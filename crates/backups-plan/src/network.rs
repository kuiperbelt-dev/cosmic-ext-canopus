//! From a folder picked in a file chooser to where the backups go on the network.
//!
//! A server that is connected in Files is a folder below the gvfs folder, named for what is connected, such as
//! `sftp:host=nas,user=ada,port=2222`. Borg does not go through that folder: an SFTP server becomes the SSH address
//! that Borg talks to by itself. Nothing here touches the disk or the network.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};

use backups_core::Location;

use crate::Mounts;

/// What kind of share a folder is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShareKind {
    /// A Windows share (SMB, CIFS).
    Smb,
    Nfs,
    Webdav,
    Ftp,
    Afp,
    /// A phone, a camera, an online drive and the like.
    Other,
}

/// Where a picked folder is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// Not on the network as far as this can tell: a folder like any other.
    Local,
    /// A folder on a server with SSH, which Borg reaches by itself.
    Server(ServerFolder),
    /// A share that Files connected. Backups cannot go there yet.
    Share { kind: ShareKind, server: String },
    /// A network share that the system mounted (`/proc/self/mountinfo`). It works as a folder.
    Mounted { kind: ShareKind, server: String },
}

/// A folder on an SSH server. All parts can stand in an address as they are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerFolder {
    /// `None` where SSH decides.
    pub user: Option<String>,
    /// Without brackets, also for IPv6.
    pub host: String,
    pub port: Option<u16>,
    /// From the top of the server's file system, starting with `/`.
    pub folder: String,
}

/// Why a folder of a connected server cannot be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unusable {
    /// The server's name, such as an IPv6 address with a zone (`%eth0`).
    Host,
    User,
    Port,
    /// The folder's name: Borg reads `::` and a leading `~` as something else, and it must be text on one line.
    Folder,
}

impl ServerFolder {
    fn bracketed(&self) -> String {
        match self.host.contains(':') {
            true => format!("[{}]", self.host),
            false => self.host.clone(),
        }
    }

    /// `user@host`, to say which server it is.
    pub fn server(&self) -> String {
        match &self.user {
            Some(user) => format!("{user}@{}", self.host),
            None => self.host.clone(),
        }
    }

    /// The repository `name` in this folder, or the folder itself when `name` is empty, as Borg takes it.
    pub fn location(&self, name: &str) -> Location {
        let user = self
            .user
            .as_ref()
            .map(|u| format!("{u}@"))
            .unwrap_or_default();
        let port = self.port.map(|p| format!(":{p}")).unwrap_or_default();
        let folder = match name {
            "" => self.folder.clone(),
            name => format!("{}/{name}", self.folder.trim_end_matches('/')),
        };
        Location::new(format!("ssh://{user}{}{port}{folder}", self.bracketed()))
    }
}

/// The folders below which Files' connected servers are: `runtime` is `XDG_RUNTIME_DIR`.
pub fn gvfs_folders(runtime: Option<&Path>, home: Option<&Path>) -> Vec<PathBuf> {
    let now = runtime.filter(|p| p.is_absolute()).map(|p| p.join("gvfs"));
    let older = home.filter(|p| p.is_absolute()).map(|p| p.join(".gvfs"));
    now.into_iter().chain(older).collect()
}

/// Where the picked folder `chosen` is. `gvfs` as [`gvfs_folders`] gives it, `mounts` from `mountinfo`.
pub fn target(chosen: &Path, gvfs: &[PathBuf], mounts: &Mounts) -> Result<Target, Unusable> {
    let below = gvfs.iter().find_map(|base| chosen.strip_prefix(base).ok());
    if let Some(below) = below {
        let mut parts = below.components();
        let Some(Component::Normal(connected)) = parts.next() else {
            return Ok(Target::Local);
        };
        return connected_server(connected, parts.as_path());
    }
    Ok(mounted(chosen, mounts).unwrap_or(Target::Local))
}

