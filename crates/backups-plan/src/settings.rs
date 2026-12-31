//! `backups.json`: what is backed up, where to, and when. The window writes it, the runner reads it. No secrets.

use std::fmt;
use std::path::{Path, PathBuf};

use backups_core::{ArchiveId, Location, Time};
use backups_import::Source;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{Keep, Mounts, Schedule, Skip, write_private};

/// The version of the file that this code writes and reads.
pub const VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub version: u32,
    pub sets: Vec<Set>,
}

/// Why the settings cannot be used. Nothing runs then, and nothing is put in their place.
#[derive(Debug)]
pub enum Broken {
    /// Not readable, or not settings.
    Unreadable(String),
    /// Written by a newer version of the app.
    Newer(u32),
}

impl fmt::Display for Broken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Broken::Unreadable(why) => write!(f, "the settings cannot be read: {why}"),
            Broken::Newer(v) => write!(f, "the settings are of a newer version ({v})"),
        }
    }
}

impl std::error::Error for Broken {}

impl Settings {
    /// `Ok(None)` when there is no file.
    pub fn load(file: &Path) -> Result<Option<Settings>, Broken> {
        let text = match std::fs::read(file) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(Broken::Unreadable(e.kind().to_string())),
        };
        let broken = |e: serde_json::Error| Broken::Unreadable(e.to_string());
        // The version first: a newer file need not have the shape of this one.
        #[derive(Deserialize)]
        struct Versioned {
            version: u32,
        }
        let Versioned { version } = serde_json::from_slice(&text).map_err(broken)?;
        if version > VERSION {
            return Err(Broken::Newer(version));
        }
        if version != VERSION {
            return Err(Broken::Unreadable(format!("version {version}")));
        }
        serde_json::from_slice(&text).map(Some).map_err(broken)
    }

    /// Writes aside and renames, readable by the user only.
    pub fn save(&self, file: &Path) -> std::io::Result<()> {
        write_private(file, &serde_json::to_vec_pretty(self)?)
    }
}

/// The 8 random characters that tell a set's archives from all others.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetId(pub String);

impl SetId {
    pub fn random() -> SetId {
        SetId::from_bytes(&random_bytes::<8>())
    }

    fn from_bytes(bytes: &[u8]) -> SetId {
        const LETTERS: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";
        SetId(
            bytes
                .iter()
                .take(8)
                .map(|b| LETTERS[(b % 32) as usize] as char)
                .collect(),
        )
    }
}

/// One folder list, one place, one schedule.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Set {
    pub id: SetId,
    /// Other ids this computer has used for the set. Their backups count as the set's.
    #[serde(default)]
    pub former: Vec<SetId>,
    /// A hash of the machine id of the computer that the set is for.
    pub machine: String,
    /// The host names this computer has had, as borg records them. The last is the one now.
    pub hosts: Vec<String>,
    /// How our archive names begin: `Backups`, or `_Backups` when another program's rule would take the former.
    pub prefix: String,
    pub place: Place,
    pub roots: Vec<PathBuf>,
    pub skip: Skip,
    pub schedule: Schedule,
    pub keep: Keep,
    /// The rule whose removal the user said yes to, when it takes more than half of the backups.
    pub keep_confirmed: Option<Keep>,
    /// When the rule was last changed. Nothing is removed until an hour later.
    pub keep_changed: Option<Time>,
    /// The backup with far fewer files than the one before that the user said is right.
    pub fewer_ok: Option<ArchiveId>,
    pub maker: Maker,
    /// As borg's `--compression` takes it.
    pub compression: String,
    /// Back up over a metered network too.
    pub metered: bool,
    /// The repository was imported without encryption.
    pub unencrypted: bool,
    /// Host and label of the series before, which ours go on.
    pub continues: Option<(String, String)>,
    /// The recovery key was copied or saved.
    pub key_saved: bool,
    /// The repository was there before this set. It is never made.
    #[serde(default)]
    pub made: bool,
    /// Folders without files that the user said are right, each with the time of the last backup that has files of it,
    /// as in `Missing`, or 0 when none is known.
    #[serde(default)]
    pub empty_ok: Vec<(PathBuf, Time)>,
    /// Folders inside the chosen ones whose disk may be away: nothing is said of it then.
    #[serde(default)]
    pub may_be_away: Vec<PathBuf>,
    /// Backups dated in the future that the user said are not to count: see `counting`.
    #[serde(default)]
    pub not_counted: Vec<ArchiveId>,
    /// Backups the user asked to have deleted. The runner deletes those that are ours and not the newest.
    #[serde(default)]
    pub unwanted: Vec<ArchiveId>,
}

