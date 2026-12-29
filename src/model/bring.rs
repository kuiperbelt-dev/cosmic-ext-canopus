//! Bringing the files of another computer to this one: which backup, what of it, and what came.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use backups_core::{ArchiveId, ArchiveState, BackupPath, Cancel};
use backups_plan::apps::AppList;
use backups_restore::{Done, Failure, Group, OldHome, Outcome, Plan, Report};

use super::{
    AppsFound, BringMsg, Effect, Model, Part, Restore, Screen, SetupMsg, Stage, TargetKind,
};
use crate::words::{self, Problem};

/// A row that can be ticked.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum BringRow {
    /// Of the old home.
    Group(Group),
    /// A folder that was backed up from outside a home, by its place in `Looked::outside`.
    Outside(usize),
}

/// What a backup holds for this computer.
#[derive(Clone, Debug)]
pub struct Looked {
    pub homes: Vec<OldHome>,
    /// The one the rest is about; `None` while there are several to choose from, or none.
    pub home: Option<usize>,
    /// Folders that lay outside a home, with the bytes in each.
    pub outside: Vec<(BackupPath, u64)>,
    /// Everything that could be brought.
    pub plan: Option<Plan>,
    /// Bytes free in the home folder of this computer.
    pub free: u64,
    /// By row, the bytes of what is not here yet; a row with nothing left has no entry.
    missing: HashMap<BringRow, u64>,
}

impl Looked {
    pub fn new(
        homes: Vec<OldHome>,
        home: Option<usize>,
        outside: Vec<(BackupPath, u64)>,
        plan: Option<Plan>,
        free: u64,
    ) -> Looked {
        let mut looked = Looked {
            homes,
            home,
            outside,
            plan,
            free,
            missing: HashMap::new(),
        };
        // Counted once: the window asks each time it is drawn, and a plan can hold very many items.
        let mut missing = HashMap::new();
        for item in looked.plan.iter().flat_map(|p| &p.items) {
            if let Some(row) = looked.row_of(&item.path).filter(|_| Plan::takes(item)) {
                *missing.entry(row).or_default() += item.size;
            }
        }
        looked.missing = missing;
        looked
    }

    pub fn old_home(&self) -> Option<&OldHome> {
        self.homes.get(self.home?)
    }

    fn row_of(&self, path: &BackupPath) -> Option<BringRow> {
        let home = self.old_home()?;
        if path.is_in(&home.path) {
            return Some(BringRow::Group(home.group_of(path)?.clone()));
        }
        let outside = self.outside.iter().position(|(o, _)| path.is_in(o))?;
        Some(BringRow::Outside(outside))
    }
}

/// How a run ended.
#[derive(Clone, Debug)]
pub struct Brought {
    pub files: u64,
    pub bytes: u64,
    /// How many files and folders did not come.
    pub failures: usize,
    /// Whether some of that may come when it is tried again.
    pub again: bool,
    pub report: Arc<Report>,
}

#[derive(Clone, Debug, Default)]
pub struct Bring {
    pub archive: Option<ArchiveId>,
    /// The list of the other backups shows.
    pub choosing_backup: bool,
    pub looked: Option<Box<Looked>>,
    pub problem: Option<Problem>,
    /// The rows that are not as they start: folders of the home unticked, others ticked.
    toggled: HashSet<BringRow>,
    /// How many files a run that was stopped had brought.
    pub stopped: Option<u64>,
    /// The next run gets what the last one left out: Undo takes back both.
    goes_on: bool,
    /// The last page.
    pub end: Option<Brought>,
    /// The apps of the old computer that are not on this one, for the last page.
    pub apps: Option<Arc<AppsFound>>,
    apps_ticket: u64,
    running: bool,
    ticket: u64,
    cancel: Cancel,
}

impl Bring {
    pub fn ticked(&self, row: &BringRow) -> bool {
        matches!(row, BringRow::Group(_)) != self.toggled.contains(row)
    }

    pub fn running(&self) -> bool {
        self.running
    }

    /// What `Bring my files` would do with the ticks as they are.
    pub fn plan(&self) -> Option<Plan> {
        let looked = self.looked.as_ref()?;
        let mut plan = looked.plan.clone()?;
        plan.free = looked.free;
        plan.goes_on = self.goes_on;
        plan.items
            .retain(|i| looked.row_of(&i.path).is_some_and(|row| self.ticked(&row)));
        Some(plan)
    }

    /// Bytes to be written, and how many of them are missing on the disk.
    pub fn space(&self) -> Option<(u64, u64)> {
        let looked = self.looked.as_ref()?;
        looked.plan.as_ref()?;
        let ticked = looked.missing.iter().filter(|(row, _)| self.ticked(row));
        let need = ticked.map(|(_, bytes)| bytes).sum::<u64>();
        Some((need, need.saturating_sub(looked.free)))
    }

