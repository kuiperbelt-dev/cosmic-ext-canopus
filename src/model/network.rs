//! Places on the network: a folder of a server picked in Files, and signing in with the server's password.

use std::path::Path;

use backups_core::{Cancel, Location, Secret};
use backups_plan::Place;
use backups_plan::gvfs::Gvfs;
use backups_plan::network::ServerFolder;

use super::msg::Work;
use super::new::Candidate;
use super::{Effect, FolderFor, Model, Part, Screen, SetupMsg};
use crate::places::key_folder;
use crate::words::{self, Problem};

/// What goes on once the password step is done with.
#[derive(Clone, Debug)]
pub enum After {
    /// The place is looked at again.
    Look(Candidate),
    /// Its backups are opened.
    Open(Candidate),
    /// New backups are made there.
    New(Candidate),
    /// The chosen import goes on.
    Import,
    /// The backups that are made now go on.
    Current,
}

/// The dialog that asks for a server's password.
#[derive(Clone, Debug)]
pub struct PasswordAsk {
    pub location: Location,
    pub text: String,
    pub shown: bool,
    /// The attempt that is under way.
    pub running: Option<u64>,
    /// Ends that attempt.
    pub(super) cancel: Cancel,
    pub problem: Option<Problem>,
    /// This computer gets in already, but only while somebody is logged in.
    pub unlocked: bool,
    pub then: After,
}

fn at(location: Location) -> Candidate {
    Candidate {
        place: Place {
            location,
            disk: None,
            on: None,
        },
        same_disk: false,
    }
}

impl Model {
    fn password_for(&mut self, then: After, location: Location, unlocked: bool) {
        // Only an address that SSH alone reads: nothing to sign in to otherwise.
        if !location.is_remote() || location.ssh_command.is_some() {
            return;
        }
        self.password = Some(PasswordAsk {
            location,
            text: String::new(),
            shown: false,
            running: None,
            cancel: Cancel::new(),
            problem: None,
            unlocked,
            then,
        });
    }

    /// Opens the password step for the place that does not let this computer in.
    pub(super) fn ask_password(&mut self) {
        if self.screen != Screen::Setup {
            if let Some(set) = &self.backups.set {
                let location = set.place.location.clone();
                self.password_for(After::Current, location, false);
            }
            return;
        }
        if self.setup.there.is_none()
            && let Some(location) = self.setup.importing().map(|l| l.clone())
        {
            self.password_for(After::Import, location, false);
            return;
        }
        let (candidate, open) = match self.setup.there.clone() {
            Some(there) => (there, true),
            None => match self.setup.probed.clone() {
                Some(probed) => (probed, false),
                None => return,
            },
        };
        let location = candidate.place.location.clone();
        let then = match open {
            true => After::Open(candidate),
            false => After::Look(candidate),
        };
        self.password_for(then, location, false);
    }

    /// Whether the problem of the page is one that the password step answers.
    pub(super) fn refused_here(&self) -> bool {
        let help = self.setup.problem.as_ref().and_then(|p| p.server.as_ref());
        help.is_some_and(|help| help.new_key.is_none())
    }

    pub(super) fn needs_agent(&mut self, candidate: Candidate, there: bool) -> Vec<Effect> {
        if self.setup.probing.take().is_none() {
            return Vec::new();
        }
        let location = candidate.place.location.clone();
        let then = match there {
            true => After::Open(candidate),
            false => After::New(candidate),
        };
        self.password_for(then, location, true);
        Vec::new()
    }

    /// The dialog is done with: with `key`, or without one.
    fn go_on(&mut self, ask: PasswordAsk, key: Option<std::path::PathBuf>) -> Vec<Effect> {
        let keyed = |mut candidate: Candidate| {
            if key.is_some() {
                candidate.place.location.ssh_key = key.clone();
            }
            candidate
        };
        match ask.then {
            After::Look(candidate) => {
                if key.is_none() {
                    return Vec::new();
                }
                self.probe(keyed(candidate))
            }
            After::Open(candidate) => {
                if key.is_none() && !ask.unlocked {
                    return Vec::new();
                }
                let part = match self.setup.part {
                    Part::Server => Part::Found { from_server: true },
                    Part::Found { from_server } => Part::Found { from_server },
                    _ => Part::Found { from_server: false },
                };
                self.open_found(keyed(candidate), part)
            }
            After::New(candidate) => self.prepare(keyed(candidate), None, true),
            After::Import => match self.setup.importing().filter(|_| key.is_some()) {
                Some(location) => {
                    location.ssh_key = key.clone();
                    self.setup_update(SetupMsg::Import)
                }
                None => Vec::new(),
            },
            After::Current => {
                let Some(set) = self.backups.set.as_mut().filter(|_| key.is_some()) else {
                    return Vec::new();
                };
                set.place.location.ssh_key = key.clone();
                self.settings.location = Some(set.place.location.clone());
                let run = Work::SaveAndRun(Box::new(set.clone()));
                vec![Effect::Save(self.settings.clone()), Effect::Backups(run)]
            }
        }
    }

