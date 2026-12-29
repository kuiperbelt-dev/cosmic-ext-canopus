//! A month of a computer that sleeps at night, whose disk is away for three days and whose backups cannot be reached
//! for two.

mod common;

use backups_make::Op;
use common::*;

#[test]
fn a_month_ends_with_the_right_backups() {
    let mut rig = Rig::new();
    let disk = rig.on_a_disk();
    for day in 1..=31 {
        if (10..=12).contains(&day) {
            rig.unplug();
        } else {
            rig.plug(&disk);
        }
        rig.fake.down = (20..=21).contains(&day);
        // Awake from 7:00 to 22:00, a tick every five minutes.
        rig.computer.now.set(march(day, 7, 0));
        rig.ticks(15 * HOUR);
    }

    let mut wanted = Vec::new();
    // The day of the last removal and the day before it, whole.
    for day in [30, 31] {
        wanted.extend((7..=22).map(|hour| march(day, hour, 0)));
    }
    // What was left of 24 hours at 7:00 on the last day.
    wanted.extend((16..=22).map(|hour| march(29, hour, 0)));
    // The last of each day with backups.
    wanted.extend(
        (1..=28)
            .filter(|d| !(10..=12).contains(d) && !(20..=21).contains(d))
            .map(|day| march(day, 22, 0)),
    );
    // The oldest, while there are places left.
    wanted.push(march(1, 7, 0));
    wanted.sort_unstable();
    let wanted: Vec<String> = wanted.into_iter().map(|t| rig.name(t)).collect();
    assert_eq!(rig.ours(), wanted);
    assert_eq!(rig.fake.names().len(), wanted.len(), "nothing else is left");

    // Told once on each day without a backup.
    let notices = rig.computer.notices.borrow().clone();
    assert_eq!(notices.len(), 5, "{notices:?}");
    assert!(rig.fake.count(Op::Test) >= 4, "a restore test each week");
    assert!(rig.fake.count(Op::Compact) >= 3);
}
