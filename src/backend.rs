//! Carries out the work for the backups this computer makes: its settings and status, the keyring, the timer and the
//! panel. Nothing here writes to a repository.

use std::fs;
use std::io::{self, Write as _};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use backups_core::{
    ArchiveInfo, ArchiveState, Cancel, Error, Fixed, Index, Location, NoPassphrase,
    PassphraseSource, Secret, Session, SignIn, Time,
};
use backups_import::{KeyringProblem, Profile, Program, Source, VortaKeyring, rivals, running};
use backups_plan::{
    Keyring, Maker, Mounts, Place, Schedule, Set, SetId, Settings, State, Step, Unread, counting,
    folders_before, host, is_ours, machine, new_key, read_status, recovery_note, set_of,
    their_schedules,
};

use crate::engine::{Engine, problem, server_problem};
use crate::files_menu::FilesMenu;
use crate::fl;
use crate::model::{
    BackupsMsg, Candidate, DiskFound, Msg, NewMsg, SetupMsg, Sizes, Unwanted, Work,
};
use crate::words::{self, Problem};
use crate::{panel, places, units};
use backups_plan::gvfs::Gvfs;

/// Writes `text` to `file`, for the user only, and reads it back.
fn write_checked(file: &Path, text: &[u8]) -> io::Result<()> {
    let mut out = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(file)?;
    out.write_all(text)?;
    out.sync_all()?;
    if fs::read(file)? == text {
        Ok(())
    } else {
        Err(io::Error::other("the file reads back differently"))
    }
}

/// A recovery key is for when this computer is lost: not in what is backed up, nor on the disk that holds the home
/// folder.
pub fn outside_this_computer(file: &Path, roots: &[PathBuf], home: &Path) -> bool {
    let Some(folder) = file.parent() else {
        return false;
    };
    let Ok(folder) = fs::canonicalize(folder) else {
        return false;
    };
    if roots.iter().any(|r| folder.starts_with(r)) {
        return false;
    }
    let device = |p: &Path| fs::metadata(p).map(|m| m.dev()).ok();
    device(&folder).is_some_and(|d| Some(d) != device(home))
}

/// Whether `file` is on the disk that `path` is on, or will be made on.
fn same_disk_as(file: &Path, path: &Path) -> bool {
    let device = |p: &Path| {
        p.ancestors()
            .find_map(|a| fs::metadata(a).ok())
            .map(|m| m.dev())
    };
    device(file).is_some_and(|d| Some(d) == device(path))
}

/// Free space for the user below `path`.
fn free(path: &Path) -> u64 {
    let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return 0;
    };
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::zeroed();
    // SAFETY: the path ends in a nul byte, and statvfs fills the struct when it returns 0.
    unsafe {
        if libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) != 0 {
            return 0;
        }
        let stat = stat.assume_init();
        stat.f_bavail * stat.f_frsize
    }
}

