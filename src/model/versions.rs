//! One file or folder through time.

use backups_core::{ArchiveId, BackupPath, Kind, Life, LifeChange, Time, Versions};

use super::browse::step;
use super::{Current, Effect, Model, Screen, VersionsMsg};
use crate::words::Problem;

/// One step in the life of the path, newest first.
#[derive(Clone, Debug)]
pub struct VersionRow {
    /// The backup it shows in first, and can be read from.
    pub archive: ArchiveId,
    pub time: Time,
    pub what: LifeChange,
    pub size: u64,
    pub mtime: Option<Time>,
    pub kind: Kind,
}

impl VersionRow {
    /// A deleted step has nothing to show or restore.
    pub fn exists(&self) -> bool {
        self.what != LifeChange::Deleted
    }

    /// The file on this computer is still this version.
    pub fn is_now(&self, current: Option<&Current>) -> bool {
        self.exists()
            && self.kind == Kind::File
            && current.is_some_and(|c| c.size == self.size && Some(c.mtime) == self.mtime)
    }
}

#[derive(Clone, Debug)]
pub struct VersionsView {
    pub path: BackupPath,
    pub rows: Vec<VersionRow>,
    pub picked: usize,
    pub current: Option<Current>,
    /// How many different versions there are.
    pub versions: usize,
    /// Older backups are still to be read.
    pub complete: bool,
    pub loading: bool,
    /// The screen to go back to.
    pub back: Screen,
}

impl VersionsView {
    pub fn picked(&self) -> Option<&VersionRow> {
        self.rows.get(self.picked)
    }
}

impl Model {
    pub(super) fn open_versions(&mut self, path: BackupPath) -> Vec<Effect> {
        let Some(library) = &self.library else {
            return Vec::new();
        };
        let series = library.current;
        let back = match self.screen {
            Screen::Search => Screen::Search,
            _ => Screen::Browse,
        };
        let ticket = self.ticket();
        self.tickets.versions = ticket;
        self.preview = None;
        self.versions = Some(VersionsView {
            path: path.clone(),
            rows: Vec::new(),
            picked: 0,
            current: None,
            versions: 0,
            complete: true,
            loading: true,
            back,
        });
        self.screen = Screen::Versions;
        vec![Effect::Versions {
            ticket,
            series,
            path,
        }]
    }

    /// Reads the open file's versions and the file itself once more.
    pub(super) fn versions_again(&mut self) -> Vec<Effect> {
        let (Some(library), Some(view)) = (&self.library, &self.versions) else {
            return Vec::new();
        };
        let (series, path) = (library.current, view.path.clone());
        let ticket = self.ticket();
        self.tickets.versions = ticket;
        vec![Effect::Versions {
            ticket,
            series,
            path,
        }]
    }

    pub(super) fn versions_loaded(
        &mut self,
        result: Result<Box<(Life, Versions, Option<Current>)>, Problem>,
    ) -> Vec<Effect> {
        let Some(view) = &mut self.versions else {
            return Vec::new();
        };
        view.loading = false;
        match result {
            Ok(loaded) => {
                let (life, versions, current) = *loaded;
                view.current = current;
                view.versions = versions.versions.len();
                view.complete = life.complete && versions.complete;
                view.rows = life
                    .events
                    .into_iter()
                    .rev()
                    .map(|e| VersionRow {
                        archive: e.archive,
                        time: e.time,
                        what: e.what,
                        size: e.entry.size,
                        mtime: e.entry.mtime,
                        kind: e.entry.kind,
                    })
                    .collect();
                view.picked = view.rows.iter().position(VersionRow::exists).unwrap_or(0);
                self.show_picked()
            }
            Err(problem) => {
                self.reading.problem = Some(problem);
                Vec::new()
            }
        }
    }

    pub(super) fn show_picked(&mut self) -> Vec<Effect> {
        let Some(view) = &self.versions else {
            return Vec::new();
        };
        match view.picked() {
            Some(row) if row.exists() && row.kind == Kind::File => {
                let (archive, size, path) = (row.archive, row.size, view.path.clone());
                self.load_preview(archive, path, size)
            }
            _ => {
                self.preview_cancel.cancel();
                self.preview = None;
                Vec::new()
            }
        }
    }

    pub(super) fn versions_update(&mut self, msg: VersionsMsg) -> Vec<Effect> {
        let Some(view) = &mut self.versions else {
            return Vec::new();
        };
        let picked = match msg {
            VersionsMsg::Pick(n) => n.min(view.rows.len().saturating_sub(1)),
            VersionsMsg::Move(by) => step(view.picked, by, view.rows.len()),
            VersionsMsg::Back => {
                self.screen = view.back;
                self.versions = None;
                self.preview_cancel.cancel();
                self.preview = None;
                return Vec::new();
            }
        };
        if picked == view.picked {
            return Vec::new();
        }
        view.picked = picked;
        self.show_picked()
    }
}
