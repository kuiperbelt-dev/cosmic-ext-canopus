//! What the window knows and how it answers. No widgets and no threads: [`Model::update`] takes a [`Msg`] and returns
//! the work to do, as [`Effect`]s that [`Engine`](crate::engine::Engine) carries out.

mod apps;
mod backups;
mod bring;
mod browse;
mod compare;
mod delete;
mod handover;
mod msg;
mod network;
mod new;
mod overview;
mod restore;
mod search;
mod setup;
mod versions;

use std::path::PathBuf;

use backups_core::{
    Archive, ArchiveId, ArchiveState, BackupPath, Cancel, Location, Progress, Series, SeriesId,
    Status, Time,
};

pub use apps::{Apps, Shown};
pub use backups::{
    Ask, Backups, Preview as KeepPreview, Sizes, folder_name, preview as keep_preview,
};
pub use bring::{Bring, BringRow, Brought, Looked};
pub use browse::{Browse, Row};
pub use compare::{Compare, CompareMsg, To};
pub use delete::{DeleteAsk, Stays};
pub use handover::take as take_profile;
pub use msg::*;
pub use network::{After, PasswordAsk};
pub use new::{
    Candidate, DiskFound, New, listed_order, made_by_app, on_disk, repository_in, server_url,
};
pub use overview::{Act, Callout, Overview};
pub use restore::{Notice, Restore, Stage, TargetKind};
pub use search::{Filter, SearchView};
pub use setup::{FoundProfile, Part, Setup};
pub use versions::{VersionRow, VersionsView};

use crate::fl;
use crate::settings::Settings;
use crate::words::{self, Problem};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    /// The saved backups are being opened.
    Starting,
    Setup,
    Browse,
    Versions,
    Search,
    /// What changed between two backups.
    Compare,
    Overview,
    BackedUp,
    /// The second page of setting up.
    New,
    /// The files of another computer, on their way to this one.
    Bring,
}

/// A row of the sidebar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Overview,
    Past,
    BackedUp,
}

/// The series of a repository and the backups of the one on screen.
#[derive(Clone, Debug)]
pub struct Library {
    pub series: Vec<Series>,
    pub current: SeriesId,
    /// Newest first.
    pub archives: Vec<Archive>,
}

impl Library {
    pub fn archive(&self, id: ArchiveId) -> Option<&Archive> {
        self.archives.iter().find(|a| a.id == id)
    }

    pub fn newest_ready(&self) -> Option<&Archive> {
        self.archives
            .iter()
            .find(|a| a.state == ArchiveState::Ready)
    }

    pub fn oldest_time(&self) -> Option<Time> {
        self.archives.last().map(|a| a.time)
    }
}

/// How reading the repository is going.
#[derive(Clone, Debug, Default)]
pub struct Reading {
    pub running: Option<Cancel>,
    /// In words, while running and after it was canceled.
    pub words: String,
    /// Part done of all backups, 0 to 1.
    pub fraction: Option<f32>,
    pub problem: Option<Problem>,
    archives: usize,
    waiting: usize,
}

impl Reading {
    /// Whether the list of the backups is that of the repository now.
    pub fn listed(&self) -> bool {
        self.archives > 0
    }

    fn loading(&mut self, archives: usize, waiting: usize) {
        self.archives = archives;
        self.waiting = waiting;
        if waiting == 0 {
            self.words = fl!("up-to-date");
            self.fraction = None;
        } else {
            self.words = fl!(
                "reading-left",
                done = (archives.saturating_sub(waiting) + 1),
                total = archives
            );
            self.fraction = Some(self.part(0.0));
        }
    }

    /// Part done of all backups, with `part` of the one being read.
    fn part(&self, part: f32) -> f32 {
        let done = self.archives.saturating_sub(self.waiting) as f32 + part;
        (done / self.archives.max(1) as f32).min(1.0)
    }
}

