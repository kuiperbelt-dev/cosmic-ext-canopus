//! Made-up sets and archives.
#![allow(dead_code)]

use backups_core::{ArchiveId, ArchiveInfo, Location, Time};
use backups_plan::{Place, Set, SetId};
use chrono::DateTime;

/// `2027-03-10T14:00:05Z`
pub fn at(text: &str) -> Time {
    Time::from_secs(DateTime::parse_from_rfc3339(text).unwrap().timestamp())
}

pub const HOUR: i64 = 3600;
pub const DAY: i64 = 24 * HOUR;

pub fn plus(time: Time, seconds: i64) -> Time {
    Time::from_secs(time.secs() + seconds)
}

pub fn set() -> Set {
    let place = Place {
        location: Location::new("/media/ada/usb/Backups-laptop"),
        disk: None,
        on: None,
    };
    let mut set = Set::new(
        place,
        vec!["/home/ada".into()],
        "machine-one".into(),
        "laptop".into(),
    );
    set.id = SetId("k7q2m9zd".into());
    set
}

pub fn archive(n: u8, name: &str, host: &str, time: Time) -> ArchiveInfo {
    let mut id = [0; 32];
    id[0] = n;
    ArchiveInfo {
        id: ArchiveId(id),
        name: name.into(),
        host: host.into(),
        user: "ada".into(),
        time,
        end: None,
    }
}
