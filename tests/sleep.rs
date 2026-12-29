//! The window's part of sleeping: a made-up logind on a private bus, the engine, and a repository of its own. Never the
//! real system bus, and nothing here makes the computer sleep.

#![allow(clippy::disallowed_methods)]

use std::fs;
use std::sync::Arc;
use std::time::{Duration, Instant};

use backups_core::{AppDirs, Cancel, LiveRoot, Location, Secret};
use backups_fixture::bus::{Bus, Logind};
use backups_fixture::{Fixture, PASSPHRASE};
use cosmic_ext_canopus::engine::Engine;
use cosmic_ext_canopus::model::{Auth, Effect, Msg};
use cosmic_ext_canopus::{APP_NAME, sleep};

#[test]
fn the_computer_sleeps_only_after_the_repository_is_let_go() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::copy(&temp.path().join("fixture"));
    let bus = Bus::start();
    let logind = Logind::on(&bus);
    let (taken, signal) = (&logind.taken, |start| logind.sleeping(start));

    let dirs = AppDirs::below(&temp.path().join("app"));
    let live = LiveRoot::new(fixture.dir.join("live"));
    let mut engine = Engine::new(dirs, live, temp.path().join("data"), None);
    let home = fixture.dir.join("home");
    engine.env = vec![
        ("HOME".into(), home.clone().into()),
        ("BORG_BASE_DIR".into(), home.join("borg").into()),
        ("XDG_RUNTIME_DIR".into(), temp.path().into()),
        // Every opening holds the lock for this long.
        ("BACKUPS_TEST_SLOW_OPEN".into(), "1".into()),
    ];
    let engine = Arc::new(engine);
    sleep::watch(&engine, Some(&bus.address));
    let none = taken.recv_timeout(Duration::from_millis(500));
    assert!(none.is_err(), "held with nothing open");

    let repo = fixture.repo();
    let location = Location::new(repo.to_str().unwrap());
    let connect = |check| Effect::Connect {
        location: location.clone(),
        auth: Auth::Typed(Secret::new(PASSPHRASE)),
        check,
        slow: false,
    };
    let free = || {
        let roster = fs::read_to_string(repo.join("lock.roster")).unwrap_or_default();
        !repo.join("lock.exclusive").exists() && !roster.contains("[[")
    };
    let connected = |engine: &Engine| {
        let mut ok = false;
        engine.run(connect(Some(Cancel::new())), &mut |msg| {
            ok = matches!(msg, Msg::Connected { result: Ok(()) });
        });
        ok
    };

    /// Lets the opening go on when the test fails, so that it ends and says why.
    struct Resumed<'a>(&'a Engine);
    impl Drop for Resumed<'_> {
        fn drop(&mut self) {
            if std::thread::panicking() {
                self.0.resume();
            }
        }
    }
    std::thread::scope(|scope| {
        let _resumed = Resumed(&engine);
        let opening = scope.spawn(|| connected(&engine));
        let first = taken.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(
            first.asked,
            ["sleep", APP_NAME, "Closing the backup repository", "delay"]
        );
        let start = Instant::now();
        while free() {
            assert!(start.elapsed() < Duration::from_secs(20), "never locked");
            std::thread::sleep(Duration::from_millis(5));
        }

        let closed = first.closed();
        assert!(closed.try_recv().is_err());
        signal(true);
        closed
            .recv_timeout(Duration::from_secs(5))
            .expect("the inhibitor stayed");
        assert!(free(), "closed with the lock held");
        std::thread::sleep(Duration::from_millis(500));
        assert!(free() && taken.try_recv().is_err());

        signal(false);
        let second = taken.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(opening.join().unwrap());

        // And the next sleep is held back as the first was.
        let closed = second.closed();
        assert!(closed.try_recv().is_err());
        signal(true);
        closed.recv_timeout(Duration::from_secs(5)).unwrap();
        signal(false);
        taken.recv_timeout(Duration::from_secs(5)).unwrap();
    });
}
