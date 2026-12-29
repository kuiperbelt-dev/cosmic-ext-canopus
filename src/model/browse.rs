//! A folder of one backup: the list, what is selected, and going through time.

use std::collections::BTreeSet;

use backups_core::{ArchiveId, BackupPath, Cancel, Difference, Entry, Kind, Mark};

use super::{BrowseMsg, Effect, FolderView, Model, Screen};

#[derive(Clone, Debug)]
pub struct Row {
    pub entry: Entry,
    pub difference: Difference,
}

impl Row {
    pub fn name(&self) -> String {
        String::from_utf8_lossy(self.entry.name()).into_owned()
    }

    /// Whether it is in the backup, so that it can be opened and restored.
    pub fn in_backup(&self) -> bool {
        self.difference != Difference::NewSince
    }
}

#[derive(Clone, Debug)]
pub struct Browse {
    pub archive: Option<ArchiveId>,
    pub folder: BackupPath,
    pub rows: Vec<Row>,
    pub missing: bool,
    pub loading: bool,
    pub marks: Vec<Mark>,
    pub earlier: Option<ArchiveId>,
    pub later: Option<ArchiveId>,
    pub checked: BTreeSet<BackupPath>,
    pub cursor: usize,
    /// The path the cursor goes to when the rows arrive.
    point_at: Option<BackupPath>,
}

impl Browse {
    pub fn new(folder: BackupPath) -> Browse {
        Browse {
            archive: None,
            folder,
            rows: Vec::new(),
            missing: false,
            loading: false,
            marks: Vec::new(),
            earlier: None,
            later: None,
            checked: BTreeSet::new(),
            cursor: 0,
            point_at: None,
        }
    }

    pub fn current(&self) -> Option<&Row> {
        self.rows.get(self.cursor)
    }

    /// What a restore or "selected" means: the checked rows, or else the row the cursor is on.
    pub fn selection(&self) -> Vec<&Row> {
        let checked: Vec<&Row> = self
            .rows
            .iter()
            .filter(|r| self.checked.contains(&r.entry.path))
            .collect();
        if checked.is_empty() {
            self.current()
                .filter(|r| r.in_backup())
                .into_iter()
                .collect()
        } else {
            checked
        }
    }

    pub(super) fn set_difference(&mut self, path: &BackupPath, difference: Difference) {
        if let Some(row) = self.rows.iter_mut().find(|r| &r.entry.path == path) {
            row.difference = difference;
        }
    }

    pub(super) fn point_at(&mut self, path: BackupPath) {
        match self.rows.iter().position(|r| r.entry.path == path) {
            Some(n) => self.cursor = n,
            None => self.point_at = Some(path),
        }
    }

    fn toggle(&mut self, n: usize) {
        let Some(row) = self.rows.get(n).filter(|r| r.in_backup()) else {
            return;
        };
        let path = row.entry.path.clone();
        if !self.checked.remove(&path) {
            self.checked.insert(path);
        }
    }
}

impl Model {
    pub(super) fn load_folder(&mut self) -> Vec<Effect> {
        let (Some(library), Some(archive)) = (&self.library, self.browse.archive) else {
            return Vec::new();
        };
        let series = library.current;
        let ticket = self.ticket();
        self.tickets.folder = ticket;
        self.browse.loading = true;
        self.folder_cancel.cancel();
        self.folder_cancel = Cancel::new();
        vec![Effect::Folder {
            ticket,
            series,
            archive,
            folder: self.browse.folder.clone(),
            hidden: self.settings.show_hidden,
            cancel: self.folder_cancel.clone(),
        }]
    }

    /// Shows another folder, at the same backup.
    pub(super) fn go_to(&mut self, folder: BackupPath) -> Vec<Effect> {
        if folder != self.browse.folder {
            // Back up: the cursor returns to the folder it came out of.
            let from = self.browse.folder.clone();
            self.browse.folder = folder.clone();
            self.browse.rows.clear();
            self.browse.checked.clear();
            self.browse.cursor = 0;
            self.browse.point_at = from
                .is_in(&folder)
                .then(|| {
                    let below = from.parts().nth(folder.parts().count())?;
                    Some(folder.join(below))
                })
                .flatten();
        }
        self.screen = Screen::Browse;
        self.load_folder()
    }

    /// The folder on screen for the file manager, if this backup has it.
    pub fn in_files(&self) -> Option<Effect> {
        let archive = self.browse.archive?;
        (self.screen == Screen::Browse && !self.browse.missing).then(|| Effect::ShowInFiles {
            archive,
            folder: self.browse.folder.clone(),
        })
    }

