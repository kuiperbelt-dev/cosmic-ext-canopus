//! Borg's locks: never held for long, never one of others removed, and none of its own left in the way.

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use backups_core::{Cancel, Error, Location, Progress, Schedule, Session, Waiting};
use common::*;

/// Kills the reader while it holds the lock; the next backup, with borg's own patience of one second, must work.
fn a_killed_reader(w: &World, location: Location) {
    let session = Arc::new(w.session_at(location, backups_fixture::PASSPHRASE));
    session.check(&Cancel::new()).unwrap();
    let stop = Cancel::new();
    let busy = std::thread::spawn({
        let (session, stop) = (session.clone(), stop.clone());
        move || {
            while !stop.is_canceled() {
                let _ = session.check(&stop);
            }
        }
    });
    let start = Instant::now();
    let held = || {
        let roster = fs::read_to_string(w.fixture.repo().join("lock.roster")).unwrap_or_default();
        roster.contains("shared") && roster.contains("[[")
    };
    let helper = loop {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "the lock was never seen"
        );
        let Some(id) = session.helper_id() else {
            continue;
        };
        // SAFETY: a process of this test.
        unsafe { libc::kill(id as i32, libc::SIGSTOP) };
        if held() {
            break id;
        }
        // SAFETY: as above.
        unsafe { libc::kill(id as i32, libc::SIGCONT) };
    };
    // No other reader starts in its place.
    stop.cancel();
    // SAFETY: as above.
    unsafe { libc::kill(helper as i32, libc::SIGKILL) };
    // Panics when borg gives up, which it does after waiting one second for the lock.
    w.fixture.backup("after-the-kill", "2027-06-01T00:00:00");
    busy.join().unwrap();
    session.check(&Cancel::new()).unwrap();
}

#[test]
fn a_killed_reader_does_not_block_the_next_backup() {
    let w = world();
    a_killed_reader(&w, w.location());
}

/// A session that gives up on a lock that stays.
fn impatient(w: &World) -> Session {
    let mut session = w.session();
    session.set_patience(Duration::from_secs(2));
    session
}

/// Who this computer is in borg's locks.
fn host(w: &World) -> String {
    let said = w
        .fixture
        .command("/usr/bin/python3")
        .args(["-c", "import borg.platform as p; print(p.hostid, end='')"])
        .output()
        .unwrap();
    assert!(said.status.success());
    String::from_utf8(said.stdout).unwrap()
}

/// Above the largest process number that Linux gives out.
const NOBODY: u32 = 99_999_999;

