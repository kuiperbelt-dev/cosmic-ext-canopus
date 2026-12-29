//! A mounted world and the program, for the tests of the folders.

#![allow(dead_code, unused_imports)]

use std::ffi::{CString, OsString};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, ErrorKind, Read, Seek, SeekFrom};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileExt, MetadataExt, PermissionsExt};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::common::{OnDisk, World, archives, walk, world};
use backups_browse::{BY_ID, Ended, Options, Served, folder_at, serve, start};
use backups_core::{BackupPath, Index, Kind, Location, Secret, Session, exec};
use backups_fixture::bus::{Bus, Logind, Notifications};
use backups_fixture::{ARCHIVES, PASSPHRASE};

pub const LONG: Duration = Duration::from_secs(600);

/// A mounted world, which is unmounted when this goes.
pub struct Mounted {
    pub point: PathBuf,
    stop: Arc<AtomicBool>,
    run: Option<JoinHandle<Ended>>,
}

impl Mounted {
    pub fn new(w: &World, session: Session, idle: Duration) -> Mounted {
        Mounted::with(w, session, idle, |_| {})
    }

    pub fn with(
        w: &World,
        session: Session,
        idle: Duration,
        change: impl FnOnce(&mut Options),
    ) -> Mounted {
        let repo = w.fixture.repo();
        let options = Options {
            dirs: w.dirs.clone(),
            location: w.location(),
            label: None,
            name: "Made up".into(),
            runtime: w.temp.path().join("runtime"),
            idle,
            is_there: Box::new(move || repo.exists()),
            largest_without_modules: 16 << 20,
            look_every: LONG,
            plain_agreed: true,
            busy_for: Duration::ZERO,
        };
        let mut options = options;
        change(&mut options);
        let Served::Here(mounted) = serve(options, session).unwrap() else {
            panic!("it is mounted already");
        };
        let point = mounted.point.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let told = stop.clone();
        Mounted {
            point,
            stop,
            run: Some(std::thread::spawn(move || mounted.run(&told))),
        }
    }

    pub fn end(&mut self) -> Ended {
        let run = self.run.take().unwrap();
        let start = Instant::now();
        while !run.is_finished() {
            assert!(start.elapsed() < Duration::from_secs(20), "it does not end");
            std::thread::sleep(Duration::from_millis(20));
        }
        run.join().unwrap()
    }

    pub fn backups(&self) -> Vec<PathBuf> {
        let mut all: Vec<PathBuf> = fs::read_dir(&self.point)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        all.sort();
        all
    }
}

impl Drop for Mounted {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(run) = self.run.take() {
            let _ = run.join();
        }
    }
}

pub fn is_mounted(point: &Path) -> bool {
    let mounts = fs::read_to_string("/proc/self/mountinfo").unwrap();
    // Spaces are written as \040 there.
    mounts.contains(&point.to_str().unwrap().replace(' ', "\\040"))
}

pub fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "waited for {what}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

pub fn random(seed: u64, len: usize) -> Vec<u8> {
    let mut x = seed;
    let mut out = Vec::with_capacity(len + 8);
    while out.len() < len {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        out.extend(x.to_le_bytes());
    }
    out.truncate(len);
    out
}

/// Borg's own lock, held until the input of this program ends.
pub struct Holder(pub Child);

impl Drop for Holder {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.wait();
    }
}

pub fn walk_names(folder: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut todo = vec![folder.to_path_buf()];
    while let Some(dir) = todo.pop() {
        for e in fs::read_dir(dir).unwrap() {
            let e = e.unwrap();
            if e.file_type().unwrap().is_dir() {
                todo.push(e.path());
            }
            out.push(e.path());
        }
    }
    out
}

/// The program itself, with the passphrase in a pipe. Without `env` it has no buses at all.
pub fn program(w: &World, location: &Location) -> (Child, String) {
    program_with(w, location, &[])
}

/// No bus: nothing of the computer's own is asked or told.
pub const NO_BUS: [(&str, &str); 2] = [
    ("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/nonexistent"),
    ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent"),
];

pub fn program_with(w: &World, location: &Location, env: &[(&str, &str)]) -> (Child, String) {
    program_args(w, location, env, &[])
}

