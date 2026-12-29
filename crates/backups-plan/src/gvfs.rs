//! Repairs the folder of connected servers (`$XDG_RUNTIME_DIR/gvfs`) when the program behind it has died: every
//! access there fails until it is taken away and the desktop's service is started again.

use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use crate::Mounts;

/// What this asks of the computer.
pub trait Desktop {
    /// The text of `/proc/self/mountinfo`.
    fn mountinfo(&self) -> Vec<u8>;
    /// Asks the file system about `folder`.
    fn look(&self, folder: &Path) -> io::Result<()>;
    /// Keeps every other copy of this away until what it answers with is dropped.
    fn lock(&self, runtime: &Path) -> io::Result<Option<File>>;
    /// Whether the service holds connections that its restart would end. `None` when that cannot be told.
    fn connected(&self) -> Option<bool>;
    /// Takes away the FUSE file system at `folder`, also while something still has a file open there.
    fn unmount(&self, folder: &Path);
    /// Restarts `gvfs-daemon.service`; whether that went well.
    fn restart(&self) -> bool;
    fn wait(&self, time: Duration);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gvfs {
    /// The folder answers, or there is none: nothing was touched.
    Fine,
    /// It is dead, and repairing it disconnects servers and stops copies in progress: nothing was touched. Ask,
    /// then call again with a yes.
    Connected,
    /// It was dead and works again. Servers have to be connected in Files once more.
    Mended,
    /// It is dead and stays so: logging out and in helps.
    Broken,
}

/// How often the folder is looked at after the restart, and the time between.
const LOOKS: u32 = 25;
const BETWEEN: Duration = Duration::from_millis(200);

/// How long one look at the folder may take.
const LOOK: Duration = Duration::from_secs(10);

/// Repairs the folder below `runtime` (`XDG_RUNTIME_DIR`) if it is dead. With `agreed` also when that ends
/// connections. Blocks for up to a minute, or while another copy is at it: not for the window's thread.
pub fn mend(desktop: &impl Desktop, runtime: &Path, agreed: bool) -> Gvfs {
    if !runtime.is_absolute() {
        return Gvfs::Fine;
    }
    let folder = runtime.join("gvfs");
    // What the kernel says of a FUSE file system whose program is gone.
    let dead = |look: &io::Result<()>| {
        look.as_ref()
            .is_err_and(|e| e.raw_os_error() == Some(libc::ENOTCONN))
    };
    let look = desktop.look(&folder);
    if !dead(&look) {
        // One that hangs is not one that answers.
        return match look {
            Err(e) if e.kind() == io::ErrorKind::TimedOut => Gvfs::Broken,
            _ => Gvfs::Fine,
        };
    }
    let Ok(_held) = desktop.lock(runtime) else {
        return Gvfs::Broken;
    };
    // Only gvfs's own, and at exactly this place: the one on top is what was looked at.
    let ours = || {
        let mounts = Mounts::parse(&desktop.mountinfo(), &|_| None);
        let top = mounts.list.iter().rfind(|m| m.point == folder);
        top.is_some_and(|m| m.fstype == "fuse.gvfsd-fuse")
    };
    // Another copy, or the service by itself, may have mended it by now.
    if !dead(&desktop.look(&folder)) {
        return Gvfs::Fine;
    }
    if !ours() {
        return Gvfs::Broken;
    }
    if !agreed && desktop.connected() != Some(false) {
        return Gvfs::Connected;
    }
    // Once more, right before: the question may have taken a while.
    if !(dead(&desktop.look(&folder)) && ours()) {
        return Gvfs::Fine;
    }
    desktop.unmount(&folder);
    // Still there: a restart would cost the connections and mend nothing.
    if ours() || !desktop.restart() {
        return Gvfs::Broken;
    }
    for _ in 0..LOOKS {
        // Without the mount the plain folder below answers too.
        if ours() && desktop.look(&folder).is_ok() {
            return Gvfs::Mended;
        }
        desktop.wait(BETWEEN);
    }
    Gvfs::Broken
}

/// This computer.
pub struct Live;

impl Desktop for Live {
    fn mountinfo(&self) -> Vec<u8> {
        std::fs::read("/proc/self/mountinfo").unwrap_or_default()
    }

    fn look(&self, folder: &Path) -> io::Result<()> {
        // A file system whose program hangs holds the call for good: it is left behind then.
        let (answer, wait) = mpsc::channel();
        let folder = folder.to_path_buf();
        std::thread::spawn(move || answer.send(std::fs::metadata(folder).map(drop)));
        wait.recv_timeout(LOOK)
            .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
    }

    fn lock(&self, runtime: &Path) -> io::Result<Option<File>> {
        let file = File::create(runtime.join("cosmic-ext-canopus-gvfs.lock"))?;
        file.lock()?;
        Ok(Some(file))
    }

