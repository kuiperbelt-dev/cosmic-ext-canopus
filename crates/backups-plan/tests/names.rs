mod common;

use backups_core::Doomed;
use backups_plan::*;
use common::*;

#[test]
fn archives_of_vorta_and_of_another_set_stay() {
    let set = set();
    let time = at("2027-03-10T14:00:05Z");
    let ours = "Backups-laptop-k7q2m9zd-2027-03-10T14:00:05";
    let others = [
        // Vorta's.
        ("laptop-2027-03-10-140005", "laptop"),
        ("laptop-home-2027", "laptop"),
        // One character off.
        ("Backups-laptop-k7q2m9ze-2027-03-10T14:00:05", "laptop"),
        ("backups-laptop-k7q2m9zd-2027-03-10T14:00:05", "laptop"),
        ("Backups-laptoq-k7q2m9zd-2027-03-10T14:00:05", "laptop"),
        ("_Backups-laptop-k7q2m9zd-2027-03-10T14:00:05", "laptop"),
        ("Backups-laptop-k7q2m9zd-2027-03-10T14:00", "laptop"),
        ("Backups-laptop-k7q2m9zd-2027-03-10T14:00:055", "laptop"),
        ("Backups-laptop-k7q2m9zd-2027-03-10 14:00:05", "laptop"),
        ("Backups-laptop-k7q2m9zd-2027-03-1xT14:00:05", "laptop"),
        ("Backups-laptop-k7q2m9zd-notes", "laptop"),
        ("Backups-laptop-x-k7q2m9zd-2027-03-10T14:00:05", "laptop"),
        // A checkpoint is not a backup.
        (
            "Backups-laptop-k7q2m9zd-2027-03-10T14:00:05.checkpoint",
            "laptop",
        ),
        // The same name from another host.
        (ours, "desktop"),
    ];
    let mut all = vec![archive(0, ours, "laptop", time)];
    for (n, (name, host)) in others.iter().enumerate() {
        all.push(archive(n as u8 + 1, name, host, time));
    }
    let taken = Doomed::pick(&all, &|a| is_ours(&set, a)).unwrap();
    assert_eq!(taken.names().collect::<Vec<_>>(), [ours]);
}

#[test]
fn checkpoints_of_ours_are_known() {
    let set = set();
    let time = at("2027-03-10T14:00:05Z");
    let is = |name: &str| is_our_checkpoint(&set, &archive(1, name, "laptop", time));
    let name = "Backups-laptop-k7q2m9zd-2027-03-10T14:00:05";
    assert!(is(&format!("{name}.checkpoint")));
    assert!(is(&format!("{name}.checkpoint.2")));
    assert!(!is(name));
    assert!(!is(&format!("{name}.checkpoint.x")));
    assert!(!is("laptop-2027.checkpoint"));
}

#[test]
fn an_earlier_host_name_still_counts() {
    let mut set = set();
    set.hosts = vec!["laptop".into(), "newname".into()];
    let time = at("2027-03-10T14:00:05Z");
    let old = archive(
        1,
        "Backups-laptop-k7q2m9zd-2027-03-10T14:00:05",
        "laptop",
        time,
    );
    assert!(is_ours(&set, &old));
    assert!(archive_name(&set, time).starts_with("Backups-newname-"));
    set.prefix = "_Backups".into();
    assert!(!is_ours(&set, &old));
    assert!(archive_name(&set, time).starts_with("_Backups-newname-"));
}

#[test]
fn a_copied_home_starts_its_own_set() {
    let mut set = set();
    let old = archive_name(&set, at("2027-03-10T14:00:05Z"));
    let of_former = archive(
        2,
        "Backups-laptop-aaaaaaaa-2027-03-10T14:00:05",
        "laptop",
        at("2027-03-10T14:00:05Z"),
    );
    assert!(!is_ours(&set, &of_former));
    set.former = vec![SetId("aaaaaaaa".into())];
    assert!(is_ours(&set, &of_former));
    let original = set.clone();
    assert!(!set.claim("machine-one", "laptop"));
    assert_eq!(set, original);

    assert!(set.claim("machine-two", "laptop"));
    assert_ne!(set.id, original.id);
    assert_eq!(set.id.0.len(), 8);
    let theirs = archive(1, &old, "laptop", at("2027-03-10T14:00:05Z"));
    assert!(!is_ours(&set, &theirs), "the old archives stay");
    assert!(!is_ours(&set, &of_former), "and those of its earlier ids");
    // The same every time, so that nothing has to be written.
    let mut again = original.clone();
    again.claim("machine-two", "laptop");
    assert_eq!(again.id, set.id);
}
