//! The computer goes to sleep: no lock and no connection stays behind, and everything goes on afterwards.

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use backups_core::{Cancel, Error, Location, PassphraseSource, Result, Secret, Session};
use common::*;

/// How long the app gives a suspension when logind allows five seconds.
const WITHIN: Duration = Duration::from_secs(3);

/// The stand-in for SSH, noting the process of each connection, with the server in a session of its own: as with a real
/// server, it outlives whatever happens to the processes here, and ends when its input does. While `gone` is there, the
/// server cannot be reached.
struct Server {
    location: Location,
    open: PathBuf,
    gone: PathBuf,
}

fn server(w: &World) -> Server {
    let mut location = remote(w);
    let ssh = w.temp.path().join("ssh-apart");
    let (open, gone) = (w.temp.path().join("open"), w.temp.path().join("gone"));
    fs::write(
        &ssh,
        format!(
            "#!/bin/sh\nif [ -e '{}' ]; then echo 'ssh: connect to host made-up-host port 22: Network is unreachable' >&2; exit 255; fi\necho $$ >> '{}'\nexec setsid '{}' \"$@\"\n",
            gone.display(),
            open.display(),
            location.ssh_command.as_deref().unwrap()
        ),
    )
    .unwrap();
    fs::set_permissions(&ssh, fs::Permissions::from_mode(0o755)).unwrap();
    location.ssh_command = Some(ssh.to_str().unwrap().into());
    Server {
        location,
        open,
        gone,
    }
}

impl Server {
    /// The connections that are still there.
    fn connections(&self) -> Vec<i32> {
        let ids = fs::read_to_string(&self.open).unwrap_or_default();
        ids.lines()
            .filter_map(|l| l.parse().ok())
            .filter(|id| running(*id))
            .collect()
    }
}

/// Whether a process is there and has not ended.
fn running(id: i32) -> bool {
    let stat = fs::read_to_string(format!("/proc/{id}/stat")).unwrap_or_default();
    stat.rsplit_once(") ")
        .is_some_and(|(_, rest)| !rest.starts_with('Z'))
}

/// Whether nobody has a lock on the repository.
fn free(w: &World) -> bool {
    let repo = w.fixture.repo();
    let roster = fs::read_to_string(repo.join("lock.roster")).unwrap_or_default();
    !repo.join("lock.exclusive").exists() && !roster.contains("[[")
}

/// Lets everything go on when a test fails, so that it ends and says why.
struct Ending<'a>(&'a Session, &'a Cancel);

impl Drop for Ending<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.1.cancel();
            self.0.resume();
        }
    }
}

/// The passphrase, counting how often it is asked for: once for each reader that is started.
struct Counted(AtomicUsize);

impl PassphraseSource for Counted {
    fn passphrase(&self, _: &Location) -> Result<Option<Secret>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(Some(Secret::new(backups_fixture::PASSPHRASE)))
    }
}

/// Like `World::session_with`, with the count of the readers started.
fn counted_session(w: &World, location: Location, open: &str) -> (Session, Arc<Counted>) {
    let home = w.fixture.dir.join("home");
    let env = vec![
        ("HOME".into(), home.clone().into()),
        ("BORG_BASE_DIR".into(), home.join("borg").into()),
        ("XDG_RUNTIME_DIR".into(), w.temp.path().into()),
        ("BACKUPS_TEST_SLOW_OPEN".into(), open.into()),
    ];
    let readers = Arc::new(Counted(AtomicUsize::new(0)));
    let session = Session::with_env(w.dirs.clone(), location, readers.clone(), env);
    session.allow_ssh();
    (session, readers)
}

fn wait_until(what: &str, limit: Duration, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < limit, "{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn during_a_long_reading(far: bool) {
    let w = world();
    let server = far.then(|| server(&w));
    let location = server
        .as_ref()
        .map_or_else(|| w.location(), |s| s.location.clone());
    // Every opening takes a while, so that the reading is long and mostly holds the lock.
    let (session, readers) = counted_session(&w, location, "0.2");
    let (cancel, stop) = (Cancel::new(), Cancel::new());
    std::thread::scope(|scope| {
        let _ending = Ending(&session, &cancel);
        let reading = scope.spawn(|| session.update(None, &cancel, &mut |_| {}));
        wait_until("never locked", Duration::from_secs(20), || !free(&w));
        let helper = session.helper_id().unwrap() as i32;
        // `helper_id` waits for the request under way.
        wait_until("never locked again", Duration::from_secs(20), || !free(&w));

        let asked = Instant::now();
        session.suspend(WITHIN);
        let took = asked.elapsed();
        assert!(took < Duration::from_secs(2), "{took:?}");
        assert!(free(&w));
        assert_eq!(session.helper_id(), None);
        assert!(!running(helper));
        if let Some(server) = &server {
            wait_until("a connection stayed", Duration::from_secs(2), || {
                server.connections().is_empty()
            });
        }
        assert!(!reading.is_finished(), "nothing was left to read");

        // A backup, with borg's patience of one second, has the repository to itself.
        w.fixture
            .backup("tern-home-2027-06-01T00:00:00", "2027-06-01T00:00:00");

        // Every call waits, and can be canceled.
        let started = readers.0.load(Ordering::SeqCst);
        let _ending_check = Ending(&session, &stop);
        let check = scope.spawn(|| session.check(&stop));
        std::thread::sleep(Duration::from_secs(2));
        assert!(!check.is_finished() && !reading.is_finished());
        assert!(free(&w));
        assert_eq!(session.helper_id(), None);
        assert_eq!(readers.0.load(Ordering::SeqCst), started);
        let asked = Instant::now();
        stop.cancel();
        assert!(matches!(check.join().unwrap(), Err(Error::Canceled)));
        assert!(asked.elapsed() < Duration::from_secs(1));

        session.resume();
        let read = reading.join().unwrap().unwrap();
        assert_eq!((read.indexed, read.failed), (12, 0));
    });
}

#[test]
fn a_sleeping_computer_holds_no_lock_on_a_folder() {
    during_a_long_reading(false);
}

#[test]
fn a_sleeping_computer_holds_no_lock_and_no_connection_on_a_server() {
    during_a_long_reading(true);
}

/// The network takes a while to come back after a sleep. The time before and during it does not count toward the limit
/// for a server that is away.
#[test]
fn a_network_that_is_not_back_after_a_sleep_is_waited_for() {
    let w = world();
    let server = server(&w);
    let session: Session = w.session_at(server.location.clone(), backups_fixture::PASSPHRASE);
    let cancel = Cancel::new();
    session.check(&cancel).unwrap();
    session.set_away_limit(Duration::from_secs(4));
    std::thread::sleep(Duration::from_millis(600));
    fs::write(&server.gone, "").unwrap();
    for id in server.connections() {
        // SAFETY: a stand-in that this test's session started.
        unsafe { libc::kill(id, libc::SIGKILL) };
    }
    std::thread::scope(|scope| {
        let _ending = Ending(&session, &cancel);
        let check = scope.spawn(|| session.check(&cancel));
        std::thread::sleep(Duration::from_secs(2));
        session.suspend(WITHIN);
        std::thread::sleep(Duration::from_secs(3));
        session.resume();
        // Five seconds after the server was lost, the limit is four.
        std::thread::sleep(Duration::from_secs(2));
        fs::remove_file(&server.gone).unwrap();
        check.join().unwrap().unwrap();
    });
}