fn writable(folder: &Path) -> bool {
    let Ok(path) = std::ffi::CString::new(folder.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: the path ends in a nul byte.
    unsafe { libc::access(path.as_ptr(), libc::W_OK) == 0 }
}

/// Whether the file system mounted on `point` is one of a second drive inside the computer that backups can go to:
/// not one the system runs from, and one the user can write to.
fn second_disk(
    point: &Path,
    uuid: &str,
    system: &[String],
    writable: impl FnOnce() -> bool,
) -> bool {
    const SYSTEM: [&str; 6] = ["/boot", "/recovery", "/snap", "/var", "/usr", "/nix"];
    !SYSTEM.iter().any(|s| point.starts_with(s)) && !system.iter().any(|s| s == uuid) && writable()
}

/// The disks that are plugged in or built in beside the system's. `BACKUPS_DISKS`, `label=folder` pairs separated by `:`, stands in for them in tests and
/// screenshots.
fn disks() -> Vec<DiskFound> {
    if let Ok(made_up) = std::env::var("BACKUPS_DISKS") {
        return made_up
            .split(':')
            .filter_map(|pair| pair.split_once('='))
            // A folder that is not there yet is a disk that is not plugged in.
            .filter(|(_, folder)| Path::new(folder).exists())
            .map(|(label, folder)| DiskFound {
                uuid: label.to_owned(),
                label: label.to_owned(),
                mount: folder.into(),
                root: "/".into(),
                free: free(Path::new(folder)),
            })
            .collect();
    }
    let labels: Vec<(PathBuf, String)> = fs::read_dir("/dev/disk/by-label")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let device = fs::canonicalize(e.path()).ok()?;
            let name = e.file_name().to_string_lossy().replace("\\x20", " ");
            Some((device, name))
        })
        .collect();
    let mounts = Mounts::read();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    // The file systems of the computer itself: a backup there is lost with what it is a backup of.
    let system: Vec<String> = [Some(PathBuf::from("/")), home]
        .into_iter()
        .flatten()
        .filter_map(|p| mounts.of(&p)?.uuid.clone())
        .collect();
    let mut found: Vec<DiskFound> = Vec::new();
    for mount in &mounts.list {
        let Some(uuid) = &mount.uuid else { continue };
        let Ok(device) = fs::canonicalize(&mount.source) else {
            continue;
        };
        let Some(name) = device.file_name() else {
            continue;
        };
        let on_usb = fs::canonicalize(Path::new("/sys/class/block").join(name)).is_ok_and(|p| {
            p.components()
                .any(|c| c.as_os_str().as_bytes().starts_with(b"usb"))
        });
        let second = name.as_bytes().starts_with(b"loop")
            || !second_disk(&mount.point, uuid, &system, || writable(&mount.point));
        if (!on_usb && second) || found.iter().any(|d| d.uuid == *uuid) {
            continue;
        }
        let label = labels
            .iter()
            .find(|(d, _)| *d == device)
            .map(|(_, l)| l.clone())
            .or_else(|| {
                let point = mount.point.file_name()?;
                Some(point.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| fl!("usb-disk"));
        found.push(DiskFound {
            uuid: uuid.clone(),
            label,
            mount: mount.point.clone(),
            root: mount.root.clone(),
            free: free(&mount.point),
        });
    }
    found
}

/// Those of the folders of a backup that are on this computer. Another computer's home folder stands for this one's.
fn on_this_computer(there: impl Iterator<Item = PathBuf>, home: &Path) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for folder in there {
        let root = match folder.is_dir() {
            true => folder,
            false if folder.parent() == home.parent() => home.to_path_buf(),
            false => continue,
        };
        if !roots.contains(&root) {
            roots.push(root);
        }
    }
    roots
}

/// What people call the place, for the keyring's list.
fn place_name(set: &Set) -> String {
    match &set.place.disk {
        Some(disk) => disk.label.clone(),
        None => set.place.location.url.clone(),
    }
}

/// The key or password alone, for the clipboard.
fn clip(secret: Secret, emit: &mut dyn FnMut(Msg)) {
    emit(Msg::Backups(BackupsMsg::Clip(secret)));
}

/// Where the repository of `set` is now; the address as saved while its disk is away.
fn location(set: &Set) -> Location {
    set.place
        .find(&Mounts::read())
        .unwrap_or_else(|| set.place.location.clone())
}

fn keyring_problem(problem: KeyringProblem) -> Problem {
    let (title, text) = match problem {
        KeyringProblem::NoService => (fl!("needs-keyring"), fl!("needs-keyring-text")),
        _ => (fl!("keyring-locked"), fl!("keyring-locked-text")),
    };
    Problem::new(title, text)
}

fn series_before(settings: &Settings, location: &Location) -> Option<(String, (String, String))> {
    let set = settings
        .sets
        .iter()
        .find(|s| &s.place.location == location)?;
    Some((backups_plan::our_start(set), set.continues.clone()?))
}

fn failed(title: String) -> Msg {
    Msg::Backups(BackupsMsg::Failed(title))
}

impl Engine {
    fn session(&self, location: &Location, secrets: Arc<dyn PassphraseSource>) -> Session {
        let session = Session::with_env(
            self.dirs.clone(),
            location.clone(),
            secrets,
            self.env.clone(),
        );
        session.allow_ssh();
        session
    }

    /// How our archives in `location` start, and the series they go on, where another program left one there.
    pub(crate) fn series_before(&self, location: &Location) -> Option<(String, (String, String))> {
        let settings = Settings::load(&self.folders.as_ref()?.settings()).ok()??;
        series_before(&settings, location)
    }

    fn server(&self, url: &str) -> Session {
        self.session(&Location::new(url), Arc::new(NoPassphrase))
    }

