//! One run of the runner: looks what is due, and does it.

mod after;
mod app_list;
mod folders;
mod tell;
mod unwanted;

use std::path::PathBuf;
use std::time::Duration;

use backups_core::{
    ArchiveInfo, BackupPath, Cancel, Error, Location, NewArchive, Result, Time, WriteEvent,
};
use backups_import::{Program, find, rivals};
use backups_plan::apps::APP_LIST;
use backups_plan::*;
use chrono::{DateTime, Local};

use crate::restore_test::on_disk;
use crate::state::{self, Made as Repositories, Run, Seen, SetState, State as Memory};
use crate::{Engine, Job, World};
use tell::{failed, written};

const HOUR: i64 = 3600;
/// The timer looks at least this often.
const LOOK: i64 = 5 * 60;
const DAY: i64 = 24 * HOUR;
/// Longer between two ticks and the computer was asleep or off.
const TICK: i64 = 10 * 60;
/// Less free than this on the disk of borg's cache, and a backup does not start.
const NEEDS: u64 = 1_000_000_000;
/// So many runs in a row that were cut off are told.
const CUT_OFF: u32 = 3;

/// Does whatever is due, writes the status and returns it. The caller holds the run's lock.
pub fn tick(world: &World, engine: &mut dyn Engine) -> Status {
    let started = world.sense.now();
    let now = time(&started);
    let folders = &world.folders;
    let settings = match Settings::load(&folders.settings()) {
        Ok(None) if was_set_up(folders) => {
            cosmic_ext_log::error!("settings-gone", "The backup settings are gone");
            return failed(world, Problem::Settings);
        }
        Ok(settings) => settings,
        Err(e) => {
            cosmic_ext_log::error!("settings-unreadable", "The backup settings cannot be used");
            drop::<Broken>(e);
            return failed(world, Problem::Settings);
        }
    };
    let Some(set) = settings.and_then(|s| s.sets.into_iter().next()) else {
        return Status::default();
    };
    let mut memory = match Memory::load(folders) {
        Ok(memory) => memory,
        Err(_) => {
            cosmic_ext_log::error!("state-unreadable", "state.json cannot be read");
            let what = "state.json cannot be read".to_string();
            return failed(world, Problem::Failed(what));
        }
    };
    let status = read_status(&folders.state);
    let mem = match memory.sets.remove(&set.id.0) {
        Some(mem) => mem,
        None => remembered(&status, &set, folders, now),
    };
    let mut run = Tick {
        world,
        engine,
        mem,
        memory,
        saved: set,
        named: None,
        now,
        started,
        status,
        most_read: 0,
    };
    run.status.tick = now;
    run.status.state = State::Idle;
    run.status.next = None;
    run.tick();
    run.finish()
}

/// Whether a set is known from elsewhere when there is no settings file.
fn was_set_up(folders: &Folders) -> bool {
    read_status(&folders.state).set.is_some()
        || !Repositories::load(folders).0.is_empty()
        || Memory::load(folders).map_or(true, |m| !m.sets.is_empty())
}

/// What is still known of a set that the state has nothing of: it is new, or the state was lost.
fn remembered(status: &Status, set: &Set, folders: &Folders, now: Time) -> SetState {
    let mut mem = SetState {
        repository: Repositories::load(folders).0.remove(&set.id.0),
        ..SetState::default()
    };
    match Seen::load(folders).0.remove(&set.id.0) {
        // A folder that was not chosen has a disk of its own.
        Some(seen) => {
            (mem.folders, mem.disks) = seen.into_iter().partition(|(f, _)| set.roots.contains(f));
        }
        None if mem.repository.is_some() => {
            // Before the backup that may follow at once.
            let before = Time::from_secs(now.secs() - 1);
            mem.unsure = set.roots.iter().map(|r| (r.clone(), before)).collect();
        }
        // The first run.
        None => {}
    }
    if status.set.as_ref() != Some(&set.id.0) {
        return mem;
    }
    mem.good = status.last_good.clone();
    mem.first_good = mem.good.as_ref().map(|g| g.time);
    for missing in &status.missing {
        if let Some(last) = missing.last {
            let of = match missing.disk {
                true => &mut mem.disks,
                false => &mut mem.folders,
            };
            of.insert(missing.folder.clone(), last);
        }
    }
    for trouble in status.troubles() {
        match trouble.what {
            Problem::Damaged(_) => mem.damaged = Some(trouble.clone()),
            Problem::TestFailed { .. } => {
                mem.test_failed = Some(trouble.clone());
                mem.tested = status.tested.clone();
            }
            Problem::FarFewer(id) => {
                // How many there were is not known any more: only an answer ends it.
                (mem.far_fewer, mem.fewer_than) = (Some(id), u64::MAX);
            }
            _ => {}
        }
    }
    mem
}

