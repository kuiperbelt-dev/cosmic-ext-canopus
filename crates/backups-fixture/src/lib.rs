//! Made-up files and a throwaway borg repository with twelve backups of them, for tests and screenshots.
//!
//! The same files, times and names every time. `story.rs` says what changes from one backup to the next; tests may rely
//! on it. Everything is below one folder, with its own HOME and borg folders, so nothing of the user's is touched.
//!
//! This crate writes repositories, so only tests may depend on it.

#![allow(clippy::disallowed_methods)]

pub mod bus;
mod story;

use std::fs::{self, File};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub use story::{ARCHIVES, HOME, LIVE_CHANGES, STORY};

pub const PASSPHRASE: &str = "made-up-passphrase";
/// Raise this when the story changes, so that saved copies are made again.
const EDITION: &str = "fixture-1";

/// A repository and the files it was made from.
///
/// - `repo/`: the repository, encrypted with [`PASSPHRASE`].
/// - `live/`: the files as they are "now", after the newest backup. Archive path `home/ada/x` is `live/home/ada/x`.
/// - `home/`: HOME and the borg folders of the tests.
pub struct Fixture {
    pub dir: PathBuf,
}

impl Fixture {
    /// Makes the files and all backups. Takes about ten seconds.
    pub fn create(dir: &Path) -> Fixture {
        let f = Fixture {
            dir: dir.to_path_buf(),
        };
        fs::create_dir_all(f.live()).unwrap();
        fs::create_dir_all(f.dir.join("home")).unwrap();
        f.run(&[
            "init",
            "--encryption",
            "repokey-blake2",
            f.repo().to_str().unwrap(),
        ]);
        for (n, (name, time)) in ARCHIVES.iter().enumerate() {
            story::step(&f.live(), n);
            f.backup(name, time);
        }
        story::now(&f.live());
        f
    }

    /// A private copy, below `dir`, of a fixture that is made once per build folder.
    pub fn copy(dir: &Path) -> Fixture {
        let exe = std::env::current_exe().unwrap();
        let build = exe
            .ancestors()
            .find(|p| p.ends_with("deps"))
            .unwrap_or(exe.parent().unwrap());
        // Borg writes the computer's name into each backup, and a build folder can come from another computer.
        let host = fs::read_to_string("/proc/sys/kernel/hostname").unwrap();
        let edition = format!("{EDITION}-{}", host.trim());
        let master = build.join(&edition);
        let lock = File::create(build.join(format!("{edition}.lock"))).unwrap();
        // SAFETY: the descriptor is open for as long as `lock` lives.
        assert_eq!(unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) }, 0);
        if !master.exists() {
            let half = build.join(format!("{edition}.part"));
            if half.exists() {
                fs::remove_dir_all(&half).unwrap();
            }
            Fixture::create(&half);
            fs::rename(&half, &master).unwrap();
        }
        fs::create_dir_all(dir).unwrap();
        let status = Command::new("cp")
            .arg("-a")
            .args([
                master.join("repo"),
                master.join("live"),
                master.join("home"),
            ])
            .arg(dir)
            .status()
            .unwrap();
        assert!(status.success(), "copying the fixture failed");
        Fixture {
            dir: dir.to_path_buf(),
        }
    }

    pub fn repo(&self) -> PathBuf {
        self.dir.join("repo")
    }

    pub fn live(&self) -> PathBuf {
        self.dir.join("live")
    }

    /// A program with the fixture's HOME and borg folders, and none of the user's environment.
    pub fn command(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        let home = self.dir.join("home");
        let mut c = Command::new(program);
        c.env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("LANG", "C.UTF-8")
            // The programs' log lines go to their standard error, not into the system log.
            .env("KUIPERBELT_LOG", "stderr")
            .env("TZ", "UTC")
            .env("HOME", &home)
            .env("BORG_BASE_DIR", home.join("borg"))
            .env("BORG_PASSPHRASE", PASSPHRASE)
            .env("BORG_RELOCATED_REPO_ACCESS_IS_OK", "yes")
            .env("BORG_UNKNOWN_UNENCRYPTED_REPO_ACCESS_IS_OK", "yes")
            .env("BORG_EXIT_CODES", "modern")
            .stdin(Stdio::null());
        c
    }

    /// Runs borg and returns what it printed. Panics when it fails.
    pub fn run(&self, args: &[&str]) -> Vec<u8> {
        let out = self
            .command("borg")
            .args(args)
            .current_dir(self.live())
            .output()
            .expect("borg is needed for these tests");
        assert!(
            out.status.success(),
            "borg {args:?}: {}\n{}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        out.stdout
    }

    /// Backs up the live files as archive `name`, dated `time` (`2027-03-09T14:00:00`, UTC).
    pub fn backup(&self, name: &str, time: &str) {
        let archive = self.archive(name);
        self.run(&["create", "--timestamp", time, &archive, "home/ada"]);
    }

    /// `repo::name`, for borg's command line.
    pub fn archive(&self, name: &str) -> String {
        format!("{}::{name}", self.repo().display())
    }

    /// Writes a file below the live files, with a modified time in seconds since 1970, making its folders.
    pub fn write(&self, path: &str, contents: &[u8], mtime: i64) {
        story::write(&self.live().join(path), contents, mtime);
    }
}

/// Writes a passphrase into a pipe and returns the reading end, for programs that take a descriptor.
pub fn passphrase_fd() -> std::io::PipeReader {
    let (read, mut write) = std::io::pipe().unwrap();
    write.write_all(PASSPHRASE.as_bytes()).unwrap();
    read
}
