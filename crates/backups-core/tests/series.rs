//! Our archives go on the series that another program's left.

mod common;

use std::sync::Arc;

use backups_core::{Changes, Fixed, Secret, Session};
use backups_fixture::PASSPHRASE;
use common::*;

const OURS: [&str; 2] = [
    "Backups-tern-aaaaaaaa-2027-06-01T00:00:00",
    "Backups-tern-aaaaaaaa-2027-06-02T00:00:00",
];

fn session(w: &World) -> Session {
    let home = w.fixture.dir.join("home");
    let env = vec![
        ("HOME".into(), home.clone().into()),
        ("BORG_BASE_DIR".into(), home.join("borg").into()),
    ];
    let secret = Arc::new(Fixed(Secret::new(PASSPHRASE)));
    Session::with_env(w.dirs.clone(), w.location(), secret, env)
}

fn add_ours(w: &World) {
    w.fixture.write("home/ada/new one", b"new", 1_800_000_000);
    w.fixture.backup(OURS[0], "2027-06-01T00:00:00");
    w.fixture.write("home/ada/new two", b"newer", 1_800_000_000);
    w.fixture.backup(OURS[1], "2027-06-02T00:00:00");
}

/// One series with all fourteen, in which ours are told apart from the last one before them.
fn assert_one_series(w: &World) {
    let index = w.index();
    let all = archives(&index);
    assert_eq!(all.len(), 14);
    let marks = index.marks(only_series(&index), &at("")).unwrap();
    for mark in &marks[..2] {
        assert!(
            matches!(mark.changes, Changes::Counted { added: 1.., .. }),
            "{mark:?}"
        );
    }
}

fn before(w: &World) -> (String, String) {
    let index = w.index();
    let series = &index.series().unwrap()[0];
    (series.host.clone(), series.label.clone())
}

#[test]
fn ours_go_on_the_series_before() {
    let w = world();
    let mut session = session(&w);
    w.update(&session);
    let (host, label) = before(&w);
    add_ours(&w);
    session.continue_series("Backups-tern-aaaaaaaa-", (&host, &label));
    assert_eq!(w.update(&session).indexed, 2);
    assert_one_series(&w);
}
