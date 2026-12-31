//! "Delete this backup…": which backups it is offered for, the question, and the wait until the runner has done it.
//! The window only saves the wish in the set; the runner deletes.

use backups_core::{ArchiveId, ArchiveState};
use backups_plan::{Held, Maker, Problem, Schedule, State, Step};

use super::{Effect, Library, Model, Screen};
use crate::model::msg::{Unwanted, Work};

/// Why a backup cannot be deleted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stays {
    NotOurs,
    /// Another program makes the backups now.
    Theirs,
    Newest,
    Damaged,
    /// It is being deleted already.
    Asked,
}

/// The dialog that asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeleteAsk {
    pub archive: ArchiveId,
    /// Files, and their bytes, that no other backup has; `None` when the index cannot say.
    pub loss: Option<(u64, u64)>,
}

impl Model {
    /// `None` when it may be deleted.
    pub fn stays(&self, archive: ArchiveId) -> Option<Stays> {
        let Some(set) = &self.backups.set else {
            return Some(Stays::NotOurs);
        };
        if set.unwanted.contains(&archive) {
            return Some(Stays::Asked);
        }
        let ours = &self.backups.ours;
        // `ours` leaves out those that keeping does not count.
        if !ours.iter().any(|a| a.id == archive) && !set.not_counted.contains(&archive) {
            return Some(Stays::NotOurs);
        }
        if set.maker != Maker::Us {
            return Some(Stays::Theirs);
        }
        let status = &self.backups.status;
        let harmed = |p: &Problem| matches!(p, Problem::Damaged(_) | Problem::TestFailed { .. });
        if status.troubles().any(|t| harmed(&t.what)) || status.held.contains(&Held::Damaged) {
            return Some(Stays::Damaged);
        }
        let good = status.last_good.as_ref().map(|g| g.archive);
        if good == Some(archive) || ours.first().is_none_or(|a| a.id == archive) {
            return Some(Stays::Newest);
        }
        None
    }

    /// The backup that the menu bar's entry is about.
    pub fn shown_to_delete(&self) -> Option<ArchiveId> {
        let shown = self
            .browse
            .archive
            .filter(|_| self.screen == Screen::Browse);
        shown.filter(|id| self.stays(*id).is_none())
    }

    /// For a backup that was asked to be deleted and still shows: whether that has to wait.
    pub fn deleting(&self, archive: ArchiveId) -> Option<bool> {
        let set = self.backups.set.as_ref()?;
        let begun = matches!(
            self.backups.status.state,
            State::Running {
                step: Step::Removing | Step::Freeing,
                ..
            }
        );
        set.unwanted.contains(&archive).then_some(!begun)
    }

    pub(super) fn ask_delete(&mut self, archive: ArchiveId) -> Vec<Effect> {
        match (&self.backups.set, self.stays(archive)) {
            (Some(set), None) => vec![Effect::Backups(Work::Loss {
                location: set.place.location.clone(),
                archive,
                going: set.unwanted.clone(),
            })],
            _ => Vec::new(),
        }
    }

    pub(super) fn answer_delete(&mut self, yes: bool) -> Vec<Effect> {
        let Some(ask) = self.backups.delete.take() else {
            return Vec::new();
        };
        // It may have become the newest, or the backups damaged, while the dialog was up.
        if !yes || self.stays(ask.archive).is_some() {
            return Vec::new();
        }
        let Some(set) = &mut self.backups.set else {
            return Vec::new();
        };
        set.unwanted.push(ask.archive);
        let manual = set.schedule == Schedule::Manual;
        let mut effects = vec![Effect::Backups(Work::Unwanted {
            set: set.id.clone(),
            change: Unwanted::Delete(ask.archive),
        })];
        // Without a schedule nothing would look again when the disk or server is back.
        if manual {
            effects.push(Effect::Backups(Work::Timer(true)));
        }
        effects
    }

    /// Whether the timer has to run though nothing is scheduled.
    pub(super) fn deletion_pending(&self) -> bool {
        let set = self.backups.set.as_ref();
        set.is_some_and(|s| !s.unwanted.is_empty())
    }

    /// Takes out of the settings the wishes that are done: the runner says so, and the list on screen agrees.
    pub(super) fn drop_deleted(&mut self) -> Vec<Effect> {
        let deleted = &self.backups.status.deleted;
        let (Some(set), Some(library)) = (&mut self.backups.set, &self.library) else {
            return Vec::new();
        };
        if self.settings.location.as_ref() != Some(&set.place.location) {
            return Vec::new();
        }
        let mut done = set.unwanted.clone();
        done.retain(|id| deleted.contains(id) && library.archive(*id).is_none());
        if done.is_empty() {
            return Vec::new();
        }
        set.unwanted.retain(|id| !done.contains(id));
        self.less_unwanted(Unwanted::Done(done))
    }

    /// Takes a wish back while the runner has not begun with it.
    pub(super) fn delete_not(&mut self, archive: ArchiveId) -> Vec<Effect> {
        if self.deleting(archive) != Some(true) {
            return Vec::new();
        }
        if let Some(set) = &mut self.backups.set {
            set.unwanted.retain(|id| *id != archive);
        }
        self.less_unwanted(Unwanted::Keep(archive))
    }

    fn less_unwanted(&self, change: Unwanted) -> Vec<Effect> {
        let Some(set) = &self.backups.set else {
            return Vec::new();
        };
        let mut effects = vec![Effect::Backups(Work::Unwanted {
            set: set.id.clone(),
            change,
        })];
        if set.unwanted.is_empty() && set.schedule == Schedule::Manual {
            effects.push(Effect::Backups(Work::Timer(false)));
        }
        effects
    }

    /// The backup to show in place of one that is gone from `new`: the next older one, else the next newer.
    pub(super) fn next_to(&self, gone: ArchiveId, new: &Library) -> Option<ArchiveId> {
        let old = &self.library.as_ref()?.archives;
        let at = old.iter().position(|a| a.id == gone)?;
        let near = old[at + 1..].iter().chain(old[..at].iter().rev());
        near.map(|a| a.id).find(|id| {
            new.archive(*id)
                .is_some_and(|a| a.state == ArchiveState::Ready)
        })
    }
}
