//! The list of installed apps of the backup on screen.

use std::sync::Arc;

use backups_core::{ArchiveId, Cancel};

use super::{AppsFound, Effect, Model, Problem};

pub struct Apps {
    /// The backup that the list is of.
    of: ArchiveId,
    pub shown: Shown,
    cancel: Cancel,
}

pub enum Shown {
    Reading,
    /// The backup is from before there was a list.
    None,
    Failed(Problem),
    Found(Arc<AppsFound>),
}

impl From<Result<Option<Arc<AppsFound>>, Problem>> for Shown {
    fn from(result: Result<Option<Arc<AppsFound>>, Problem>) -> Shown {
        match result {
            Ok(Some(found)) => Shown::Found(found),
            Ok(None) => Shown::None,
            Err(problem) => Shown::Failed(problem),
        }
    }
}

impl Model {
    /// Reads the list of the backup on screen, unless that is what is there already.
    pub fn read_apps(&mut self) -> Vec<Effect> {
        let (Some(library), Some(archive)) = (&self.library, self.browse.archive) else {
            return Vec::new();
        };
        let series = library.current;
        if self.apps.as_ref().is_some_and(|a| a.of == archive) {
            return Vec::new();
        }
        self.close_apps();
        let cancel = Cancel::new();
        let ticket = self.ticket();
        self.tickets.apps = ticket;
        self.apps = Some(Apps {
            of: archive,
            shown: Shown::Reading,
            cancel: cancel.clone(),
        });
        vec![Effect::AppList {
            ticket,
            series,
            archive,
            cancel,
        }]
    }

    pub fn close_apps(&mut self) {
        if let Some(apps) = self.apps.take() {
            apps.cancel.cancel();
        }
    }
}
