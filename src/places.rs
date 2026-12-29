//! What a picked folder or an address is: a folder here or on a server, and the backups that stand in it.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use backups_core::Location;
use backups_plan::Mounts;
use backups_plan::network::{ServerFolder, Target, gvfs_folders, target};

use crate::words::{self, Problem};

/// Where a folder from the file chooser is.
#[derive(Clone, Debug)]
pub enum Picked {
    /// Here, or on a share that the system mounted: a folder like any other.
    Folder(PathBuf),
    /// Below a server that Files connected: Borg reaches it by its address.
    Server {
        folder: ServerFolder,
        /// The picked folder is the backups themselves.
        is_repository: bool,
        /// The names of computers' backups in it.
        others: Vec<String>,
    },
    Refused(Problem),
}

/// Looks at the picked folder. It may be on a slow server: not for the window's thread.
pub fn picked(path: PathBuf) -> Picked {
    let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let gvfs = gvfs_folders(var("XDG_RUNTIME_DIR").as_deref(), var("HOME").as_deref());
    match target(&path, &gvfs, &Mounts::read()) {
        Ok(Target::Local | Target::Mounted { .. }) => Picked::Folder(path),
        Ok(Target::Server(folder)) => Picked::Server {
            folder,
            is_repository: is_repository(&path),
            others: backups_in(&path)
                .iter()
                .filter_map(|p| Some(p.file_name()?.to_str()?.to_owned()))
                .collect(),
        },
        Ok(Target::Share { kind, .. }) => Picked::Refused(words::share_refused(kind)),
        Err(why) => Picked::Refused(words::unusable(why)),
    }
}

/// Whether `folder` holds the files of a Borg repository.
pub fn is_repository(folder: &Path) -> bool {
    let mut start = [0; 12];
    fs::File::open(folder.join("config"))
        .and_then(|mut f| f.read_exact(&mut start))
        .is_ok()
        && &start == b"[repository]"
        && folder.join("data").is_dir()
}

/// The backups of computers in `folder`, the most recently changed first.
pub fn backups_in(folder: &Path) -> Vec<PathBuf> {
    let mut found: Vec<(std::time::SystemTime, PathBuf)> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("Backups-"))
        .map(|e| e.path())
        .filter(|p| is_repository(p))
        .map(|p| {
            // Borg writes its index anew with every backup.
            let changed = fs::metadata(&p).and_then(|m| m.modified());
            (changed.unwrap_or(std::time::UNIX_EPOCH), p)
        })
        .collect();
    found.sort_by(|a, b| b.cmp(a));
    found.into_iter().map(|(_, p)| p).collect()
}

/// The folder on the server that the app's key for `location` may reach, as the server names it: the one that holds a
/// computer's backups, else the backups' own.
pub fn key_folder(location: &Location) -> Option<String> {
    let url = &location.url;
    let path = match url.strip_prefix("ssh://") {
        Some(rest) => {
            let path = &rest[rest.find('/')?..];
            // `/~/x` and `/./x` are below the user's home.
            path.strip_prefix("/~/")
                .or_else(|| path.strip_prefix("/./"))
                .unwrap_or(path)
        }
        None => {
            let from = url.find(']').unwrap_or(0);
            &url[from + url[from..].find(':')? + 1..]
        }
    };
    let path = path.trim_end_matches('/');
    let folder = match path.rsplit_once('/') {
        Some((above, name)) if name.starts_with("Backups-") => match above {
            "" => "/",
            above => above,
        },
        None if path.starts_with("Backups-") || path.is_empty() => ".",
        _ => path,
    };
    Some(folder.to_owned())
}