    pub(crate) fn work(&self, work: Work, emit: &mut dyn FnMut(Msg)) {
        match work {
            Work::Disks => emit(Msg::Setup(SetupMsg::Disks(disks()))),
            Work::PanelState => {
                emit(Msg::Backups(BackupsMsg::Panel(self.panel_shown())));
                emit(self.files_menu_state());
            }
            Work::FilesMenu(on) => {
                if let Err(e) = self.files_menu_show(on) {
                    cosmic_ext_log::error!(
                        "files-menu-failed",
                        "The menu of Files was not changed: {:?}",
                        e.kind()
                    );
                    emit(failed(fl!("files-menu-failed")));
                }
                emit(self.files_menu_state());
            }
            Work::Panel(on) => {
                if let Err(e) = self.panel_show(on) {
                    cosmic_ext_log::error!(
                        "panel-change-failed",
                        "The panel was not changed: {:?}",
                        e.kind()
                    );
                    emit(failed(fl!("panel-failed")));
                }
                emit(Msg::Backups(BackupsMsg::Panel(self.panel_shown())));
            }
            Work::Poll { theirs, place } => self.poll(theirs, place.as_deref(), emit),
            Work::Save(set) => {
                if self.save_set(&set).is_err() {
                    cosmic_ext_log::error!(
                        "settings-save-failed",
                        "The settings could not be saved"
                    );
                    emit(failed(fl!("not-saved")));
                }
            }
            Work::Unwanted { set, change } => {
                if self.save_unwanted(&set, &change).is_err() {
                    cosmic_ext_log::error!(
                        "settings-save-failed",
                        "The settings could not be saved"
                    );
                    emit(failed(fl!("not-saved")));
                    return;
                }
                match change {
                    Unwanted::Delete(_) => {
                        if units::start().is_err() {
                            // The runner hears of it at its next tick all the same.
                            cosmic_ext_log::warning!(
                                "runner-not-started",
                                "The backup service did not start"
                            );
                        }
                    }
                    // Saved first, then looked: the runner says what it does and then reads the settings.
                    Unwanted::Keep(_) if self.is_removing() => emit(failed(fl!("delete-begun"))),
                    Unwanted::Keep(_) | Unwanted::Done(_) => {}
                }
            }
            Work::Ours(set) => {
                if let Some(ours) = self.ours(&set) {
                    emit(Msg::Backups(BackupsMsg::Ours(ours)));
                }
            }
            Work::RunNow => {
                if self.run_now().is_err() {
                    emit(failed(fl!("not-started")));
                }
            }
            Work::Loss {
                location,
                archive,
                going,
            } => {
                let index = Index::open(&self.dirs, &location);
                let loss = index
                    .and_then(|i| i.only_here(archive, &going))
                    .ok()
                    .flatten();
                emit(Msg::Backups(BackupsMsg::DeleteLoss { archive, loss }));
            }
            Work::Answer(set) => {
                if self.save_set(&set).is_err() {
                    cosmic_ext_log::error!(
                        "settings-save-failed",
                        "The settings could not be saved"
                    );
                    emit(failed(fl!("not-saved")));
                } else if units::start().is_err() {
                    // The runner hears of it at its next tick all the same.
                    cosmic_ext_log::warning!(
                        "runner-not-started",
                        "The backup service did not start"
                    );
                }
            }
            Work::SaveAndRun(set) => {
                // In one step: the runner must not read the settings before they are saved.
                if self.save_set(&set).is_err() {
                    cosmic_ext_log::error!(
                        "settings-save-failed",
                        "The settings could not be saved"
                    );
                    emit(failed(fl!("not-saved")));
                } else if self.run_now().is_err() {
                    emit(failed(fl!("not-started")));
                }
            }
            Work::Tick => {
                if units::start().is_err() {
                    emit(failed(fl!("not-started")));
                }
            }
            Work::Stop => {
                let stopped = match &self.folders {
                    Some(folders) => units::stop_run(&folders.state.0),
                    None => Err(String::new()),
                };
                if stopped.is_err() {
                    emit(failed(fl!("not-stopped")));
                }
            }
            Work::Timer(on) => {
                if units::timer(on).is_err() {
                    emit(failed(fl!("not-turned-on")));
                }
            }
            Work::Probe { candidate, cancel } => {
                let found = self.looked(&candidate, &cancel);
                if !cancel.is_canceled() {
                    emit(Msg::Setup(found));
                }
            }
            Work::Mend { agreed } => {
                let runtime = self.variable("XDG_RUNTIME_DIR").map(PathBuf::from);
                let mended = runtime.map_or(Gvfs::Fine, |runtime| {
                    backups_plan::gvfs::mend(&backups_plan::gvfs::Live, &runtime, agreed)
                });
                emit(Msg::Setup(SetupMsg::Mended(mended)));
            }
            Work::Install {
                location,
                folder,
                password,
                ticket,
                cancel,
            } => {
                let session = self.session(&location, Arc::new(NoPassphrase));
                let result = session
                    .install_key(&password, &folder, &cancel)
                    .map_err(|e| {
                        cosmic_ext_log::error!(
                            "server-setup-failed",
                            "This computer was not set up on the server"
                        );
                        words::key_error(&e)
                    });
                emit(Msg::Setup(SetupMsg::SignedIn { ticket, result }));
            }
            Work::ReadProfile { source, candidate } => {
                let profile = self.profile(&source, &candidate.place.location);
                emit(Msg::New(NewMsg::Profile {
                    source,
                    candidate,
                    profile,
                }));
            }
            Work::Prepare {
                candidate,
                from,
                continues,
                new_place,
            } => emit(Msg::New(
                self.prepare(candidate, from, continues, new_place),
            )),
            Work::Measure(set) => self.measure(&set, emit),
            Work::Start {
                set,
                key,
                typed,
                vorta,
                panel,
            } => {
                let result = self.begin(&set, key, typed, vorta, panel);
                emit(Msg::New(NewMsg::Started(result)));
            }
            Work::Note { set, file, bare } => {
                let secret = Keyring::new(set.id.clone())
                    .passphrase(&set.place.location)
                    .ok()
                    .flatten();
                match secret {
                    Some(secret) if bare => clip(secret, emit),
                    Some(secret) => self.note(&set, &secret, file, emit),
                    None => emit(failed(fl!("keyring-locked"))),
                }
            }
            Work::NewNote { set, secret, file } => self.note(&set, &secret, Some(file), emit),
            Work::CopyNewNote { set, secret, bare } => match bare {
                true => clip(secret, emit),
                false => self.note(&set, &secret, None, emit),
            },
            Work::TheirNote { set, source, typed } => {
                self.their_note(&set, source, typed, emit);
            }
            Work::Unlock(set) => {
                let opened = Keyring::new(set.id.clone()).passphrase(&set.place.location);
                if opened.is_ok() && self.run_now().is_err() {
                    emit(failed(fl!("not-started")));
                }
            }
            Work::SavePassphrase { set, secret } => {
                // A passphrase that does not open the backups is not saved.
                let session = self.session(&location(&set), Arc::new(Fixed(secret.clone())));
                match session.check(&Cancel::new()) {
                    Err(Error::PassphraseWrong) => emit(failed(fl!("passphrase-wrong"))),
                    Err(e) => emit(failed(problem(e).title)),
                    Ok(_) => {
                        let saved = Keyring::new(set.id.clone()).save(&place_name(&set), &secret);
                        match saved {
                            Err(p) => emit(failed(keyring_problem(p).title)),
                            Ok(()) => {
                                if self.run_now().is_err() {
                                    emit(failed(fl!("not-started")));
                                }
                            }
                        }
                    }
                }
            }
            Work::Trust { url, key } => {
                let trusted = self.server(&url).trust(&key).map_err(|e| {
                    cosmic_ext_log::error!(
                        "server-key-save-failed",
                        "The server's key was not kept: {:?}",
                        e.kind()
                    );
                    Problem::new(fl!("server-key-not-saved"), String::new())
                });
                emit(Msg::Setup(SetupMsg::Trusted(trusted)));
            }
            Work::PublicKey { url } => match self.server(&url).public_key() {
                Ok(key) => emit(Msg::Setup(SetupMsg::PublicKey(key))),
                Err(e) => {
                    cosmic_ext_log::error!("public-key-failed", "No public key: {:?}", e.kind());
                    emit(failed(fl!("no-public-key")));
                }
            },
            Work::ChooseKeyFile
            | Work::ChooseRoot
            | Work::OpenVorta
            | Work::OpenProgram(..)
            | Work::OpenDisks(_)
            | Work::CopyText(_)
            | Work::Copy(_)
            | Work::OpenFiles => {}
        }
    }