    pub(super) fn network_update(&mut self, msg: SetupMsg) -> Vec<Effect> {
        match msg {
            SetupMsg::ChooseNetwork => {
                if self.network_broken {
                    self.setup.problem = Some(words::network_folders_broken());
                } else if !self.setup.mending {
                    self.setup.mending = true;
                    self.setup.problem = None;
                    return vec![Effect::Backups(Work::Mend { agreed: false })];
                }
            }
            SetupMsg::Repair(yes) => {
                self.setup.repair_ask = false;
                if yes {
                    self.setup.mending = true;
                    return vec![Effect::Backups(Work::Mend { agreed: true })];
                }
            }
            SetupMsg::Mended(gvfs) => {
                if !std::mem::take(&mut self.setup.mending) {
                    return Vec::new();
                }
                match gvfs {
                    Gvfs::Fine => return vec![Effect::ChooseFolder(FolderFor::Place)],
                    Gvfs::Connected => self.setup.repair_ask = true,
                    Gvfs::Mended => self.setup.problem = Some(words::network_folders_repaired()),
                    Gvfs::Broken => {
                        self.network_broken = true;
                        self.setup.problem = Some(words::network_folders_broken());
                    }
                }
            }
            SetupMsg::PlaceServer {
                folder,
                is_repository,
                others,
            } => return self.place_server(&folder, is_repository, &others),
            SetupMsg::Refused(problem) => self.setup.problem = Some(problem),
            SetupMsg::Others { candidate, there } => return self.others(*candidate, &there),
            SetupMsg::NewBeside => {
                if let Some(mut beside) = self.setup.beside.take() {
                    // A key that the server took for the backups there covers the place beside them.
                    if let Some(there) = self.setup.there.take() {
                        beside.place.location.ssh_key = there.place.location.ssh_key;
                    }
                    self.setup.connected = false;
                    if let Some(cancel) = self.setup.connecting.take() {
                        cancel.cancel();
                    }
                    let mut effects = self.end_look();
                    // A server is looked at first, so that one it does not get into says so. In a local folder the
                    // look would answer with the backups beside again.
                    effects.extend(match beside.place.location.is_remote() {
                        true => self.probe(beside),
                        false => self.prepare(beside, None, true),
                    });
                    return effects;
                }
            }
            SetupMsg::NeedsAgent { candidate, there } => {
                return self.needs_agent(*candidate, there);
            }
            SetupMsg::AskPassword => self.ask_password(),
            SetupMsg::Password(text) => {
                if let Some(ask) = &mut self.password {
                    ask.text = text;
                    ask.problem = None;
                }
            }
            SetupMsg::ShowPassword => {
                if let Some(ask) = &mut self.password {
                    ask.shown ^= true;
                }
            }
            SetupMsg::SignIn => {
                let ticket = self.attempts + 1;
                let Some(ask) = &mut self.password else {
                    return Vec::new();
                };
                let folder = key_folder(&ask.location);
                let (None, false, Some(folder)) = (ask.running, ask.text.is_empty(), folder) else {
                    return Vec::new();
                };
                self.attempts = ticket;
                ask.running = Some(ticket);
                ask.problem = None;
                return vec![Effect::Backups(Work::Install {
                    location: ask.location.clone(),
                    folder,
                    password: Secret::new(ask.text.clone()),
                    ticket,
                    cancel: ask.cancel.clone(),
                })];
            }
            SetupMsg::SignedIn { ticket, result } => {
                let mine = |ask: &PasswordAsk| ask.running == Some(ticket);
                if !self.password.as_ref().is_some_and(mine) {
                    return Vec::new();
                }
                match result {
                    Ok(key) => {
                        let ask = self.password.take().expect("asked above");
                        self.setup.problem = None;
                        return self.go_on(ask, Some(key));
                    }
                    Err(problem) => {
                        if let Some(ask) = &mut self.password {
                            ask.running = None;
                            ask.problem = Some(problem);
                        }
                    }
                }
            }
            SetupMsg::PasswordClose => {
                if let Some(ask) = self.password.take() {
                    ask.cancel.cancel();
                    return self.go_on(ask, None);
                }
            }
            _ => {}
        }
        Vec::new()
    }

    /// A folder of a connected server was picked.
    fn place_server(
        &mut self,
        folder: &ServerFolder,
        is_repository: bool,
        others: &[String],
    ) -> Vec<Effect> {
        if self.setup.probing.is_some() {
            return Vec::new();
        }
        if is_repository {
            return self.probe(at(folder.location("")));
        }
        let name = |host: &str| folder.location(&format!("Backups-{host}"));
        let host = self.name_at(name);
        let ours = format!("Backups-{host}");
        match others.first() {
            Some(other) if !others.contains(&ours) => {
                self.setup.beside = Some(at(name(&host)));
                let from_server = self.setup.part == Part::Server;
                self.open_found(at(folder.location(other)), Part::Found { from_server })
            }
            _ => self.probe(at(name(&host))),
        }
    }

    /// Nothing is at the picked place, but another computer's backups are beside it or are what was picked.
    fn others(&mut self, candidate: Candidate, there: &Path) -> Vec<Effect> {
        if self.setup.probing.take().is_none() {
            return Vec::new();
        }
        let ours = self.backups.set.as_ref();
        let found = Location::new(there.display().to_string());
        // The ones that this set left behind when they were damaged.
        if ours.is_some_and(|set| set.place.location.same_place(&found)) {
            return self.prepare(candidate, None, true);
        }
        let other = candidate.at_folder(there);
        self.setup.beside = Some(candidate);
        let from_server = self.setup.part == Part::Server;
        self.open_found(other, Part::Found { from_server })
    }
}