/// Numbers that tell a late answer from the one that is waited for.
#[derive(Clone, Copy, Debug, Default)]
struct Tickets {
    next: u64,
    library: u64,
    folder: u64,
    versions: u64,
    compare: u64,
    preview: u64,
    search: u64,
    apps: u64,
    plan: u64,
}

pub struct Model {
    pub now: Time,
    pub settings: Settings,
    /// The home folder as backups name it.
    pub home: BackupPath,
    pub screen: Screen,
    pub setup: Setup,
    pub backups: Backups,
    pub new: Option<New>,
    pub bring: Option<Bring>,
    /// A copied key is for a password field: the key alone, not the recovery note.
    pub bare_key: bool,
    /// The dialog that asks for a server's password.
    pub password: Option<PasswordAsk>,
    /// How many times a password was tried.
    attempts: u64,
    /// The folder of connected servers could not be repaired; only logging in again helps.
    network_broken: bool,
    /// The name of this computer, as new backups are named after it.
    pub host: String,
    /// The passphrase typed to open the backups, kept to be saved if this app takes over.
    typed: Option<backups_core::Secret>,
    /// `typed` as it was when setting up was opened.
    typed_before: Option<backups_core::Secret>,
    /// What was remembered before backups at a picked place were opened to be looked at.
    before_look: Option<Box<BeforeLook>>,
    /// The name Vorta's removal is limited to, from its settings.
    their_prefix: Option<String>,
    past_first: bool,
    pub library: Option<Library>,
    pub reading: Reading,
    /// A run ended while the backups were being read.
    read_again: bool,
    /// Whether reading waits for a backup.
    pub status: Status,
    pub browse: Browse,
    pub compare: Option<Compare>,
    pub versions: Option<VersionsView>,
    pub search: SearchView,
    pub preview: Option<Preview>,
    /// The list of installed apps, while it is asked for.
    pub apps: Option<Apps>,
    pub restore: Option<Restore>,
    /// The last restore that changed something, until the next one starts or it is taken back.
    pub undoable: Option<Restore>,
    /// The passphrase being typed for backups that are open.
    pub passphrase: String,
    /// The last request to open backups, to make again once the user has agreed to what it needs.
    opening: Option<Effect>,
    slow_allowed: bool,
    /// From the command line: the file or folder to show once backups are open.
    pending: Option<Pending>,
    preview_cancel: Cancel,
    folder_cancel: Cancel,
    compare_cancel: Cancel,
    tickets: Tickets,
}

/// What looking at a place changes. The other settings stay as they are set while looking.
struct BeforeLook {
    location: Option<Location>,
    vorta: Option<PathBuf>,
    vorta_flatpak: bool,
    series: Option<String>,
    typed: Option<backups_core::Secret>,
}

struct Pending {
    path: BackupPath,
    folder: bool,
}

impl Model {
    pub fn new(settings: Settings, home: BackupPath, now: Time) -> Model {
        Model {
            now,
            settings,
            browse: Browse::new(home.clone()),
            home,
            screen: Screen::Starting,
            setup: Setup::default(),
            backups: Backups::default(),
            new: None,
            bring: None,
            bare_key: false,
            password: None,
            attempts: 0,
            network_broken: false,
            host: String::new(),
            typed: None,
            typed_before: None,
            before_look: None,
            their_prefix: None,
            past_first: false,
            library: None,
            reading: Reading::default(),
            read_again: false,
            status: Status::default(),
            versions: None,
            compare: None,
            search: SearchView::default(),
            preview: None,
            apps: None,
            restore: None,
            undoable: None,
            passphrase: String::new(),
            pending: None,
            opening: None,
            slow_allowed: false,
            preview_cancel: Cancel::new(),
            folder_cancel: Cancel::new(),
            compare_cancel: Cancel::new(),
            tickets: Tickets::default(),
        }
    }

    /// The set and status that were read at the start.
    pub fn with_set(mut self, set: Option<backups_plan::Set>, broken: bool) -> Model {
        self.backups.set = set;
        self.backups.broken = broken;
        self
    }

