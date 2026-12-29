//! Setting up backups: where they go, then "Back up this computer". Nothing is written before "Start backing up".

use std::path::{Path, PathBuf};

use backups_core::{Cancel, Location, Secret, Series};
use backups_import::{Profile, Source};
use backups_plan::{Disk, Maker, Place, Problem, Set};

use super::msg::{NewMsg, Work};
use super::{Effect, Model, Part, Screen};
use crate::fl;
use crate::words;

/// A plugged-in disk that backups can go to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiskFound {
    pub uuid: String,
    pub label: String,
    /// Where it is mounted now.
    pub mount: PathBuf,
    /// The folder of the file system that is mounted there: `/` unless it is a subvolume.
    pub root: PathBuf,
    pub free: u64,
}

/// A place that was picked, to be looked at before it is used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub place: Place,
    /// On the disk that holds the home folder.
    pub same_disk: bool,
}

impl Candidate {
    /// The place at `folder`, which holds the picked folder or stands beside it.
    pub fn at_folder(&self, folder: &Path) -> Candidate {
        let mut other = self.clone();
        let url = folder.display().to_string();
        other.place.location.url.clone_from(&url);
        if let (Some(disk), Some(local)) = (&mut other.place.disk, self.place.location.local_path())
        {
            disk.folder = match (local.parent() == Some(folder), folder.file_name()) {
                (false, Some(name)) => disk.folder.with_file_name(name),
                _ => disk.folder.parent().unwrap_or(Path::new("/")).to_path_buf(),
            };
            // A disk's backups are known by the folder on it.
            other.place.location = disk.location(&url, other.place.location);
        }
        other
    }
}

/// Where the backups of this computer go, in a folder `dir`: `Backups-<computer>`.
pub fn repository_in(dir: &Path, host: &str) -> PathBuf {
    dir.join(format!("Backups-{host}"))
}

/// The place for a disk: found again by the file system's id wherever it is mounted.
pub fn on_disk(disk: &DiskFound, host: &str) -> Place {
    let name = format!("Backups-{host}");
    let url = disk.mount.join(&name).display().to_string();
    let disk = Disk {
        uuid: disk.uuid.clone(),
        label: disk.label.clone(),
        folder: disk.root.join(name),
    };
    Place {
        location: disk.location(&url, Location::new(url.as_str())),
        disk: Some(disk),
        on: None,
    }
}

/// Whether backups named like `label` are this app's.
pub fn made_by_app(label: &str) -> bool {
    label.trim_start_matches('_').starts_with("Backups-")
}

/// The computers' backups of one place as they are listed: this computer's first, of one name those this app made
/// before those of another program. The first is the one to go on with.
pub fn listed_order<'a>(series: &'a [Series], host: &str) -> Vec<&'a Series> {
    let mut series: Vec<_> = series.iter().collect();
    series.sort_by_key(|s| (s.host != host, !made_by_app(&s.label)));
    series
}

/// An address for a server: `user@host:folder`, borg's `ssh://` form for `user@host:port`, or `ssh://` as typed.
pub fn server_url(address: &str, folder: &str) -> Option<String> {
    let address = address.trim();
    let folder = folder.trim();
    if address.is_empty() || folder.is_empty() {
        return None;
    }
    if address.starts_with("ssh://") {
        let folder = folder.trim_start_matches('/');
        return Some(format!("{}/{folder}", address.trim_end_matches('/')));
    }
    let address = address.trim_end_matches(':');
    if !has_port(address) {
        return Some(format!("{address}:{folder}"));
    }
    // After `ssh://host`, `/x` is that folder, and `/~/x` and `/./x` are below the user's home there.
    let path = if folder.starts_with('/') {
        folder.to_owned()
    } else if folder == "~" {
        "/~/".to_owned()
    } else if folder.starts_with('~') {
        format!("/{folder}")
    } else {
        let below = folder.strip_prefix("./").unwrap_or(folder);
        format!("/./{below}")
    };
    Some(format!("ssh://{address}{path}"))
}

