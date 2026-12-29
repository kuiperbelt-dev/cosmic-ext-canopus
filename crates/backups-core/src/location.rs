//! Where a repository is and how to reach it, and where this app keeps its own files.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// A repository. Holds no secrets, so it can be saved as it is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Location {
    /// As borg writes it: `/path/to/repo`, `ssh://user@host:port/path` or `user@host:path`.
    pub url: String,
    /// The SSH key to use, when it is not the one SSH picks by itself.
    #[serde(default)]
    pub ssh_key: Option<PathBuf>,
    /// The borg program on the server, when it is not `borg`.
    #[serde(default)]
    pub remote_borg: Option<String>,
    /// The whole SSH command, in place of `ssh` with this app's options. `ssh_key` is not used then.
    #[serde(default)]
    pub ssh_command: Option<String>,
    /// What the index is named after in place of the address, for a disk whose path changes from mount to mount.
    #[serde(default)]
    pub name: Option<String>,
}

impl Location {
    pub fn new(url: impl Into<String>) -> Self {
        Location {
            url: url.into(),
            ..Default::default()
        }
    }

    /// Whether the repository is reached over SSH. Such a one is only opened after `Session::allow_ssh`.
    pub fn is_remote(&self) -> bool {
        if self.url.starts_with("ssh://") {
            return true;
        }
        if self.url.starts_with('/') || self.url.starts_with("file://") {
            return false;
        }
        // user@host:path or host:path; a colon after a slash belongs to a folder name.
        match (self.url.find(':'), self.url.find('/')) {
            (Some(colon), Some(slash)) => colon < slash,
            (Some(_), None) => true,
            _ => false,
        }
    }

    /// The server's name, to say which one it is. `None` for a folder on this computer.
    pub fn host(&self) -> Option<&str> {
        let server = Server::parse(&self.url).filter(|_| self.is_remote())?;
        Some(server.host.trim_start_matches('[').trim_end_matches(']'))
    }

    /// The folder of a repository on this computer. `None` for one reached over SSH.
    pub fn local_path(&self) -> Option<&Path> {
        let path = self.url.strip_prefix("file://").unwrap_or(&self.url);
        (!self.is_remote()).then_some(Path::new(path))
    }

    /// The host of a repository on a server, and its folder there without the leading slash or `~`.
    pub fn server(&self) -> Option<(&str, String)> {
        let server = self.is_remote().then(|| Server::parse(&self.url))??;
        let folder = server.path.get(1..).unwrap_or_default().join("/");
        Some((server.host, folder))
    }

    /// Whether both are one repository, however the addresses are written. What an address leaves open, the user or the
    /// port, may be in SSH's own settings, so it counts as the same.
    pub fn same_place(&self, other: &Location) -> bool {
        match (self.local_path(), other.local_path()) {
            (Some(one), Some(two)) => same_folder(one, two),
            (None, None) => {
                let (Some(one), Some(two)) = (Server::parse(&self.url), Server::parse(&other.url))
                else {
                    return self.url == other.url;
                };
                let open = |one: Option<&str>, two: Option<&str>| match (one, two) {
                    (Some(one), Some(two)) => one == two,
                    _ => true,
                };
                one.host.eq_ignore_ascii_case(two.host)
                    && open(one.user, two.user)
                    && open(one.port, two.port)
                    && one.path == two.path
            }
            _ => false,
        }
    }

    /// The name of this repository's folder in the app's data. Made from the address, so that the index is found
    /// without asking the server.
    pub(crate) fn key(&self) -> String {
        let url = self
            .name
            .as_deref()
            .unwrap_or(&self.url)
            .trim_end_matches('/');
        let url = url.strip_prefix("file://").unwrap_or(url);
        Sha256::digest(url.as_bytes())[..12]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }
}

/// Through links and other mounts of the same folder too.
fn same_folder(one: &Path, two: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let id = |path: &Path| std::fs::metadata(path).map(|m| (m.dev(), m.ino())).ok();
    if let (Some(one), Some(two)) = (id(one), id(two)) {
        return one == two;
    }
    // A folder that is not there now is compared by where it would be.
    let real = |path: &Path| {
        path.ancestors()
            .find_map(|a| Some(a.canonicalize().ok()?.join(path.strip_prefix(a).ok()?)))
            .unwrap_or_else(|| path.into())
    };
    real(one).components().eq(real(two).components())
}

/// The parts of an address of a server.
pub(crate) struct Server<'a> {
    pub user: Option<&'a str>,
    pub host: &'a str,
    pub port: Option<&'a str>,
    path: Vec<&'a str>,
}

