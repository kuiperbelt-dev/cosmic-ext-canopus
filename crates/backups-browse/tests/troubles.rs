//! What goes wrong around the folders: borg that changed, a terminal that closed, a long backup, sleep, a program that
//! was killed. Needs borg, /dev/fuse and fusermount3.

#[path = "../../backups-core/tests/common/mod.rs"]
mod common;
mod support;

use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use backups_fixture::bus::{Bus, Notifications};
use common::World;
use support::*;

/// Reads on a thread of its own, so that a test fails where the read would hang.
fn reading(file: &Path) -> mpsc::Receiver<Result<usize, ErrorKind>> {
    let (done, read) = mpsc::channel();
    let file = file.to_path_buf();
    std::thread::spawn(move || done.send(fs::read(file).map(|b| b.len()).map_err(|e| e.kind())));
    read
}

fn within(seconds: u64, file: &Path) -> Result<usize, ErrorKind> {
    let read = reading(file).recv_timeout(Duration::from_secs(seconds));
    read.unwrap_or_else(|_| panic!("no answer after {seconds} s"))
}

/// Borg is no Python program from now on, as after an update to one that is installed as one binary.
fn plain_borg_only(w: &World) -> String {
    drop(without_modules(w));
    format!("{}:/usr/bin:/bin", w.temp.path().join("bin").display())
}

#[test]
fn the_plain_command_is_used_only_when_agreed_to_in_the_window() {
    let w = indexed_for_the_program();
    let path = plain_borg_only(&w);
    let bus = Bus::start();
    let notifications = Notifications::on(&bus);
    let env = [
        ("DBUS_SESSION_BUS_ADDRESS", bus.address.as_str()),
        ("PATH", path.as_str()),
    ];
    let (child, point) = program_with(&w, &w.location(), &env);
    let _program = Program(child);
    let files = files(Path::new(&point));
    assert!(within(30, &files[0]).is_err(), "read without asking");
    assert_eq!(
        told_once(&notifications),
        told("Open the backups in Canopus")
    );

    // The window asks, and shows the folders again: the program that is there takes the answer.
    let (mut second, same) = program_args(&w, &w.location(), &env, &["--plain-agreed"]);
    assert_eq!(same, point);
    assert!(second.wait().unwrap().success());
    assert!(within(30, &files[0]).unwrap() > 0);
}
