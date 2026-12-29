//! The name of a backup's folder: its date and time, so that names sort by time.

use std::collections::{HashMap, HashSet};

use backups_core::{ArchiveId, Time};
use chrono::{DateTime, TimeZone};

/// Names once given stay for as long as the file system is there, also when backups come and go around them.
#[derive(Default)]
pub struct Names {
    given: HashMap<ArchiveId, String>,
}

impl Names {
    /// Names those of `backups` that have none yet. Give them oldest first: of two in the same minute the older one gets
    /// the plain name, the other one its seconds too.
    pub fn give<Z: TimeZone>(
        &mut self,
        backups: impl IntoIterator<Item = (ArchiveId, Time)>,
        zone: &Z,
    ) where
        Z::Offset: std::fmt::Display,
    {
        let mut used: HashSet<String> = self.given.values().cloned().collect();
        for (id, time) in backups {
            if self.given.contains_key(&id) {
                continue;
            }
            let time: DateTime<Z> = DateTime::from_timestamp_nanos(time.0).with_timezone(zone);
            let long = time.format("%Y-%m-%d %H.%M.%S").to_string();
            let name = std::iter::once(time.format("%Y-%m-%d %H.%M").to_string())
                .chain(std::iter::once(long.clone()))
                .chain((2..).map(|n| format!("{long} ({n})")))
                .find(|name| !used.contains(name))
                .expect("the numbers do not end");
            used.insert(name.clone());
            self.given.insert(id, name);
        }
    }

    pub fn of(&self, id: ArchiveId) -> Option<&str> {
        self.given.get(&id).map(String::as_str)
    }
}