    fn panel_shown(&self) -> Option<bool> {
        self.panel.then(panel::shown).flatten()
    }

    fn panel_show(&self, on: bool) -> io::Result<()> {
        if self.panel {
            panel::show(on)
        } else {
            Err(io::Error::other("there is no panel here"))
        }
    }

    fn files_menu_state(&self) -> Msg {
        let state = self.files_menu.as_ref().map(FilesMenu::state);
        Msg::Backups(BackupsMsg::FilesMenu(state))
    }

    fn files_menu_show(&self, on: bool) -> io::Result<()> {
        match &self.files_menu {
            Some(menu) => menu.set(on, &fl!("past-versions")),
            None => Err(io::Error::other("there is no menu of Files here")),
        }
    }

    /// Sizes of the set's folders, one after the other so that each has its own. A newer call ends the one under way.
    fn measure(&self, set: &Set, emit: &mut dyn FnMut(Msg)) {
        let Some(folders) = &self.folders else {
            return;
        };
        let cancel = Cancel::new();
        let older = self
            .measuring
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .replace(cancel.clone());
        if let Some(older) = older {
            older.cancel();
        }
        let mounts = Mounts::read();
        let mut total = Sizes::default();
        for root in &set.roots {
            let found = backups_plan::measure(
                &set.skip,
                &folders.homes.home,
                std::slice::from_ref(root),
                &mounts,
                &cancel,
                &mut |found| {
                    let mut so_far = total.clone();
                    so_far.add(root, found);
                    emit(Msg::Backups(BackupsMsg::Sizes(so_far)));
                },
            );
            if cancel.is_canceled() {
                return;
            }
            total.add(root, &found);
        }
        total.done = true;
        let place = set.place.find(&mounts).and_then(|l| {
            // The repository's folder is made only at the start.
            let folder = l.local_path()?.ancestors().find(|p| p.exists())?;
            Some(free(folder))
        });
        total.free = place.filter(|free| *free > 0);
        emit(Msg::Backups(BackupsMsg::Sizes(total)));
    }

