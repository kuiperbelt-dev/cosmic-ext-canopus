//! "What changed": two backups, or a backup and the disk, side by side.

use std::sync::Arc;

use backups_core::{
    ArchiveId, ArchiveState, BackupPath, Between, Cancel, FileChange, MOST_FILES, What,
};
use backups_plan::Set;

use super::browse::step;
use super::{Effect, Model, Screen};
use crate::words::Problem;

/// The newer side of a comparison.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum To {
    Backup(ArchiveId),
    /// The folder on this computer as it is.
    Now,
}

#[derive(Clone, Debug)]
pub struct Compare {
    /// The folder that was on screen.
    pub folder: BackupPath,
    /// The whole backup is compared, not `folder`.
    pub everything: bool,
    /// The older side; `None` when there is no backup before the one asked about.
    pub from: Option<ArchiveId>,
    pub to: To,
    pub filter: Option<What>,
    /// `None` while it is being looked up, and when there is nothing to look up.
    pub result: Option<Result<Arc<Between>, Problem>>,
    pub cursor: usize,
}

impl Compare {
    pub fn loading(&self) -> bool {
        self.from.is_some() && self.result.is_none()
    }

    pub fn compared(&self) -> Option<&Between> {
        self.result.as_ref()?.as_ref().ok().map(|b| &**b)
    }

    /// The files of the list, and whether there are more of them than it shows.
    pub fn rows(&self) -> (Vec<&FileChange>, bool) {
        let Some(Between::Changed(changed)) = self.compared() else {
            return (Vec::new(), false);
        };
        let rows: Vec<&FileChange> = changed
            .files
            .iter()
            .filter(|f| self.filter.is_none_or(|w| w == f.what))
            .take(MOST_FILES)
            .collect();
        let all = match self.filter {
            None => changed.added + changed.changed + changed.deleted,
            Some(What::Added) => changed.added,
            Some(What::Changed) => changed.changed,
            Some(What::Deleted) => changed.deleted,
        };
        let more = all > rows.len() as u64;
        (rows, more)
    }
}

#[derive(Clone, Debug)]
pub enum CompareMsg {
    /// What changed in this backup.
    Open(ArchiveId),
    From(ArchiveId),
    To(To),
    Everything(bool),
    Filter(Option<What>),
    Move(isize),
    /// Goes to the file of this row, among past backups.
    Show(usize),
    ShowCursor,
    Back,
}

impl Model {
    /// The set whose skip rules say what a backup of the disk would hold, when the backups on screen are its own.
    pub fn comparable_with_now(&self) -> Option<&Set> {
        let set = self.backups.set.as_ref()?;
        let library = self.library.as_ref()?;
        let series = library.series.iter().find(|s| s.id == library.current)?;
        let own = set.hosts.iter().any(|host| {
            *host == series.host && series.label == format!("{}-{host}-{}", set.prefix, set.id.0)
        });
        let continued = set
            .continues
            .as_ref()
            .is_some_and(|(host, label)| *host == series.host && *label == series.label);
        (own || continued).then_some(set)
    }

    /// The backup before this one that was not given up on.
    fn before(&self, archive: ArchiveId) -> Option<ArchiveId> {
        let archives = &self.library.as_ref()?.archives;
        let at = archives.iter().position(|a| a.id == archive)?;
        let older = archives[at + 1..].iter();
        older
            .filter(|a| a.state != ArchiveState::Failed)
            .map(|a| a.id)
            .next()
    }

    fn compare_again(&mut self) -> Vec<Effect> {
        self.compare_cancel.cancel();
        self.compare_cancel = Cancel::new();
        let ticket = self.ticket();
        self.tickets.compare = ticket;
        let set = self.comparable_with_now().cloned();
        let Some(view) = &mut self.compare else {
            return Vec::new();
        };
        view.result = None;
        view.cursor = 0;
        let Some(from) = view.from else {
            return Vec::new();
        };
        let folder = match view.everything {
            true => BackupPath::root(),
            false => view.folder.clone(),
        };
        vec![Effect::Compare {
            ticket,
            from,
            to: view.to,
            folder,
            set: set.filter(|_| view.to == To::Now).map(Box::new),
            cancel: self.compare_cancel.clone(),
        }]
    }