/// Whether the address ends in `:port`. An IPv6 host has colons of its own and stands in brackets.
fn has_port(address: &str) -> bool {
    let Some((place, port)) = address.rsplit_once(':') else {
        return false;
    };
    let host = place.rsplit_once('@').map_or(place, |(_, host)| host);
    let bracketed = host.starts_with('[') && host.ends_with(']');
    (bracketed || !host.contains(':'))
        && port.bytes().all(|b| b.is_ascii_digit())
        && port.parse::<u16>().is_ok_and(|port| port > 0)
}

/// Everything of `old` that a person chose, and nothing that belongs to its place.
fn keep_chosen(set: &mut Set, old: &Set) {
    set.roots = old.roots.clone();
    set.skip = old.skip.clone();
    set.schedule = old.schedule;
    set.keep = old.keep;
    set.keep_confirmed = old.keep_confirmed;
    set.metered = old.metered;
    set.compression = old.compression.clone();
    set.may_be_away = old.may_be_away.clone();
    set.empty_ok = old.empty_ok.clone();
}

/// The second page, filled in.
pub struct New {
    pub set: Set,
    /// The recovery key of a new place; `None` when the backups there have a passphrase already.
    pub key: Option<Secret>,
    pub same_disk: bool,
    pub panel: bool,
    /// The way from Vorta: the button says `Switch`.
    pub vorta: Option<Source>,
    /// What of Vorta's settings does not come over.
    pub stays: Vec<String>,
    pub starting: bool,
    pub problem: Option<words::Problem>,
    pub skipped_open: bool,
    pub sizes: Option<super::Sizes>,
    /// The field for the recovery key of the backups there, when it has to be typed.
    pub passphrase: Option<String>,
    /// The key to them that the keyring still had.
    pub found: Option<Secret>,
    /// The new key was copied and the user has not said that it is saved.
    pub copied: bool,
    /// "Save the recovery key first?" is up.
    pub ask_key: bool,
}

impl Model {
    /// Vorta's settings that these backups came from.
    pub fn vorta_source(&self) -> Option<Source> {
        if let Some(Maker::Other(source)) = self.backups.set.as_ref().map(|s| &s.maker) {
            return Some(source.clone());
        }
        let path = self.settings.vorta.as_ref()?;
        Some(super::setup::vorta_source(
            path,
            self.settings.vorta_flatpak,
        ))
    }

    /// The other program and the place where its schedule is looked at.
    pub fn watched(&self) -> Option<(Source, Location)> {
        // Before a switch, nothing is in the settings yet.
        let switching = self
            .new
            .as_ref()
            .and_then(|new| Some((new.vorta.clone()?, new.set.place.location.clone())));
        switching.or_else(|| self.vorta_source().zip(self.settings.location.clone()))
    }

    /// Whether the page that switches from Vorta says how to turn its schedule off.
    pub fn vorta_still_on(&self) -> bool {
        self.new.as_ref().is_some_and(|new| new.vorta.is_some())
            && self.backups.theirs_on == Some(true)
    }

    /// Whether it is true that this computer has no backup: a first set of backups, at a new place, with no other
    /// program that made any.
    pub fn nothing_yet(&self) -> bool {
        self.new
            .as_ref()
            .is_some_and(|new| new.key.is_some() && new.vorta.is_none())
            && self.backups.set.is_none()
            && self.vorta_source().is_none()
    }

    /// The computer's name as a new repository takes it, `at` giving the place for a name. Damaged backups are left
    /// as they are: beside them the new ones get a number.
    pub(super) fn name_at(&self, at: impl Fn(&str) -> Location) -> String {
        let damaged = self
            .backups
            .status
            .troubles()
            .any(|t| matches!(t.what, Problem::Damaged(_)));
        let ours = self.backups.set.as_ref().filter(|_| damaged);
        let Some(ours) = ours.map(|s| &s.place.location) else {
            return self.host.clone();
        };
        // The one there is now, or one that was left behind before it.
        let number = ours
            .url
            .rsplit_once('-')
            .and_then(|(_, n)| n.parse::<u32>().ok());
        let taken = number.filter(|n| at(&format!("{}-{n}", self.host)).same_place(ours));
        match taken {
            Some(n) => format!("{}-{}", self.host, n.saturating_add(1)),
            None if at(&self.host).same_place(ours) => format!("{}-2", self.host),
            None => self.host.clone(),
        }
    }

