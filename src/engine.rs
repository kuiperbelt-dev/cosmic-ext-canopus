//! Carries out the model's [`Effect`]s. Every call here may block, so each runs on a thread of its own.

use std::ffi::OsString;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use crate::model::AppsFound;
use crate::thumbnail;
use backups_core::exec::{clear_dead_folders, on_path, show_as_folders};
use backups_core::{
    AppDirs, ArchiveId, BackupPath, Between, Cancel, Difference, Direction, Error, Fixed, Index,
    Kind, LiveRoot, Location, NoPassphrase, PassphraseSource, Schedule, SeriesId, Session, Status,
};
use backups_import::{Homes, Source, VortaKeyring};
use backups_plan::apps;
use backups_plan::{Folders, Keyring, Mounts, Set};
use backups_restore::{Choice, Request, Restorer, Target};
use chrono::{DateTime, Local};

use crate::files_menu::FilesMenu;
use crate::model::{
    Auth, BringMsg, Content, Current, Effect, FolderView, FoundProfile, Library, Looked, Msg,
    NotShown, RestoreMsg, Row, SearchHits, SetupMsg, To,
};
use crate::words::{Problem, ServerHelp};

/// The most of a text file that is read and shown.
const TEXT_LIMIT: u64 = 200_000;
const TEXT_LINES: usize = 2000;
/// Pictures bigger than this are not shown.
const PICTURE_LIMIT: u64 = 20_000_000;
const DRAWING_LIMIT: u64 = 2_000_000;
/// What is read of a file for the system's thumbnailers, which need all of it.
const THUMBNAIL_LIMIT: u64 = 50_000_000;

/// The repository that is open.
struct Repo {
    location: Location,
    session: Session,
    /// For the program that shows the backups as folders.
    secrets: Arc<dyn PassphraseSource>,
}

/// Every repository that a call may still use, and whether the computer is going to sleep.
#[derive(Default)]
struct Open {
    repos: Vec<Weak<Repo>>,
    /// How long a suspension may take, while one lasts.
    asleep: Option<Duration>,
}

pub struct Engine {
    pub dirs: AppDirs,
    /// Set for borg on top of the environment. For tests.
    /// A wait after each step of reading and restoring, for trying progress and Cancel on made-up files.
    pub step_delay: Duration,
    pub env: Vec<(OsString, OsString)>,
    pub live: LiveRoot,
    /// `XDG_DATA_HOME`, where the Trash is.
    pub data_home: PathBuf,
    /// Where other programs' settings are looked for; `None` without a home folder.
    pub homes: Option<Homes>,
    /// The app's folders for making backups; `None` without a home folder.
    pub folders: Option<Folders>,
    /// The panel's lists may be read and changed. Off in tests, which must not reach the user's panel.
    pub panel: bool,
    /// The list of actions of COSMIC Files; `None` in tests, which must not reach the user's list.
    pub files_menu: Option<FilesMenu>,
    /// Ends the measurement under way when a newer one is asked for.
    pub(crate) measuring: std::sync::Mutex<Option<backups_core::Cancel>>,
    cleaned: OnceLock<usize>,
    repo: Mutex<Option<Arc<Repo>>>,
    /// The repository that is being opened for the first time, which may wait for a backup.
    opening: Mutex<Option<Arc<Repo>>>,
    open: Mutex<Open>,
    /// Told when a repository was opened or given up.
    pub on_sessions: OnceLock<Box<dyn Fn() + Send + Sync>>,
}

/// The numbers of one reading, for the log.
fn numbers(t: &backups_core::Tally) -> String {
    format!(
        "{:.1} s, {} holds, longest {:.2} s, {} waits of {:.1} s",
        t.reading.as_secs_f64(),
        t.holds,
        t.longest.as_secs_f64(),
        t.waits,
        t.waited.as_secs_f64()
    )
}

pub(crate) fn problem(error: Error) -> Problem {
    cosmic_ext_log::warning!(
        "operation-stopped",
        "An operation stopped: {}",
        error.code()
    );
    Problem::from(&error)
}