    /// Starts on the past backups, not on the Overview.
    pub fn show_past(&mut self) {
        self.past_first = true;
    }

    /// Shows this file or folder as soon as the backups are open.
    pub fn show_path(&mut self, path: BackupPath, folder: bool) {
        self.pending = Some(Pending { path, folder });
    }

    /// The work to do when the window opens.
    pub fn start(&mut self) -> Vec<Effect> {
        let mut effects = self.opening_effects();
        if self.backups.set.is_some() {
            effects.extend(self.refresh_backups());
        }
        effects.push(Effect::Backups(Work::PanelState));
        // The timer may have been turned off behind the app's back.
        let scheduled = self
            .backups
            .set
            .as_ref()
            .is_some_and(|s| s.schedule != backups_plan::Schedule::Manual);
        if (scheduled || self.deletion_pending()) && self.making() {
            effects.push(Effect::Backups(Work::Timer(true)));
        }
        self.gate(effects)
    }

    fn opening_effects(&mut self) -> Vec<Effect> {
        let ours = self.backups.set.as_ref();
        let ours = ours.is_some_and(|s| s.maker == backups_plan::Maker::Us);
        let lost = self.backups.broken || self.backups.settings_gone();
        let overview = lost && !self.past_first && self.pending.is_none();
        match self.opening_connect() {
            // The Overview shows before the repository is open, which may take long.
            Some(connect) => {
                let at_start = (ours && !self.past_first && self.pending.is_none()) || overview;
                self.screen = match at_start {
                    true => Screen::Overview,
                    false => Screen::Starting,
                };
                vec![connect]
            }
            None if overview => {
                self.screen = Screen::Overview;
                Vec::new()
            }
            None => self.open_setup(),
        }
    }

    /// What opens the backups that are remembered: this app's own, else the ones opened last.
    fn opening_connect(&mut self) -> Option<Effect> {
        let ours = self.backups.set.as_ref();
        let ours = ours.filter(|s| s.maker == backups_plan::Maker::Us);
        let (location, auth) = match ours {
            Some(set) => {
                let location = set.place.location.clone();
                self.settings.location = Some(location.clone());
                (location, Auth::Ours(set.id.clone()))
            }
            None => {
                let location = self.settings.location.clone()?;
                let auth = match (&self.typed, &self.settings.vorta) {
                    (Some(typed), _) => Auth::Typed(typed.clone()),
                    (None, Some(path)) => {
                        Auth::Vorta(setup::vorta_source(path, self.settings.vorta_flatpak))
                    }
                    (None, None) => Auth::None,
                };
                (location, auth)
            }
        };
        Some(Effect::Connect {
            location,
            auth,
            check: None,
            slow: false,
        })
    }

    /// Looking at a place changes nothing: leaving it goes back to the backups that were open.
    pub(super) fn end_look(&mut self) -> Vec<Effect> {
        let Some(before) = self.before_look.take() else {
            return Vec::new();
        };
        self.settings.location = before.location;
        self.settings.vorta = before.vorta;
        self.settings.vorta_flatpak = before.vorta_flatpak;
        self.settings.series = before.series;
        self.typed = before.typed;
        self.forget_loaded();
        // An answer about the place that is left may still be on its way.
        self.tickets.library = self.ticket();
        self.opening_connect().into_iter().collect()
    }

    /// The settings as they are to be saved: while a place is only looked at, with the one remembered before.
    pub fn to_save(&self) -> Settings {
        let mut settings = self.settings.clone();
        if let Some(before) = &self.before_look {
            settings.location.clone_from(&before.location);
            settings.vorta.clone_from(&before.vorta);
            settings.vorta_flatpak = before.vorta_flatpak;
            settings.series.clone_from(&before.series);
        }
        settings
    }

    pub(crate) fn ticket(&mut self) -> u64 {
        self.tickets.next += 1;
        self.tickets.next
    }

    /// What is said while backups are loaded.
    pub fn reading_words(&self) -> String {
        match self.status.waiting {
            Some(why) if self.reading.running.is_some() => words::waiting(why),
            _ => self.reading.words.clone(),
        }
    }

