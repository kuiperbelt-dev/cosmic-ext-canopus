//! What the status says at the end of a run, and what the user is told besides.

use super::*;
use crate::notify;
use chrono::Timelike;

pub(super) fn written(folders: &Folders, status: Status) -> Status {
    if write_status(&folders.state, &status).is_err() {
        cosmic_ext_log::error!("status-save-failed", "The status cannot be written");
    }
    status
}

/// The status when the settings or the state cannot be used: what was known stays, also what is wrong with the backups,
/// and the user is told.
pub(super) fn failed(world: &World, what: Problem) -> Status {
    let started = world.sense.now();
    let now = time(&started);
    let mut status = read_status(&world.folders.state);
    let mut all: Vec<Trouble> = status.troubles().cloned().collect();
    let since = all.iter().find(|t| t.what == what).map_or(now, |t| t.since);
    let kind = std::mem::discriminant(&what);
    all.retain(|t| std::mem::discriminant(&t.what) != kind);
    let trouble = Trouble { what, since };
    let only = Status {
        trouble: Some(trouble.clone()),
        ..Status::default()
    };
    status.set_troubles(std::iter::once(trouble).chain(all));
    status.tick = now;
    status.state = State::Idle;
    status.next = None;
    let line = line(&only, started).filter(|_| may_tell(&status, now));
    let said = line.map(|line| (APP_NAME.to_string(), line));
    write_and_send(world, status, said).0
}

/// At most one notification a day.
fn may_tell(status: &Status, now: Time) -> bool {
    status
        .told
        .is_none_or(|t| t > now || now.secs() - t.secs() >= DAY)
}

/// Writes the status, and sends the notification once it is noted there: otherwise it would come with every run. Returns
/// whether it was sent.
fn write_and_send(
    world: &World,
    mut status: Status,
    said: Option<(String, Line)>,
) -> (Status, bool) {
    let before = status.told;
    if said.is_some() {
        status.told = Some(time(&world.sense.now()));
    }
    let noted = write_status(&world.folders.state, &status).is_ok();
    if !noted {
        cosmic_ext_log::error!("status-save-failed", "The status cannot be written");
        status.told = before;
    }
    match said {
        Some((title, line)) if noted => {
            world.sense.notify(&title, &line, &world.folders.state);
            (status, true)
        }
        _ => (status, false),
    }
}

/// Whether the user said that the folder may be without files, or without its disk.
pub(super) fn excused(set: &Set, missing: &Missing) -> bool {
    if missing.disk {
        return set.may_be_away.contains(&missing.folder);
    }
    let excuse = (missing.folder.clone(), missing.last.unwrap_or_default());
    !missing.gone && set.empty_ok.contains(&excuse)
}

/// What is wrong with a chosen folder.
pub(super) fn about(missing: &Missing) -> Problem {
    let folder = missing.folder.clone();
    if missing.disk {
        let last = missing.last;
        return Problem::DiskGone { folder, last };
    }
    match missing.gone {
        true => Problem::FolderGone(folder),
        false => Problem::FolderEmpty {
            folder,
            last: missing.last,
        },
    }
}