    fn poll(
        &self,
        theirs: Option<(Source, Location)>,
        place: Option<&Place>,
        emit: &mut dyn FnMut(Msg),
    ) {
        let Some(folders) = &self.folders else {
            return;
        };
        let status = read_status(&folders.state);
        let vorta = theirs.is_some();
        let schedules = theirs
            .as_ref()
            .and_then(|(source, location)| their_schedules(source, location, &folders.homes).ok());
        let theirs_on = schedules.as_ref().map(|s| !s.is_empty());
        // Profiles that disagree have no schedule that can be told as one.
        let theirs_every = schedules.and_then(|mut s| {
            s.dedup();
            (s.len() == 1).then(|| s.remove(0))
        });
        let theirs_last = theirs.and_then(|(source, location)| {
            let last = backups_import::last_backup(&source, &location, &folders.homes);
            last.ok().flatten().map(Time::from_secs)
        });
        emit(Msg::Backups(BackupsMsg::Others {
            rivals: rivals(&folders.homes),
            vorta_stopped: vorta && !running(Program::Vorta, &folders.homes),
            disk_tool: folders.homes.root.join("usr/bin/gnome-disks").exists(),
        }));
        let free = place
            .and_then(|p| p.find(&Mounts::read())?.local_path().map(free))
            .filter(|free| *free > 0);
        let unread = if status.last_good.as_ref().is_some_and(|g| g.unread > 0) {
            Unread::load(&folders.state)
                .unwrap_or_default()
                .paths
                .iter()
                .map(|path| path.display())
                .collect()
        } else {
            Vec::new()
        };
        emit(Msg::Backups(BackupsMsg::Status {
            status: Box::new(status),
            theirs_on,
            theirs_last,
            theirs_every,
            free,
            unread,
        }));
    }

    fn is_removing(&self) -> bool {
        let status = self.folders.as_ref().map(|f| read_status(&f.state));
        status.is_some_and(|s| {
            let step = Step::Removing;
            matches!(s.state, State::Running { step: now, .. } if now == step)
        })
    }

    fn save_unwanted(&self, id: &SetId, change: &Unwanted) -> Result<(), String> {
        let folders = self.folders.as_ref().ok_or("no home folder")?;
        let file = folders.settings();
        let settings = Settings::load(&file).map_err(|e| e.to_string())?;
        let mut settings = settings.ok_or("no settings")?;
        let set = settings.sets.iter_mut().find(|s| s.id == *id);
        let unwanted = &mut set.ok_or("no such set")?.unwanted;
        match change {
            Unwanted::Delete(a) if unwanted.contains(a) => {}
            Unwanted::Delete(a) => unwanted.push(*a),
            Unwanted::Keep(a) => unwanted.retain(|id| id != a),
            Unwanted::Done(done) => unwanted.retain(|id| !done.contains(id)),
        }
        settings.save(&file).map_err(|e| e.kind().to_string())
    }

    /// Puts `set` into `backups.json`, leaving other sets as they are, and what is to be deleted: that is
    /// `save_unwanted`'s. A file that cannot be read is not written over.
    fn save_set(&self, set: &Set) -> Result<(), String> {
        let folders = self.folders.as_ref().ok_or("no home folder")?;
        let file = folders.settings();
        let mut settings = Settings::load(&file)
            .map_err(|e| e.to_string())?
            .unwrap_or(Settings {
                version: backups_plan::VERSION,
                sets: Vec::new(),
            });
        match settings.sets.iter_mut().find(|s| s.id == set.id) {
            Some(old) => {
                let unwanted = std::mem::take(&mut old.unwanted);
                *old = Set {
                    unwanted,
                    ..set.clone()
                };
            }
            // The window has one set.
            None => settings.sets = vec![set.clone()],
        }
        settings.save(&file).map_err(|e| e.kind().to_string())
    }