/// As `problem`, with what the first page offers for a server that is new or does not know this computer.
pub(crate) fn server_problem(session: &Session, url: &str, error: Error) -> Problem {
    let new_key = match &error {
        Error::ServerUnknown { .. } => session.server_key().map(Some),
        Error::ServerRefused { .. } => Some(None),
        _ => None,
    };
    let not_ready = matches!(
        error,
        Error::ServerWithoutBorg { .. } | Error::ServerBorgTooOld { .. }
    );
    let mut problem = problem(error);
    if not_ready && let Some(name) = Location::new(url).host() {
        problem.title = crate::words::server_not_ready(name);
    }
    problem.server = new_key.map(|new_key| {
        Box::new(ServerHelp {
            url: url.to_string(),
            new_key,
        })
    });
    problem
}

impl Engine {
    pub fn new(dirs: AppDirs, live: LiveRoot, data_home: PathBuf, homes: Option<Homes>) -> Engine {
        Engine {
            dirs,
            step_delay: Duration::ZERO,
            env: Vec::new(),
            live,
            data_home,
            homes,
            folders: None,
            panel: false,
            files_menu: None,
            measuring: Default::default(),
            repo: Mutex::new(None),
            opening: Mutex::new(None),
            cleaned: OnceLock::new(),
            open: Mutex::default(),
            on_sessions: OnceLock::new(),
        }
    }

    fn open(&self) -> std::sync::MutexGuard<'_, Open> {
        self.open.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn sessions(&self) -> Vec<Arc<Repo>> {
        self.open().repos.iter().filter_map(Weak::upgrade).collect()
    }

    /// Whether a repository is open.
    pub fn is_open(&self) -> bool {
        !self.sessions().is_empty()
    }

    fn sessions_changed(&self) {
        if let Some(told) = self.on_sessions.get() {
            told();
        }
    }

    /// Lets go of every repository before the computer sleeps, see `Session::suspend`. One that is opened until
    /// `resume` waits too.
    pub fn suspend(&self, within: Duration) {
        let repos: Vec<Arc<Repo>> = {
            let mut open = self.open();
            open.asleep = Some(within);
            open.repos.iter().filter_map(Weak::upgrade).collect()
        };
        std::thread::scope(|scope| {
            for repo in &repos {
                scope.spawn(move || repo.session.suspend(within));
            }
        });
    }

    pub fn resume(&self) {
        self.open().asleep = None;
        for repo in self.sessions() {
            repo.session.resume();
        }
    }

    pub fn restorer(&self) -> Restorer {
        Restorer::new(&self.dirs, self.data_home.clone())
    }

    fn repo(&self) -> Result<Arc<Repo>, Error> {
        self.repo
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or(Error::NoIndex)
    }

    /// The index, opened for the calling thread.
    fn index(&self) -> Result<Index, Error> {
        Index::open(&self.dirs, &self.repo()?.location)
    }

    /// The list of apps of a backup, and which of them are not installed here.
    fn app_list(
        &self,
        series: SeriesId,
        archive: ArchiveId,
        cancel: &Cancel,
    ) -> Result<Option<Arc<AppsFound>>, Error> {
        let index = self.index()?;
        let session = &self.repo()?.session;
        let Some(list) = apps::in_backup(session, &index, series, archive, cancel)? else {
            return Ok(None);
        };
        let here = self.homes.as_ref().map(|homes| apps::Computer {
            root: homes.root.clone(),
            data: homes.data.clone(),
        });
        let installed = here.as_ref().map(apps::Computer::installed);
        let missing = apps::missing(&list, &installed.unwrap_or_default());
        let apt = here.is_some_and(|c| c.has_apt());
        Ok(Some(Arc::new(AppsFound { list, missing, apt })))
    }

    /// Has the backups shown as folders, and answers where this one is.
    fn in_files(&self, archive: ArchiveId, folder: &BackupPath) -> Result<PathBuf, Error> {
        let repo = self.repo()?;
        let secret = repo.secrets.passphrase(&repo.location)?;
        // Installed next to this program.
        let program = std::env::current_exe()?.with_file_name("cosmic-ext-canopus-browse");
        let point = show_as_folders(
            &program,
            &repo.location,
            secret.as_ref(),
            self.series_before(&repo.location).as_ref(),
            // The window asked before it turned to the plain command.
            repo.session.uses_command(),
            &self.env,
        )?;
        backups_browse::folder_at(&point, &self.index()?, archive, folder)
    }

    /// Whether and why reading waits, and the numbers of the last reading.
    pub fn status(&self) -> Status {
        let held =
            |m: &Mutex<Option<Arc<Repo>>>| m.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let Some(repo) = held(&self.opening).or_else(|| held(&self.repo)) else {
            return Status::default();
        };
        repo.session.status()
    }