impl Tick<'_> {
    pub(super) fn finish(mut self) -> Status {
        self.tell();
        self.mem.ticked = Some(self.now);
        self.save_memory();
        self.status
    }

    /// Takes in what the user answered since the last run, so that nobody is asked twice.
    pub(super) fn hear(&mut self) {
        let (mem, set) = (&mut self.mem, &self.saved);
        if mem.far_fewer.is_some() && mem.far_fewer == set.fewer_ok {
            mem.far_fewer = None;
        }
        mem.ahead.retain(|id| !set.not_counted.contains(id));
        let chosen = |m: &Missing| m.disk || set.roots.contains(&m.folder);
        mem.missing.retain(|m| chosen(m) && !excused(set, m));
    }

    /// Whether the user has answered what holds removing up. It is lifted by the next removal.
    fn answered(&self, held: &Held) -> bool {
        match held {
            Held::FarFewer => self.mem.far_fewer.is_none(),
            Held::Clock(_) => self.mem.ahead.is_empty(),
            Held::Unconfirmed(_) => self.saved.keep_confirmed == Some(self.saved.keep),
            Held::Damaged | Held::Changed | Held::Failed => false,
        }
    }

    /// Puts what is remembered into the status.
    fn fill(&mut self) {
        let mem = &self.mem;
        let trouble = |what, since| Trouble { what, since };
        let missing = mem.missing.iter().map(|m| trouble(about(m), m.since));
        let fewer = mem.far_fewer.map(|id| {
            let since = mem.good.as_ref().map_or(self.now, |g| g.time);
            trouble(Problem::FarFewer(id), since)
        });
        let unchecked = [self.test_late(), self.check_late()]
            .into_iter()
            .flatten()
            .min()
            .map(|t| trouble(Problem::Unchecked(t), t));
        let first = [&mem.damaged, &mem.test_failed, &mem.trouble];
        let first = first.into_iter().flatten().cloned();
        let all = first.chain(missing).chain(fewer).chain(unchecked);
        self.status.set_troubles(all);
        self.status.overdue = self.overdue();
        self.status.last_good = mem.good.clone();
        self.status.tested = mem.tested.clone();
        self.status.checked = mem.checked;
        self.status.set = Some(self.saved.id.0.clone());
        self.status.missing = mem.missing.clone();
        let held = mem.held.iter().filter(|h| !self.answered(h));
        self.status.held = held.copied().collect();
        self.status.ahead = mem.ahead.clone();
        self.status.deleted = mem.deleted.clone();
    }

    /// Writes the status, and tells the user what is worth it.
    pub(super) fn tell(&mut self) {
        self.fill();
        // What is told once is told again when it comes again.
        let mem = &self.mem;
        let mut once: Vec<Problem> = mem.missing.iter().map(about).collect();
        once.extend(self.status.troubles().filter_map(|t| match t.what {
            Problem::Unchecked(_) => Some(t.what.clone()),
            _ => None,
        }));
        self.mem.told.retain(|t| once.contains(t));

        let told = &self.mem.told;
        let new = once.into_iter().find(|p| !told.contains(p));
        let (said, new) = match self.worth_telling() {
            Some(said) => (Some(said), None),
            None => (new.as_ref().and_then(|p| self.said_of(p)), new),
        };
        let may = self.saved.maker == Maker::Us
            && !matches!(self.status.state, State::Running { .. })
            && may_tell(&self.status, self.now);
        let (status, sent) = write_and_send(self.world, self.status.clone(), said.filter(|_| may));
        self.status = status;
        if sent {
            self.mem.told.extend(new);
        }
    }

    fn said_of(&self, what: &Problem) -> Option<(String, Line)> {
        let status = Status {
            trouble: Some(Trouble {
                what: what.clone(),
                since: self.now,
            }),
            ..Status::default()
        };
        Some((APP_NAME.to_string(), line(&status, self.started)?))
    }

    /// So long without a good backup, or without a first one, that it is worth telling.
    fn overdue(&self) -> bool {
        let good = self.mem.good.as_ref().map(|g| g.time);
        good.or(self.mem.first).is_some_and(|last| {
            let since = self.now.secs() - last.secs();
            notify::overdue(self.saved.schedule, self.mem.awake, since)
        })
    }

    /// What is told each day for as long as it lasts: title and text.
    fn worth_telling(&self) -> Option<(String, Line)> {
        let since = |t: Time| self.now.secs() - t.secs();
        let said = line(&self.status, self.started);
        let disk = self.saved.place.disk.as_ref().filter(|_| {
            matches!(self.status.state, State::Waiting(Why::Disk(_)))
                && self.mem.disk_seen.is_some_and(|t| since(t) >= 7 * DAY)
        });
        if let Some(disk) = disk {
            let line = Line::new(format!("Plug in {}", disk.label), None);
            return Some((APP_NAME.to_string(), line));
        }
        if let Some(harm) = self.mem.damaged.as_ref().or(self.mem.test_failed.as_ref()) {
            return self.said_of(&harm.what);
        }
        if !self.status.overdue {
            return None;
        }
        let good = self.mem.good.as_ref().map(|g| g.time);
        let title = match good {
            None => "No backup yet".to_string(),
            Some(good) => {
                let at = DateTime::from_timestamp(good.secs(), 0)
                    .unwrap_or_default()
                    .with_timezone(&Local);
                let since = if at.date_naive() == self.started.date_naive() {
                    backups_plan::clock::written(at.hour(), at.minute())
                } else {
                    at.format("%b %-d").to_string()
                };
                format!("No backup since {since}")
            }
        };
        let line = said.unwrap_or(Line::new("Backups are not being made", None));
        Some((title, line))
    }
}
