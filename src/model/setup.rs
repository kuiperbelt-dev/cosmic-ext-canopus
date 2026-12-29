//! The first run: taking over another program's settings, or opening backups by their address.

use std::path::{Path, PathBuf};

use backups_core::{Cancel, Location, Secret};
use backups_import::{Install, Profile, Program, Source};

use super::msg::Work;
use super::new::{Candidate, DiskFound, on_disk, repository_in};
use super::{Auth, Effect, FolderFor, Model, Notice, Screen, SetupMsg};
use crate::fl;
use crate::settings::Settings;
use crate::words::Problem;

pub(super) fn vorta_source(path: &Path, flatpak: bool) -> Source {
    Source {
        program: Program::Vorta,
        install: if flatpak {
            Install::Flatpak
        } else {
            Install::Package
        },
        path: path.to_path_buf(),
    }
}

/// One profile of another program.
#[derive(Clone, Debug)]
pub struct FoundProfile {
    pub source: Source,
    /// `None` when the program's settings could not be read; `problem` says why.
    pub profile: Option<Box<Profile>>,
    pub problem: Option<String>,
}

/// Which page of setting up is shown, besides an import under way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Part {
    /// The list of places.
    #[default]
    Places,
    Server,
    /// The address of earlier backups to use.
    Continue,
    /// Backups found at a picked place: what they are, and what to do with them.
    Found {
        from_server: bool,
    },
}

#[derive(Clone, Debug, Default)]
pub struct Setup {
    pub found: Vec<FoundProfile>,
    pub looking: bool,
    /// The profile being imported.
    pub chosen: Option<usize>,
    pub address: String,
    pub passphrase: String,
    pub connecting: Option<Cancel>,
    pub problem: Option<Problem>,
    /// What to remember when the connection works.
    pending: Option<(Location, Option<Source>)>,
    /// There are open backups to go back to.
    pub can_leave: bool,
    /// The places are asked about the backups of an old computer, to bring its files here.
    pub bring: bool,
    /// Plugged-in disks to back up to.
    pub disks: Vec<DiskFound>,
    pub part: Part,
    /// The address and folder typed for a server.
    pub server: (String, String),
    /// A picked place is being looked at.
    pub probing: Option<Cancel>,
    /// The place that was looked at last.
    pub probed: Option<Candidate>,
    /// Where new backups go instead of going on with the ones found.
    pub beside: Option<Candidate>,
    /// The folder of connected servers is being looked at before the file chooser.
    pub mending: bool,
    /// Whether to repair that folder is being asked.
    pub repair_ask: bool,
    /// The place of the page `Part::Found`.
    pub there: Option<Candidate>,
    /// Its backups are open.
    pub connected: bool,
    /// What was chosen on the last step before the place was changed.
    pub kept: Option<backups_plan::Set>,
}

impl Setup {
    /// Whether the page of backups that were found asks for their key.
    pub fn asks_key(&self) -> bool {
        let wrong = self.problem.as_ref().is_some_and(|p| p.ask_passphrase);
        let trying = self.connecting.is_some() && !self.passphrase.is_empty();
        matches!(self.part, Part::Found { .. }) && (wrong || trying)
    }

    /// The other program that backs up to the place of the page.
    pub fn source(&self) -> Option<Source> {
        let there = &self.there.as_ref()?.place.location;
        let writes_there = |f: &&FoundProfile| {
            let place = f.profile.as_ref().and_then(|p| p.location.as_ref());
            place.is_some_and(|l| l.same_place(there))
        };
        Some(self.found.iter().find(writes_there)?.source.clone())
    }

    /// Stops what is under way and drops what was said about it: it belongs to the page that is left.
    fn leave(&mut self) {
        for cancel in [self.probing.take(), self.connecting.take()]
            .into_iter()
            .flatten()
        {
            cancel.cancel();
        }
        self.problem = None;
        self.there = None;
        self.probed = None;
        self.beside = None;
        self.mending = false;
        self.connected = false;
    }

    /// Whether a place that was picked is still to be remembered.
    /// The place of the import that is chosen.
    pub(super) fn importing(&mut self) -> Option<&mut Location> {
        let found = self.found.get_mut(self.chosen?)?;
        found.profile.as_mut()?.location.as_mut()
    }

    /// Whether a place that was picked is still to be remembered.
    pub(super) fn waiting(&self) -> bool {
        self.pending.is_some()
    }

    /// Remembers what was just connected.
    pub(super) fn accept(&mut self, settings: &mut Settings) -> Effect {
        if let Some((location, source)) = self.pending.take() {
            settings.location = Some(location);
            settings.vorta_flatpak = source
                .as_ref()
                .is_some_and(|s| s.install == Install::Flatpak);
            settings.vorta = source.map(|s| s.path);
            settings.series = None;
        }
        self.connecting = None;
        self.passphrase.clear();
        Effect::Save(settings.clone())
    }
}

/// What opens backups: the typed passphrase, else what the other program saved.
fn auth(typed: &str, source: Option<&Source>) -> Auth {
    match source {
        _ if !typed.is_empty() => Auth::Typed(Secret::new(typed)),
        Some(source) => Auth::Vorta(source.clone()),
        None => Auth::None,
    }
}