    /// When the program that makes the backups does so, as its own settings say.
    fn schedule(&self, source: &Source, location: &Location) -> Schedule {
        let Some(homes) = &self.homes else {
            return Schedule::Unknown;
        };
        let Ok(imported) = backups_import::read(source, homes) else {
            return Schedule::Unknown;
        };
        let theirs = imported
            .profiles
            .iter()
            .filter(|p| p.location.as_ref().is_some_and(|l| l.url == location.url))
            .map(|p| expected(&p.schedule, chrono::Local::now()));
        // The first profile with a schedule, when several back up to one place.
        let all: Vec<Schedule> = theirs.collect();
        let scheduled = all.iter().find(|s| **s != Schedule::Manual);
        scheduled.or(all.first()).copied().unwrap_or_default()
    }

    fn secrets(&self, auth: Auth) -> Arc<dyn PassphraseSource> {
        match auth {
            Auth::None => Arc::new(NoPassphrase),
            Auth::Typed(secret) => Arc::new(Fixed(secret)),
            Auth::Ours(set) => Arc::new(Keyring::new(set)),
            Auth::Vorta(source) => match &self.homes {
                Some(homes) => Arc::new(VortaKeyring::new(homes, Some(source))),
                None => Arc::new(NoPassphrase),
            },
        }
    }

    /// As the programs that this starts have it.
    pub(crate) fn variable(&self, name: &str) -> Option<std::ffi::OsString> {
        let set = self.env.iter().rev().find(|(n, _)| n == name);
        set.map(|(_, v)| v.clone())
            .or_else(|| std::env::var_os(name))
    }

