//! Other programs that back this computer up on their own, told by reading their settings, timers and autostart.
//! Nothing of theirs is written, and none of them is started or asked.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use backups_core::Location;

use crate::{Homes, Install, Program, Schedule, dconf, find, read};

/// A program that is set to back up by itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rival {
    pub program: Program,
    pub install: Install,
    /// The Borg repositories it backs up to. Empty for a program that does not use Borg.
    pub places: Vec<Location>,
    /// What its destination is called, where that can be told.
    pub to: Option<String>,
    /// How often it backs up, where that is one schedule for all of them and can be told.
    pub every: Option<Schedule>,
}

/// The programs that back up on their own now.
pub fn rivals(homes: &Homes) -> Vec<Rival> {
    [vorta(homes), pika(homes), deja_dup(homes), borgmatic(homes)]
        .into_iter()
        .flatten()
        .collect()
}

/// The short name of a place: the disk's for one on a removable disk, the computer's for a server, else the folder's.
fn short(location: &Location) -> Option<String> {
    let Some(path) = location.local_path() else {
        let url = location.url.strip_prefix("ssh://").unwrap_or(&location.url);
        let host = url.split(['/', ':']).next()?;
        let host = host.rsplit('@').next()?;
        return (!host.is_empty()).then(|| host.to_owned());
    };
    let mut parts = path.iter().filter_map(|p| p.to_str()).skip(1);
    let disk = match parts.next() {
        Some("media") => parts.nth(1),
        Some("run") if parts.next() == Some("media") => parts.nth(1),
        _ => None,
    };
    let name = disk.or_else(|| path.file_name().and_then(|n| n.to_str()));
    name.map(str::to_owned)
}

/// Whether a process of this user runs the program.
pub fn running(program: Program, homes: &Homes) -> bool {
    let name = match program {
        Program::Vorta => "vorta",
        Program::Pika => "pika-backup",
        Program::DejaDup => "deja-dup",
        Program::Borgmatic => "borgmatic",
    };
    // What cannot be looked at is not called stopped.
    runs_one(homes, &[name]).unwrap_or(true)
}

/// Whether a process of this user is one of these programs. `None` where the processes cannot be looked at.
pub(crate) fn runs_one(homes: &Homes, names: &[&str]) -> Option<bool> {
    let owner = fs::metadata(&homes.home).map(|m| m.uid()).ok();
    let processes = fs::read_dir(homes.root.join("proc")).ok()?;
    Some(processes.flatten().any(|process| {
        let ours = process.metadata().map(|m| m.uid()).ok() == owner;
        let line = ours.then(|| fs::read(process.path().join("cmdline")).ok());
        line.flatten()
            .is_some_and(|line| names.iter().any(|name| runs(&line, name)))
    }))
}

/// Whether a command line is the program's: itself, or a Python or Mono that runs it.
fn runs(cmdline: &[u8], name: &str) -> bool {
    let mut words = cmdline.split(|b| *b == 0);
    let is = |word: &[u8]| {
        let file = Path::new(std::str::from_utf8(word).unwrap_or_default()).file_name();
        file.is_some_and(|f| f == name)
    };
    let first = words.next().unwrap_or_default();
    if is(first) {
        return true;
    }
    let python = Path::new(std::str::from_utf8(first).unwrap_or_default())
        .file_name()
        .and_then(|f| f.to_str())
        .is_some_and(|f| f.starts_with("python") || f == "mono");
    let second = words.next().unwrap_or_default();
    python && (is(second) || second == b"-m" && words.next() == Some(name.as_bytes()))
}

fn vorta(homes: &Homes) -> Option<Rival> {
    let mut found: Option<Rival> = None;
    for source in find(homes) {
        let Ok(imported) = read(&source, homes) else {
            continue;
        };
        for profile in imported.profiles {
            if profile.schedule == Schedule::Off {
                continue;
            }
            let Some(location) = profile.location else {
                continue;
            };
            let rival = found.get_or_insert_with(|| Rival {
                program: Program::Vorta,
                install: source.install,
                places: Vec::new(),
                to: short(&location),
                every: Some(profile.schedule.clone()),
            });
            if rival.every.as_ref() != Some(&profile.schedule) {
                rival.every = None;
            }
            rival.places.push(location);
        }
    }
    // Its schedule runs only while it does.
    found.filter(|_| running(Program::Vorta, homes))
}

/// How a program with this name and Flatpak ID is installed.
fn installed(homes: &Homes, name: &str, id: &str) -> Option<Install> {
    if homes.root.join("usr/bin").join(name).exists() {
        return Some(Install::Package);
    }
    let system = homes.root.join("var/lib/flatpak/app");
    let user = homes.data.join("flatpak/app");
    [system, user]
        .iter()
        .any(|apps| apps.join(id).exists())
        .then_some(Install::Flatpak)
}

pub const PIKA_ID: &str = "org.gnome.World.PikaBackup";
const DEJA_DUP_ID: &str = "org.gnome.DejaDup";

/// Where an installed program keeps its settings.
fn config_of(homes: &Homes, install: Install, id: &str) -> PathBuf {
    match install {
        Install::Package => homes.config.clone(),
        Install::Flatpak => homes.home.join(".var/app").join(id).join("config"),
    }
}