    fn ours(&self, set: &Set) -> Option<Vec<ArchiveInfo>> {
        let index = Index::open(&self.dirs, &set.place.location).ok()?;
        let mut ours = Vec::new();
        for series in index.series().ok()? {
            for archive in index.archives(series.id).ok()? {
                let info = ArchiveInfo {
                    id: archive.id,
                    name: archive.name,
                    host: archive.host,
                    user: archive.user,
                    time: archive.time,
                    end: None,
                };
                if is_ours(set, &info) {
                    ours.push(info);
                }
            }
        }
        ours.sort_by_key(|a| std::cmp::Reverse(a.time));
        Some(counting(set, ours))
    }

    fn run_now(&self) -> Result<(), ()> {
        let folders = self.folders.as_ref().ok_or(())?;
        units::run_now(&folders.state.0).map_err(|_| {
            cosmic_ext_log::warning!("runner-not-started", "The backup service did not start");
        })
    }

    /// Whether backups are at the place. A folder that is missing or empty holds none.
    fn probe(&self, candidate: &Candidate, cancel: &Cancel) -> Result<bool, Problem> {
        let location = &candidate.place.location;
        if let Some(folder) = location.local_path() {
            let empty = match fs::read_dir(folder) {
                Err(e) => e.kind() == io::ErrorKind::NotFound,
                Ok(mut entries) => entries.next().is_none(),
            };
            if empty {
                return Ok(false);
            }
        }
        let session = self.session(location, Arc::new(NoPassphrase));
        match session.check(cancel) {
            Ok(_) | Err(Error::PassphraseNeeded) => Ok(true),
            Err(Error::NotThere) => Ok(false),
            Err(e) => Err(server_problem(&session, &location.url, e)),
        }
    }

    /// What the look at a picked place comes to.
    fn looked(&self, candidate: &Candidate, cancel: &Cancel) -> SetupMsg {
        let result = self.probe(candidate, cancel);
        let location = &candidate.place.location;
        let boxed = || Box::new(candidate.clone());
        // Nothing where this computer's backups go: another computer's may be there.
        if result == Ok(false)
            && let Some(folder) = location.local_path().and_then(Path::parent)
        {
            // The picked folder is backups itself: nothing goes inside them.
            if places::is_repository(folder) {
                return SetupMsg::Probed {
                    candidate: Box::new(candidate.at_folder(folder)),
                    result: Ok(true),
                };
            }
            if let Some(there) = places::backups_in(folder).into_iter().next() {
                return SetupMsg::Others {
                    candidate: boxed(),
                    there,
                };
            }
        }
        if let Ok(there) = result
            && location.is_remote()
            && location.ssh_key.is_none()
            && matches!(
                self.session(location, Arc::new(NoPassphrase)).sign_in(),
                Ok(SignIn::NeedsAgent)
            )
        {
            return SetupMsg::NeedsAgent {
                candidate: boxed(),
                there,
            };
        }
        SetupMsg::Probed {
            candidate: boxed(),
            result,
        }
    }

    fn profile(&self, source: &Source, location: &Location) -> Option<Box<Profile>> {
        let homes = self.homes.as_ref()?;
        let imported = backups_import::read(source, homes).ok()?;
        imported
            .profiles
            .into_iter()
            .find(|p| p.location.as_ref().is_some_and(|l| l.url == location.url))
            .map(Box::new)
    }

    fn prepare(
        &self,
        candidate: Candidate,
        from: Option<(Source, Box<Profile>)>,
        continues: Option<(String, String)>,
        new_place: bool,
    ) -> NewMsg {
        let home = self
            .folders
            .as_ref()
            .map(|f| f.homes.home.clone())
            .unwrap_or_default();
        let mut set = Set::new(
            candidate.place,
            vec![home.clone()],
            machine().unwrap_or_default(),
            host(),
        );
        set.continues = continues;
        set.made = !new_place;
        if set.place.disk.is_none() {
            let folder = set.place.location.local_path();
            set.place.on = folder.and_then(|folder| Mounts::read().on(folder));
        }
        let mut stays = Vec::new();
        let mut vorta = None;
        if let Some((source, profile)) = from {
            stays = crate::model::take_profile(&mut set, &profile);
            vorta = Some(source);
        }
        let (mut ask, mut found) = (false, None);
        if !new_place {
            match &vorta {
                // Vorta's own passphrase is read when backups are started.
                Some(source) => ask = !self.vorta_knows(source, &set.place.location),
                None => {
                    let (unencrypted, key) = self.key_there(&set.place.location);
                    set.unencrypted = unencrypted;
                    ask = !unencrypted && key.is_none();
                    found = key;
                    set.roots = self.roots_before(&set.place.location, &home);
                }
            }
        }
        NewMsg::Prepared {
            ask,
            found,
            key: new_place.then(new_key),
            set: Box::new(set),
            same_disk: candidate.same_disk,
            panel: self.panel_shown().is_some(),
            vorta,
            stays,
        }
    }

