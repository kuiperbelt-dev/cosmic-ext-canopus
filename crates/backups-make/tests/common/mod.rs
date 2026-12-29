//! A made-up computer: a clock that is moved by hand, folders in a temp folder, and a `Fake` for borg.
#![allow(dead_code)]

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use backups_core::{Location, Stop};
use backups_make::{Fake, Power, Sense, World, tick};
use backups_plan::*;
use chrono::{DateTime, Local, TimeZone};

pub const MINUTE: i64 = 60;
pub const HOUR: i64 = 3600;
pub const DAY: i64 = 24 * HOUR;

/// A day of March 2027 at a local time, in seconds.
pub fn march(day: u32, hour: u32, minute: u32) -> i64 {
    Local
        .with_ymd_and_hms(2027, 3, day, hour, minute, 0)
        .unwrap()
        .timestamp()
}

pub struct Computer {
    pub now: Rc<Cell<i64>>,
    pub mounts: RefCell<Mounts>,
    pub battery: Cell<Option<u8>>,
    pub metered: Cell<bool>,
    pub free: Cell<u64>,
    pub machine: RefCell<(String, String)>,
    /// Title and text of each notification.
    pub notices: RefCell<Vec<(String, String)>>,
}

impl Sense for Computer {
    fn now(&self) -> DateTime<Local> {
        Local.timestamp_opt(self.now.get(), 0).unwrap()
    }
    fn mounts(&self) -> Mounts {
        self.mounts.borrow().clone()
    }
    fn power(&self) -> Power {
        Power {
            battery: self.battery.get(),
        }
    }
    fn metered(&self) -> bool {
        self.metered.get()
    }
    fn free(&self, _: &Path) -> Option<u64> {
        Some(self.free.get())
    }
    fn notify(&self, title: &str, line: &Line, _state: &StateDir) {
        let said = (title.to_string(), line.text.clone());
        self.notices.borrow_mut().push(said);
    }
    fn machine(&self) -> (String, String) {
        self.machine.borrow().clone()
    }
    fn keep_awake(&self) -> Option<Box<dyn Any>> {
        None
    }
}

pub struct Rig {
    pub temp: tempfile::TempDir,
    pub folders: Folders,
    pub computer: Computer,
    pub fake: Fake,
    pub set: Set,
    pub stop: Stop,
}

impl Rig {
    /// A set that backs up a home to a server, on March 1 at 7:00.
    pub fn new() -> Rig {
        let temp = tempfile::tempdir().unwrap();
        let folders = Folders::below(temp.path());
        let root = folders.homes.home.clone();
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("letter"), "x").unwrap();
        let place = Place {
            location: Location::new("ada@nas:borg"),
            disk: None,
            on: None,
        };
        let set = Set::new(place, vec![root], "one".into(), "laptop".into());
        let rig = Rig {
            temp,
            folders,
            computer: Computer {
                now: Rc::new(Cell::new(march(1, 7, 0))),
                mounts: RefCell::default(),
                battery: Cell::new(None),
                metered: Cell::new(false),
                free: Cell::new(1 << 40),
                machine: RefCell::new(("one".into(), "laptop".into())),
                notices: RefCell::default(),
            },
            fake: Fake::default(),
            set,
            stop: Stop::new(),
        };
        rig.save();
        rig
    }

    pub fn save(&self) {
        Settings {
            version: 1,
            sets: vec![self.set.clone()],
        }
        .save(&self.folders.settings())
        .unwrap();
    }

    pub fn edit(&mut self, change: impl FnOnce(&mut Set)) {
        change(&mut self.set);
        self.save();
    }

    /// Makes the place a folder on a disk, mounted below the temp folder.
    pub fn on_a_disk(&mut self) -> PathBuf {
        let point = self.temp.path().join("disk");
        std::fs::create_dir_all(point.join("Backups-laptop")).unwrap();
        self.edit(|set| {
            set.place = Place {
                location: Location::new("/media/old/Backups-laptop"),
                disk: Some(Disk {
                    uuid: "1234".into(),
                    label: "Field Disk".into(),
                    folder: "/Backups-laptop".into(),
                }),
                on: None,
            }
        });
        self.plug(&point);
        point
    }

    pub fn plug(&self, point: &Path) {
        *self.computer.mounts.borrow_mut() = Mounts {
            list: vec![Mount {
                point: point.into(),
                root: "/".into(),
                fstype: "ext4".into(),
                source: "/dev/sdb1".into(),
                uuid: Some("1234".into()),
            }],
            ..Mounts::default()
        };
    }

    pub fn unplug(&self) {
        *self.computer.mounts.borrow_mut() = Mounts::default();
    }

    pub fn tick(&mut self) -> Status {
        let world = World {
            folders: self.folders.clone(),
            sense: &self.computer,
            stop: self.stop.clone(),
        };
        let lock = backups_core::RunLock::take(&self.folders.state.0)
            .unwrap()
            .unwrap();
        let status = tick(&world, &mut self.fake);
        drop(lock);
        status
    }

    pub fn at(&mut self, time: i64) -> Status {
        self.computer.now.set(time);
        self.tick()
    }

    pub fn later(&mut self, seconds: i64) -> Status {
        self.at(self.computer.now.get() + seconds)
    }

    /// A tick every five minutes for `seconds`.
    pub fn ticks(&mut self, seconds: i64) -> Status {
        let end = self.computer.now.get() + seconds;
        let mut status = self.tick();
        while self.computer.now.get() < end {
            status = self.later(5 * MINUTE);
        }
        status
    }

    pub fn said(&self, status: &Status) -> Option<String> {
        line(status, self.computer.now()).map(|l| l.text)
    }

    pub fn all_said(&self, status: &Status) -> Vec<String> {
        let lines = lines(status, self.computer.now());
        lines.into_iter().map(|l| l.text).collect()
    }

    /// Ask for a backup now, and tick.
    pub fn now(&mut self) -> Status {
        ask_now(&self.folders.state).unwrap();
        self.tick()
    }

    /// The names of our full backups in the repository, oldest first.
    pub fn ours(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .fake
            .archives
            .iter()
            .filter(|a| is_ours(&self.set, a))
            .map(|a| a.name.clone())
            .collect();
        names.sort();
        names
    }

    pub fn name(&self, time: i64) -> String {
        archive_name(&self.set, backups_core::Time::from_secs(time))
    }
}