    pub fn reading_part(&self) -> Option<f32> {
        self.reading
            .fraction
            .filter(|_| self.status.waiting.is_none())
    }

    /// Something is going on that may have to wait for a backup.
    pub fn may_wait(&self) -> bool {
        self.reading.running.is_some()
            || self.setup.connecting.is_some()
            || self.restore.is_some()
            || self.preview.is_some()
            || self.versions.is_some()
    }

    fn load_library(&mut self) -> Vec<Effect> {
        let ticket = self.ticket();
        self.tickets.library = ticket;
        vec![Effect::Library {
            ticket,
            series: self.settings.series.clone(),
        }]
    }

    fn start_reading(&mut self) -> Vec<Effect> {
        if let Some(cancel) = self.reading.running.take() {
            cancel.cancel();
        }
        let cancel = Cancel::new();
        self.reading = Reading {
            running: Some(cancel.clone()),
            words: fl!("reading-list"),
            fraction: None,
            problem: None,
            ..Reading::default()
        };
        vec![Effect::Update { cancel }]
    }

    pub fn update(&mut self, msg: Msg) -> Vec<Effect> {
        let gone = msg.says_gone();
        let mut effects = self.handle(msg);
        if gone && self.reading.running.is_none() {
            effects.extend(self.start_reading());
        }
        if !self.may_wait() {
            self.status.waiting = None;
            self.status.asked = None;
        }
        self.gate(effects)
    }

    /// Remembers the last request to open backups, and has it read the slow way once the user allowed that.
    fn gate(&mut self, mut effects: Vec<Effect>) -> Vec<Effect> {
        for effect in &mut effects {
            if let Effect::Connect { slow, .. } = effect {
                *slow = self.slow_allowed;
                self.opening = Some(effect.clone());
            }
        }
        effects
    }

    fn read_slowly(&mut self) -> Vec<Effect> {
        self.slow_allowed = true;
        self.reading.problem = None;
        self.setup.problem = None;
        self.opening.take().into_iter().collect()
    }