    fn vorta_knows(&self, source: &Source, location: &Location) -> bool {
        self.homes.as_ref().is_some_and(|homes| {
            let keyring = VortaKeyring::new(homes, Some(source.clone()));
            keyring.passphrase(location).is_ok_and(|p| p.is_some())
        })
    }

    fn opens(&self, location: &Location, secrets: Arc<dyn PassphraseSource>) -> bool {
        self.session(location, secrets)
            .check(&Cancel::new())
            .is_ok()
    }

    /// Whether the backups at `location` need no key, and else the one in the keyring that opens them. The sets
    /// whose key may be there are those of the runner's notes and those that the backups are named after.
    fn key_there(&self, location: &Location) -> (bool, Option<Secret>) {
        if self.opens(location, Arc::new(NoPassphrase)) {
            return (true, None);
        }
        let mut ids = Vec::new();
        if let Some(folders) = &self.folders {
            ids.extend(read_status(&folders.state).set);
            ids.extend(backups_plan::seen(&folders.config).into_keys());
        }
        if let Ok(index) = Index::open(&self.dirs, location) {
            for series in index.series().into_iter().flatten() {
                let archives = index.archives(series.id).unwrap_or_default();
                ids.extend(archives.iter().filter_map(|a| set_of(&a.name)).map(|s| s.0));
            }
        }
        let mut tried = Vec::new();
        for id in ids {
            if tried.contains(&id) {
                continue;
            }
            let keyring = Keyring::new(SetId(id.clone())).never_ask();
            tried.push(id);
            if let Ok(Some(key)) = keyring.passphrase(location)
                && self.opens(location, Arc::new(Fixed(key.clone())))
            {
                return (false, Some(key));
            }
        }
        (false, None)
    }

    /// The folders that were backed up last: by the runner's notes, else as the newest backup there has them.
    fn roots_before(&self, location: &Location, home: &Path) -> Vec<PathBuf> {
        let mut roots = self.folders.as_ref().map_or_else(Vec::new, |folders| {
            let set = read_status(&folders.state).set;
            folders_before(&backups_plan::seen(&folders.config), set.as_deref())
        });
        if roots.is_empty() {
            let index = Index::open(&self.dirs, location).ok();
            let newest = index.as_ref().and_then(|index| {
                let series = index.series().ok()?;
                let archives = index.archives(series.first()?.id).ok()?;
                let ready = archives.iter().find(|a| a.state == ArchiveState::Ready)?;
                index.roots(ready.id).ok()
            });
            let there = newest.into_iter().flatten().map(|r| self.live.path_of(&r));
            roots = on_this_computer(there, home);
        }
        if roots.is_empty() {
            roots.push(home.to_path_buf());
        }
        roots
    }