    /// Whether anything ticked is not here yet.
    pub fn has_something(&self) -> bool {
        self.looked
            .as_ref()
            .is_some_and(|l| l.missing.keys().any(|row| self.ticked(row)))
    }
}

impl Model {
    /// The first page, to find the backups of the old computer.
    pub(super) fn bring_start(&mut self) -> Vec<Effect> {
        let effects = self.open_setup();
        self.setup.bring = true;
        self.bring = None;
        effects
    }

    /// The backups of the picked place are open.
    pub(super) fn bring_opened(&mut self) {
        self.screen = Screen::Bring;
        self.bring = Some(Bring::default());
    }

    /// The backups are listed, or listed anew: looks into the newest one there is.
    pub(super) fn bring_listed(&mut self) -> Vec<Effect> {
        // An earlier look at this place may have left a list that lacks the newest backups.
        let reading = self.reading.running.is_some();
        if reading && !self.reading.listed() {
            return Vec::new();
        }
        // Of several computers, the one that was backed up last.
        if self.settings.series.is_none()
            && let Some(library) = &self.library
            && let Some(latest) = library.series.iter().max_by_key(|s| s.newest)
            && latest.id != library.current
        {
            self.settings.series = Some(latest.label.clone());
            return self.load_library();
        }
        let Some(library) = &self.library else {
            return Vec::new();
        };
        let Some(bring) = &self.bring else {
            return Vec::new();
        };
        if bring
            .archive
            .is_some_and(|id| library.archive(id).is_some())
        {
            return Vec::new();
        }
        // The newest one is waited for while it is read.
        let newest = library
            .archives
            .iter()
            .find(|a| match a.state {
                ArchiveState::Ready => true,
                ArchiveState::Waiting => reading,
                ArchiveState::Failed => false,
            })
            .filter(|a| a.state == ArchiveState::Ready);
        match newest.map(|a| a.id) {
            Some(archive) => self.bring_look(archive, None),
            None => Vec::new(),
        }
    }

    fn bring_look(&mut self, archive: ArchiveId, home: Option<BackupPath>) -> Vec<Effect> {
        let ticket = self.ticket();
        let to = self.home.clone();
        let label = self
            .library
            .as_ref()
            .and_then(|l| l.archive(archive))
            .map(|a| words::label(a.time))
            .unwrap_or_default();
        let Some(bring) = &mut self.bring else {
            return Vec::new();
        };
        bring.cancel.cancel();
        bring.cancel = Cancel::new();
        bring.ticket = ticket;
        bring.archive = Some(archive);
        bring.choosing_backup = false;
        bring.looked = None;
        bring.problem = None;
        vec![Effect::Bring {
            ticket,
            archive,
            home,
            to,
            label,
            cancel: bring.cancel.clone(),
        }]
    }

    pub(super) fn bring_update(&mut self, msg: BringMsg) -> Vec<Effect> {
        if let BringMsg::Start = msg {
            return self.bring_start();
        }
        let Some(bring) = &mut self.bring else {
            return Vec::new();
        };
        match msg {
            BringMsg::Start => {}
            BringMsg::Backups => bring.choosing_backup ^= true,
            BringMsg::Archive(id) => {
                bring.stopped = None;
                bring.goes_on = false;
                return self.bring_look(id, None);
            }
            BringMsg::Home(path) => {
                if let Some(archive) = bring.archive {
                    bring.stopped = None;
                    bring.goes_on = false;
                    return self.bring_look(archive, Some(path));
                }
            }
            BringMsg::Tick(row) => {
                if !bring.toggled.remove(&row) {
                    bring.toggled.insert(row);
                }
            }
            BringMsg::Looked { ticket, result } => {
                if ticket == bring.ticket {
                    match result {
                        Ok(looked) => bring.looked = Some(looked),
                        Err(problem) => bring.problem = Some(problem),
                    }
                }
            }
            BringMsg::Go => return self.bring_go(),
            BringMsg::Rest => return self.bring_again(),
            BringMsg::LookAround => {
                // There is no home folder to begin at.
                self.browse.archive = bring.archive;
                self.browse.folder = BackupPath::root();
                self.bring = None;
                self.setup.bring = false;
                self.screen = Screen::Setup;
                return self.setup_update(SetupMsg::Look);
            }
            // The page of the backups that were found, with `Continue these backups`.
            BringMsg::BackUpHere => {
                self.bring = None;
                self.setup.bring = false;
                self.screen = Screen::Setup;
            }
            BringMsg::Back => {
                bring.cancel.cancel();
                return self.bring_start();
            }
        }
        Vec::new()
    }

