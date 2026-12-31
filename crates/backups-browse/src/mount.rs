//! Where the file system is mounted, and when it ends.

use std::fs::{self, DirBuilder, File, OpenOptions, TryLockError};
use std::io::{Read, Seek, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use backups_core::{AppDirs, Cancel, Error, Location, Result, Session, exec};
use backups_plan::Mounts;
use backups_plan::sleep::Holds;
use fuser::{BackgroundSession, Config, MountOption, SessionACL};

use crate::fs::{Fs, Shared};
use crate::look;
use crate::reading::Reading;
use crate::tree::Tree;

/// Threads that answer the kernel.
const LOOPS: usize = 4;
/// So many repositories can be shown at once.
const MOST: usize = 9;
const TICK: Duration = Duration::from_millis(500);
/// How often to look whether the disk is there. It has to be away twice in a row.
const LOOK: Duration = Duration::from_secs(1);
/// How long letting go of the repository may take at the end.
const LET_GO: Duration = Duration::from_secs(3);
/// How long to wait for another process that is about to mount the same.
const OTHER: Duration = Duration::from_secs(10);

pub struct Options {
    pub dirs: AppDirs,
    pub location: Location,
    /// Only the series of this label.
    pub label: Option<String>,
    /// The name of the folder it is mounted on, which file managers show.
    pub name: String,
    /// `XDG_RUNTIME_DIR`: only the user can open it, and it goes when they sign out.
    pub runtime: PathBuf,
    /// Ends after this long without a request and with nothing open.
    pub idle: Duration,
    /// How often a server is asked for new backups, while the folders are used.
    pub look_every: Duration,
    /// Whether the repository's disk is there. Asked from a thread of its own, since a disk may hang.
    pub is_there: Box<dyn Fn() -> bool + Send>,
    /// Where borg's modules cannot be used, files come whole from the plain command, and no more than this many bytes
    /// of them are kept. A larger file does not open.
    pub largest_without_modules: u64,
    /// Whether the person agreed, in the window, to the plain command where borg's modules cannot be used.
    pub plain_agreed: bool,
    /// After an answer that a backup is running, further requests get it at once for this long.
    pub busy_for: Duration,
}

/// Why it ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ended {
    Unused,
    /// By a signal, as on signing out.
    Told,
    /// The repository's disk is away.
    DiskGone,
    /// Somebody unmounted it.
    Unmounted,
}

pub enum Served {
    /// Mounted by this process, which has to `run` it.
    Here(Box<Mounted>),
    /// Another process has it mounted at this place already.
    Elsewhere(PathBuf),
}

pub struct Mounted {
    pub point: PathBuf,
    /// What has the repository, for who lets it go before the computer sleeps.
    pub reading: Arc<Reading>,
    session: BackgroundSession,
    shared: Arc<Shared>,
    idle: Duration,
    gone: Arc<AtomicBool>,
    /// Ends the reading of new backups.
    end: Cancel,
    /// Held for as long as this process has it mounted.
    _lock: File,
}

/// Below the runtime folder.
pub fn mount_point(runtime: &Path, name: &str) -> PathBuf {
    let name: String = name
        .chars()
        .map(|c| if c == '/' || c.is_control() { '-' } else { c })
        .collect();
    // Never hidden, and never `..`.
    let name = match name.trim().trim_start_matches('.') {
        "" => "Backups",
        name => name,
    };
    runtime.join("cosmic-ext-canopus").join("browse").join(name)
}

/// Whether something is mounted there. Does not touch the folder: that would count as use, and may hang.
fn is_mounted(point: &Path) -> bool {
    let text = fs::read("/proc/self/mountinfo").unwrap_or_default();
    let mounts = Mounts::parse(&text, &|_| None);
    mounts.list.iter().any(|m| m.point == point)
}

enum Claim {
    /// Free until now; ours for as long as the file is open.
    Ours(File),
    /// The same repository is shown there.
    Shown,
    /// Another repository is.
    Another,
}

fn claim(point: &Path, url: &str) -> Result<Claim> {
    let mut path = point.as_os_str().to_os_string();
    path.push(".lock");
    let mut options = OpenOptions::new();
    options.create(true).truncate(false).read(true).write(true);
    let mut lock = options.mode(0o600).open(path)?;
    let start = Instant::now();
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(TryLockError::Error(e)) => return Err(e.into()),
            Err(TryLockError::WouldBlock) => {}
        }
        // Not mounted yet, or not any more: soon it is one or the other.
        if is_mounted(point) {
            let mut place = String::new();
            lock.rewind()?;
            lock.read_to_string(&mut place)?;
            return Ok(if place == url {
                Claim::Shown
            } else {
                Claim::Another
            });
        }
        if start.elapsed() > OTHER {
            return Err(Error::Busy);
        }
        std::thread::sleep(TICK);
    }
    lock.set_len(0)?;
    lock.rewind()?;
    lock.write_all(url.as_bytes())?;
    Ok(Claim::Ours(lock))
}

/// Beside the folder: the person agreed to the plain command. The program that shows the folder looks when it needs it,
/// so the latest start of the window decides.
fn agreement(point: &Path) -> PathBuf {
    let mut path = point.as_os_str().to_os_string();
    path.push(".plain");
    path.into()
}

fn agree(point: &Path, agreed: bool) -> Result<()> {
    let path = agreement(point);
    if agreed {
        let mut options = OpenOptions::new();
        options.create(true).truncate(false).write(true);
        options.mode(0o600).open(path)?;
    } else if let Err(e) = fs::remove_file(path)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        return Err(e.into());
    }
    Ok(())
}