/// A backup in a container has this computer's name and a process number that nobody has out here.
#[test]
fn locks_of_others_stay_also_when_their_process_is_not_seen_here() {
    let w = world();
    let (repo, host) = (w.fixture.repo(), host(&w));
    let (session, index) = w.ready();
    let roster = repo.join("lock.roster");
    let read = |session: &Session| {
        let mut text = Vec::new();
        let file = at("Documents/Garden/Garden plan.md");
        session.read_file(
            *ids(&index).last().unwrap(),
            &file,
            None,
            &mut text,
            &Cancel::new(),
        )
    };

    fs::write(
        &roster,
        format!(r#"{{"shared": [["{host}", {NOBODY}, 0]], "exclusive": []}}"#),
    )
    .unwrap();
    session.check(&Cancel::new()).unwrap();
    read(&session).unwrap();
    drop(session);
    let left = fs::read_to_string(&roster).unwrap();
    assert!(left.contains(&NOBODY.to_string()), "{left}");
    assert_eq!(left.matches(&host).count(), 1, "{left}");

    let lock = repo.join("lock.exclusive");
    let entry = lock.join(format!("{host}.{NOBODY}-0"));
    fs::create_dir(&lock).unwrap();
    fs::write(&entry, "").unwrap();
    let all = format!(r#"{{"shared": [], "exclusive": [["{host}", {NOBODY}, 0]]}}"#);
    fs::write(&roster, &all).unwrap();
    let session = impatient(&w);
    assert!(matches!(session.check(&Cancel::new()), Err(Error::Busy)));
    drop(session);
    assert!(entry.exists());
    assert_eq!(fs::read_to_string(&roster).unwrap(), all);
}

/// Kills the reader of a session that has just been used, and writes locks with its process number, before or after its
/// end. Returns the number and what is in the roster.
fn locks_with_the_number_of_a_killed_reader(
    w: &World,
    session: &Session,
    after: bool,
) -> (u32, String) {
    let (repo, host) = (w.fixture.repo(), host(w));
    session.check(&Cancel::new()).unwrap();
    let id = session.helper_id().unwrap();
    // By then it has let go of its own lock.
    std::thread::sleep(Duration::from_millis(600));
    // SAFETY: a process of this test.
    let signal = |s| assert_eq!(unsafe { libc::kill(id as i32, s) }, 0);
    signal(libc::SIGSTOP);
    if after {
        signal(libc::SIGKILL);
        std::thread::sleep(Duration::from_millis(500));
    }
    fs::create_dir(repo.join("lock.exclusive")).unwrap();
    fs::write(repo.join(format!("lock.exclusive/{host}.{id}-0")), "").unwrap();
    let roster = format!(r#"{{"shared": [["{host}", {id}, 0], ["{host}", {NOBODY}, 0]]}}"#);
    fs::write(repo.join("lock.roster"), &roster).unwrap();
    if !after {
        signal(libc::SIGKILL);
    }
    (id, roster)
}

#[test]
fn a_lock_that_a_killed_reader_left_is_removed_by_the_next_one() {
    let w = world();
    let session = w.session();
    let (id, _) = locks_with_the_number_of_a_killed_reader(&w, &session, false);
    session.check(&Cancel::new()).unwrap();
    drop(session);
    assert!(!w.fixture.repo().join("lock.exclusive").exists());
    let left = fs::read_to_string(w.fixture.repo().join("lock.roster")).unwrap();
    assert!(
        !left.contains(&format!(" {id},")) && left.contains(&NOBODY.to_string()),
        "{left}"
    );
}

/// A backup in a container can have any number, also this one.
#[test]
fn a_lock_written_after_a_reader_was_killed_is_not_its_own() {
    let w = world();
    let session = impatient(&w);
    let (_, roster) = locks_with_the_number_of_a_killed_reader(&w, &session, true);
    assert!(matches!(session.check(&Cancel::new()), Err(Error::Busy)));
    let lock = w.fixture.repo().join("lock.exclusive");
    assert_eq!(fs::read_dir(&lock).unwrap().count(), 1);
    // The shared one stays too.
    fs::remove_dir_all(&lock).unwrap();
    session.check(&Cancel::new()).unwrap();
    drop(session);
    let left = fs::read_to_string(w.fixture.repo().join("lock.roster")).unwrap();
    assert_eq!(left.matches("99999999").count(), 1);
    assert_eq!(
        left.matches("[\"").count(),
        roster.matches("[\"").count(),
        "{left}"
    );
}

/// Runs `borg create` with a patience of one second again and again while `session` reads everything and extracts. The
/// backups start once everything was read one time, and the longest time the lock was held in any round is returned.
fn backups_meanwhile(w: &World, location: &Location, session: &Session, backups: u32) -> Duration {
    let stop = Cancel::new();
    // Also when a backup fails, or the other thread would go on forever.
    struct Stop<'a>(&'a Cancel);
    impl Drop for Stop<'_> {
        fn drop(&mut self) {
            self.0.cancel();
        }
    }
    let (read_once, first) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        let _stop = Stop(&stop);
        let reader = scope.spawn(|| {
            let round = || -> backups_core::Result<()> {
                session.update(None, &stop, &mut |_| {})?;
                let index = backups_core::Index::open(&w.dirs, location)?;
                let newest = *ids(&index).last().unwrap();
                let into = tempfile::tempdir().unwrap();
                session.extract(newest, &[at("")], into.path(), &stop, &mut |_| {})?;
                fs::remove_dir_all(w.dirs.data.join("index"))?;
                Ok(())
            };
            let mut longest = Duration::ZERO;
            while !stop.is_canceled() {
                match round() {
                    Ok(()) | Err(Error::Canceled) => {}
                    Err(e) => panic!("{e:?}"),
                }
                // Each round counts its holds anew.
                longest = longest.max(session.longest_hold());
                let _ = read_once.send(());
            }
            longest
        });
        first.recv().expect("the reader reads");
        for n in 0..backups {
            // Panics when borg gives up, which it does after one second.
            w.fixture.backup(
                &format!("tern-home-2027-06-01T00:00:{n:02}"),
                &format!("2027-06-01T00:00:{n:02}"),
            );
        }
        stop.cancel();
        reader.join().expect("the reader did not fail")
    })
}

