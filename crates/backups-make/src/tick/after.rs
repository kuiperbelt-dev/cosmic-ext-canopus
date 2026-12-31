//! What follows a backup: it is noted as good, tested and checked, and the old ones go.

use std::time::Instant;

use super::*;
use crate::Check;
use backups_core::{ArchiveId, Doomed};

/// How often the count before the first backup is in the status.
const COUNTED: Duration = Duration::from_secs(1);
/// From one restore test, round of checking, or part of a round to the next.
const TEST: i64 = 7 * DAY;
const ROUND: i64 = 30 * DAY;
const PART: i64 = DAY;
/// So long after it was due it is late: it is put off no more, and told when it still cannot be made.
const LATE: i64 = 30 * DAY;

impl Tick<'_> {
    /// Whether `t` is so long ago, or in the future by a clock that was wrong.
    fn is_past(&self, t: Option<Time>, span: i64) -> bool {
        t.is_none_or(|t| t > self.now || self.now.secs() - t.secs() >= span)
    }

    /// Damage or a failed restore test holds up everything that takes something out of the repository.
    pub(super) fn is_harmed(&self) -> bool {
        self.mem.damaged.is_some() || self.mem.test_failed.is_some()
    }

    /// Gives up the reserve, which a server does not have, removes what is due anyway, frees the space and takes the
    /// reserve again.
    pub(super) fn make_room(&mut self, location: &Location) -> std::result::Result<(), Stopped> {
        if self.is_harmed() {
            // Nothing may be removed, and the reserve is only there to make that possible.
            return Err(Stopped::Problem(Problem::DiskFull, "full", Retry::Soon));
        }
        cosmic_ext_log::warning!("disk-full", "The backup disk is full; making room");
        let stop = self.world.stop.clone();
        // Noted first, so that a run that is killed here does not leave it given up.
        self.mem.reserve_given_up = true;
        self.save_memory();
        self.engine
            .reserve(false, &stop)
            .map_err(|e| self.cause(e, location))?;
        let archives = self.engine.list(&stop);
        let room = archives.map_err(|e| self.cause(e, location)).and_then(|a| {
            self.mem.removed = None;
            self.remove(&a, location)?;
            if self.mem.compacted == Some(self.now) {
                return Ok(());
            }
            self.engine
                .compact(&stop)
                .map_err(|e| self.cause(e, location))
        });
        self.take_reserve();
        room
    }

    /// Without it the disk can fill up so far that nothing can be removed either. Tried again at the next run.
    pub(super) fn take_reserve(&mut self) {
        match self.engine.reserve(true, &self.world.stop) {
            Ok(()) => self.mem.reserve_given_up = false,
            Err(e) => cosmic_ext_log::warning!(
                "reserve-failed",
                "The reserve on the backup disk is not taken: {}",
                e.code()
            ),
        }
    }

    pub(super) fn good(&mut self, id: ArchiveId, made: &Made) {
        let before = self.mem.good.as_ref().map(|g| g.files);
        let ended = time(&self.world.sense.now());
        let took = u64::try_from(ended.secs() - self.now.secs()).ok();
        self.mem.good = Some(Good {
            took: took.map(std::time::Duration::from_secs),
            time: self.now,
            archive: id,
            files: made.files,
            unread: made.unread_count,
            unread_folders: made.unread_folders,
            size: Some((made.bytes, made.new_bytes)),
        });
        self.mem.first_good.get_or_insert(self.now);
        self.mem.read = made.bytes;
        self.mem.read_files = made.files;
        self.mem.history = History {
            good: Some(self.now),
            tried: Some(self.now),
            failures: 0,
            retry: Retry::Soon,
        };
        self.mem.trouble = None;
        self.mem.awake = 0;
        for host in &self.named.as_ref().expect("set in tick").hosts {
            if !self.mem.hosts.contains(host) {
                self.mem.hosts.push(host.clone());
            }
        }
        let unread = Unread {
            paths: made.unread.clone(),
            total: made.unread_count,
        };
        if unread.save(&self.world.folders.state).is_err() {
            cosmic_ext_log::warning!(
                "unread-save-failed",
                "The list of unread files cannot be written"
            );
        }
        let far_fewer = |than: u64| made.files.saturating_mul(2) < than;
        if self.mem.far_fewer.is_some() && !far_fewer(self.mem.fewer_than) {
            // They are back.
            self.mem.far_fewer = None;
        }
        if let Some(before) = before.filter(|b| far_fewer(*b)) {
            // When files go in steps, what counts is how many there were before the first.
            let open = self.mem.far_fewer.is_some();
            let first = if open { self.mem.fewer_than } else { 0 };
            self.mem.far_fewer = Some(id);
            self.mem.fewer_than = before.max(first);
        }
    }

    /// After a good backup, which stays good whatever becomes of this.
    pub(super) fn tidy(&mut self, archives: &[ArchiveInfo], location: &Location) {
        match self.remove(archives, location) {
            Ok(()) | Err(Stopped::Interrupted) => {}
            Err(stopped) => {
                self.mem.held = vec![Held::Failed];
                if let Stopped::Problem(what, code, _) = stopped {
                    cosmic_ext_log::error!("cleanup-failed", "Removing old backups failed: {code}");
                    if matches!(what, Problem::Damaged(_)) {
                        self.damaged(what);
                    }
                }
            }
        }
    }

    /// Once a day: the old backups, and the checkpoints and empty backups that are of no use any more. Then, once a week,
    /// the space is freed.
    fn remove(
        &mut self,
        archives: &[ArchiveInfo],
        location: &Location,
    ) -> std::result::Result<(), Stopped> {
        let mut held = Vec::new();
        if self.is_harmed() {
            held.push(Held::Damaged);
        }
        if self.mem.far_fewer.is_some() {
            held.push(Held::FarFewer);
        }
        let nothing_goes = !held.is_empty();
        let stop = self.world.stop.clone();
        if stop.asked().is_some() {
            return Ok(());
        }
        let began = std::time::Instant::now();
        let (mut removed, mut freed) = (0, false);
        if self.is_past(self.mem.removed, DAY) || nothing_goes || !self.mem.held.is_empty() {
            let named = self.named();
            let empty = &self.mem.empty;
            let ours = archives
                .iter()
                .filter(|a| is_ours(named, a) && !empty.contains(&a.id))
                .cloned()
                .collect();
            let ours = counting(named, ours);
            let last = last_with(&self.mem.missing);
            let old = removal(named, &ours, self.now, self.mem.applied, &last, &Local);
            let old = old.unwrap_or_else(|why| {
                held.extend(why);
                Vec::new()
            });
            // A clock that is wrong says nothing about what is newer either.
            let ahead = match held.iter().any(|h| matches!(h, Held::Clock(_))) {
                true => ahead(&ours, self.now),
                false => Vec::new(),
            };
            let newest = ours.iter().map(|a| a.time).max();
            let newest = newest.filter(|_| ahead.is_empty());
            // One reason does not hide another: the rule is looked at all the same, so that all are told.
            if nothing_goes {
                (self.mem.held, self.mem.ahead) = (held, ahead);
                return Ok(());
            }
            // It need not be the newest: the clock may have been ahead before.
            let good = self.mem.good.as_ref().map(|g| g.archive);
            let doomed = Doomed::pick(archives, &|a| {
                if Some(a.id) == good {
                    return false;
                }
                let useless = is_our_checkpoint(named, a) || empty.contains(&a.id);
                old.contains(&a.id) || (useless && newest.is_some_and(|n| a.time < n))
            });
            if let Some(doomed) = doomed {
                self.running(Step::Removing, 0, 0);
                let count = doomed.names().count();
                cosmic_ext_log::debug!("cleanup-started", "Removing {count} old backups");
                // Some may be gone also when it does not end well.
                self.mem.to_compact = true;
                self.engine
                    .remove(doomed, &stop)
                    .map_err(|e| self.cause(e, location))?;
                removed = count;
            }
            if let Some(newest) = newest {
                let old: Vec<_> = archives.iter().filter(|a| a.time < newest).collect();
                self.mem.empty.retain(|id| !old.iter().any(|a| a.id == *id));
            }
            if held.is_empty() {
                self.mem.removed = Some(self.now);
                self.mem.applied = Some(self.saved.keep);
            }
            (self.mem.held, self.mem.ahead) = (held, ahead);
        }
        if self.mem.to_compact
            && self.is_past(self.mem.compacted, 7 * DAY)
            && stop.asked().is_none()
        {
            self.running(Step::Freeing, 0, 0);
            self.engine
                .compact(&stop)
                .map_err(|e| self.cause(e, location))?;
            self.mem.compacted = Some(self.now);
            self.mem.to_compact = false;
            freed = true;
        }
        if removed > 0 || freed {
            cosmic_ext_log::info!(
                "cleanup-finished",
                "Cleanup finished: {removed} old backups removed, space freed: {}, {} s",
                if freed { "yes" } else { "no" },
                began.elapsed().as_secs()
            );
        }
        Ok(())
    }

    /// Once a week, looks for git repositories inside what is skipped.
    ///
    /// With `told`, what has been counted is in the status as it grows.
    pub(super) fn measure(&mut self, told: bool) {
        let now = self.now;
        let stop = &self.world.stop;
        if stop.asked().is_some() || !self.is_past(self.mem.measured, 7 * DAY) {
            return;
        }
        let named = self.named();
        let cancel = Cancel::new();
        let mut status = self.status.clone();
        let folders = &self.world.folders;
        let began = Some(self.now);
        let mut last = Instant::now();
        let sizes = measure(
            &named.skip,
            &self.world.folders.homes.home,
            &named.roots,
            &self.world.sense.mounts(),
            &cancel,
            &mut |sizes| {
                if stop.asked().is_some() {
                    cancel.cancel();
                }
                if told && last.elapsed() >= COUNTED {
                    last = Instant::now();
                    status.state = State::Running {
                        step: Step::Preparing,
                        files: sizes.included.files,
                        new_bytes: 0,
                        left: None,
                        read: 0,
                        total: sizes.included.bytes,
                    };
                    status.going.began = began;
                    written(folders, status.clone());
                }
            },
        );
        if sizes.complete {
            self.mem.repos = sizes.kept_repos;
            self.mem.marked = sizes.marked;
            if self.mem.good.is_none() {
                self.mem.read = sizes.included.bytes;
                self.mem.read_files = sizes.included.files;
            }
            self.mem.measured = Some(now);
        }
    }

    /// The time of the last restore test, or of the first backup without one, when the last backup came long after the
    /// next was due.
    pub(super) fn test_late(&self) -> Option<Time> {
        self.late(self.mem.test_tried, TEST)
    }

    /// The same for the last check.
    pub(super) fn check_late(&self) -> Option<Time> {
        match self.mem.checking {
            true => self.late(self.mem.checked_part, PART),
            false => self.late(self.mem.checked, ROUND),
        }
    }

    fn late(&self, last: Option<Time>, every: i64) -> Option<Time> {
        let last = last.filter(|t| *t <= self.now);
        let due = if last.is_some() { every } else { 0 };
        let since = last.or(self.mem.first_good)?;
        let newest = self.mem.good.as_ref()?.time;
        (newest.secs() - since.secs() >= due + LATE).then_some(since)
    }

    /// The restore test once a week, and a part of checking a day until a month's round is through. When they are to be
    /// `put_off`, only what is late.
    pub(super) fn verify(&mut self, put_off: bool) {
        let test = !put_off || self.test_late().is_some();
        let check = !put_off || self.check_late().is_some();
        let stop = self.world.stop.clone();
        let now = self.now;
        if test && stop.asked().is_none() && self.is_past(self.mem.test_tried, TEST) {
            let id = self.mem.good.as_ref().map(|g| g.archive);
            let archive = self
                .engine
                .list(&stop)
                .ok()
                .and_then(|a| a.into_iter().find(|a| Some(a.id) == id));
            'test: {
                let Some(archive) = archive else {
                    break 'test;
                };
                self.running(Step::Testing, 0, 0);
                // Another draw would hardly find them again.
                let again = self.mem.tested.as_ref().map(|t| t.names.clone());
                match self
                    .engine
                    .test(&archive, &again.unwrap_or_default(), &stop)
                {
                    Ok(mut tested) => {
                        tested.time = now;
                        self.mem.test_tried = Some(now);
                        // With no file to compare, the test says nothing.
                        if tested.files == 0 {
                            cosmic_ext_log::debug!(
                                "restore-test-empty",
                                "Restore test: no file to compare"
                            );
                            break 'test;
                        }
                        self.mem.test_failed = (tested.differ > 0).then_some(Trouble {
                            what: Problem::TestFailed {
                                differ: tested.differ,
                                files: tested.files,
                            },
                            since: now,
                        });
                        self.mem.tested = Some(tested);
                    }
                    Err(Error::Damaged { detail }) => self.damaged(Problem::Damaged(detail)),
                    Err(Error::Canceled) => {}
                    Err(e) => cosmic_ext_log::warning!(
                        "restore-test-failed",
                        "The restore test was not made: {}",
                        e.code()
                    ),
                }
            }
        }
        let due = self.mem.checking
            || self.mem.damaged.is_some()
            || self.is_past(self.mem.checked, ROUND);
        if check && stop.asked().is_none() && due && self.is_past(self.mem.checked_part, PART) {
            self.running(Step::Checking, 0, 0);
            let part = self.engine.check(Check::Part, &stop);
            let round = match part {
                Ok(false) => Ok(false),
                Ok(true) => self.engine.check(Check::Newest, &stop).map(|_| true),
                Err(e) => Err(e),
            };
            match round {
                Ok(through) => {
                    self.mem.checked_part = Some(now);
                    self.mem.checking = !through;
                    if through {
                        // Borg goes on behind damage it found, so the end of such a round says nothing. The next one
                        // starts with the first part again.
                        if self.mem.whole || self.mem.damaged.is_none() {
                            self.mem.checked = Some(now);
                            self.mem.damaged = None;
                        }
                        self.mem.whole = true;
                    }
                }
                Err(Error::Damaged { detail }) => {
                    self.mem.checked_part = Some(now);
                    self.mem.checking = false;
                    self.damaged(Problem::Damaged(detail));
                }
                Err(Error::Canceled) => {}
                Err(e) => cosmic_ext_log::warning!(
                    "check-failed",
                    "The check of the backups was not made: {}",
                    e.code()
                ),
            }
        }
        self.status.state = State::Idle;
    }
}