    /// Puts the two backups in their order in time.
    fn order(&mut self) {
        let (Some(library), Some(view)) = (&self.library, &mut self.compare) else {
            return;
        };
        let (Some(from), To::Backup(to)) = (view.from, view.to) else {
            return;
        };
        // The list is newest first.
        let at = |id| library.archives.iter().position(|a| a.id == id);
        if at(from) < at(to) {
            (view.from, view.to) = (Some(to), To::Backup(from));
        }
    }

    /// The list of backups was read again: a backup of the comparison may be gone, or read by now.
    pub(super) fn follow_compare(&mut self) -> Vec<Effect> {
        let (Some(library), Some(view)) = (&self.library, &self.compare) else {
            return Vec::new();
        };
        let gone = |id| library.archive(id).is_none();
        let to_gone = matches!(view.to, To::Backup(id) if gone(id));
        if view.from.is_some_and(gone) || to_gone {
            let shown = self.screen == Screen::Compare;
            self.compare_cancel.cancel();
            self.compare = None;
            if shown {
                self.screen = Screen::Browse;
            }
            return Vec::new();
        }
        match view.compared() {
            Some(Between::NotRead) if self.screen == Screen::Compare => self.compare_again(),
            _ => Vec::new(),
        }
    }

    pub(super) fn compared(&mut self, result: Result<Box<Between>, Problem>) {
        if let Some(view) = &mut self.compare {
            view.result = Some(result.map(Arc::from));
        }
    }

    fn close_compare(&mut self) {
        self.compare_cancel.cancel();
        self.compare = None;
        self.screen = Screen::Browse;
    }

    pub(super) fn compare_update(&mut self, msg: CompareMsg) -> Vec<Effect> {
        if let CompareMsg::Open(archive) = msg {
            if self.library.is_none() {
                return Vec::new();
            }
            let folder = self.browse.folder.clone();
            let everything = folder.is_root();
            self.compare = Some(Compare {
                folder,
                everything,
                from: self.before(archive),
                to: To::Backup(archive),
                filter: None,
                result: None,
                cursor: 0,
            });
            self.preview = None;
            self.versions = None;
            self.screen = Screen::Compare;
            return self.compare_again();
        }
        let Some(view) = &mut self.compare else {
            return Vec::new();
        };
        match msg {
            CompareMsg::Open(_) => {}
            CompareMsg::From(id) => view.from = Some(id),
            CompareMsg::To(to) => view.to = to,
            CompareMsg::Everything(on) => view.everything = on,
            CompareMsg::Filter(filter) => {
                view.filter = filter;
                view.cursor = 0;
                return Vec::new();
            }
            CompareMsg::Move(by) => {
                let rows = view.rows().0.len();
                view.cursor = step(view.cursor, by, rows);
                return Vec::new();
            }
            CompareMsg::Show(n) => return self.show_change(n),
            CompareMsg::ShowCursor => {
                let n = view.cursor;
                return self.show_change(n);
            }
            CompareMsg::Back => {
                self.close_compare();
                return self.load_folder();
            }
        }
        self.order();
        self.compare_again()
    }

    /// Goes to the file of a row, at the backup that has it.
    fn show_change(&mut self, n: usize) -> Vec<Effect> {
        let Some(view) = &self.compare else {
            return Vec::new();
        };
        let Some((path, what)) = view.rows().0.get(n).map(|f| (f.path.clone(), f.what)) else {
            return Vec::new();
        };
        let newest = || Some(self.library.as_ref()?.newest_ready()?.id);
        let archive = match view.to {
            To::Backup(to) if what != What::Deleted => Some(to),
            // What is new on this computer may be in a backup made since.
            To::Now if what == What::Added => newest(),
            _ => view.from,
        };
        let Some(archive) = archive else {
            return Vec::new();
        };
        self.close_compare();
        let hidden = path.name().starts_with(b".") && !self.settings.show_hidden;
        self.browse.archive = Some(archive);
        self.browse.folder = path.parent().unwrap_or_default();
        self.browse.rows.clear();
        self.browse.checked.clear();
        self.browse.cursor = 0;
        self.browse.point_at(path);
        let mut effects = Vec::new();
        if hidden {
            self.settings.show_hidden = true;
            effects.push(Effect::Save(self.to_save()));
        }
        effects.extend(self.load_folder());
        effects
    }
}