    /// Carries out one effect. Answers, one or several, go to `emit`.
    pub fn run(&self, effect: Effect, emit: &mut dyn FnMut(Msg)) {
        // What a restore that was cut off left behind is dealt with before anything else.
        self.cleaned.get_or_init(|| {
            if let Some(runtime) = self.variable("XDG_RUNTIME_DIR") {
                clear_dead_folders(Path::new(&runtime));
            }
            self.restorer().clean_up()
        });
        match effect {
            Effect::Look => {
                emit(Msg::Setup(self.look()));
            }
            Effect::Connect {
                location,
                auth,
                check,
                slow,
            } => {
                let schedule = match &auth {
                    Auth::Vorta(source) => self.schedule(source, &location),
                    _ => Schedule::Unknown,
                };
                let secrets = self.secrets(auth);
                let mut session = Session::with_env(
                    self.dirs.clone(),
                    location.clone(),
                    secrets.clone(),
                    self.env.clone(),
                );
                if let Some((ours, (host, label))) = self.series_before(&location) {
                    session.continue_series(&ours, (&host, &label));
                }
                session.allow_ssh();
                session.expect(schedule);
                let repo = Arc::new(Repo {
                    location,
                    session,
                    secrets,
                });
                {
                    let mut open = self.open();
                    open.repos.retain(|r| r.strong_count() > 0);
                    open.repos.push(Arc::downgrade(&repo));
                    if let Some(within) = open.asleep {
                        repo.session.suspend(within);
                    }
                }
                self.sessions_changed();
                let allowed = if slow {
                    repo.session.use_command("the user asked for it")
                } else {
                    Ok(())
                };
                *self.opening.lock().unwrap_or_else(|e| e.into_inner()) =
                    check.is_some().then(|| repo.clone());
                let result = allowed.and_then(|()| match &check {
                    Some(cancel) => repo.session.check(cancel).map(|_| ()),
                    None => Ok(()),
                });
                *self.opening.lock().unwrap_or_else(|e| e.into_inner()) = None;
                let canceled = check.as_ref().is_some_and(Cancel::is_canceled);
                // Only what the user is waiting for offers help with a server.
                let result = result.map_err(|e| match check {
                    Some(_) if !canceled => server_problem(&repo.session, &repo.location.url, e),
                    _ => problem(e),
                });
                if result.is_ok() && !canceled {
                    *self.repo.lock().unwrap_or_else(|e| e.into_inner()) = Some(repo);
                } else {
                    drop(repo);
                    self.sessions_changed();
                }
                if canceled {
                    return;
                }
                emit(Msg::Connected { result });
            }
            Effect::Save(settings) => {
                if let Err(e) = settings.save(&self.dirs.data) {
                    cosmic_ext_log::error!(
                        "settings-save-failed",
                        "The settings could not be saved: {:?}",
                        e.kind()
                    );
                }
            }
            Effect::Library { ticket, series } => emit(Msg::Library {
                ticket,
                result: match self.library(series) {
                    Err(Error::NoIndex) => Ok(None),
                    other => other.map_err(problem),
                },
            }),
            Effect::Update { cancel } => {
                let result = self.repo().and_then(|repo| {
                    repo.session.update(None, &cancel, &mut |p| {
                        if !cancel.is_canceled() {
                            emit(Msg::Progress(p));
                            std::thread::sleep(self.step_delay);
                        }
                    })
                });
                // A reading that was replaced says nothing.
                if !cancel.is_canceled() {
                    match &result {
                        Ok(u) => {
                            let tally = self.repo().map(|r| r.session.status().tally);
                            cosmic_ext_log::debug!(
                                "reading-done",
                                "Reading done: read {} backups, {} failed{}",
                                u.indexed,
                                u.failed,
                                tally.map_or_else(
                                    |_| String::new(),
                                    |t| format!(", {}", numbers(&t))
                                )
                            );
                        }
                        Err(_) => cosmic_ext_log::debug!("reading-stopped", "Reading stopped"),
                    }
                    emit(Msg::Updated(result.map_err(|e| Some(problem(e)))));
                }
            }
            Effect::Folder {
                ticket,
                series,
                archive,
                folder,
                hidden,
                cancel,
            } => {
                let result = self.folder(series, archive, &folder, hidden);
                let folders: Vec<BackupPath> = result
                    .iter()
                    .flat_map(|v| &v.rows)
                    .filter(|r| r.entry.kind == Kind::Folder && r.difference == Difference::Same)
                    .map(|r| r.entry.path.clone())
                    .collect();
                if let Ok(view) = &result {
                    cosmic_ext_log::debug!(
                        "folder-read",
                        "Read a folder of {} entries",
                        view.rows.len()
                    );
                }
                emit(Msg::Folder {
                    ticket,
                    result: result.map(Box::new).map_err(problem),
                });
                // A folder that looks the same may hold changes further down.
                if let Ok(index) = self.index() {
                    for path in folders {
                        match index.compare_folder_deep(archive, &path, &self.live, &cancel) {
                            Ok(Difference::Same) | Err(_) => {}
                            Ok(difference) => emit(Msg::Deep {
                                ticket,
                                path,
                                difference,
                            }),
                        }
                    }
                }
            }
            Effect::Versions {
                ticket,
                series,
                path,
            } => {
                let result = self.index().and_then(|c| {
                    let life = c.life(series, &path)?;
                    let versions = c.versions(series, &path)?;
                    Ok(Box::new((life, versions, self.current(&path))))
                });
                emit(Msg::VersionsLoaded {
                    ticket,
                    result: result.map_err(problem),
                });
            }
            Effect::Compare {
                ticket,
                from,
                to,
                folder,
                set,
                cancel,
            } => {
                let result = self.compare(from, to, &folder, set.as_deref(), &cancel);
                // One that was left says nothing.
                if !cancel.is_canceled() {
                    emit(Msg::Compared {
                        ticket,
                        result: result.map(Box::new).map_err(problem),
                    });
                }
            }
            Effect::Preview {
                ticket,
                archive,
                path,
                size,
                cancel,
            } => {
                let content = self.preview(archive, &path, size, &cancel);
                if !cancel.is_canceled() {
                    emit(Msg::Preview { ticket, content });
                }
            }
            Effect::AppList {
                ticket,
                series,
                archive,
                cancel,
            } => {
                let result = self.app_list(series, archive, &cancel);
                if !cancel.is_canceled() {
                    emit(Msg::AppList {
                        ticket,
                        result: result.map_err(problem),
                    });
                }
            }
            Effect::Search { ticket, search } => {
                let result = self.index().and_then(|c| {
                    let results = c.search(&search)?;
                    let now = results
                        .found
                        .iter()
                        .map(|f| self.live.compare(&f.entry))
                        .collect();
                    Ok(Arc::new(SearchHits { results, now }))
                });
                emit(Msg::Found {
                    ticket,
                    result: result.map_err(problem),
                });
            }
            Effect::Plan {
                ticket,
                request,
                cancel,
            } => {
                let result = self
                    .index()
                    .and_then(|c| backups_restore::plan(&c, &self.live, &request, &cancel));
                if !cancel.is_canceled() {
                    emit(Msg::Restore(RestoreMsg::Planned {
                        ticket,
                        result: result.map(Arc::new).map_err(problem),
                    }));
                }
            }
            Effect::Bring {
                ticket,
                archive,
                home,
                to,
                label,
                cancel,
            } => {
                let started = std::time::Instant::now();
                let result = self.bring(archive, home.as_ref(), &to, label, &cancel);
                let items = result.as_ref().ok().and_then(|l| l.plan.as_ref());
                cosmic_ext_log::debug!(
                    "old-home",
                    "Old home looked at: {} to place, {} ms",
                    items.map_or(0, |p| p.items.len()),
                    started.elapsed().as_millis()
                );
                if !cancel.is_canceled() {
                    emit(Msg::Bring(BringMsg::Looked {
                        ticket,
                        result: result.map(Box::new).map_err(problem),
                    }));
                }
            }
            Effect::Restore { plan, cancel } => {
                let result = self.repo().and_then(|repo| {
                    self.restorer()
                        .run(&repo.session, &plan, &cancel, &mut |p| {
                            emit(Msg::Restore(RestoreMsg::Progress(p)));
                            std::thread::sleep(self.step_delay);
                        })
                });
                emit(Msg::Restore(RestoreMsg::Done(
                    result.map(Arc::new).map_err(problem),
                )));
            }
            Effect::Undo { edited_too } => {
                let restorer = self.restorer();
                let edited = match edited_too {
                    Some(_) => Ok(Vec::new()),
                    None => restorer
                        .last()
                        .map(|l| l.map(|l| l.edited).unwrap_or_default()),
                };
                emit(Msg::Restore(match edited {
                    Ok(edited) if !edited.is_empty() => RestoreMsg::Edited(edited),
                    Ok(_) => RestoreMsg::Undone(
                        restorer
                            .undo(edited_too.unwrap_or(false))
                            .map(Arc::new)
                            .map_err(problem),
                    ),
                    Err(e) => RestoreMsg::Undone(Err(problem(e))),
                }))
            }
            Effect::Backups(work) => self.work(work, emit),
            Effect::ShowInFiles { archive, folder } => {
                // The program that shows them mounts with it.
                let shown = if !on_path("fusermount3", &self.env) {
                    Err(NotShown::NoFuse)
                } else {
                    let shown = self.in_files(archive, &folder);
                    shown.map_err(|e| {
                        problem(e);
                        NotShown::Failed
                    })
                };
                emit(Msg::InFiles(shown));
            }
            Effect::ChooseFolder(_) | Effect::OpenFolder(_) | Effect::Toast(_) => {}
        }
    }