    fn bring_go(&mut self) -> Vec<Effect> {
        let Some(bring) = &mut self.bring else {
            return Vec::new();
        };
        let short = bring.space().is_none_or(|(_, short)| short > 0);
        let Some(plan) = bring.plan().filter(|_| !short && bring.has_something()) else {
            return Vec::new();
        };
        let Some(time) = self
            .library
            .as_ref()
            .and_then(|l| l.archive(plan.archive))
            .map(|a| a.time)
        else {
            return Vec::new();
        };
        bring.running = true;
        bring.stopped = None;
        let goes_on = bring.goes_on;
        let cancel = Cancel::new();
        self.restore = Some(Restore {
            archive: plan.archive,
            time,
            paths: plan.items.iter().map(|i| i.path.clone()).collect(),
            bytes: plan.size(),
            target: TargetKind::Original,
            folder: None,
            plan: Some(plan.clone()),
            stage: Stage::Running(None),
            cancel: cancel.clone(),
        });
        if !goes_on {
            self.undoable = None;
        }
        vec![Effect::Toast(None), Effect::Restore { plan, cancel }]
    }

    /// The run of `Bring my files` is over. A stop goes back to the page it started from, which then holds only
    /// what is still missing; anything else leads to the last page.
    pub(super) fn bring_done(&mut self, report: Arc<Report>) -> Vec<Effect> {
        let Some(mut restore) = self.restore.take() else {
            return Vec::new();
        };
        restore.stage = Stage::Done(report.clone());
        let placed = |done: &Done| matches!(done, Done::Restored | Done::Renamed);
        let came: HashSet<&BackupPath> = report
            .outcomes
            .iter()
            .filter(|o| placed(&o.done))
            .map(|o| &o.path)
            .collect();
        let items = || restore.plan.iter().flat_map(|p| &p.items);
        let (files, bytes) = items()
            .filter(|i| came.contains(&i.path))
            .fold((0, 0), |(files, bytes), i| {
                (files + i.files, bytes + i.size)
            });
        // A folder that came can lack files, which are told of by themselves.
        let whole: HashSet<&BackupPath> = items().map(|i| &i.path).collect();
        let failed = |o: &&Outcome| matches!(o.done, Done::Failed(_));
        let all_failed = report.outcomes.iter().filter(failed);
        let lacking = all_failed.clone().filter(|o| !whole.contains(&o.path));
        let files = files.saturating_sub(lacking.count() as u64);
        let failures = all_failed.clone().count();
        // What is in the way stays in the way.
        let again = all_failed.clone().any(|o| {
            !matches!(
                o.done,
                Done::Failed(
                    Failure::Blocked(_) | Failure::LinkInTheWay | Failure::CannotMoveSafely
                )
            )
        });
        if restore.can_undo() {
            self.undoable = Some(restore.clone());
        }
        let Some(bring) = &mut self.bring else {
            return Vec::new();
        };
        bring.running = false;
        bring.goes_on = report.canceled || failures > 0;
        if report.canceled {
            bring.stopped = Some(files);
            let archive = restore.archive;
            let home = bring.looked.as_ref().and_then(|l| l.old_home());
            let home = home.map(|h| h.path.clone());
            return self.bring_look(archive, home);
        }
        bring.end = Some(Brought {
            files,
            bytes,
            failures,
            again,
            report,
        });
        self.bring_apps(restore.archive)
    }

    /// Asks for the list of apps in the backup.
    fn bring_apps(&mut self, archive: ArchiveId) -> Vec<Effect> {
        let ticket = self.ticket();
        let (Some(library), Some(bring)) = (&self.library, &mut self.bring) else {
            return Vec::new();
        };
        bring.apps = None;
        bring.apps_ticket = ticket;
        vec![Effect::AppList {
            ticket,
            series: library.current,
            archive,
            cancel: bring.cancel.clone(),
        }]
    }

    /// The answer to `bring_apps`. A backup without a list says nothing on the last page.
    pub(super) fn bring_apps_found(&mut self, ticket: u64, found: Option<Arc<AppsFound>>) {
        let Some(bring) = self.bring.as_mut().filter(|b| b.apps_ticket == ticket) else {
            return;
        };
        bring.apps = found.filter(|f| !f.missing.is_empty()).map(|f| {
            Arc::new(AppsFound {
                list: AppList {
                    apps: f.missing.clone(),
                    ..f.list.clone()
                },
                missing: f.missing.clone(),
                apt: f.apt,
            })
        });
    }

    /// What the runs brought was taken back.
    pub(super) fn bring_undone(&mut self) -> Vec<Effect> {
        if let Some(bring) = &mut self.bring {
            bring.stopped = None;
            bring.goes_on = false;
        }
        self.bring_again()
    }

    /// The run did not happen, was taken back, or left something out: the page is worked out again.
    pub(super) fn bring_again(&mut self) -> Vec<Effect> {
        let Some(bring) = &mut self.bring else {
            return Vec::new();
        };
        bring.running = false;
        bring.end = None;
        let home = bring.looked.as_ref().and_then(|l| l.old_home());
        let home = home.map(|h| h.path.clone());
        match bring.archive {
            Some(archive) => self.bring_look(archive, home),
            None => Vec::new(),
        }
    }

    /// Whether the page is the one reached from the first page, with its own list of places.
    pub fn bringing(&self) -> bool {
        self.setup.bring && self.setup.part != Part::Server
    }
}