    pub(super) fn show_archive(&mut self, archive: ArchiveId) -> Vec<Effect> {
        let ready = self
            .library
            .as_ref()
            .and_then(|l| l.archive(archive))
            .is_some_and(|a| a.state == backups_core::ArchiveState::Ready);
        if !ready || self.browse.archive == Some(archive) {
            return Vec::new();
        }
        self.browse.archive = Some(archive);
        self.browse.point_at = self.browse.current().map(|r| r.entry.path.clone());
        self.load_folder()
    }

    pub(super) fn folder_loaded(
        &mut self,
        result: Result<Box<FolderView>, crate::words::Problem>,
    ) -> Vec<Effect> {
        self.browse.loading = false;
        let view = match result {
            Ok(view) => *view,
            Err(problem) => {
                self.reading.problem = Some(problem);
                return Vec::new();
            }
        };
        let browse = &mut self.browse;
        let at = browse
            .point_at
            .take()
            .or_else(|| browse.current().map(|r| r.entry.path.clone()));
        browse.rows = view.rows;
        browse.missing = view.missing;
        browse.marks = view.marks;
        browse.earlier = view.earlier;
        browse.later = view.later;
        browse.cursor = at
            .and_then(|p| browse.rows.iter().position(|r| r.entry.path == p))
            .unwrap_or(0);
        let rows = &browse.rows;
        browse
            .checked
            .retain(|p| rows.iter().any(|r| &r.entry.path == p));
        Vec::new()
    }

    pub(super) fn browse_update(&mut self, msg: BrowseMsg) -> Vec<Effect> {
        match msg {
            BrowseMsg::PickArchive(id) => return self.show_archive(id),
            BrowseMsg::Earlier => {
                if let Some(id) = self.browse.earlier {
                    return self.show_archive(id);
                }
            }
            BrowseMsg::Later => {
                if let Some(id) = self.browse.later {
                    return self.show_archive(id);
                }
            }
            BrowseMsg::Folder(folder) => return self.go_to(folder),
            BrowseMsg::Up => {
                let top = self.folder_words(&self.browse.folder)[0].1.clone();
                if let Some(parent) = self.browse.folder.parent()
                    && self.browse.folder != top
                {
                    return self.go_to(parent);
                }
            }
            BrowseMsg::Point(n) => {
                if n < self.browse.rows.len() {
                    self.browse.cursor = n;
                }
            }
            BrowseMsg::Move(by) => {
                self.browse.cursor = step(self.browse.cursor, by, self.browse.rows.len());
            }
            BrowseMsg::Toggle(n) => {
                if n < self.browse.rows.len() {
                    self.browse.cursor = n;
                    self.browse.toggle(n);
                }
            }
            BrowseMsg::ToggleCursor => self.browse.toggle(self.browse.cursor),
            BrowseMsg::SelectAll => {
                self.browse.checked = self
                    .browse
                    .rows
                    .iter()
                    .filter(|r| r.in_backup())
                    .map(|r| r.entry.path.clone())
                    .collect();
            }
            BrowseMsg::Clear => self.browse.checked.clear(),
            BrowseMsg::Open(n) => {
                if n < self.browse.rows.len() {
                    self.browse.cursor = n;
                }
                return self.browse_update(BrowseMsg::OpenCursor);
            }
            BrowseMsg::OpenCursor => {
                let Some(row) = self.browse.current().filter(|r| r.in_backup()) else {
                    return Vec::new();
                };
                let path = row.entry.path.clone();
                return match row.entry.kind {
                    Kind::Folder => self.go_to(path),
                    _ => self.open_versions(path),
                };
            }
            BrowseMsg::Preview => {
                let (Some(archive), Some(row)) = (
                    self.browse.archive,
                    self.browse
                        .current()
                        .filter(|r| r.in_backup() && r.entry.kind == Kind::File),
                ) else {
                    return Vec::new();
                };
                let (path, size) = (row.entry.path.clone(), row.entry.size);
                return self.load_preview(archive, path, size);
            }
            BrowseMsg::ShowInFiles => {
                if let Some(effect) = self.in_files() {
                    return vec![effect];
                }
            }
            BrowseMsg::Versions => {
                if let Some(row) = self.browse.current() {
                    let path = row.entry.path.clone();
                    return self.open_versions(path);
                }
            }
        }
        Vec::new()
    }
}

/// `at` moved by `by` within a list of `len`.
pub(super) fn step(at: usize, by: isize, len: usize) -> usize {
    at.saturating_add_signed(by).min(len.saturating_sub(1))
}