impl Set {
    /// A new set for this computer, with a random id and the usual schedule, rules and keeping.
    pub fn new(place: Place, roots: Vec<PathBuf>, machine: String, host: String) -> Set {
        Set {
            id: SetId::random(),
            former: Vec::new(),
            machine,
            hosts: vec![host],
            prefix: "Backups".into(),
            place,
            roots,
            skip: Skip::usual(),
            schedule: Schedule::default(),
            keep: Keep::STANDARD,
            keep_confirmed: None,
            keep_changed: None,
            fewer_ok: None,
            maker: Maker::Us,
            compression: "zstd,3".into(),
            metered: false,
            unencrypted: false,
            continues: None,
            key_saved: false,
            made: false,
            empty_ok: Vec::new(),
            may_be_away: Vec::new(),
            not_counted: Vec::new(),
            unwanted: Vec::new(),
        }
    }

    /// Makes the set this computer's, in memory: returns whether it changed. With another machine the set id is another
    /// one, so that two computers with a copied home do not share archives, and a new host name is added to `hosts`.
    /// The result is for naming only and is not to be saved: the keyring entry is under the id as saved.
    pub fn claim(&mut self, machine: &str, host: &str) -> bool {
        let mut changed = false;
        if self.machine != machine {
            // Made from the old id and the machine, so that it is the same each time without being written down.
            let digest = Sha256::digest(format!("{}\n{machine}", self.id.0));
            self.id = SetId::from_bytes(&digest);
            self.machine = machine.into();
            self.former.clear();
            self.hosts.clear();
            changed = true;
        }
        if self.hosts.last().is_none_or(|h| h != host) {
            self.hosts.retain(|h| h != host);
            self.hosts.push(host.into());
            changed = true;
        }
        changed
    }
}

/// A hash of this computer's machine id. `None` when it cannot be read. Saved settings hold it: with other words in it,
/// every computer would look like another one to its own backups.
pub fn machine() -> Option<String> {
    let id = ["/etc/machine-id", "/var/lib/dbus/machine-id"]
        .iter()
        .find_map(|p| std::fs::read_to_string(p).ok())?;
    let digest = Sha256::digest(format!("cosmic-ext-canopus\n{}", id.trim()));
    Some(digest[..16].iter().map(|b| format!("{b:02x}")).collect())
}

/// The host name, as borg records it.
pub fn host() -> String {
    let name = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
    name.trim().to_string()
}

/// From the system's source of random numbers.
pub(crate) fn random_bytes<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    let mut done = 0;
    while done < N {
        // SAFETY: the pointer and length are of the rest of `bytes`.
        let got = unsafe { libc::getrandom(bytes[done..].as_mut_ptr().cast(), N - done, 0) };
        match usize::try_from(got) {
            Ok(got) => done += got,
            // Without random numbers no key may be made.
            Err(_) if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted => {
            }
            Err(_) => panic!("the system gives no random numbers"),
        }
    }
    bytes
}

/// Where the repository is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    pub location: Location,
    /// On a disk that is mounted in different places.
    pub disk: Option<Disk>,
    /// What a plain folder is on, as `Mounts::on` told when it was chosen.
    #[serde(default)]
    pub on: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Disk {
    /// The id of the file system.
    pub uuid: String,
    /// What people call the disk.
    pub label: String,
    /// The repository's folder, from the top of the file system.
    pub folder: PathBuf,
}

impl Place {
    /// Where the repository is now. `None` while its disk is not mounted.
    pub fn find(&self, mounts: &Mounts) -> Option<Location> {
        let Some(disk) = &self.disk else {
            return Some(self.location.clone());
        };
        let path = mounts
            .list
            .iter()
            .filter(|m| m.uuid.as_deref() == Some(&disk.uuid))
            .find_map(|m| Some(m.point.join(disk.folder.strip_prefix(&m.root).ok()?)))?;
        Some(disk.location(path.to_str()?, self.location.clone()))
    }
}

impl Disk {
    /// `of` while the repository is at `url`. The name is the same wherever that is, so that there is one index for it.
    pub fn location(&self, url: &str, of: Location) -> Location {
        Location {
            url: url.to_string(),
            name: Some(format!("disk:{}:{}", self.uuid, self.folder.display())),
            ..of
        }
    }
}

impl Place {
    /// Whether `location`, where the place is now, is on the disk it was chosen on. While a disk is not mounted, the
    /// folder it is mounted on is one like any other.
    pub fn is_there(&self, location: &Location, mounts: &Mounts) -> bool {
        let Some(path) = location.local_path() else {
            return true;
        };
        if let Some(disk) = &self.disk {
            return mounts
                .of(path)
                .is_some_and(|m| m.uuid.as_deref() == Some(disk.uuid.as_str()));
        }
        self.on.is_none() || self.on == mounts.on(path)
    }
}

/// Who makes the backups of this set.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Maker {
    Us,
    Other(Source),
}