fn mounted(chosen: &Path, mounts: &Mounts) -> Option<Target> {
    let mount = mounts.of(chosen)?;
    let source = mount.source.to_string_lossy();
    let (kind, server) = match mount.fstype.as_str() {
        // `host:/export`, `[fe80::1]:/export`
        "nfs" | "nfs4" => (ShareKind::Nfs, source.split_once(":/")?.0),
        // `//server/share`
        "cifs" | "smb3" | "smbfs" => (
            ShareKind::Smb,
            source.trim_start_matches('/').split('/').next()?,
        ),
        _ => return None,
    };
    let server = server.trim_start_matches('[').trim_end_matches(']').into();
    Some(Target::Mounted { kind, server })
}

/// `connected` is `type:key=value,key=value`, with `%XX` in the values.
fn connected_server(connected: &OsStr, inside: &Path) -> Result<Target, Unusable> {
    let bytes = connected.as_bytes();
    let colon = bytes.iter().position(|b| *b == b':');
    let (kind, rest) = bytes.split_at(colon.unwrap_or(bytes.len()));
    let value = |key: &str| {
        rest.get(1..)
            .unwrap_or_default()
            .split(|b| *b == b',')
            .find_map(|pair| pair.strip_prefix(key.as_bytes())?.strip_prefix(b"="))
            .map(decoded)
    };
    let kind = match kind {
        b"sftp" => return ssh(value("host"), value("user"), value("port"), inside),
        b"smb-share" | b"smb-server" | b"smb-network" => ShareKind::Smb,
        b"nfs" => ShareKind::Nfs,
        b"dav" | b"davs" => ShareKind::Webdav,
        b"ftp" | b"ftps" | b"ftpis" => ShareKind::Ftp,
        b"afp-volume" | b"afp-server" => ShareKind::Afp,
        _ => ShareKind::Other,
    };
    let server = value("server")
        .or_else(|| value("host"))
        .unwrap_or_default();
    let server = String::from_utf8_lossy(&server).into_owned();
    Ok(Target::Share { kind, server })
}

fn ssh(
    host: Option<Vec<u8>>,
    user: Option<Vec<u8>>,
    port: Option<Vec<u8>>,
    inside: &Path,
) -> Result<Target, Unusable> {
    // A dash at the start would make the name an option of `ssh`.
    let plain = |text: &str| {
        !text.is_empty() && !text.starts_with('-') && !text.chars().any(char::is_control)
    };
    let host = String::from_utf8(host.ok_or(Unusable::Host)?).map_err(|_| Unusable::Host)?;
    let host = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(&host)
        .to_string();
    let fits = match host.contains(':') {
        true => host
            .chars()
            .all(|c| c.is_ascii_hexdigit() || ":.".contains(c)),
        false => !host.contains(|c: char| c.is_whitespace() || "/@%[]".contains(c)),
    };
    if !plain(&host) || !fits {
        return Err(Unusable::Host);
    }
    let user = match user {
        None => None,
        Some(user) => {
            let user = String::from_utf8(user).map_err(|_| Unusable::User)?;
            if !plain(&user) || user.contains(['@', ':', '/']) {
                return Err(Unusable::User);
            }
            Some(user)
        }
    };
    let port = match port {
        None => None,
        Some(port) => {
            let port = std::str::from_utf8(&port).ok().and_then(|p| p.parse().ok());
            Some(port.filter(|p| *p != 0).ok_or(Unusable::Port)?)
        }
    };
    let mut folder = String::new();
    for part in inside.components() {
        let Component::Normal(name) = part else {
            return Err(Unusable::Folder);
        };
        let name = name.to_str().ok_or(Unusable::Folder)?;
        // `/~x` is a home folder to Borg.
        if (folder.is_empty() && name.starts_with('~')) || name.chars().any(char::is_control) {
            return Err(Unusable::Folder);
        }
        folder.push('/');
        folder.push_str(name);
    }
    // Borg reads what follows `::` as the name of a backup.
    if folder.contains("::") {
        return Err(Unusable::Folder);
    }
    if folder.is_empty() {
        folder.push('/');
    }
    Ok(Target::Server(ServerFolder {
        user,
        host,
        port,
        folder,
    }))
}

