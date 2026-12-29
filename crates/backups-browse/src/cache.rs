//! Pieces of contents in memory. Several readers of one piece fetch it once.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use backups_core::{Cancel, Error, PieceId, Result};

pub type Data = Arc<Vec<u8>>;
/// Gets pieces from the repository, in the order asked for.
pub type Fetch<'a> = &'a dyn Fn(&[PieceId]) -> Result<Vec<Vec<u8>>>;

enum Slot {
    /// Somebody is fetching it.
    Coming,
    There {
        data: Data,
        used: u64,
    },
}

#[derive(Default)]
struct State {
    slots: HashMap<PieceId, Slot>,
    /// By `used`, the one that was not used for longest first.
    order: BTreeMap<u64, PieceId>,
    bytes: usize,
    clock: u64,
}

impl State {
    fn there(&mut self, id: &PieceId) -> Option<Data> {
        self.clock += 1;
        match self.slots.get_mut(id)? {
            Slot::There { data, used } => {
                self.order.remove(used);
                *used = self.clock;
                self.order.insert(*used, *id);
                Some(data.clone())
            }
            Slot::Coming => None,
        }
    }

    /// Drops what was not used for longest.
    fn shrink(&mut self, limit: usize) {
        while self.bytes > limit
            && let Some((_, id)) = self.order.pop_first()
        {
            if let Some(Slot::There { data, .. }) = self.slots.remove(&id) {
                self.bytes -= data.len();
            }
        }
    }
}

pub struct Cache {
    state: Mutex<State>,
    /// Told when a fetch ends.
    came: Condvar,
    limit: usize,
}

/// The pieces that one thread is fetching. What did not come is free for others again when this goes.
struct Fetching<'a> {
    cache: &'a Cache,
    ids: Vec<PieceId>,
}

impl Drop for Fetching<'_> {
    fn drop(&mut self) {
        let mut state = self.cache.lock();
        for id in &self.ids {
            if matches!(state.slots.get(id), Some(Slot::Coming)) {
                state.slots.remove(id);
            }
        }
        drop(state);
        self.cache.came.notify_all();
    }
}

impl Cache {
    pub fn new(limit: usize) -> Cache {
        Cache {
            state: Mutex::default(),
            came: Condvar::new(),
            limit,
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The pieces, when all of them are here.
    pub fn at_hand(&self, ids: &[PieceId]) -> Option<Vec<Data>> {
        let mut state = self.lock();
        ids.iter().map(|id| state.there(id)).collect()
    }

    fn put(&self, ids: &[PieceId], all: Vec<Vec<u8>>, mut each: impl FnMut(PieceId, &Data)) {
        let mut state = self.lock();
        for (id, data) in ids.iter().zip(all) {
            state.clock += 1;
            let (data, used) = (Arc::new(data), state.clock);
            state.bytes += data.len();
            each(*id, &data);
            state.order.insert(used, *id);
            state.slots.insert(*id, Slot::There { data, used });
        }
        state.shrink(self.limit);
    }

    /// How many of `ids`, from the first on, are here or being fetched.
    pub fn known(&self, ids: &[PieceId]) -> usize {
        let state = self.lock();
        ids.iter()
            .take_while(|id| state.slots.contains_key(*id))
            .count()
    }

    /// Fetches those of `ids` that are not here and that nobody is fetching.
    pub fn fill(&self, ids: &[PieceId], fetch: Fetch) -> Result<()> {
        let mut missing = Vec::new();
        let mut state = self.lock();
        for id in ids {
            if !state.slots.contains_key(id) {
                state.slots.insert(*id, Slot::Coming);
                missing.push(*id);
            }
        }
        drop(state);
        if missing.is_empty() {
            return Ok(());
        }
        let fetching = Fetching {
            cache: self,
            ids: missing,
        };
        let all = fetch(&fetching.ids)?;
        self.put(&fetching.ids, all, |_, _| {});
        Ok(())
    }

    /// The pieces `wanted`. What is not here comes from `fetch`, together with those of `ahead` that are not here
    /// either. A piece of `ahead` that cannot be read is no error.
    pub fn get(
        &self,
        wanted: &[PieceId],
        ahead: &[PieceId],
        cancel: &Cancel,
        fetch: Fetch,
    ) -> Result<Vec<Data>> {
        // Held here too, because a small cache may drop them before all are there.
        let mut have: HashMap<PieceId, Data> = HashMap::new();
        let mut ahead = ahead;
        loop {
            let mut state = self.lock();
            let mut missing = Vec::new();
            let mut coming = false;
            for id in wanted {
                if have.contains_key(id) {
                    continue;
                }
                match state.there(id) {
                    Some(data) => drop(have.insert(*id, data)),
                    None if state.slots.contains_key(id) => coming = true,
                    None if missing.contains(id) => {}
                    None => missing.push(*id),
                }
            }
            if missing.is_empty() && !coming {
                return Ok(wanted.iter().map(|id| have[id].clone()).collect());
            }
            if cancel.is_canceled() {
                return Err(Error::Canceled);
            }
            if missing.is_empty() {
                let wait = Duration::from_millis(100);
                drop(self.came.wait_timeout(state, wait));
                continue;
            }
            let must = missing.len();
            for id in ahead {
                if !state.slots.contains_key(id) && !missing.contains(id) {
                    missing.push(*id);
                }
            }
            for id in &missing {
                state.slots.insert(*id, Slot::Coming);
            }
            drop(state);
            let fetching = Fetching {
                cache: self,
                ids: missing,
            };
            let ids = &fetching.ids;
            match fetch(ids) {
                Ok(all) if all.len() == ids.len() => {
                    self.put(ids, all, |id, data| {
                        if wanted.contains(&id) {
                            have.insert(id, data.clone());
                        }
                    });
                }
                Ok(_) => {
                    return Err(Error::Damaged {
                        detail: "pieces are missing".into(),
                    });
                }
                Err(Error::Canceled) => return Err(Error::Canceled),
                // One that was only read ahead may be the damaged one.
                Err(_) if ids.len() > must => ahead = &[],
                Err(e) => return Err(e),
            }
        }
    }
}
