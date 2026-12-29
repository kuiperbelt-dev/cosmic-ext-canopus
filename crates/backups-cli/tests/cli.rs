//! The `backups` program on the made-up repository.
#![allow(clippy::disallowed_methods)]

use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::process::Output;

use backups_fixture::{Fixture, PASSPHRASE};

struct World {
    fixture: Fixture,
    temp: tempfile::TempDir,
}

impl World {
    fn new() -> World {
        let temp = tempfile::tempdir().unwrap();
        World {
            fixture: Fixture::copy(&temp.path().join("fixture")),
            temp,
        }
    }

    /// Runs `backups` with the passphrase in an open file.
    fn backups(&self, words: &[&str]) -> Output {
        let (read, mut write) = std::io::pipe().unwrap();
        write.write_all(PASSPHRASE.as_bytes()).unwrap();
        drop(write);
        let fd = read.as_raw_fd();
        let mut command = self.fixture.command(env!("CARGO_BIN_EXE_backups"));
        command
            .env_remove("BORG_PASSPHRASE")
            .env("BACKUPS_REPO", self.fixture.repo())
            .arg("--data")
            .arg(self.temp.path().join("app"))
            .args(["--passphrase-fd", "9"])
            .args(words);
        // SAFETY: dup2 and fcntl may be called between fork and exec.
        unsafe {
            command.pre_exec(move || {
                // `dup2` onto itself would leave the descriptor to close at exec.
                let done = match fd {
                    9 => libc::fcntl(9, libc::F_SETFD, 0),
                    _ => libc::dup2(fd, 9),
                };
                match done {
                    -1 => Err(std::io::Error::last_os_error()),
                    _ => Ok(()),
                }
            })
        };
        command.output().unwrap()
    }
}

#[test]
fn commands_that_write_do_not_exist() {
    let w = World::new();
    for word in [
        "create",
        "delete",
        "prune",
        "compact",
        "check",
        "break-lock",
        "key",
        "config",
        "init",
        "restore",
    ] {
        let out = w.backups(&[word, "x"]);
        assert_eq!(out.status.code(), Some(2), "{word}");
    }
}

#[test]
fn the_passphrase_can_come_on_standard_input() {
    let w = World::new();
    let mut command = w.fixture.command("timeout");
    let mut child = command
        .env_remove("BORG_PASSPHRASE")
        .args(["30", env!("CARGO_BIN_EXE_backups"), "--data"])
        .arg(w.temp.path().join("app"))
        .arg("--repo")
        .arg(w.fixture.repo())
        .args(["--passphrase-fd", "0", "index"])
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    input.write_all(PASSPHRASE.as_bytes()).unwrap();
    drop(input);
    assert!(child.wait().unwrap().success());
}