impl Server<'_> {
    pub fn parse(url: &str) -> Option<Server<'_>> {
        let (place, port, path) = match url.strip_prefix("ssh://") {
            Some(rest) => {
                let (place, path) = rest.split_at(rest.find('/')?);
                // In `[::1]:22` only the last colon is before a port.
                match place.rsplit_once(':') {
                    Some((name, port)) if !port.contains(']') => (name, Some(port), path),
                    _ => (place, None, path),
                }
            }
            None => {
                let from = url.find(']').unwrap_or(0);
                let colon = from + url[from..].find(':')?;
                (&url[..colon], None, &url[colon + 1..])
            }
        };
        let (user, host) = match place.rsplit_once('@') {
            Some((user, host)) => (Some(user), host),
            None => (None, place),
        };
        // `/./x` and `/~/x` after `ssh://`, and `x`, `./x` and `~/x` after `host:`, are below the user's home there.
        let home = path.trim_start_matches('/');
        let below_home = !path.starts_with('/') || home.starts_with("./") || home.starts_with("~/");
        let parts = path.split('/').filter(|p| !matches!(*p, "" | "."));
        let path = match below_home {
            true => std::iter::once("~")
                .chain(parts.skip_while(|p| *p == "~"))
                .collect(),
            false => std::iter::once("/").chain(parts).collect(),
        };
        Some(Server {
            user,
            host,
            port,
            path,
        })
    }
}

/// The folders this app writes to. Everything it writes is below these, readable only by the user.
#[derive(Clone, Debug)]
pub struct AppDirs {
    /// The indexes and what borg remembers about known repositories.
    pub data: PathBuf,
    /// Things that can go at any time.
    pub cache: PathBuf,
}

impl AppDirs {
    /// `cosmic-ext-canopus` below the user's XDG folders. `None` without a home folder.
    pub fn from_env() -> Option<Self> {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let dir = |var: &str, fallback: &str| {
            std::env::var_os(var)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .or_else(|| Some(home.as_ref()?.join(fallback)))
                .map(|p| p.join("cosmic-ext-canopus"))
        };
        Some(AppDirs {
            data: dir("XDG_DATA_HOME", ".local/share")?,
            cache: dir("XDG_CACHE_HOME", ".cache")?,
        })
    }

    /// Both folders below one, for tests.
    pub fn below(dir: &Path) -> Self {
        AppDirs {
            data: dir.join("data"),
            cache: dir.join("cache"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_place_in_other_words() {
        let temp = tempfile::tempdir().unwrap();
        let top = temp.path().to_str().unwrap();
        std::fs::create_dir(temp.path().join("repo")).unwrap();
        std::os::unix::fs::symlink(top, temp.path().join("link")).unwrap();
        let same = |one: &str, two: &str| {
            let (one, two) = (Location::new(one), Location::new(two));
            assert_eq!(one.same_place(&two), two.same_place(&one));
            one.same_place(&two)
        };
        for name in ["repo", "gone"] {
            let ours = format!("{top}/{name}");
            for theirs in [
                format!("{top}/{name}/"),
                format!("file://{top}/{name}"),
                format!("{top}/link/{name}"),
                format!("{top}/./{name}"),
                format!("{top}//{name}"),
            ] {
                assert!(same(&ours, &theirs), "{theirs}");
            }
            assert!(!same(&ours, &format!("{top}/{name}2")));
            assert!(!same(&ours, &format!("nas:{top}/{name}")));
        }
        for (one, two) in [
            ("ssh://nas/./borg", "nas:borg"),
            ("ssh://nas/~/borg", "nas:./borg/"),
            ("ssh://ada@NAS:2222/./borg", "ada@nas:borg"),
            ("ssh://nas/srv/borg", "nas:/srv//borg"),
            ("ssh://[::1]:22/srv/borg", "[::1]:/srv/borg"),
        ] {
            assert!(same(one, two), "{one} {two}");
        }
        for (one, two) in [
            ("nas:borg", "nas:/borg"),
            ("nas:borg", "nas2:borg"),
            ("ada@nas:borg", "eve@nas:borg"),
            ("ssh://nas:22/borg", "ssh://nas:23/borg"),
            ("nas:borg", "nas:borg/x"),
        ] {
            assert!(!same(one, two), "{one} {two}");
        }
    }

    #[test]
    fn a_trailing_slash_is_the_same_repository() {
        assert_eq!(
            Location::new("/srv/borg/").key(),
            Location::new("file:///srv/borg").key()
        );
        assert_ne!(
            Location::new("/srv/borg").key(),
            Location::new("/srv/borg2").key()
        );
    }
}
