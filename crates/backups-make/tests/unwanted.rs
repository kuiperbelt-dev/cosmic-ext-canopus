//! "Delete this backup…" through the runner, on real borg.

#![allow(clippy::disallowed_methods)]

mod common;
mod throwaway;

use std::cell::{Cell, RefCell};
use std::fs;
use std::rc::Rc;

use backups_core::Stop;
use backups_make::{Engine, World, tick};

#[test]
fn of_what_is_asked_only_ours_but_the_newest_goes_and_the_neighbors_stay_whole() {
    let w = throwaway::World::new();
    let mut borg = w.ready();
    // Borg records this computer's name, which ours are named after.
    let host = backups_plan::host();
    let ours = |time: &str| format!("Backups-{host}-aaaaaaaa-2027-03-10T{time}");
    let [first, middle, last] = ["14:00:05", "14:30:05", "15:00:05"].map(ours);
    // Another program's and another set's of this app.
    let theirs = [
        "tern-2027-03-09T14:00:00".to_string(),
        format!("Backups-{host}-bbbbbbbb-2027-03-09T15:00:00"),
    ];
    for name in &theirs {
        // Older than ours, which are dated now: only whose they are keeps them.
        w.theirs(name, "2020-03-09T14:00:00");
    }
    for (name, only_here) in [(&first, "first"), (&middle, "secret"), (&last, "last")] {
        // Borg's times are whole seconds here, and of two newest backups both stay.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        w.write("same", b"same in all");
        w.write("changing", only_here.as_bytes());
        borg.create(&w.new_archive(name), &Stop::new(), &mut |_| {})
            .unwrap();
    }
    let all = borg.list(&Stop::new()).unwrap();
    let id_of = |name: &str| all.iter().find(|a| a.name == name).unwrap().id;
    let repository = borg.prepare(&w.job(None), false, &Stop::new()).unwrap().id;
    let made = format!(r#"{{"aaaaaaaa":"{}"}}"#, repository.0);
    fs::create_dir_all(w.folders().config).unwrap();
    fs::write(w.folders().config.join("made.json"), made).unwrap();
    let mut asked: Vec<_> = theirs.iter().map(|name| id_of(name)).collect();
    asked.extend([id_of(&middle), id_of(&last)]);
    w.ask_to_delete(asked);

    let computer = common::Computer {
        now: Rc::new(Cell::new(common::march(12, 7, 0))),
        mounts: RefCell::default(),
        battery: Cell::new(None),
        metered: Cell::new(false),
        free: Cell::new(1 << 40),
        machine: RefCell::new(("machine".into(), host.clone())),
        notices: RefCell::default(),
    };
    let world = World {
        folders: w.folders(),
        sense: &computer,
        stop: Stop::new(),
    };
    let status = tick(&world, &mut borg);
    assert_eq!(status.deleted, [id_of(&middle)]);

    let listed = w
        .fixture
        .run(&["list", "--short", w.repo().to_str().unwrap()]);
    let mut left: Vec<&str> = std::str::from_utf8(&listed).unwrap().lines().collect();
    left.sort();
    let mut kept = [first.as_str(), &last, &theirs[0], &theirs[1]];
    kept.sort();
    assert_eq!(left, kept);
    for (name, only_here) in [(&first, "first"), (&last, "last")] {
        assert_eq!(w.file_in(name, "same"), b"same in all");
        assert_eq!(w.file_in(name, "changing"), only_here.as_bytes());
    }
}