    pub(super) fn prepare(
        &mut self,
        candidate: Candidate,
        from: Option<(Source, Box<Profile>)>,
        new_place: bool,
    ) -> Vec<Effect> {
        // Files are brought from backups that are there. Nothing new is started for that.
        if self.setup.bring && self.screen == Screen::Setup {
            self.setup.problem = Some(words::Problem::new(
                fl!("bring-nothing"),
                fl!("bring-nothing-text"),
            ));
            return Vec::new();
        }
        // Backups made where there are some already go on their history.
        let continues = (!new_place).then_some(()).and_then(|()| {
            let library = self.library.as_ref()?;
            let series = library.series.iter().find(|s| s.id == library.current)?;
            Some((series.host.clone(), series.label.clone()))
        });
        vec![Effect::Backups(Work::Prepare {
            candidate,
            from,
            continues,
            new_place,
        })]
    }

    /// `Make backups here…`: page 2 with what is known of the backups that are open.
    pub(super) fn start_switch(&mut self) -> Vec<Effect> {
        // A set that was handed to Vorta comes back as it is: the same id, so that its backups stay its own.
        if let Some(set) = &self.backups.set {
            let mut set = set.clone();
            set.maker = backups_plan::Maker::Us;
            self.new = Some(New {
                set: set.clone(),
                key: None,
                same_disk: false,
                panel: self.backups.panel.unwrap_or(true),
                vorta: self.vorta_source(),
                stays: Vec::new(),
                starting: false,
                problem: None,
                skipped_open: false,
                sizes: None,
                passphrase: None,
                found: None,
                copied: false,
                ask_key: false,
            });
            self.screen = Screen::New;
            return vec![Effect::Backups(Work::Measure(Box::new(set)))];
        }
        let Some(location) = self.settings.location.clone() else {
            return self.open_setup();
        };
        let candidate = Candidate {
            place: Place {
                location: location.clone(),
                disk: None,
                on: None,
            },
            same_disk: false,
        };
        match self.vorta_source() {
            Some(source) => vec![Effect::Backups(Work::ReadProfile { source, candidate })],
            None => self.prepare(candidate, None, false),
        }
    }