/// The program as `program_args` starts it, with the pipe that has its passphrase, which is to live until it has.
pub fn program_command(
    w: &World,
    location: &Location,
    env: &[(&str, &str)],
    more: &[&str],
) -> (Command, std::io::PipeReader) {
    let pass = backups_fixture::passphrase_fd();
    // SAFETY: the descriptor is open; the program is to inherit it.
    assert_eq!(
        unsafe { libc::fcntl(pass.as_raw_fd(), libc::F_SETFD, 0) },
        0
    );
    let runtime = w.temp.path().join("runtime");
    fs::create_dir_all(&runtime).unwrap();
    let mut command: Command = w
        .fixture
        .command(env!("CARGO_BIN_EXE_cosmic-ext-canopus-browse"));
    command
        .env_remove("BORG_PASSPHRASE")
        .env("XDG_RUNTIME_DIR", &runtime)
        .env("XDG_DATA_HOME", w.temp.path().join("xdg"))
        .envs(NO_BUS)
        .envs(env.iter().copied())
        .args(more)
        .args(["--repo", &location.url, "--passphrase-fd"])
        .arg(pass.as_raw_fd().to_string())
        .stdout(Stdio::piped());
    (command, pass)
}

pub fn program_args(
    w: &World,
    location: &Location,
    env: &[(&str, &str)],
    more: &[&str],
) -> (Child, String) {
    let (mut command, _pass) = program_command(w, location, env, more);
    let mut child = command.spawn().unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    (child, line.trim_end().to_string())
}

/// Ends the program when the test does.
pub struct Program(pub Child);

impl Drop for Program {
    fn drop(&mut self) {
        // SAFETY: a plain call on a process that was started here and not waited for.
        unsafe { libc::kill(self.0.id() as i32, libc::SIGTERM) };
        let _ = self.0.wait();
    }
}

/// The files with contents, in the order of their names.
pub fn files(folder: &Path) -> Vec<PathBuf> {
    let mut all = walk_names(folder);
    all.retain(|p| fs::symlink_metadata(p).is_ok_and(|m| m.is_file() && m.len() > 0));
    all.sort();
    all
}

/// Waits for one notification, and sees that no second one follows.
pub fn told_once(notifications: &Notifications) -> (String, String) {
    let first = notifications.sent.recv_timeout(Duration::from_secs(10));
    let first = first.expect("nobody was told");
    let second = notifications.sent.recv_timeout(Duration::from_secs(1));
    assert!(second.is_err(), "told again: {second:?}");
    first
}

pub fn told(text: &str) -> (String, String) {
    ("Could not open the file".into(), text.into())
}

pub fn indexed_for_the_program() -> World {
    let mut w = world();
    w.dirs.data = w.temp.path().join("xdg/cosmic-ext-canopus");
    w.ready();
    w
}

/// A session that finds a `borg` which is no Python program, as where borg is installed as one binary.
pub fn without_modules(w: &World) -> Session {
    let bin = w.temp.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    let borg = bin.join("borg");
    fs::write(&borg, "#!/bin/sh\nexec /usr/bin/borg \"$@\"\n").unwrap();
    fs::set_permissions(&borg, fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:/usr/bin:/bin", bin.display());
    w.session_with(w.location(), PASSPHRASE, &[("PATH", &path)])
}

pub fn set_attribute(path: &Path, name: &str, value: &[u8]) {
    let path = CString::new(path.as_os_str().as_bytes()).unwrap();
    let name = CString::new(name).unwrap();
    // SAFETY: both names end in NUL and the value has the length given.
    let done = unsafe {
        libc::setxattr(
            path.as_ptr(),
            name.as_ptr(),
            value.as_ptr().cast(),
            value.len(),
            0,
        )
    };
    assert_eq!(done, 0, "{}", std::io::Error::last_os_error());
}

pub fn attribute(path: &Path, name: &str) -> std::io::Result<Vec<u8>> {
    let path = CString::new(path.as_os_str().as_bytes()).unwrap();
    let name = CString::new(name).unwrap();
    let mut value = vec![0u8; 4096];
    // SAFETY: both names end in NUL and the buffer has the length given.
    let n = unsafe {
        libc::getxattr(
            path.as_ptr(),
            name.as_ptr(),
            value.as_mut_ptr().cast(),
            value.len(),
        )
    };
    value.truncate(usize::try_from(n).map_err(|_| std::io::Error::last_os_error())?);
    Ok(value)
}