/// Pika Backup: `backup.json`, a list of backups, each with its repository and schedule.
fn pika(homes: &Homes) -> Option<Rival> {
    let install = installed(homes, "pika-backup", PIKA_ID)?;
    let file = config_of(homes, install, PIKA_ID).join("pika-backup/backup.json");
    let json: serde_json::Value = serde_json::from_slice(&fs::read(file).ok()?).ok()?;
    let mut rival: Option<Rival> = None;
    for backup in json.as_array()? {
        if backup["schedule"]["enabled"].as_bool() != Some(true) {
            continue;
        }
        let repo = &backup["repo"];
        let location = match repo["type"].as_str() {
            Some("Remote") => repo["uri"].as_str().map(Location::new),
            Some("Local") => repo["path"].as_str().map(|path| {
                let mount = repo["mount_path"].as_str().unwrap_or("/");
                Location::new(Path::new(mount).join(path).display().to_string())
            }),
            _ => None,
        };
        let title = backup["title"].as_str().filter(|t| !t.is_empty());
        let disk = repo["mount_name"].as_str().filter(|t| !t.is_empty());
        let to = title
            .or(disk)
            .map(str::to_owned)
            .or_else(|| location.as_ref().and_then(short));
        let rival = rival.get_or_insert_with(|| Rival {
            program: Program::Pika,
            install,
            places: Vec::new(),
            to,
            every: None,
        });
        rival.places.extend(location);
    }
    rival
}

/// Déjà Dup: its GSettings, in dconf or, for the Flatpak, in a key file.
fn deja_dup(homes: &Homes) -> Option<Rival> {
    let install = installed(homes, "deja-dup", DEJA_DUP_ID)?;
    let config = config_of(homes, install, DEJA_DUP_ID);
    let settings = match install {
        Install::Package => dconf::read(&fs::read(config.join("dconf/user")).ok()?),
        Install::Flatpak => {
            let file = config.join("glib-2.0/settings/keyfile");
            dconf::keyfile(&fs::read_to_string(file).ok()?)
        }
    };
    let get = |key: &str| {
        let key = format!("/org/gnome/deja-dup/{key}");
        settings.get(&key).map(String::as_str)
    };
    if get("periodic") != Some("true") {
        return None;
    }
    let text = |key| get(key).filter(|t| !t.is_empty()).map(str::to_owned);
    let to = match get("backend") {
        Some("drive") => text("drive/name"),
        Some("google") => Some("Google Drive".into()),
        Some("microsoft") => Some("OneDrive".into()),
        Some("local") => text("local/folder")
            .and_then(|f| Path::new(&f).file_name()?.to_str().map(str::to_owned)),
        Some("remote") => text("remote/uri").and_then(|uri| {
            let host = uri.split_once("://")?.1.split('/').next()?;
            Some(host.rsplit('@').next()?.to_owned())
        }),
        _ => None,
    };
    Some(Rival {
        program: Program::DejaDup,
        install,
        places: Vec::new(),
        to,
        every: None,
    })
}

/// borgmatic: the repositories in the configuration files that an enabled timer or a cron file runs.
fn borgmatic(homes: &Homes) -> Option<Rival> {
    const TIMER: &str = "timers.target.wants/borgmatic.timer";
    let root = &homes.root;
    let enabled = |file: PathBuf| file.symlink_metadata().is_ok();
    let system = enabled(root.join("etc/systemd/system").join(TIMER))
        || enabled(root.join("etc/cron.d/borgmatic"));
    let user = enabled(homes.config.join("systemd/user").join(TIMER));
    let mut files = Vec::new();
    for (on, folder) in [(system, root.join("etc")), (user, homes.config.clone())] {
        if !on {
            continue;
        }
        files.push(folder.join("borgmatic/config.yaml"));
        let more = fs::read_dir(folder.join("borgmatic.d")).into_iter();
        files.extend(more.flatten().flatten().map(|entry| entry.path()));
    }
    let places: Vec<Location> = files
        .iter()
        .filter_map(|file| fs::read_to_string(file).ok())
        .flat_map(|text| repositories(&text))
        .map(Location::new)
        .collect();
    (system || user).then(|| Rival {
        program: Program::Borgmatic,
        install: Install::Package,
        to: places.first().and_then(short),
        places,
        every: None,
    })
}

/// The entries of the `repositories:` list of a borgmatic configuration, as paths or addresses.
fn repositories(yaml: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut list = None;
    for line in yaml.lines() {
        let text = line.trim_start();
        let indent = line.len() - text.len();
        if text.is_empty() || text.starts_with('#') {
            continue;
        }
        if let Some(key) = list {
            if indent > key || indent == key && text.starts_with('-') {
                let item = text.strip_prefix('-').map_or(text, str::trim_start);
                let (entry, keyed) = match item.strip_prefix("path:") {
                    Some(path) => (path, true),
                    None => (item, false),
                };
                // Another key of the same entry, such as `label:`, is not a repository.
                if keyed || text.starts_with('-') && !entry.contains(": ") {
                    let entry = entry.split(" #").next().unwrap_or_default().trim();
                    found.push(entry.trim_matches(['"', '\'']).to_owned());
                }
                continue;
            }
            list = None;
        }
        if text == "repositories:" {
            list = Some(indent);
        }
    }
    found
}