#[test]
fn backups_get_in_while_everything_is_read() {
    for far in [false, true] {
        let w = world();
        let location = if far { remote(&w) } else { w.location() };
        let session = w.session_at(location.clone(), backups_fixture::PASSPHRASE);
        let longest = backups_meanwhile(&w, &location, &session, 8);
        // Over SSH up to a fifth of a second of waiting for the lock is counted with it.
        let limit = Duration::from_millis(if far { 800 } else { 600 });
        assert!(longest > Duration::ZERO && longest < limit, "{longest:?}");
    }
}

/// Also when it is someone who waits for one file, and for longer than any patience of the app's own.
#[test]
fn a_running_backup_is_waited_for() {
    let w = world();
    let (session, index) = w.ready();
    w.fixture
        .backup("tern-home-2027-06-01T00:00:00", "2027-06-01T00:00:00");
    let hold = |seconds: &str| {
        let mut borg = w.fixture.command("borg");
        borg.args([
            "with-lock",
            w.fixture.repo().to_str().unwrap(),
            "sh",
            "-c",
            &format!("echo held; sleep {seconds}"),
        ]);
        let mut child = borg.stdout(Stdio::piped()).spawn().unwrap();
        let mut line = String::new();
        std::io::BufRead::read_line(
            &mut std::io::BufReader::new(child.stdout.take().unwrap()),
            &mut line,
        )
        .unwrap();
        child
    };
    let mut backup = hold("4");
    let mut waits = 0;
    let start = Instant::now();
    let done = session.update(None, &Cancel::new(), &mut |p| {
        waits += u32::from(matches!(p, Progress::WaitingForLock { .. }))
    });
    assert_eq!(done.unwrap().indexed, 1);
    assert!(
        waits >= 1 && start.elapsed() > Duration::from_secs(3),
        "{waits} {:?}",
        start.elapsed()
    );
    assert_eq!(session.status().tally.waits, 1);
    backup.wait().unwrap();

    let mut backup = hold("14");
    // Canceling does not wait for the other program.
    let cancel = Cancel::new();
    let start = Instant::now();
    let stopped = session.update(None, &cancel, &mut |_| cancel.cancel());
    assert!(matches!(stopped, Err(Error::Canceled)) && start.elapsed() < Duration::from_secs(4));
    let file = at("Projects/run.sh");
    let (mut text, first) = (Vec::new(), ids(&index)[0]);
    std::thread::scope(|scope| {
        let reading =
            scope.spawn(|| session.read_file(first, &file, None, &mut text, &Cancel::new()));
        std::thread::sleep(Duration::from_secs(3));
        assert_eq!(session.status().waiting, Some(Waiting::Backup));
        reading.join().unwrap().unwrap();
    });
    assert!(
        start.elapsed() > Duration::from_secs(12),
        "{:?}",
        start.elapsed()
    );
    assert!(!text.is_empty());
    assert_eq!(session.status().waiting, None);
    backup.wait().unwrap();
}