    fn connected(&self) -> Option<bool> {
        backups_core::exec::gvfs_connected()
    }

    fn unmount(&self, folder: &Path) {
        backups_core::exec::unmount(folder);
    }

    fn restart(&self) -> bool {
        backups_core::exec::restart_gvfs()
    }

    fn wait(&self, time: Duration) {
        std::thread::sleep(time);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const OURS: &str = "40 1 0:50 / /run/user/1000/gvfs rw - fuse.gvfsd-fuse gvfsd-fuse rw\n";

    #[derive(Default)]
    struct Fake {
        /// The error of looking; 0 for none.
        error: RefCell<i32>,
        mounts: RefCell<String>,
        /// What a restart mounts, and whether it says it went well.
        after: &'static str,
        restarts: bool,
        /// What the service says it holds; `None` for no answer.
        holds: Option<bool>,
        /// It answers again after this many looks, mended by somebody else.
        mended_after: Option<u32>,
        looks: RefCell<u32>,
        /// The unmount does nothing.
        stuck: bool,
        did: RefCell<Vec<String>>,
    }

    impl Fake {
        fn dead(after: &'static str) -> Fake {
            Fake {
                error: libc::ENOTCONN.into(),
                mounts: RefCell::new(OURS.into()),
                after,
                restarts: true,
                holds: Some(false),
                ..Fake::default()
            }
        }

        fn did(&self) -> Vec<String> {
            let mut did = self.did.borrow().clone();
            did.retain(|d| d != "wait");
            did
        }
    }

    impl Desktop for Fake {
        fn mountinfo(&self) -> Vec<u8> {
            self.mounts.borrow().clone().into_bytes()
        }

        fn look(&self, folder: &Path) -> io::Result<()> {
            assert_eq!(folder, Path::new("/run/user/1000/gvfs"));
            *self.looks.borrow_mut() += 1;
            if self.mended_after.is_some_and(|n| *self.looks.borrow() > n) {
                return Ok(());
            }
            match *self.error.borrow() {
                0 => Ok(()),
                e => Err(io::Error::from_raw_os_error(e)),
            }
        }

        fn lock(&self, _: &Path) -> io::Result<Option<File>> {
            Ok(None)
        }

        fn connected(&self) -> Option<bool> {
            self.holds
        }

        fn unmount(&self, folder: &Path) {
            self.did
                .borrow_mut()
                .push(format!("unmount {}", folder.display()));
            if self.stuck {
                return;
            }
            self.mounts.borrow_mut().clear();
            *self.error.borrow_mut() = 0;
        }

        fn restart(&self) -> bool {
            self.did.borrow_mut().push("restart".into());
            self.mounts.borrow_mut().push_str(self.after);
            self.restarts
        }

        fn wait(&self, _: Duration) {
            self.did.borrow_mut().push("wait".into());
        }
    }

    fn run(fake: &Fake) -> Gvfs {
        mend(fake, Path::new("/run/user/1000"), false)
    }

    const BOTH: [&str; 2] = ["unmount /run/user/1000/gvfs", "restart"];

    #[test]
    fn a_folder_that_answers_or_fails_otherwise_is_left_alone() {
        for error in [0, libc::ENOENT, libc::EACCES] {
            let fake = Fake::dead(OURS);
            *fake.error.borrow_mut() = error;
            assert_eq!(run(&fake), Gvfs::Fine, "{error}");
            assert!(fake.did().is_empty());
        }
        let fake = Fake::dead(OURS);
        assert_eq!(mend(&fake, Path::new(""), false), Gvfs::Fine);
        assert!(fake.did().is_empty());
    }

    #[test]
    fn what_is_not_gvfs_is_never_unmounted() {
        for mounts in [
            "".to_string(),
            OURS.replace("fuse.gvfsd-fuse", "fuse.sshfs"),
            OURS.replace("/run/user/1000/gvfs", "/run/user/1000"),
            OURS.replace("/run/user/1000/gvfs", "/run/user/1000/gvfs/x"),
            // Something else mounted on top of it.
            format!("{OURS}41 40 0:51 / /run/user/1000/gvfs rw - tmpfs tmpfs rw\n"),
        ] {
            let fake = Fake::dead(OURS);
            *fake.mounts.borrow_mut() = mounts.clone();
            assert_eq!(run(&fake), Gvfs::Broken, "{mounts}");
            assert!(fake.did().is_empty(), "{mounts}");
        }
    }

    #[test]
    fn connections_are_ended_only_after_a_yes() {
        for holds in [Some(true), None] {
            let fake = Fake {
                holds,
                ..Fake::dead(OURS)
            };
            assert_eq!(run(&fake), Gvfs::Connected, "{holds:?}");
            assert!(fake.did().is_empty());
            assert_eq!(mend(&fake, Path::new("/run/user/1000"), true), Gvfs::Mended);
            assert_eq!(fake.did(), BOTH);
        }
    }
}