    /// What a backup holds for the home folder `to`, and the plan to bring all of it.
    fn bring(
        &self,
        archive: ArchiveId,
        home: Option<&BackupPath>,
        to: &BackupPath,
        label: String,
        cancel: &Cancel,
    ) -> Result<Looked, Error> {
        // Without a home folder there is nowhere a file could safely go.
        if to.is_root() {
            return Err(Error::Io(io::ErrorKind::NotFound.into()));
        }
        let to = self.live.path_of(to);
        let index = self.index()?;
        let homes = backups_restore::homes(&index, archive)?;
        let in_a_home = |p: &BackupPath| {
            let mut parts = p.parts();
            match parts.next() {
                Some(b"home") => true,
                Some(b"var") => parts.next().is_none_or(|p| p == b"home"),
                _ => false,
            }
        };
        let mut outside = Vec::new();
        for path in index.roots(archive)? {
            if !in_a_home(&path) {
                let size = index.entry(archive, &path)?.size;
                outside.push((path, size));
            }
        }
        let chosen = match home {
            Some(path) => homes.iter().position(|h| h.path == *path),
            None => (homes.len() == 1).then_some(0),
        };
        let plan = match chosen.and_then(|n| homes.get(n)) {
            Some(old) => {
                let entries = old.entries.iter().map(|(p, _)| p.clone());
                let request = Request {
                    archive,
                    paths: entries
                        .chain(outside.iter().map(|(p, _)| p.clone()))
                        .collect(),
                    target: Target::Moved(backups_restore::moved(&old.path, to.clone())),
                    label,
                };
                let mut plan = backups_restore::plan(&index, &self.live, &request, cancel)?;
                plan.choose_all(Choice::Replace);
                Some(plan)
            }
            None => None,
        };
        let free = backups_restore::free_space(&to)?;
        Ok(Looked::new(homes, chosen, outside, plan, free))
    }