    fn handle(&mut self, msg: Msg) -> Vec<Effect> {
        match msg {
            Msg::ReadSlowly => return self.read_slowly(),
            Msg::Tick(now) => self.now = now,
            Msg::Status(status) => self.status = status,
            Msg::Connected { result } => return self.connected(result),
            Msg::Library { ticket, result } => {
                if ticket == self.tickets.library {
                    return self.library_loaded(result);
                }
            }
            Msg::Progress(progress) => return self.progress(progress),
            Msg::Updated(result) => {
                self.reading.running = None;
                self.reading.fraction = None;
                self.reading.words.clear();
                if let Err(problem) = result {
                    self.reading.problem = problem;
                }
                let mut effects = self.load_library();
                effects.extend(self.refresh_backups());
                if std::mem::take(&mut self.read_again) {
                    effects.extend(self.start_reading());
                }
                return effects;
            }
            Msg::ReadAgain => return self.start_reading(),
            Msg::StopReading => {
                if let Some(cancel) = self.reading.running.take() {
                    cancel.cancel();
                    self.reading.words = fl!("reading-stopped");
                    self.reading.fraction = None;
                    return self.load_library();
                }
            }
            Msg::PassphraseInput(text) => self.passphrase = text,
            Msg::SubmitPassphrase => return self.submit_passphrase(),
            Msg::PickSeries(id) => return self.pick_series(id),
            Msg::ShowHidden(on) => {
                self.settings.show_hidden = on;
                let mut effects = vec![Effect::Save(self.to_save())];
                effects.extend(self.load_folder());
                return effects;
            }
            Msg::Setup(msg) => return self.setup_update(msg),
            Msg::Backups(msg) => return self.backups_update(msg),
            Msg::Bring(msg) => return self.bring_update(msg),
            Msg::New(msg) => return self.new_update(msg),
            Msg::Page(page) => return self.go_page(page),
            Msg::OpenSettings => return self.open_settings(),
            Msg::Browse(msg) => return self.browse_update(msg),
            Msg::Versions(msg) => return self.versions_update(msg),
            Msg::Compare(msg) => return self.compare_update(msg),
            Msg::Compared { ticket, result } => {
                if ticket == self.tickets.compare {
                    self.compared(result);
                }
            }
            Msg::Search(msg) => return self.search_update(msg),
            Msg::Restore(RestoreMsg::Undo) if self.backups.undo.is_some() => {
                return self.undo_set().unwrap_or_default();
            }
            Msg::Restore(msg) => {
                if matches!(msg, RestoreMsg::Start) {
                    self.backups.undo = None;
                }
                return self.restore_update(msg);
            }
            Msg::InFiles(Ok(folder)) => return vec![Effect::OpenFolder(folder)],
            Msg::InFiles(Err(why)) => {
                return vec![Effect::Toast(Some(Notice {
                    text: match why {
                        NotShown::NoFuse => fl!("no-fuse"),
                        NotShown::Failed => fl!("no-files"),
                    },
                    undo: false,
                }))];
            }
            Msg::Folder { ticket, result } => {
                if ticket == self.tickets.folder {
                    return self.folder_loaded(result);
                }
            }
            Msg::Deep {
                ticket,
                path,
                difference,
            } => {
                if ticket == self.tickets.folder {
                    self.browse.set_difference(&path, difference);
                }
            }
            Msg::VersionsLoaded { ticket, result } => {
                if ticket == self.tickets.versions {
                    return self.versions_loaded(result);
                }
            }
            Msg::Preview { ticket, content } => {
                if ticket == self.tickets.preview
                    && let Some(preview) = &mut self.preview
                {
                    preview.content = content;
                }
            }
            Msg::AppList { ticket, result } => {
                if let Ok(found) = &result {
                    self.bring_apps_found(ticket, found.clone());
                }
                if ticket == self.tickets.apps
                    && let Some(apps) = &mut self.apps
                {
                    apps.shown = Shown::from(result);
                }
            }
            Msg::ClosePreview => {
                self.preview_cancel.cancel();
                self.preview = None;
            }
            Msg::Found { ticket, result } => {
                if ticket == self.tickets.search {
                    self.search.loaded(result);
                }
            }
        }
        Vec::new()
    }

    fn go_page(&mut self, page: Page) -> Vec<Effect> {
        if self.screen == Screen::Setup {
            self.drop_typed();
        }
        let mut effects = self.end_look();
        if self.page().is_none() {
            return Vec::new();
        }
        let screen = match page {
            Page::Overview => Screen::Overview,
            Page::Past if self.page() == Some(Page::Past) => return effects,
            Page::Past if !self.search.text.is_empty() => Screen::Search,
            Page::Past => Screen::Browse,
            Page::BackedUp => Screen::BackedUp,
        };
        self.screen = screen;
        self.preview = None;
        effects.extend(match page {
            Page::Past => self.load_folder(),
            Page::BackedUp => match &self.backups.set {
                Some(set) => vec![Effect::Backups(Work::Measure(Box::new(set.clone())))],
                None => Vec::new(),
            },
            Page::Overview => Vec::new(),
        });
        effects
    }

    /// What the settings show that may have changed since it was last asked.
    fn open_settings(&mut self) -> Vec<Effect> {
        let mut effects = vec![Effect::Backups(Work::PanelState)];
        effects.extend(self.refresh_backups());
        effects
    }