/// `%XX` as bytes; a `%` that is not followed by two hex digits stays.
fn decoded(value: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(value.len());
    let mut i = 0;
    while i < value.len() {
        let hex = value
            .get(i + 1..i + 3)
            .filter(|h| value[i] == b'%' && h.iter().all(u8::is_ascii_hexdigit))
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match hex {
            Some(byte) => {
                out.push(byte);
                i += 3;
            }
            None => {
                out.push(value[i]);
                i += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const GVFS: &str = "/run/user/1000/gvfs";

    fn at(path: &str) -> Result<Target, Unusable> {
        let gvfs = gvfs_folders(
            Some(Path::new("/run/user/1000")),
            Some(Path::new("/home/ada")),
        );
        target(Path::new(path), &gvfs, &Mounts::default())
    }

    fn url(below: &str) -> Result<String, Unusable> {
        match at(&format!("{GVFS}/{below}"))? {
            Target::Server(folder) => Ok(folder.location("").url),
            other => panic!("{below}: {other:?}"),
        }
    }

    #[test]
    fn an_sftp_folder_becomes_the_address_borg_takes() {
        for (below, address) in [
            (
                "sftp:host=nas,user=ada,port=2222/srv/backup",
                "ssh://ada@nas:2222/srv/backup",
            ),
            (
                "sftp:host=nas/home/ada/backups",
                "ssh://nas/home/ada/backups",
            ),
            ("sftp:user=ada,host=nas.lan/", "ssh://ada@nas.lan/"),
            ("sftp:host=nas", "ssh://nas/"),
            (
                "sftp:host=fd00%3A%3A5,user=ada/srv/b",
                "ssh://ada@[fd00::5]/srv/b",
            ),
            ("sftp:host=%5B%3A%3A1%5D,port=22/srv", "ssh://[::1]:22/srv"),
            (
                "sftp:host=nas,user=DOM%5Cada%20l/My Backups/{now}/100%",
                "ssh://DOM\\ada l@nas/My Backups/{now}/100%",
            ),
            (
                "sftp:host=nas,user=a%2Cb%3Dc/x %41 #?",
                "ssh://a,b=c@nas/x %41 #?",
            ),
            ("sftp:host=nas/srv/a:b/-x/~y", "ssh://nas/srv/a:b/-x/~y"),
        ] {
            assert_eq!(url(below).as_deref(), Ok(address), "{below}");
        }
    }

    #[test]
    fn names_that_would_be_read_as_something_else_are_refused() {
        for (below, why) in [
            ("sftp:host=-oProxyCommand%3Dx/srv", Unusable::Host),
            ("sftp:host=a%20b/srv", Unusable::Host),
            ("sftp:host=a%40b/srv", Unusable::Host),
            ("sftp:host=a%2Fb/srv", Unusable::Host),
            ("sftp:host=fe80%3A%3A1%25eth0/srv", Unusable::Host),
            ("sftp:user=ada/srv", Unusable::Host),
            ("sftp:host=nas,user=-l/srv", Unusable::User),
            ("sftp:host=nas,user=ada%40corp/srv", Unusable::User),
            ("sftp:host=nas,user=a%3Ab/srv", Unusable::User),
            ("sftp:host=nas,user=a%0Ab/srv", Unusable::User),
            ("sftp:host=nas,user=%FF/srv", Unusable::User),
            ("sftp:host=nas,port=0/srv", Unusable::Port),
            ("sftp:host=nas,port=22%20-v/srv", Unusable::Port),
            ("sftp:host=nas/~/srv", Unusable::Folder),
            ("sftp:host=nas/~eve", Unusable::Folder),
            ("sftp:host=nas/srv/a::b", Unusable::Folder),
            ("sftp:host=nas/srv/a\nb", Unusable::Folder),
            ("sftp:host=nas/srv/../etc", Unusable::Folder),
        ] {
            assert_eq!(url(below), Err(why), "{below}");
        }
        let odd = PathBuf::from(OsStr::from_bytes(b"/run/user/1000/gvfs/sftp:host=nas/\xff"));
        let gvfs = [PathBuf::from(GVFS)];
        assert_eq!(
            target(&odd, &gvfs, &Mounts::default()),
            Err(Unusable::Folder)
        );
    }
}