    fn look(&self) -> SetupMsg {
        let mut found = Vec::new();
        if let Some(homes) = &self.homes {
            for source in backups_import::find(homes) {
                match backups_import::read(&source, homes) {
                    Ok(imported) => {
                        found.extend(imported.profiles.into_iter().map(|p| FoundProfile {
                            source: source.clone(),
                            profile: Some(Box::new(p)),
                            problem: None,
                        }))
                    }
                    Err(e) => found.push(FoundProfile {
                        source: source.clone(),
                        profile: None,
                        problem: Some(e.to_string()),
                    }),
                }
            }
        }
        SetupMsg::Looked { found }
    }

    fn library(&self, label: Option<String>) -> Result<Option<Library>, Error> {
        let index = self.index()?;
        let series = index.series()?;
        let Some(current) = series
            .iter()
            .find(|s| Some(&s.label) == label.as_ref())
            .or(series.first())
            .map(|s| s.id)
        else {
            return Ok(None);
        };
        Ok(Some(Library {
            archives: index.archives(current)?,
            series,
            current,
        }))
    }

    fn folder(
        &self,
        series: SeriesId,
        archive: ArchiveId,
        folder: &BackupPath,
        hidden: bool,
    ) -> Result<FolderView, Error> {
        let index = self.index()?;
        let (rows, missing) = self.rows(&index, archive, folder, hidden)?;
        Ok(FolderView {
            rows,
            missing,
            marks: index.marks(series, folder)?,
            earlier: index.step(archive, folder, Direction::Earlier)?,
            later: index.step(archive, folder, Direction::Later)?,
        })
    }

    fn compare(
        &self,
        from: ArchiveId,
        to: To,
        folder: &BackupPath,
        set: Option<&Set>,
        cancel: &Cancel,
    ) -> Result<Between, Error> {
        let index = self.index()?;
        let began = std::time::Instant::now();
        let result = match (to, set, &self.folders) {
            (To::Backup(to), ..) => index.between(from, to, folder)?,
            (To::Now, Some(set), Some(folders)) => {
                let Some(mut since) = index.since(from, folder, &self.live, cancel)? else {
                    return Ok(Between::NotRead);
                };
                let mut failed = None;
                backups_plan::files_below(
                    &set.skip,
                    &folders.homes.home,
                    &set.roots,
                    &Mounts::read(),
                    &self.live.path_of(folder),
                    cancel,
                    &mut |file, size| {
                        if let Some(path) = self.live.backup_path(file)
                            && let Err(e) = since.found(path, size)
                        {
                            failed = Some(e);
                        }
                    },
                );
                match failed {
                    Some(e) => return Err(e),
                    None if cancel.is_canceled() => return Err(Error::Canceled),
                    None => Between::Changed(since.finish()?),
                }
            }
            // Without rules for what a backup takes, the disk cannot be compared.
            (To::Now, ..) => Between::OtherSeries,
        };
        cosmic_ext_log::debug!("compared", "Compared in {} ms", began.elapsed().as_millis());
        Ok(result)
    }

    /// The rows of a folder, and whether the backup lacks it.
    fn rows(
        &self,
        index: &Index,
        archive: ArchiveId,
        folder: &BackupPath,
        hidden: bool,
    ) -> Result<(Vec<Row>, bool), Error> {
        let (compared, missing) = match index.compare_now(archive, folder, &self.live) {
            Ok(rows) => (rows, false),
            Err(Error::NoSuchPath) => (Vec::new(), true),
            Err(e) => return Err(e),
        };
        let rows = compared
            .into_iter()
            .filter(|(entry, _)| hidden || !entry.name().starts_with(b"."))
            .map(|(entry, difference)| Row { entry, difference })
            .collect();
        Ok((rows, missing))
    }

    /// A folder as it was, for a picture of it. Reads the index and the folder on the disk, never the repository.
    pub(crate) fn glance(
        &self,
        archive: ArchiveId,
        folder: &BackupPath,
        hidden: bool,
    ) -> Result<(Vec<Row>, bool), Error> {
        self.rows(&self.index()?, archive, folder, hidden)
    }