    pub(super) fn new_update(&mut self, msg: NewMsg) -> Vec<Effect> {
        match msg {
            NewMsg::Profile {
                source,
                candidate,
                profile,
            } => {
                self.their_prefix = profile
                    .as_ref()
                    .filter(|p| p.keep.remove_old)
                    .map(|p| p.keep.prefix.clone());
                return self.prepare(candidate, profile.map(|p| (source, p)), false);
            }
            NewMsg::Prepared {
                set,
                key,
                same_disk,
                panel,
                vorta,
                stays,
                ask,
                found,
            } => {
                let mut set = *set;
                let mut panel = panel;
                // Another place for the same backups: what was chosen stays. Vorta's settings speak for themselves.
                let before = self.setup.kept.take().filter(|_| key.is_some());
                if let (Some(old), None) = (before.as_ref().or(self.backups.set.as_ref()), &vorta) {
                    keep_chosen(&mut set, old);
                    panel = self.backups.panel.unwrap_or(panel);
                }
                self.new = Some(New {
                    set: set.clone(),
                    key,
                    same_disk,
                    panel,
                    vorta,
                    stays,
                    starting: false,
                    problem: None,
                    skipped_open: false,
                    sizes: None,
                    passphrase: (ask && self.typed.is_none()).then(String::new),
                    found,
                    copied: false,
                    ask_key: false,
                });
                self.screen = Screen::New;
                return vec![Effect::Backups(Work::Measure(Box::new(set)))];
            }
            NewMsg::Passphrase(text) => self.with_new(|n| {
                if let Some(field) = &mut n.passphrase {
                    *field = text;
                    n.problem = None;
                }
            }),
            NewMsg::Back => {
                self.new = None;
                if matches!(self.setup.part, Part::Found { .. }) {
                    self.screen = Screen::Setup;
                } else if self.backups.set.is_some() || self.library.is_some() {
                    self.screen = Screen::Overview;
                } else {
                    return self.open_setup();
                }
            }
            NewMsg::Elsewhere => {
                let old = self.new.take();
                let effects = self.open_setup();
                self.setup.kept = old.map(|new| new.set);
                return effects;
            }
            NewMsg::Schedule(schedule) => self.with_new(|n| n.set.schedule = schedule),
            NewMsg::ShowSkipped => self.with_new(|n| n.skipped_open ^= true),
            NewMsg::Group(group, on) => {
                self.with_new(|n| {
                    n.set.skip.groups.insert(group, on);
                });
            }
            NewMsg::CopyKey => {
                if let Some(new) = &mut self.new
                    && let Some(secret) = new.key.clone()
                {
                    new.ask_key = false;
                    return vec![Effect::Backups(Work::CopyNewNote {
                        set: Box::new(new.set.clone()),
                        secret,
                        bare: self.bare_key,
                    })];
                }
            }
            NewMsg::CopyTheirs => {
                if let Some(new) = &self.new
                    && let Some(source) = new.vorta.clone()
                {
                    return vec![Effect::Backups(Work::TheirNote {
                        set: Box::new(new.set.clone()),
                        source,
                        typed: self.typed.clone(),
                    })];
                }
            }
            NewMsg::Start => return self.start_new(false),
            NewMsg::StartAnyway => return self.start_new(true),
            NewMsg::CloseKeyAsk => self.with_new(|n| n.ask_key = false),
            NewMsg::Started(Ok(())) => return self.started(),
            NewMsg::Started(Err(problem)) => self.with_new(|n| {
                n.starting = false;
                n.problem = Some(problem);
            }),
        }
        Vec::new()
    }

    fn start_new(&mut self, anyway: bool) -> Vec<Effect> {
        let Some(new) = &mut self.new else {
            return Vec::new();
        };
        if new.starting || new.passphrase.as_deref() == Some("") {
            return Vec::new();
        }
        if !anyway && new.key.is_some() && !new.set.key_saved {
            new.ask_key = true;
            return Vec::new();
        }
        new.ask_key = false;
        // Who types the key has it.
        new.set.key_saved |= new.passphrase.is_some();
        let typed = new.passphrase.as_deref().map(Secret::new);
        new.starting = true;
        new.problem = None;
        vec![Effect::Backups(Work::Start {
            set: Box::new(new.set.clone()),
            key: new.key.clone(),
            typed: typed
                .or_else(|| new.found.clone())
                .or_else(|| self.typed.clone()),
            vorta: new.vorta.clone(),
            panel: new.panel,
        })]
    }

    /// The program that is set to back up to the place of the last step. With Vorta's own settings taken over, the
    /// page speaks of Vorta already.
    pub fn writes_there(&self) -> Option<backups_import::Program> {
        let new = self.new.as_ref()?;
        let place = &new.set.place.location;
        self.backups
            .rivals
            .iter()
            .filter(|r| !(r.program == backups_import::Program::Vorta && new.vorta.is_some()))
            .find(|r| r.places.iter().any(|p| p.same_place(place)))
            .map(|r| r.program)
    }

    /// Whether going on leaves backups that this app made of this computer before where they are for good: a new set
    /// removes only its own.
    pub fn keeps_older(&self) -> bool {
        let Some(there) = &self.setup.there else {
            return false;
        };
        let ours = self.backups.set.as_ref();
        if ours.is_some_and(|set| set.place.location.same_place(&there.place.location)) {
            return false;
        }
        let library = self.library.as_ref();
        library.is_some_and(|l| {
            l.series
                .iter()
                .any(|s| s.host == self.host && made_by_app(&s.label))
        })
    }