/// Mounts the backups of `session`, which must be of the same place as the options say. Does not open the repository.
pub fn serve(options: Options, session: Session) -> Result<Served> {
    // As the list of mounts has it.
    fs::create_dir_all(&options.runtime)?;
    let point = mount_point(&options.runtime.canonicalize()?, &options.name);
    let folder = point.parent().expect("it is below the runtime folder");
    let mut private = DirBuilder::new();
    private.recursive(true).mode(0o700);
    private.create(folder)?;

    let url = &options.location.url;
    let mut names = std::iter::once(point.clone()).chain((2..=MOST).map(|n| {
        let mut name = point.clone().into_os_string();
        name.push(format!(" {n}"));
        name.into()
    }));
    let (point, lock) = loop {
        let point = names.next().ok_or(Error::Busy)?;
        match claim(&point, url)? {
            Claim::Ours(lock) => break (point, lock),
            Claim::Shown => {
                agree(&point, options.plain_agreed)?;
                return Ok(Served::Elsewhere(point));
            }
            Claim::Another => {}
        }
    };
    // Whoever had it was killed, and fusermount3 did not notice in time.
    if is_mounted(&point) {
        exec::unmount(&point);
    }
    private.create(&point)?;
    agree(&point, options.plain_agreed)?;

    let location = options.location.clone();
    let tree = Tree::new(options.dirs, options.location, options.label.as_deref())?;
    let shared = Shared::new();
    let marker = agreement(&point);
    let reading = Reading::new(
        session,
        location.clone(),
        options.largest_without_modules,
        Box::new(move || marker.exists()),
        options.busy_for,
    );
    let fs = Fs::new(tree, reading, shared.clone())?;
    let reading = fs.reading();
    let mut config = Config::default();
    config.mount_options = vec![
        MountOption::RO,
        MountOption::NoSuid,
        MountOption::NoDev,
        MountOption::NoExec,
        MountOption::FSName("Backups".into()),
        // COSMIC Files goes by the kind of a mount alone: in one it takes for a local disk it reads every picture for a
        // thumbnail, and that comes from the repository. `fuse.rclone` is one of the kinds it takes for remote.
        MountOption::Subtype("rclone".into()),
    ];
    // Asks fusermount3 to unmount when this process is killed. Where it does not, every access fails at once then, until
    // the window starts again or the folders are asked for again.
    if exec::unmounts_after_a_kill() {
        config.mount_options.push(MountOption::AutoUnmount);
    }
    config.acl = SessionACL::Owner;
    config.n_threads = Some(LOOPS);
    let session = fuser::Session::new(fs, &point, &config)?.spawn()?;

    let gone = Arc::new(AtomicBool::new(false));
    watch(options.is_there, gone.clone())?;
    let end = Cancel::new();
    look::watch(
        reading.clone(),
        shared.clone(),
        location,
        options.look_every,
        end.clone(),
    )?;
    Ok(Served::Here(Box::new(Mounted {
        point,
        reading,
        session,
        shared,
        idle: options.idle,
        gone,
        end,
        _lock: lock,
    })))
}

/// Says in `gone` when the disk is away.
fn watch(is_there: Box<dyn Fn() -> bool + Send>, gone: Arc<AtomicBool>) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("disk".into())
        .spawn(move || {
            let mut away = 0;
            while away < 2 {
                std::thread::sleep(LOOK);
                away = if is_there() { 0 } else { away + 1 };
            }
            gone.store(true, Ordering::Relaxed);
        })?;
    Ok(())
}

/// Whether a program of the user has its working folder below `point`, such as a terminal.
fn has_visitors(point: &Path) -> bool {
    let processes = fs::read_dir("/proc").into_iter().flatten().flatten();
    processes
        .filter_map(|p| fs::read_link(p.path().join("cwd")).ok())
        .any(|cwd| cwd.starts_with(point))
}

impl Mounted {
    /// Stays until it is not needed any more, then unmounts. A program that has a file open gets errors from then on.
    pub fn run(self, stop: &AtomicBool) -> Ended {
        let why = loop {
            if stop.load(Ordering::Relaxed) {
                break Ended::Told;
            }
            if self.gone.load(Ordering::Relaxed) {
                break Ended::DiskGone;
            }
            if !is_mounted(&self.point) {
                break Ended::Unmounted;
            }
            if self.shared.idle() >= self.idle && !has_visitors(&self.point) {
                break Ended::Unused;
            }
            std::thread::sleep(TICK);
        };
        self.end.cancel();
        if let Err(e) = self.session.umount_and_join() {
            // Detached all the same; the connection ends with this process.
            cosmic_ext_log::warning!(
                "still-mounted",
                "The folder of a past backup is still in use: {:?}",
                e.kind()
            );
        }
        let _ = fs::remove_dir(&self.point);
        let _ = fs::remove_file(agreement(&self.point));
        // The threads that read still have the session: nothing else would end its connection to a server, or let a
        // request under way finish before the process ends.
        self.reading.suspend(LET_GO);
        why
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_one_visible_folder() {
        let point = |name| mount_point(Path::new("/run/user/1"), name);
        let top = Path::new("/run/user/1/cosmic-ext-canopus/browse");
        assert_eq!(point("USB disk"), top.join("USB disk"));
        assert_eq!(point("nas:/srv/borg"), top.join("nas:-srv-borg"));
        assert_eq!(point(".."), top.join("Backups"));
        assert_eq!(point(".x"), top.join("x"));
        assert_eq!(point(" "), top.join("Backups"));
    }
}