    fn connected(&mut self, result: Result<(), Problem>) -> Vec<Effect> {
        match result {
            Ok(()) => {
                let mut effects = Vec::new();
                if self.screen == Screen::Setup && self.setup.waiting() {
                    // Backups found at a picked place stay on their page, which tells of them. They are remembered
                    // once they are looked at or gone on with.
                    if matches!(self.setup.part, Part::Found { .. }) {
                        self.before_look.get_or_insert_with(|| {
                            Box::new(BeforeLook {
                                location: self.settings.location.clone(),
                                vorta: self.settings.vorta.clone(),
                                vorta_flatpak: self.settings.vorta_flatpak,
                                series: self.settings.series.clone(),
                                typed: self.typed_before.clone(),
                            })
                        });
                        self.setup.accept(&mut self.settings);
                        self.setup.connected = true;
                        if self.setup.bring {
                            // Which computer's backups to show is chosen anew.
                            self.settings.series = None;
                            self.bring_opened();
                        }
                    } else {
                        self.before_look = None;
                        effects.push(self.setup.accept(&mut self.settings));
                        self.screen = Screen::Starting;
                    }
                    self.library = None;
                    self.browse = Browse::new(self.home.clone());
                    self.versions = None;
                    self.compare = None;
                    self.search = SearchView::default();
                }
                effects.extend(self.load_library());
                effects.extend(self.start_reading());
                // What could not be read for want of a passphrase can be now.
                let failed = self
                    .preview
                    .as_ref()
                    .is_some_and(|p| matches!(p.content, Content::Failed(_)));
                if failed && self.screen == Screen::Versions {
                    effects.extend(self.show_picked());
                }
                effects
            }
            // The backups that were open could not be opened again while another place is picked.
            Err(_) if self.screen == Screen::Setup && !self.setup.waiting() => Vec::new(),
            Err(problem) => {
                self.setup.connecting = None;
                self.setup.problem = Some(problem);
                if self.screen == Screen::Setup && self.refused_here() {
                    self.ask_password();
                }
                Vec::new()
            }
        }
    }

    fn library_loaded(&mut self, result: Result<Option<Library>, Problem>) -> Vec<Effect> {
        let library = match result {
            Ok(Some(library)) => library,
            // Nothing has been read yet: the reading that is running will fill it.
            Ok(None) => {
                if self.screen == Screen::Starting {
                    self.screen = self.landing();
                }
                return Vec::new();
            }
            Err(problem) => {
                self.reading.problem = Some(problem);
                if self.screen != Screen::Setup {
                    self.screen = Screen::Browse;
                }
                return Vec::new();
            }
        };
        if self.screen == Screen::Starting {
            self.screen = self.landing();
        }
        let keep = self
            .browse
            .archive
            .and_then(|id| match library.archive(id) {
                Some(_) => Some(id),
                None => self.next_to(id, &library),
            });
        self.browse.archive = keep.or_else(|| library.newest_ready().map(|a| a.id));
        self.library = Some(library);
        let mut done = self.drop_deleted();
        done.extend(self.follow_compare());
        // Of several, this computer's or this app's backups are chosen.
        if self.screen == Screen::Setup
            && self.setup.connected
            && self.settings.series.is_none()
            && let Some(library) = &self.library
            && let Some(&ours) = listed_order(&library.series, &self.host).first()
            && (ours.host == self.host || made_by_app(&ours.label))
            && ours.id != library.current
        {
            self.settings.series = Some(ours.label.clone());
            done.extend(self.load_library());
            return done;
        }
        if self.screen == Screen::Bring {
            done.extend(self.bring_listed());
            return done;
        }
        if self.browse.archive.is_none() {
            return done;
        }
        done.extend(match self.pending.take() {
            Some(Pending { path, folder: true }) => self.go_to(path),
            Some(Pending {
                path,
                folder: false,
            }) => {
                let mut effects = self.go_to(path.parent().unwrap_or_default());
                effects.extend(self.open_versions(path));
                effects
            }
            None => self.load_folder(),
        });
        done
    }

    /// The first page to show: past backups when a file or folder was asked for.
    fn landing(&self) -> Screen {
        if self.past_first || self.pending.is_some() {
            Screen::Browse
        } else {
            Screen::Overview
        }
    }

