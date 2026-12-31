//! The backups the user asked to have deleted (`Set::unwanted`). They go at the next tick, due or not.

use backups_core::{ArchiveId, Doomed};

use super::*;

impl Tick<'_> {
    /// Deletes what was asked for and frees the space. `location` is where the repository is, if it is there.
    pub(super) fn delete_unwanted(&mut self, location: Option<&Location>) {
        let unwanted = &self.saved.unwanted;
        self.mem.deleted.retain(|id| unwanted.contains(id));
        if self.wanted().is_empty() && !self.mem.freeing {
            self.mem.delete_after = None;
            return;
        }
        // While the backups are harmed, nothing is taken out of them.
        let later = self.mem.delete_after.is_some_and(|t| t > self.now);
        let stop = self.world.stop.asked().is_some();
        let Some(location) = location.filter(|_| !self.is_harmed() && !later && !stop) else {
            return;
        };
        let outcome = self.delete_from(location);
        self.status.state = State::Idle;
        match outcome {
            Ok(()) => self.mem.delete_after = None,
            Err(Stopped::Held(program)) => self.status.state = State::Held(program),
            Err(Stopped::Keyring) => self.status.state = State::Waiting(Why::Keyring),
            Err(Stopped::Interrupted) => {}
            Err(Stopped::Problem(what, code, retry)) => {
                cosmic_ext_log::error!("cleanup-failed", "Deleting backups failed: {code}");
                // Such as a server that refuses: asking it every few minutes would only shut this computer out.
                if retry == Retry::NextDue {
                    self.mem.delete_after = Some(Time::from_secs(self.now.secs() + HOUR));
                }
                if matches!(what, Problem::Damaged(_)) {
                    self.damaged(what);
                }
            }
        }
    }

    /// Those asked for that may still be in the repository.
    fn wanted(&self) -> Vec<ArchiveId> {
        let unwanted = self.saved.unwanted.iter();
        unwanted
            .filter(|id| !self.mem.deleted.contains(id))
            .copied()
            .collect()
    }

    /// Those of `archives` that go. A backup that is not to count goes when asked for, and protects no other one.
    fn doomed(&self, archives: &[ArchiveInfo]) -> Option<Doomed> {
        let (named, wanted) = (self.named(), self.wanted());
        let apart = |a: &ArchiveInfo| self.saved.not_counted.contains(&a.id);
        let ours = archives.iter().filter(|a| is_ours(named, a) && !apart(a));
        let newest = ours.map(|a| a.time).max()?;
        let good = self.mem.good.as_ref().map(|g| g.archive);
        Doomed::pick(archives, &|a| {
            wanted.contains(&a.id)
                && is_ours(named, a)
                && Some(a.id) != good
                && (a.time < newest || apart(a))
        })
    }

    /// Reads again what is asked for: the user may have taken it back since the tick began. Whether that worked.
    fn ask_again(&mut self) -> bool {
        let Ok(settings) = Settings::load(&self.world.folders.settings()) else {
            return false;
        };
        let set = settings.and_then(|s| s.sets.into_iter().find(|s| s.id == self.saved.id));
        self.saved.unwanted = set.map(|s| s.unwanted).unwrap_or_default();
        true
    }

    fn delete_from(&mut self, location: &Location) -> std::result::Result<(), Stopped> {
        let unsure = match self.other(location) {
            Ok(Some(program)) => return Err(Stopped::Held(program)),
            Ok(None) => None,
            Err(program) => Some(program),
        };
        // Only the repository that the backups are known to be in.
        let Some(known) = self.mem.repository.clone() else {
            return Ok(());
        };
        let stop = self.world.stop.clone();
        let job = Job {
            set: &self.saved,
            location,
            known: Some(&known),
            make: false,
        };
        let prepared = self
            .engine
            .prepare(&job, false, &stop)
            .map_err(|e| self.cause(e, location))?;
        if prepared.id != known {
            return Err(Stopped::Problem(
                Problem::NotYours,
                "not-yours",
                Retry::Soon,
            ));
        }
        if self.mem.reserve_given_up {
            self.take_reserve();
        }
        let mut archives = self
            .engine
            .list(&stop)
            .map_err(|e| self.cause(e, location))?;
        if let Some(program) = unsure.filter(|_| self.still_writes(&archives)) {
            return Err(Stopped::Held(program));
        }

        if self.doomed(&archives).is_some() {
            // Said first, then read: the window saves first and then looks, so one of the two sees the other.
            self.running(Step::Removing, 0, 0);
            if !self.ask_again() {
                return Ok(());
            }
        }
        let began = std::time::Instant::now();
        let mut deleted_now = 0;
        if let Some(doomed) = self.doomed(&archives) {
            deleted_now = doomed.names().count();
            cosmic_ext_log::debug!("cleanup-started", "Deleting {deleted_now} backups");
            // Noted first: some may be gone also when it does not end well, and a run may be killed.
            self.mem.freeing = true;
            self.mem.to_compact = true;
            self.save_memory();
            self.with_room(location, |engine, stop| {
                engine.remove(doomed.clone(), stop).map(drop)
            })?;
            archives = self
                .engine
                .list(&stop)
                .map_err(|e| self.cause(e, location))?;
        }
        // Gone is only what the repository does not list, however it went.
        let gone = self.wanted().into_iter();
        let gone = gone.filter(|id| !archives.iter().any(|a| a.id == *id));
        self.mem.deleted.extend(gone);
        let deleted = &self.mem.deleted;
        self.mem.ahead.retain(|id| !deleted.contains(id));
        if self.mem.freeing {
            self.running(Step::Freeing, 0, 0);
            self.with_room(location, |engine, stop| engine.compact(stop))?;
            self.mem.freeing = false;
            self.mem.to_compact = false;
            self.mem.compacted = Some(self.now);
        }
        if deleted_now > 0 {
            cosmic_ext_log::info!(
                "cleanup-finished",
                "Cleanup finished: {deleted_now} backups deleted, {} s",
                began.elapsed().as_secs()
            );
        }
        Ok(())
    }

    /// Does `write`, and when the disk is full once more with the reserve given up.
    fn with_room(
        &mut self,
        location: &Location,
        write: impl Fn(&mut dyn Engine, &backups_core::Stop) -> Result<()>,
    ) -> std::result::Result<(), Stopped> {
        let stop = self.world.stop.clone();
        let Err(error) = write(self.engine, &stop) else {
            return Ok(());
        };
        if !self.is_full(&error, location) {
            return Err(self.cause(error, location));
        }
        // Noted first, so that a run that is killed here does not leave it given up.
        self.mem.reserve_given_up = true;
        self.save_memory();
        self.engine
            .reserve(false, &stop)
            .map_err(|e| self.cause(e, location))?;
        let done = write(self.engine, &stop).map_err(|e| self.cause(e, location));
        self.take_reserve();
        done
    }
}