    /// "Start backing up": the passphrase goes to the keyring and is read back before anything else happens.
    fn begin(
        &self,
        set: &Set,
        key: Option<Secret>,
        typed: Option<Secret>,
        vorta: Option<Source>,
        panel: bool,
    ) -> Result<(), Problem> {
        let location = set.place.location.clone();
        // A key that was typed is saved only if it opens the backups there.
        if key.is_none()
            && let Some(typed) = &typed
        {
            let session = self.session(&location, Arc::new(Fixed(typed.clone())));
            session.check(&Cancel::new()).map_err(problem)?;
        }
        let secret = match key.or(typed) {
            Some(secret) => Some(secret),
            None => match (&vorta, &self.homes) {
                (Some(source), Some(homes)) => VortaKeyring::new(homes, Some(source.clone()))
                    .passphrase(&location)
                    .map_err(problem)?,
                _ => None,
            },
        };
        match secret {
            Some(secret) => Keyring::new(set.id.clone())
                .save(&place_name(set), &secret)
                .map_err(keyring_problem)?,
            None if set.unencrypted => {}
            None => {
                return Err(Problem::new(fl!("passphrase-needed"), String::new()));
            }
        }
        let mut set = set.clone();
        set.maker = Maker::Us;
        // Turned on for the first time: later the menu of Files stays as the person has it.
        let first = self.folders.as_ref().is_some_and(|f| {
            matches!(Settings::load(&f.settings()), Ok(s) if s.iter().all(|s| s.sets.is_empty()))
        });
        self.save_set(&set)
            .map_err(|e| Problem::new(fl!("not-saved"), e))?;
        if panel && self.panel_show(true).is_err() {
            cosmic_ext_log::warning!("panel-add-failed", "The applet was not added to the panel");
        }
        if first && self.files_menu.is_some() && self.files_menu_show(true).is_err() {
            cosmic_ext_log::warning!(
                "files-menu-add-failed",
                "Nothing was added to the menu of Files"
            );
        }
        if set.schedule != Schedule::Manual {
            units::timer(true).map_err(|e| Problem::new(fl!("not-turned-on"), e.to_string()))?;
        }
        self.run_now()
            .map_err(|()| Problem::new(fl!("not-started"), String::new()))
    }

    /// The password that was typed, or else the one Vorta saved, to the clipboard.
    fn their_note(
        &self,
        set: &Set,
        source: Source,
        typed: Option<Secret>,
        emit: &mut dyn FnMut(Msg),
    ) {
        let secret = typed.or_else(|| {
            let keyring = VortaKeyring::new(self.homes.as_ref()?, Some(source));
            keyring.passphrase(&set.place.location).ok().flatten()
        });
        match secret {
            Some(secret) => clip(secret, emit),
            None => emit(failed(fl!("keyring-locked"))),
        }
    }

    /// The recovery note, to the clipboard or into `file`.
    fn note(&self, set: &Set, secret: &Secret, file: Option<PathBuf>, emit: &mut dyn FnMut(Msg)) {
        let exported =
            fs::read_to_string(self.dirs.data.join(format!("key-{}.txt", set.id.0))).ok();
        let note = recovery_note(set, secret, exported.as_deref());
        let Some(file) = file else {
            let note = Secret::new(note.as_bytes().to_vec());
            emit(Msg::Backups(BackupsMsg::Clip(note)));
            return;
        };
        let home = self.folders.as_ref().map(|f| f.homes.home.clone());
        if !home.is_some_and(|home| outside_this_computer(&file, &set.roots, &home)) {
            emit(failed(fl!("choose-outside")));
        } else if write_checked(&file, note.as_bytes()).is_err() {
            emit(failed(fl!("key-not-saved-there")));
        } else {
            let repository = location(set).local_path().map(Path::to_path_buf);
            let on_backup_disk = repository.is_some_and(|r| same_disk_as(&file, &r));
            emit(Msg::Backups(BackupsMsg::KeyKept { on_backup_disk }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_file_leaves_the_computer() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        fs::create_dir_all(home.join("docs")).unwrap();
        let roots = vec![home.clone()];
        assert!(!outside_this_computer(
            &home.join("docs/key.txt"),
            &roots,
            &home
        ));
        // The same disk, though not backed up.
        assert!(!outside_this_computer(
            &temp.path().join("key.txt"),
            &roots,
            &home
        ));
        // Another file system.
        let other = tempfile::tempdir_in("/dev/shm").unwrap();
        assert!(outside_this_computer(
            &other.path().join("key.txt"),
            &roots,
            &home
        ));
        assert!(!outside_this_computer(
            &other.path().join("key.txt"),
            &[fs::canonicalize(other.path()).unwrap()],
            &home
        ));
    }
}

#[cfg(test)]
mod before_tests {
    use super::*;

    #[test]
    fn a_key_beside_a_repository_that_is_not_there_yet_is_on_its_disk() {
        let disk = tempfile::tempdir().unwrap();
        let key = disk.path().join("key.txt");
        fs::write(&key, "made up").unwrap();
        assert!(same_disk_as(&key, &disk.path().join("Backups-tern")));
        let other = tempfile::tempdir_in("/dev/shm").unwrap();
        assert!(!same_disk_as(&key, &other.path().join("Backups-tern")));
    }

    #[test]
    fn another_computers_home_is_this_ones_and_what_is_not_here_is_left_out() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home/ada");
        let photos = temp.path().join("srv/photos");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&photos).unwrap();
        let there = [
            temp.path().join("home/grace"),
            photos.clone(),
            temp.path().join("srv/music"),
        ];
        assert_eq!(on_this_computer(there.into_iter(), &home), [home, photos]);
    }
}