    fn current(&self, path: &BackupPath) -> Option<Current> {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::symlink_metadata(self.live.path_of(path)).ok()?;
        Some(Current {
            size: m.len(),
            mtime: backups_core::Time(m.mtime() * 1_000_000_000 + m.mtime_nsec()),
        })
    }

    fn preview(
        &self,
        archive: ArchiveId,
        path: &BackupPath,
        size: u64,
        cancel: &Cancel,
    ) -> Content {
        let name = String::from_utf8_lossy(path.name()).to_lowercase();
        let extension = name.rsplit_once('.').map_or("", |(_, e)| e);
        let picture = matches!(extension, "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp");
        let drawing = extension == "svg";
        let other = !picture && !drawing && size <= THUMBNAIL_LIMIT;
        let thumbnailers = other.then(|| thumbnail::for_extension(extension)).flatten();
        let limit = match (picture, drawing) {
            _ if thumbnailers.is_some() => Some(THUMBNAIL_LIMIT),
            (true, _) => Some(PICTURE_LIMIT),
            (_, true) => Some(DRAWING_LIMIT),
            _ => None,
        };
        if let Some(limit) = limit
            && size > limit
        {
            return Content::TooBig(size);
        }
        let mut out = Capped {
            bytes: Vec::new(),
            limit: limit.unwrap_or(TEXT_LIMIT),
        };
        let limit = out.limit;
        let read = self.repo().and_then(|repo| {
            repo.session
                .read_file(archive, path, Some(limit), &mut out, cancel)
        });
        if let Err(e) = read {
            return Content::Failed(problem(e));
        }
        let made = thumbnailers
            .filter(|_| !out.bytes.is_empty())
            .and_then(|t| t.picture(&out.bytes, extension, cancel));
        if let Some(png) = made {
            return Content::Picture(png.into());
        }
        // Without a picture of it, the beginning may do as text.
        if !picture && !drawing {
            out.bytes.truncate(TEXT_LIMIT as usize);
        }
        if out.bytes.is_empty() {
            Content::Empty
        } else if picture {
            Content::Picture(out.bytes.into())
        } else if drawing {
            Content::Drawing(out.bytes.into())
        } else {
            text(&out.bytes, size > out.bytes.len() as u64)
        }
    }
}

/// Vorta's schedule as the times reading has to keep clear of. A daily time is one of today's.
pub fn expected(theirs: &backups_import::Schedule, now: DateTime<Local>) -> Schedule {
    use backups_import::{Schedule as Theirs, Unit};
    match theirs {
        Theirs::Off => Schedule::Manual,
        Theirs::Every { count, unit } => {
            let unit = match unit {
                Unit::Minutes => 60,
                Unit::Hours => 3600,
                Unit::Days => 24 * 3600,
                Unit::Weeks => 7 * 24 * 3600,
            };
            Schedule::Every {
                seconds: i64::from(*count) * unit,
            }
        }
        Theirs::DailyAt { hour, minute } => now
            .date_naive()
            .and_hms_opt((*hour).into(), (*minute).into(), 0)
            .and_then(|at| at.and_local_timezone(Local).earliest())
            .map_or(Schedule::Unknown, |at| Schedule::Daily {
                at: at.timestamp(),
            }),
        Theirs::Unknown(_) => Schedule::Unknown,
    }
}

/// Takes at most `limit` bytes, whatever is written to it.
struct Capped {
    bytes: Vec<u8>,
    limit: u64,
}

impl Write for Capped {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let room = (self.limit as usize).saturating_sub(self.bytes.len());
        self.bytes.extend_from_slice(&data[..data.len().min(room)]);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The bytes as text, if they are text. `cut`: there is more of the file.
pub fn text(bytes: &[u8], cut: bool) -> Content {
    if bytes.contains(&0) {
        return Content::None;
    }
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text,
        // A character cut in two at the end.
        Err(e) if cut && e.error_len().is_none() => {
            std::str::from_utf8(&bytes[..e.valid_up_to()]).unwrap_or_default()
        }
        Err(_) => return Content::None,
    };
    let end = text.match_indices('\n').nth(TEXT_LINES - 1).map(|(n, _)| n);
    Content::Text {
        cut: cut || end.is_some_and(|n| n + 1 < text.len()),
        text: text[..end.unwrap_or(text.len())].into(),
    }
}