/// The listing goes ahead; the reading of the archives leaves the repository to the backup that is due.
#[test]
fn the_long_reading_pauses_for_a_backup_that_is_due() {
    let w = world();
    let session = w.session();
    let in_half_a_minute = SystemTime::now() + Duration::from_secs(30);
    let at = in_half_a_minute.duration_since(UNIX_EPOCH).unwrap();
    session.expect(Schedule::Daily {
        at: at.as_secs() as i64,
    });
    let cancel = Cancel::new();
    let mut listed = 0;
    let done = std::thread::scope(|scope| {
        scope.spawn(|| {
            let given_up = Instant::now() + Duration::from_secs(25);
            let mut waiting = None;
            while waiting != Some(Waiting::Due) && Instant::now() < given_up {
                std::thread::sleep(Duration::from_millis(100));
                waiting = session.status().waiting;
            }
            cancel.cancel();
            assert_eq!(waiting, Some(Waiting::Due));
        });
        session.update(None, &cancel, &mut |p| {
            if let Progress::Listed { waiting, .. } = p {
                listed = waiting;
            }
        })
    });
    assert!(matches!(done, Err(Error::Canceled)), "{done:?}");
    assert_eq!(listed, 12);
    assert_eq!(session.status().waiting, None);
}

#[test]
fn a_network_that_is_gone_for_a_while_is_waited_for() {
    let w = world();
    let mut location = remote(&w);
    // The stand-in for SSH refuses while this file is there, and counts how often.
    let gone = w.temp.path().join("gone");
    let tries = w.temp.path().join("tries");
    let open = w.temp.path().join("open");
    let ssh = w.temp.path().join("ssh-that-can-fail");
    fs::write(
        &ssh,
        format!(
            "#!/bin/sh\nif [ -e '{}' ]; then echo >> '{}'; echo 'ssh: connect to host made-up-host port 22: Network is unreachable' >&2; exit 255; fi\necho $$ >> '{}'\nexec '{}' \"$@\"\n",
            gone.display(),
            tries.display(),
            open.display(),
            location.ssh_command.as_deref().unwrap()
        ),
    )
    .unwrap();
    fs::set_permissions(&ssh, fs::Permissions::from_mode(0o755)).unwrap();
    location.ssh_command = Some(ssh.to_str().unwrap().into());
    let session = w.session_at(location, backups_fixture::PASSPHRASE);
    let cancel = Cancel::new();
    session.check(&cancel).unwrap();
    std::thread::sleep(Duration::from_secs(1));

    // The connections there are end with the network, the one that waits ready for the next opening too.
    let lose = || {
        fs::write(&gone, "").unwrap();
        for id in fs::read_to_string(&open).unwrap().lines() {
            // SAFETY: a stand-in that this test's session started, or a number that is free again.
            unsafe { libc::kill(id.parse().unwrap(), libc::SIGKILL) };
        }
        fs::write(&open, "").unwrap();
    };
    lose();
    std::thread::scope(|scope| {
        let back = scope.spawn(|| {
            std::thread::sleep(Duration::from_secs(5));
            fs::remove_file(&gone).unwrap();
        });
        session.check(&cancel).unwrap();
        back.join().unwrap();
    });
    let refused = fs::read_to_string(&tries).unwrap().lines().count();
    assert!((2..12).contains(&refused), "{refused}");

    // Cancel ends the waiting at once.
    std::thread::sleep(Duration::from_secs(1));
    lose();
    let cancel = Cancel::new();
    std::thread::scope(|scope| {
        let one = scope.spawn(|| session.check(&cancel));
        std::thread::sleep(Duration::from_secs(5));
        let asked = Instant::now();
        cancel.cancel();
        assert!(matches!(one.join().unwrap(), Err(Error::Canceled)));
        assert!(asked.elapsed() < Duration::from_secs(2));
    });

    // Away for too long, it is said.
    session.set_away_limit(Duration::from_secs(3));
    let asked = Instant::now();
    let said = session.check(&Cancel::new());
    assert!(matches!(said, Err(Error::ServerAway { .. })), "{said:?}");
    assert!(asked.elapsed() >= Duration::from_secs(3));
}