/// What was typed as an address: a folder below `~`, or borg's form.
fn address(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if let Some(rest) = text.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME")
    {
        return Some(PathBuf::from(home).join(rest).display().to_string());
    }
    Some(text.to_owned())
}

impl Model {
    /// A key typed for backups that it did not open is not kept: it would be taken for the one of other backups.
    pub(super) fn drop_typed(&mut self) {
        let asked = matches!(self.setup.part, Part::Found { .. }) || self.setup.chosen.is_some();
        if asked && self.setup.waiting() {
            self.typed = self.typed_before.clone();
        }
    }

    pub(super) fn open_setup(&mut self) -> Vec<Effect> {
        self.drop_typed();
        let back = self.end_look();
        self.typed_before = self.typed.clone();
        // Back leads to the backups that are open, also while they are opened again.
        let can_leave = self.library.is_some() || !back.is_empty();
        self.setup = Setup {
            looking: true,
            can_leave,
            ..Setup::default()
        };
        self.screen = Screen::Setup;
        self.restore = None;
        self.preview = None;
        self.new = None;
        self.bring = None;
        if let Some(ask) = self.password.take() {
            ask.cancel.cancel();
        }
        let mut effects = back;
        effects.extend([Effect::Look, Effect::Backups(Work::Disks)]);
        effects
    }

    /// The page about the backups at `there`, which are opened for it: with Vorta's key where Vorta backs up there,
    /// else with what was typed, else without one.
    pub(super) fn open_found(&mut self, there: Candidate, part: Part) -> Vec<Effect> {
        let location = there.place.location.clone();
        self.setup.part = part;
        self.setup.there = Some(there);
        let source = self.setup.source();
        let auth = auth(&self.setup.passphrase, source.as_ref());
        self.setup.connected = false;
        self.connect(location, auth, source)
    }

    fn connect(&mut self, location: Location, auth: Auth, source: Option<Source>) -> Vec<Effect> {
        let cancel = Cancel::new();
        self.typed = match &auth {
            Auth::Typed(secret) => Some(secret.clone()),
            _ => None,
        };
        self.setup.connecting = Some(cancel.clone());
        self.setup.problem = None;
        self.setup.pending = Some((location.clone(), source));
        // What is being read belongs to the backups that were open.
        if let Some(reading) = self.reading.running.take() {
            reading.cancel();
        }
        vec![Effect::Connect {
            location,
            auth,
            check: Some(cancel),
            slow: false,
        }]
    }