    /// `Continue these backups`: the last step for the backups that were found.
    pub(super) fn continue_here(&mut self) -> Vec<Effect> {
        let ready = self.setup.connected && self.reading.running.is_none();
        let Some(there) = self.setup.there.clone().filter(|_| ready) else {
            return Vec::new();
        };
        // The set that is there already comes back as it is.
        let ours = self.backups.set.as_ref();
        if ours.is_some_and(|set| set.place.location.same_place(&there.place.location)) {
            let effects = self.start_switch();
            // A key that the server took just now goes with the set.
            let key = there.place.location.ssh_key;
            if let (Some(new), Some(key)) = (&mut self.new, key) {
                new.set.place.location.ssh_key = Some(key);
            }
            return effects;
        }
        let vorta = self.settings.vorta.as_deref();
        match vorta.map(|path| super::setup::vorta_source(path, self.settings.vorta_flatpak)) {
            Some(source) => vec![Effect::Backups(Work::ReadProfile {
                source,
                candidate: there,
            })],
            None => self.prepare(there, None, false),
        }
    }

    pub(super) fn forget_loaded(&mut self) {
        if let Some(cancel) = self.reading.running.take() {
            cancel.cancel();
        }
        self.reading = Default::default();
        self.library = None;
        self.browse = super::Browse::new(self.home.clone());
        self.versions = None;
        self.search = Default::default();
    }

    fn with_new(&mut self, change: impl FnOnce(&mut New)) {
        if let Some(new) = &mut self.new {
            change(new);
        }
    }

    fn started(&mut self) -> Vec<Effect> {
        let Some(new) = self.new.take() else {
            return Vec::new();
        };
        self.before_look = None;
        // Another place: what is loaded is of the one before.
        if self.settings.location.as_ref() != Some(&new.set.place.location) {
            self.forget_loaded();
        }
        self.settings.location = Some(new.set.place.location.clone());
        self.settings.series = None;
        if new.vorta.is_none() {
            self.settings.vorta = None;
        }
        self.backups.set = Some(new.set);
        self.backups.handed_back = None;
        self.backups.starting = true;
        self.typed = None;
        self.screen = Screen::Overview;
        let mut effects = vec![Effect::Save(self.settings.clone())];
        effects.extend(self.refresh_backups());
        effects
    }

    /// The first page's answers about the places it lists.
    pub(super) fn probed(
        &mut self,
        candidate: Candidate,
        result: Result<bool, words::Problem>,
    ) -> Vec<Effect> {
        if self.setup.probing.take().is_none() {
            return Vec::new();
        }
        match result {
            Ok(false) => return self.prepare(candidate, None, true),
            // Backups are there already: they are gone on with or looked at, never written over.
            Ok(true) => {
                let from_server = self.setup.part == Part::Server;
                return self.open_found(candidate, Part::Found { from_server });
            }
            Err(problem) => {
                self.setup.problem = Some(problem);
                if self.refused_here() {
                    self.ask_password();
                }
            }
        }
        Vec::new()
    }

    pub(super) fn probe(&mut self, candidate: Candidate) -> Vec<Effect> {
        let cancel = Cancel::new();
        self.setup.probing = Some(cancel.clone());
        self.setup.problem = None;
        self.setup.there = None;
        self.setup.probed = Some(candidate.clone());
        vec![Effect::Backups(Work::Probe { candidate, cancel })]
    }

    pub(super) fn server_connect(&mut self) -> Vec<Effect> {
        let (address, folder) = &self.setup.server;
        if self.setup.probing.is_some() {
            return Vec::new();
        }
        let Some(url) = server_url(address, folder) else {
            self.setup.problem = Some(words::Problem::new(
                fl!("no-address"),
                fl!("no-address-text"),
            ));
            return Vec::new();
        };
        self.probe(Candidate {
            place: Place {
                location: Location::new(url),
                disk: None,
                on: None,
            },
            same_disk: false,
        })
    }
}
