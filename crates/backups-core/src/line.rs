//! One SSH connection for everything a session does, by way of SSH's own sharing (`ControlMaster`). Without it every
//! opening of the repository is a connection, and a firewall that counts those would shut this computer out.

use std::ffi::{CString, OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// The folder that holds SSH's socket, which only the user can open. SSH makes the socket with the first connection.
#[derive(Debug)]
pub(crate) struct Line {
    folder: PathBuf,
    /// Counts the connections, so that the end of one cannot take the socket of the next along.
    number: AtomicU32,
}

/// SSH ends the shared connection by itself when it was not used for this long: in case nobody is left to end it.
const KEEP: &str = "60";

/// A socket has a path of at most 107 bytes, and SSH adds 17 to it while it makes the socket.
const LONGEST: usize = 107 - 17;

/// How the folder's name begins. The number of its process and six random letters follow.
const NAME: &str = "cosmic-ext-canopus-";

/// Takes away the empty folders of processes that are gone: the window ends without dropping what it holds.
fn clear_left(dir: &Path) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let process = name
            .to_str()
            .and_then(|n| n.strip_prefix(NAME)?.split_once('-')?.0.parse::<u32>().ok());
        if process.is_some_and(|id| !Path::new("/proc").join(id.to_string()).exists()) {
            let _ = std::fs::remove_dir(entry.path());
        }
    }
}

impl Line {
    /// `None` when there is no place for it; then each opening is a connection of its own.
    pub fn new(runtime: Option<&Path>) -> Option<Line> {
        [runtime, Some(Path::new("/tmp"))]
            .into_iter()
            .flatten()
            .filter(|p| p.is_absolute())
            .find_map(Self::below)
    }

    fn below(dir: &Path) -> Option<Line> {
        clear_left(dir);
        let name = dir.join(format!("{NAME}{}-XXXXXX", std::process::id()));
        let mut name = CString::new(name.into_os_string().into_vec())
            .ok()?
            .into_bytes_with_nul();
        // SAFETY: a string that ends in NUL and is not used by anyone else.
        if unsafe { libc::mkdtemp(name.as_mut_ptr().cast()) }.is_null() {
            return None;
        }
        name.pop();
        let line = Line {
            folder: OsString::from_vec(name).into(),
            number: AtomicU32::new(0),
        };
        (line.socket().as_os_str().len() <= LONGEST).then_some(line)
    }

    pub fn socket(&self) -> PathBuf {
        self.folder
            .join(format!("ssh{}", self.number.load(Ordering::Relaxed)))
    }

    /// Ends the connection. Programs started from now on make a new one.
    pub fn end(&self) {
        let socket = self.socket();
        self.number.fetch_add(1, Ordering::Relaxed);
        if socket.exists() {
            crate::exec::end_ssh(&socket);
        }
        let _ = std::fs::remove_file(socket);
    }

    /// Options for the SSH command. SSH takes the first value it sees, so those of a command of the user's own win.
    pub fn options(&self) -> [OsString; 3] {
        let mut path = OsString::from("ControlPath=");
        // SSH replaces %x in it.
        for (n, part) in self
            .socket()
            .as_os_str()
            .as_bytes()
            .split(|b| *b == b'%')
            .enumerate()
        {
            path.push(if n > 0 { "%%" } else { "" });
            path.push(OsStr::from_bytes(part));
        }
        [
            "ControlMaster=auto".into(),
            format!("ControlPersist={KEEP}").into(),
            path,
        ]
    }
}

impl Drop for Line {
    fn drop(&mut self) {
        self.end();
        let _ = std::fs::remove_dir(&self.folder);
    }
}