    pub(super) fn setup_update(&mut self, msg: SetupMsg) -> Vec<Effect> {
        let setup = &mut self.setup;
        match msg {
            SetupMsg::Show => return self.open_setup(),
            SetupMsg::Disks(disks) => setup.disks = disks,
            SetupMsg::Disk(n) => {
                let disk = setup.disks.get(n).filter(|_| setup.probing.is_none());
                if let Some(disk) = disk.cloned() {
                    let disk = &disk;
                    let host = self.name_at(|host| on_disk(disk, host).location);
                    let place = on_disk(disk, &host);
                    return self.probe(Candidate {
                        place,
                        same_disk: false,
                    });
                }
            }
            SetupMsg::Server => {
                setup.leave();
                setup.part = Part::Server;
            }
            SetupMsg::ServerAddress(text) => setup.server.0 = text,
            SetupMsg::ServerFolder(text) => setup.server.1 = text,
            SetupMsg::ServerConnect => return self.server_connect(),
            SetupMsg::Trust => {
                if let Some(help) = setup.problem.as_ref().and_then(|p| p.server.clone())
                    && let Some(key) = help.new_key
                {
                    setup.problem = None;
                    let url = help.url;
                    return vec![Effect::Backups(Work::Trust { url, key })];
                }
            }
            SetupMsg::Trusted(Ok(())) if setup.there.is_some() => {
                return self.setup_update(SetupMsg::Open);
            }
            SetupMsg::Trusted(Ok(())) => {
                return match setup.probed.clone() {
                    Some(candidate) => self.probe(candidate),
                    None => self.server_connect(),
                };
            }
            SetupMsg::Trusted(Err(problem)) => setup.problem = Some(problem),
            SetupMsg::CopyPublicKey => {
                if let Some(help) = setup.problem.as_ref().and_then(|p| p.server.as_ref()) {
                    let url = help.url.clone();
                    return vec![Effect::Backups(Work::PublicKey { url })];
                }
            }
            SetupMsg::PublicKey(key) => {
                return vec![
                    Effect::Backups(Work::CopyText(key)),
                    Effect::Toast(Some(Notice {
                        text: fl!("public-key-copied"),
                        undo: false,
                    })),
                ];
            }
            SetupMsg::PlaceFolder => return vec![Effect::ChooseFolder(FolderFor::Place)],
            SetupMsg::PlaceChosen { folder, same_disk } => {
                let at = |host: &str| repository_in(&folder, host).display().to_string();
                let url = at(&self.name_at(|host| Location::new(at(host))));
                return self.probe(Candidate {
                    place: backups_plan::Place {
                        location: Location::new(url),
                        disk: None,
                        on: None,
                    },
                    same_disk,
                });
            }
            SetupMsg::Probed { candidate, result } => return self.probed(*candidate, result),
            SetupMsg::ContinueEarlier => {
                setup.leave();
                setup.part = Part::Continue;
            }
            SetupMsg::Computer(id) => {
                let series = self.library.as_ref().map(|l| l.series.as_slice());
                if let Some(series) = series.and_then(|s| s.iter().find(|s| s.id == id)) {
                    self.settings.series = Some(series.label.clone());
                    return self.load_library();
                }
            }
            SetupMsg::Continue => return self.continue_here(),
            SetupMsg::Look => {
                if setup.connected {
                    self.before_look = None;
                    self.screen = Screen::Browse;
                    let mut effects = vec![Effect::Save(self.settings.clone())];
                    effects.extend(self.load_folder());
                    return effects;
                }
            }
            SetupMsg::ChooseNetwork
            | SetupMsg::Repair(_)
            | SetupMsg::Mended(_)
            | SetupMsg::PlaceServer { .. }
            | SetupMsg::Refused(_)
            | SetupMsg::Others { .. }
            | SetupMsg::NewBeside
            | SetupMsg::NeedsAgent { .. }
            | SetupMsg::AskPassword
            | SetupMsg::Password(_)
            | SetupMsg::ShowPassword
            | SetupMsg::SignIn
            | SetupMsg::SignedIn { .. }
            | SetupMsg::PasswordClose => return self.network_update(msg),
            SetupMsg::OpenFiles => return vec![Effect::Backups(Work::OpenFiles)],
            SetupMsg::Looked { found } => {
                setup.looking = false;
                setup.found = found;
            }
            SetupMsg::Choose(n) => {
                if setup.connecting.is_none()
                    && setup.found.get(n).is_some_and(|f| f.profile.is_some())
                {
                    setup.chosen = Some(n);
                    setup.probed = None;
                    setup.passphrase.clear();
                    return self.setup_update(SetupMsg::Import);
                }
            }
            SetupMsg::Back => {
                self.drop_typed();
                let setup = &mut self.setup;
                setup.leave();
                if setup.chosen.take().is_some() {
                    setup.passphrase.clear();
                    return Vec::new();
                }
                let looked = matches!(setup.part, Part::Found { .. });
                if setup.part == Part::Places && setup.bring && !setup.can_leave {
                    setup.bring = false;
                    return Vec::new();
                }
                match setup.part {
                    Part::Places if setup.can_leave => {
                        self.screen = Screen::Overview;
                        return self.load_folder();
                    }
                    Part::Found { from_server: true } => setup.part = Part::Server,
                    _ => setup.part = Part::Places,
                }
                if looked {
                    return self.end_look();
                }
            }
            SetupMsg::Import => {
                if setup.connecting.is_some() {
                    return Vec::new();
                }
                let Some(found) = setup.chosen.and_then(|n| setup.found.get(n)) else {
                    return Vec::new();
                };
                let source = found.source.clone();
                let Some(location) = found.profile.as_ref().and_then(|p| p.location.clone()) else {
                    setup.problem = Some(Problem::new(
                        fl!("no-repository"),
                        fl!("no-repository-text"),
                    ));
                    return Vec::new();
                };
                // A typed passphrase goes before what Vorta saved, which did not work or was not there.
                let auth = if setup.passphrase.is_empty() {
                    Auth::Vorta(source.clone())
                } else {
                    Auth::Typed(Secret::new(setup.passphrase.clone()))
                };
                return self.connect(location, auth, Some(source));
            }
            SetupMsg::Address(text) => setup.address = text,
            SetupMsg::Passphrase(text) => setup.passphrase = text,
            SetupMsg::ChooseFolder => return vec![Effect::ChooseFolder(FolderFor::Repository)],
            SetupMsg::FolderChosen(folder) => setup.address = folder.display().to_string(),
            SetupMsg::Open => {
                if setup.connecting.is_some() {
                    return Vec::new();
                }
                if matches!(setup.part, Part::Found { .. }) {
                    let Some(there) = &setup.there else {
                        return Vec::new();
                    };
                    let location = there.place.location.clone();
                    let source = setup.pending.as_ref().and_then(|(_, s)| s.clone());
                    let auth = auth(&setup.passphrase, source.as_ref());
                    return self.connect(location, auth, source);
                }
                let Some(url) = address(&setup.address) else {
                    setup.problem = Some(Problem::new(fl!("no-address"), fl!("no-address-text")));
                    return Vec::new();
                };
                let candidate = Candidate {
                    place: backups_plan::Place {
                        location: Location::new(url),
                        disk: None,
                        on: None,
                    },
                    same_disk: false,
                };
                return self.open_found(candidate, Part::Found { from_server: false });
            }
            SetupMsg::Cancel => {
                if let Some(cancel) = setup.probing.take() {
                    cancel.cancel();
                }
                if let Some(cancel) = setup.connecting.take() {
                    cancel.cancel();
                }
                setup.chosen = None;
                setup.mending = false;
            }
        }
        Vec::new()
    }
}
