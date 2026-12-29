//! Searching all backups by name.

use std::sync::Arc;

use backups_core::{ArchiveId, BackupPath, Difference, Found, Kind, Search};

use super::browse::step;
use super::{Effect, Model, Screen, SearchHits, SearchMsg};
use crate::words::Problem;

/// How many results are shown.
const LIMIT: usize = 200;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    Everything,
    Deleted,
    Changed,
}

#[derive(Clone, Debug, Default)]
pub struct SearchView {
    pub text: String,
    pub filter: Filter,
    pub hits: Option<Arc<SearchHits>>,
    pub searching: bool,
    pub problem: Option<Problem>,
    /// Which of the shown results the keyboard is on.
    pub cursor: usize,
}

impl SearchView {
    /// The results that pass the filter, with how each stands against the disk.
    pub fn shown(&self) -> Vec<(&Found, Difference)> {
        let Some(hits) = &self.hits else {
            return Vec::new();
        };
        hits.results
            .found
            .iter()
            .zip(&hits.now)
            .filter(|(_, now)| match self.filter {
                Filter::Everything => true,
                Filter::Deleted => **now == Difference::DeletedSince,
                Filter::Changed => **now == Difference::ChangedSince,
            })
            .map(|(f, now)| (f, *now))
            .collect()
    }

    pub fn current(&self) -> Option<(ArchiveId, BackupPath, u64, Kind)> {
        self.shown()
            .get(self.cursor)
            .map(|(f, _)| (f.last, f.entry.path.clone(), f.entry.size, f.entry.kind))
    }

    pub(super) fn loaded(&mut self, result: Result<Arc<SearchHits>, Problem>) {
        self.searching = false;
        match result {
            Ok(hits) => {
                self.cursor = self.cursor.min(hits.results.found.len().saturating_sub(1));
                self.hits = Some(hits);
                self.problem = None;
            }
            Err(problem) => {
                self.hits = None;
                self.problem = Some(problem);
            }
        }
    }
}

impl Model {
    /// Runs the search that is typed, if one is.
    pub(super) fn search_again(&mut self) -> Vec<Effect> {
        let Some(library) = &self.library else {
            return Vec::new();
        };
        if self.search.text.trim().is_empty() {
            return Vec::new();
        }
        let search = Search {
            text: self.search.text.clone(),
            series: library.current,
            folder: BackupPath::root(),
            limit: LIMIT,
        };
        self.search.searching = true;
        let ticket = self.ticket();
        self.tickets.search = ticket;
        vec![Effect::Search { ticket, search }]
    }

    pub(super) fn search_update(&mut self, msg: SearchMsg) -> Vec<Effect> {
        match msg {
            SearchMsg::Text(text) => {
                self.search.text = text;
                if self.search.text.trim().is_empty() {
                    return self.search_update(SearchMsg::Close);
                }
                if self.library.is_none() {
                    return Vec::new();
                }
                self.screen = Screen::Search;
                self.versions = None;
                self.preview = None;
                self.search.cursor = 0;
                return self.search_again();
            }
            SearchMsg::Filter(filter) => {
                self.search.filter = filter;
                self.search.cursor = 0;
            }
            SearchMsg::Point(n) => {
                if n < self.search.shown().len() {
                    self.search.cursor = n;
                }
            }
            SearchMsg::Move(by) => {
                self.search.cursor = step(self.search.cursor, by, self.search.shown().len());
            }
            SearchMsg::Open(n) => {
                if n < self.search.shown().len() {
                    self.search.cursor = n;
                }
                return self.search_update(SearchMsg::OpenCursor);
            }
            SearchMsg::OpenCursor => {
                if let Some((_, path, _, _)) = self.search.current() {
                    return self.open_versions(path);
                }
            }
            SearchMsg::ShowInFolder => {
                if let Some((archive, path, _, _)) = self.search.current() {
                    self.browse.archive = Some(archive);
                    let effects = self.go_to(path.parent().unwrap_or_default());
                    self.browse.point_at(path);
                    return effects;
                }
            }
            SearchMsg::Preview => {
                if let Some((archive, path, size, Kind::File)) = self.search.current() {
                    return self.load_preview(archive, path, size);
                }
            }
            SearchMsg::Close => {
                let filter = self.search.filter;
                self.search = super::SearchView {
                    filter,
                    ..Default::default()
                };
                if self.screen == Screen::Search {
                    self.screen = Screen::Browse;
                    return self.load_folder();
                }
            }
        }
        Vec::new()
    }
}