fn time(at: &DateTime<Local>) -> Time {
    Time::from_secs(at.timestamp())
}

struct Tick<'a> {
    world: &'a World<'a>,
    engine: &'a mut dyn Engine,
    memory: Memory,
    mem: SetState,
    /// The set as the settings have it.
    saved: Set,
    /// The set as this computer names its archives.
    named: Option<Set>,
    now: Time,
    started: DateTime<Local>,
    status: Status,
    /// The most that any try of this run has read.
    most_read: u64,
}

/// What a backup that was made had.
#[derive(Default)]
struct Made {
    files: u64,
    /// Bytes read.
    bytes: u64,
    new_bytes: u64,
    unread: Vec<BackupPath>,
    unread_count: u64,
    unread_folders: u64,
}

impl Tick<'_> {
    fn save_memory(&mut self) {
        let mut memory = self.memory.clone();
        memory
            .sets
            .insert(self.saved.id.0.clone(), self.mem.clone());
        if memory.save(&self.world.folders).is_err() {
            cosmic_ext_log::error!("state-save-failed", "state.json cannot be written");
        }
    }

    fn named(&self) -> &Set {
        self.named.as_ref().unwrap_or(&self.saved)
    }

    /// Adds to what is backed up the git repositories found inside skipped folders, at setup and since.
    fn keep_repos(&mut self) {
        let named = self.named.as_mut().expect("set in tick");
        for repo in &self.mem.repos {
            if !named.skip.kept.contains(repo) {
                named.skip.kept.push(repo.clone());
            }
        }
    }

    fn tick(&mut self) {
        let (machine, host) = self.world.sense.machine();
        let mut named = self.saved.clone();
        named.claim(&machine, &host);
        for earlier in self.mem.hosts.iter().rev() {
            if !named.hosts.contains(earlier) {
                named.hosts.insert(0, earlier.clone());
            }
        }
        self.named = Some(named);
        self.keep_repos();
        if let Some(last) = self.mem.ticked
            && last <= self.now
        {
            self.mem.awake += (self.now.secs() - last.secs()).min(TICK);
        }
        if self.saved.maker != Maker::Us {
            return;
        }

        self.mem.first.get_or_insert(self.now);
        self.hear();
        self.cut_off();

        let place = &self.saved.place;
        // Asking for it mounts what is mounted on demand.
        let exists = place.location.local_path().is_some_and(|p| p.exists());
        let mounts = self.world.sense.mounts();
        let location = place.find(&mounts).filter(|l| {
            // On the right disk, a repository that is not there is gone. Without a disk to compare, it may be away.
            let sure = l.is_remote() || place.disk.is_some() || place.on.is_some();
            place.is_there(l, &mounts) && (sure || exists || self.new_repository())
        });
        let label = match &self.saved.place.disk {
            Some(disk) => disk.label.clone(),
            None => self.saved.place.location.url.clone(),
        };
        if location.is_some() {
            self.mem.disk_seen = Some(self.now);
        }
        // Before what is due: it needs no backup to be due, and frees room for one.
        self.delete_unwanted(location.as_ref());
        let state = &self.world.folders.state;
        let asked = state.0.join(NOW).exists();
        let remote = location.as_ref().is_some_and(Location::is_remote);
        let battery = self.world.sense.power().battery;
        let conditions = Conditions {
            asked,
            battery,
            remote,
            metered: remote && self.world.sense.metered(),
            metered_allowed: self.saved.metered,
            disk_away: location.is_none().then_some(label),
        };
        let due = due(
            &self.saved.schedule,
            &self.mem.history,
            self.started,
            &conditions,
        );
        match due {
            Due::At(at) => self.status.next = Some(at),
            Due::ByHand => {}
            Due::Waiting(why) => self.status.state = State::Waiting(why),
            Due::Now => {
                if let Some(location) = location {
                    self.run(location, asked, battery.is_some());
                }
            }
        }
    }

    /// Whether the repository is still to be made.
    fn new_repository(&self) -> bool {
        self.mem.repository.is_none() && !self.saved.made
    }

    /// Notes the end of a run that could not do so itself: it was killed, or the computer went off.
    fn cut_off(&mut self) {
        let Some(start) = self.mem.running.take() else {
            return;
        };
        self.mem.cut_off += 1;
        self.mem.history.tried = Some(start);
        self.mem.history.failures += 1;
        self.mem.history.retry = Retry::Soon;
        cosmic_ext_log::warning!("backup-cut-off", "The last backup was cut off");
        self.add_line(&Run {
            start,
            end: self.mem.ticked.unwrap_or(start),
            files: 0,
            new_bytes: 0,
            code: "cut-off".into(),
        });
        if self.mem.cut_off >= CUT_OFF {
            let what = format!("The last {} backups were cut off", self.mem.cut_off);
            self.trouble(Problem::Failed(what));
        }
        self.tell();
    }

    fn add_line(&self, line: &Run) {
        if state::add_run(&self.world.folders.state.0, line).is_err() {
            cosmic_ext_log::warning!("history-save-failed", "history.jsonl cannot be written");
        }
    }

    /// The other program that is set to back up to this place, or `Err` when Vorta's settings cannot be read.
    fn other(&self, location: &Location) -> std::result::Result<Option<Program>, Program> {
        let homes = &self.world.folders.homes;
        let mut unreadable = None;
        for source in find(homes) {
            match other_writes(&source, location, homes) {
                Ok(true) => return Ok(Some(source.program)),
                Ok(false) => {}
                Err(_) => unreadable = Some(source.program),
            }
        }
        let same = rivals(homes).into_iter().find(|rival| {
            rival.program != Program::Vorta && rival.places.iter().any(|p| p.same_place(location))
        });
        match (same, unreadable) {
            (Some(rival), _) => Ok(Some(rival.program)),
            (None, unreadable) => unreadable.map_or(Ok(None), Err),
        }
    }

    /// Two or more new archives of this computer that are not ours, since the last look.
    fn still_writes(&self, archives: &[ArchiveInfo]) -> bool {
        let named = self.named();
        let theirs = archives.iter().filter(|a| {
            self.mem.looked.is_some_and(|since| a.time > since)
                && named.hosts.contains(&a.host)
                && !is_ours(named, a)
                && !is_our_checkpoint(named, a)
        });
        theirs.count() >= 2
    }

    /// Whether an error is the repository's disk being full.
    fn is_full(&self, error: &Error, location: &Location) -> bool {
        matches!(error, Error::Full)
            // A full disk can also end borg without a word about it.
            || (matches!(error, Error::Borg { .. })
                && location
                    .local_path()
                    .and_then(|p| self.world.sense.free(p))
                    .is_some_and(|f| f < NEEDS / 10))
    }

    /// Starts a backup, and after a good one what else is due.
    fn run(&mut self, location: Location, asked: bool, on_battery: bool) {
        let state = self.world.folders.state.0.clone();
        let unsure = match self.other(&location) {
            Ok(Some(program)) => {
                self.status.state = State::Held(program);
                return;
            }
            Ok(None) => None,
            Err(program) => Some(program),
        };
        let _ = std::fs::remove_file(state.join(NOW));
        let _ = std::fs::remove_file(state.join(STOP));
        let _awake = (!on_battery)
            .then(|| self.world.sense.keep_awake())
            .flatten();
        self.running(Step::Preparing, 0, 0);
        cosmic_ext_log::debug!("backup-started", "A backup starts");
        self.mem.running = Some(self.now);
        self.mem.ticked = Some(self.now);
        self.save_memory();
        let mut made = Made::default();
        let outcome = self.back_up(&location, unsure, &mut made);
        // "Back up now" during a run is this run.
        let _ = std::fs::remove_file(state.join(NOW));
        let end = time(&self.world.sense.now());
        self.mem.running = None;
        self.mem.cut_off = 0;
        let code = match &outcome {
            Ok(_) => "good",
            Err(Stopped::Held(_)) => "held",
            Err(Stopped::Problem(_, code, _)) => code,
            Err(Stopped::Keyring) => "keyring",
            Err(Stopped::Interrupted) => "stopped",
        };
        let seconds = end.secs() - self.now.secs();
        match &outcome {
            Ok(_) => cosmic_ext_log::info!(
                "backup-finished",
                "Backup finished: {} files, {} new bytes, {} not read, {seconds} s",
                made.files,
                made.new_bytes,
                made.unread_count
            ),
            // Once for a row of failures: the runner comes back every few minutes.
            Err(Stopped::Problem(..)) if self.mem.history.failures == 0 => {
                cosmic_ext_log::error!("backup-failed", "Backup failed: {code}, after {seconds} s")
            }
            Err(_) => {
                cosmic_ext_log::debug!("backup-ended", "The run ends: {code}, after {seconds} s")
            }
        }
        let line = Run {
            start: self.now,
            end,
            files: made.files,
            new_bytes: made.new_bytes,
            code: code.into(),
        };
        // A run that only waits comes again at every tick, and is not a line each time.
        let waits = matches!(outcome, Err(Stopped::Held(_) | Stopped::Keyring));
        if !waits {
            self.add_line(&line);
        }
        self.save_memory();
        self.status.state = State::Idle;
        match outcome {
            Ok(archives) => {
                // Damage is looked for before anything is removed.
                let by_hand = self.saved.schedule == Schedule::Manual;
                let put_off = on_battery || (asked && !by_hand);
                if !put_off {
                    self.measure(false);
                }
                self.verify(put_off);
                self.tidy(&archives, &location);
                self.status.state = State::Idle;
                self.status.next = self.next(end);
            }
            Err(Stopped::Held(program)) => self.status.state = State::Held(program),
            Err(Stopped::Keyring) => self.status.state = State::Waiting(Why::Keyring),
            // Stop, sleep or logout. Only the first is told, and it waits for its next time.
            Err(Stopped::Interrupted) => {
                let asked = state.join(STOP).exists();
                if asked {
                    let _ = std::fs::remove_file(state.join(STOP));
                    self.mem.history.tried = Some(end);
                    self.mem.history.failures += 1;
                    self.mem.history.retry = Retry::NextDue;
                    self.trouble(Problem::Stopped);
                }
                // When it goes on: at the next time, or at the timer's next look.
                let soon = Time::from_secs(end.secs() + LOOK);
                self.status.next = match self.saved.schedule {
                    Schedule::Manual => None,
                    _ => Some(self.next(end).unwrap_or(soon)),
                };
            }
            Err(Stopped::Problem(problem, _, retry)) => {
                self.mem.history.tried = Some(end);
                self.mem.history.failures += 1;
                self.mem.history.retry = retry;
                let problem = match problem {
                    Problem::ServerAway { .. } => Problem::ServerAway {
                        tries: self.mem.history.failures,
                    },
                    other => other,
                };
                if matches!(problem, Problem::Damaged(_)) {
                    self.damaged(problem);
                } else {
                    self.trouble(problem);
                }
                self.status.next = self.next(end);
            }
        }
    }

    fn next(&self, now: Time) -> Option<Time> {
        let at = DateTime::from_timestamp(now.secs(), 0)?.with_timezone(&Local);
        match due(
            &self.saved.schedule,
            &self.mem.history,
            at,
            &Conditions::default(),
        ) {
            Due::At(next) => Some(next),
            _ => None,
        }
    }

    /// Keeps the time since which it has been so.
    fn trouble(&mut self, what: Problem) {
        let since = self
            .mem
            .trouble
            .as_ref()
            .filter(|t| std::mem::discriminant(&t.what) == std::mem::discriminant(&what))
            .map_or(self.now, |t| t.since);
        self.mem.trouble = Some(Trouble { what, since });
    }

    fn damaged(&mut self, what: Problem) {
        let since = self.mem.damaged.as_ref().map_or(self.now, |t| t.since);
        self.mem.damaged = Some(Trouble { what, since });
        self.mem.whole = false;
    }

    fn running(&mut self, step: Step, files: u64, new_bytes: u64) {
        self.status.state = State::Running {
            step,
            files,
            new_bytes,
            left: None,
            read: 0,
            total: 0,
        };
        self.status.going = Going {
            began: Some(self.now),
            ..Going::default()
        };
        written(&self.world.folders, self.status.clone());
    }

    fn back_up(
        &mut self,
        location: &Location,
        unsure: Option<Program>,
        made: &mut Made,
    ) -> std::result::Result<Vec<ArchiveInfo>, Stopped> {
        let stop = self.world.stop.clone();
        // The first backup is told by the folders' size how long is left, and has to find the repositories itself.
        if self.mem.measured.is_none() {
            self.measure(self.mem.good.is_none());
            self.keep_repos();
        }
        let before = self.look();
        if before.folders.is_empty() {
            self.note(&before, None);
            // Which folders are missing is told besides.
            let code = match self.mem.missing.is_empty() {
                true => "no-files",
                false => "folders-missing",
            };
            return Err(Stopped::Problem(Problem::NoFiles, code, Retry::Soon));
        }
        let cache = &self.world.folders.app.cache;
        if self.world.sense.free(cache).is_some_and(|f| f < NEEDS) {
            return Err(Stopped::Problem(
                Problem::ComputerFull,
                "computer-full",
                Retry::Soon,
            ));
        }

        let known = self.mem.repository.clone();
        let job = Job {
            set: &self.saved,
            location,
            known: known.as_ref(),
            make: self.new_repository(),
        };
        // A repository without encryption has no key to export.
        let export = !self.mem.key_exported && !self.saved.unencrypted;
        let prepared = self
            .engine
            .prepare(&job, export, &stop)
            .map_err(|e| self.cause(e, location))?;
        if known.as_ref().is_some_and(|id| *id != prepared.id) {
            return Err(Stopped::Problem(
                Problem::NotYours,
                "not-yours",
                Retry::Soon,
            ));
        }
        self.mem.repository = Some(prepared.id.clone());
        if known.is_none()
            && Repositories::add(&self.world.folders, &self.saved.id.0, prepared.id).is_err()
        {
            cosmic_ext_log::warning!("made-save-failed", "made.json cannot be written");
        }
        if let Some(key) = prepared.key {
            let file = self
                .world
                .folders
                .app
                .data
                .join(format!("key-{}.txt", self.saved.id.0));
            self.mem.key_exported = write_private(&file, key.expose()).is_ok();
        }
        self.save_memory();
        if self.mem.reserve_given_up {
            self.take_reserve();
        }

        // Another program's settings cannot be read: its new archives tell whether it still writes.
        if let Some(program) = unsure {
            let archives = self
                .engine
                .list(&self.world.stop)
                .map_err(|e| self.cause(e, location))?;
            if self.still_writes(&archives) {
                return Err(Stopped::Held(program));
            }
        }

        self.create(location, made)?;
        let archives = self
            .engine
            .list(&self.world.stop)
            .map_err(|e| self.cause(e, location))?;
        self.mem.looked = Some(self.now);
        let name = archive_name(self.named(), self.now);
        // Good is only what the repository lists.
        let Some(new) = archives.iter().find(|a| a.name == name) else {
            return Err(Stopped::Problem(
                Problem::Failed(String::new()),
                "not-listed",
                Retry::Soon,
            ));
        };
        // The list of apps is in every backup, and is not one of the person's files.
        if made.files <= u64::from(self.world.folders.app.data.join(APP_LIST).is_file()) {
            self.mem.empty.push(new.id);
            return Err(Stopped::Problem(Problem::NoFiles, "no-files", Retry::Soon));
        }
        // A disk may have gone while borg was at work.
        let both = before.both(&self.look());
        self.note(&both, Some(new.time));
        self.good(new.id, made);
        Ok(archives)
    }

    fn create(&mut self, location: &Location, made: &mut Made) -> std::result::Result<(), Stopped> {
        let named = self.named().clone();
        let home = &self.world.folders.homes.home;
        let roots: Vec<PathBuf> = named.roots.iter().filter_map(|r| real(r)).collect();
        let mounts = self.world.sense.mounts();
        let mut taking = taking(&named.skip, home, &roots, &mounts, &self.mem.marked);
        if let Some(folder) = location.local_path() {
            // The repository does not go into itself.
            taking.rules.extend(never_in(&taking.roots, folder));
        }
        let always = self.list_apps(&named.skip, &roots);
        let new = NewArchive {
            name: archive_name(&named, self.now),
            roots: taking.roots,
            always,
            rules: taking.rules,
            if_present: taking.if_present,
            exclude_caches: taking.exclude_caches,
            compression: named.compression.clone(),
        };
        self.running(Step::BackingUp, 0, 0);
        let mut full = false;
        loop {
            match self.create_once(&new, made) {
                Ok(()) => return Ok(()),
                Err(error) => {
                    let disk_full = self.is_full(&error, location);
                    if disk_full && !full {
                        full = true;
                        self.make_room(location)?;
                        continue;
                    }
                    if disk_full {
                        return Err(Stopped::Problem(Problem::DiskFull, "full", Retry::Soon));
                    }
                    return Err(self.cause(error, location));
                }
            }
        }
    }

    fn create_once(&mut self, new: &NewArchive, made: &mut Made) -> Result<()> {
        *made = Made::default();
        let stop = self.world.stop.clone();
        let mut status = self.status.clone();
        let folders = &self.world.folders;
        let sense = self.world.sense;
        let began = sense.now();
        let total = self.mem.read;
        let mut left = Left::new(total, self.mem.read_files);
        let started = Some(self.now);
        let mut folder = None;
        let mut most = self.most_read;
        let mut last = Duration::ZERO;
        self.engine
            .create(new, &stop, &mut |event| match event {
                WriteEvent::Progress {
                    files,
                    bytes,
                    new_bytes,
                    at,
                } => {
                    if let Some(at) = at {
                        folder = at.parent().or(folder.take());
                    }
                    made.files = files;
                    made.bytes = bytes;
                    made.new_bytes = new_bytes;
                    // A run that starts over after making room reads from the start again.
                    most = most.max(bytes);
                    let elapsed = (sense.now() - began).to_std().unwrap_or_default();
                    if elapsed.saturating_sub(last).as_secs() >= 2 {
                        last = elapsed;
                        status.state = State::Running {
                            step: Step::BackingUp,
                            files,
                            new_bytes,
                            left: left.after(elapsed, bytes, files),
                            read: most,
                            total,
                        };
                        status.going = Going {
                            began: started,
                            speed: left.speed(),
                            folder: folder.clone(),
                        };
                        written(folders, status.clone());
                    }
                }
                WriteEvent::Unread(path) => {
                    made.unread_count += 1;
                    if on_disk(&path).is_dir() {
                        made.unread_folders += 1;
                    }
                    if made.unread.len() < Unread::NAMES {
                        made.unread.push(path);
                    }
                }
                // May hold paths.
                WriteEvent::Log(_) => {}
            })
            .inspect_err(|_| self.most_read = most)?;
        Ok(())
    }

    /// What an error of the engine means for the run.
    fn cause(&self, error: Error, location: &Location) -> Stopped {
        use Problem as P;
        use Retry::{NextDue, Soon};
        let code = error.code();
        let (problem, retry) = match error {
            Error::Canceled => return Stopped::Interrupted,
            Error::PassphraseUnavailable { .. } => return Stopped::Keyring,
            Error::ServerAway { .. } => (P::ServerAway { tries: 0 }, Soon),
            Error::ServerRefused { .. } => (P::ServerRefused, NextDue),
            Error::ServerUnknown { detail } => (P::ServerUnknown(detail), NextDue),
            // These two are mended on the server, and a server just started may not have its borg yet.
            Error::ServerFolderNotAllowed { detail, .. } => (P::ServerFolder(detail), Soon),
            Error::ServerWithoutBorg { .. } => (P::ServerWithoutBorg, Soon),
            Error::ServerBorgTooOld { .. } => (P::ServerBorgTooOld, NextDue),
            Error::NoPermission { .. } => (P::NoPermission, Soon),
            Error::Busy => (P::Locked, Soon),
            Error::LockUnseen => (P::LockUnseen, Soon),
            Error::PassphraseWrong => (P::WrongPassphrase, NextDue),
            Error::PassphraseNeeded if self.saved.unencrypted => (P::NotYours, Soon),
            // The keyring answered without our entry, as it may while it starts.
            Error::PassphraseNeeded => return Stopped::Keyring,
            Error::NotThere | Error::NotTrusted { .. } | Error::NotARepository { .. } => {
                (P::NotYours, Soon)
            }
            Error::Damaged { detail } => (P::Damaged(detail), Soon),
            Error::Full => (P::DiskFull, Soon),
            Error::BorgMissing | Error::BorgUnsupported { .. } => (P::NeedsBorg, Soon),
            // A disk that was pulled during the run. While the repository is still to be made, its folder is not there
            // either, and borg says why it could not make it.
            _ if !self.new_repository() && location.local_path().is_some_and(|p| !p.exists()) => {
                (P::Failed(String::new()), Soon)
            }
            other => (P::Failed(other.to_string()), Soon),
        };
        Stopped::Problem(problem, code, retry)
    }
}

/// Why a run is not good.
enum Stopped {
    Held(Program),
    Keyring,
    Interrupted,
    Problem(Problem, &'static str, Retry),
}