    fn progress(&mut self, progress: Progress) -> Vec<Effect> {
        if self.reading.running.is_none() {
            return Vec::new();
        }
        match progress {
            // The window says it from the status, once it has lasted.
            Progress::WaitingForLock { .. } => self.reading.fraction = None,
            Progress::Listed { archives, waiting } => {
                self.reading.loading(archives, waiting);
                return self.load_library();
            }
            Progress::Reading { done, total, .. } => {
                if total > 0 {
                    self.reading.fraction = Some(self.reading.part(done as f32 / total as f32));
                }
            }
            Progress::Ready { waiting, .. } => {
                self.reading.loading(self.reading.archives, waiting);
                return self.load_library();
            }
            Progress::Failed { .. } => return self.load_library(),
        }
        Vec::new()
    }

    fn submit_passphrase(&mut self) -> Vec<Effect> {
        let (Some(location), false) = (self.settings.location.clone(), self.passphrase.is_empty())
        else {
            return Vec::new();
        };
        let auth = Auth::Typed(backups_core::Secret::new(std::mem::take(
            &mut self.passphrase,
        )));
        self.reading.problem = None;
        if let Auth::Typed(secret) = &auth {
            self.typed = Some(secret.clone());
        }
        vec![Effect::Connect {
            location,
            auth,
            check: None,
            slow: false,
        }]
    }

    fn pick_series(&mut self, id: SeriesId) -> Vec<Effect> {
        let Some(series) = self
            .library
            .as_ref()
            .and_then(|l| l.series.iter().find(|s| s.id == id))
        else {
            return Vec::new();
        };
        self.settings.series = Some(series.label.clone());
        self.browse = Browse::new(self.home.clone());
        self.versions = None;
        self.compare = None;
        self.screen = Screen::Browse;
        let mut effects = vec![Effect::Save(self.settings.clone())];
        effects.extend(self.load_library());
        effects
    }

    /// Reads a file of a backup to show it.
    pub(crate) fn load_preview(
        &mut self,
        archive: ArchiveId,
        path: BackupPath,
        size: u64,
    ) -> Vec<Effect> {
        self.preview_cancel.cancel();
        self.preview_cancel = Cancel::new();
        let ticket = self.ticket();
        self.tickets.preview = ticket;
        self.preview = Some(Preview {
            path: path.clone(),
            content: Content::Loading,
        });
        vec![Effect::Preview {
            ticket,
            archive,
            path,
            size,
            cancel: self.preview_cancel.clone(),
        }]
    }

    /// The path of the command line or a chosen folder, as text for the header.
    pub fn folder_words(&self, folder: &BackupPath) -> Vec<(String, BackupPath)> {
        let mut crumbs = Vec::new();
        let mut at = if folder.is_in(&self.home) && !self.home.is_root() {
            crumbs.push((fl!("home-folder"), self.home.clone()));
            self.home.clone()
        } else {
            crumbs.push((fl!("all-files"), BackupPath::root()));
            BackupPath::root()
        };
        for part in folder.parts().skip(at.parts().count()) {
            at = at.join(part);
            crumbs.push((String::from_utf8_lossy(part).into_owned(), at.clone()));
        }
        crumbs
    }
}

/// What to show for the files a file manager handed over: the one, or else the folder that holds them all.
pub fn picked_target(
    root: &backups_core::LiveRoot,
    mut paths: Vec<PathBuf>,
) -> Option<(BackupPath, bool)> {
    let first = paths.pop()?;
    if paths.is_empty() {
        return live_target(root, first);
    }
    let folder = first
        .ancestors()
        .skip(1)
        .find(|folder| paths.iter().all(|p| p.starts_with(folder)))?;
    live_target(root, folder.to_owned())
}

/// A path on this computer as the folder or file it is now, for the command line.
pub fn live_target(root: &backups_core::LiveRoot, path: PathBuf) -> Option<(BackupPath, bool)> {
    let real = std::fs::canonicalize(&path).ok().or_else(|| {
        // The file may be gone; its folder says where it was.
        let parent = std::fs::canonicalize(path.parent()?).ok()?;
        Some(parent.join(path.file_name()?))
    })?;
    let folder = real.is_dir();
    Some((root.backup_path(&real)?, folder))
}
