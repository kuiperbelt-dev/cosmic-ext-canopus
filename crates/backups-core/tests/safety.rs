//! This app only reads, never keeps others waiting, and says why something does not work.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;

use backups_core::{Cancel, Error, Location, NoPassphrase, Session};
use common::*;

/// Every file of the repository with its contents and time. A lock that nobody holds may leave an empty roster.
fn files(repo: &Path) -> BTreeMap<Vec<u8>, (i64, Vec<u8>)> {
    let all = walk(repo)
        .into_iter()
        .filter(|(p, _)| !p.starts_with(b"lock."));
    all.map(|(p, d)| {
        (
            p,
            (if d.contents.is_empty() { 0 } else { d.mtime }, d.contents),
        )
    })
    .collect()
}

fn locks(repo: &Path) -> Vec<String> {
    let names = fs::read_dir(repo)
        .unwrap()
        .map(|f| f.unwrap().file_name().into_string().unwrap());
    names.filter(|n| n.starts_with("lock.")).collect()
}

fn use_everything(w: &World, location: Location) {
    let session = w.session_at(location.clone(), backups_fixture::PASSPHRASE);
    session.check(&Cancel::new()).unwrap();
    w.update(&session);
    let index = backups_core::Index::open(&w.dirs, &location).unwrap();
    let newest = *ids(&index).last().unwrap();
    let mut text = Vec::new();
    session
        .read_file(
            newest,
            &at("Documents/Garden/Garden plan.md"),
            None,
            &mut text,
            &Cancel::new(),
        )
        .unwrap();
    assert_eq!(text, b"# Garden plan, new\n\n- Bed 1: beans\n");
    let into = w.temp.path().join("into");
    fs::create_dir_all(&into).unwrap();
    let done = session
        .extract(newest, &[at("")], &into, &Cancel::new(), &mut |_| {})
        .unwrap();
    assert!(done.failed.is_empty() && done.files > 200, "{done:?}");
    fs::remove_dir_all(&into).unwrap();
}

#[test]
fn nothing_in_the_repository_changes() {
    let w = world();
    let before = files(&w.fixture.repo());
    use_everything(&w, w.location());
    assert!(
        before == files(&w.fixture.repo()),
        "a read in a folder changed the repository"
    );
    assert_eq!(locks(&w.fixture.repo()), [] as [&str; 0]);
    use_everything(&w, remote(&w));
    assert!(
        before == files(&w.fixture.repo()),
        "a read over SSH changed the repository"
    );
    assert_eq!(locks(&w.fixture.repo()), [] as [&str; 0]);
    let session = w.session();
    session.use_command("test").unwrap();
    w.update(&session);
    assert!(
        before == files(&w.fixture.repo()),
        "a read with the borg command changed the repository"
    );
}

/// Runs `check` with the helper's own classes, and returns what it writes.
fn within_the_reader(w: &World, check: &str) -> String {
    let source = include_str!("../helper/reader.py")
        .strip_suffix("main()\n")
        .unwrap();
    let file = w.temp.path().join("check.py");
    // The helper keeps what is printed for itself, so an exception has to go the way of an answer.
    let tell = r#"
def tell(kind, error, trace):
    import traceback
    wire_out.write(''.join(traceback.format_exception(kind, error, trace)).encode())
    wire_out.send()
sys.excepthook = tell
setup_logging(level='warning')
"#;
    fs::write(&file, format!("{source}{tell}{check}")).unwrap();
    let out = w
        .fixture
        .command("/usr/bin/python3")
        .arg(&file)
        .arg(w.fixture.repo())
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap()
}

/// The helper's own classes, asked to write.
#[test]
fn the_reader_refuses_to_write() {
    let w = world();
    let check = r#"
repo = LocalReader(sys.argv[1], exclusive=False)
repo.start(1)
def refused(call, *args, **kwargs):
    try:
        call(*args, **kwargs)
    except (Refused, NeedsRecovery):
        return
    raise SystemExit('not refused: %s' % call)
refused(repo.put, b'x' * 32, b'data')
refused(repo.delete, b'x' * 32)
refused(repo.commit)
refused(repo.check, repair=True)
refused(repo.destroy)
refused(repo.break_lock)
refused(repo.save_key, b'key')
refused(repo.save_config, repo.path, repo.config)
refused(repo.commit_nonce_reservation, 1, 0)
refused(repo.compact_segments, 0.1)
refused(repo.prepare_txn, 1)
refused(repo.write_index)
refused(repo.create, repo.path)
repo.close()
far = RemoteReader.__new__(RemoteReader)
for name in ('put', 'delete', 'commit', 'check', 'destroy', 'break_lock', 'save_key', 'commit_nonce_reservation',
             'inject_exception'):
    refused(lambda: list(far.call_many(name, [{}])))
for flag in ('create', 'exclusive', 'append_only'):
    refused(lambda: list(far.call_many('open', [{flag: True}])))
far.p = far.sock = None
wire_out.write(b'all refused')
wire_out.send()
os._exit(0)
"#;
    let before = files(&w.fixture.repo());
    assert_eq!(within_the_reader(&w, check), "all refused");
    assert!(before == files(&w.fixture.repo()));
}

#[test]
fn a_repository_behind_ssh_is_opened_only_when_that_is_allowed() {
    let w = world();
    let mut location = remote(&w);
    let (ssh, started) = (
        location.ssh_command.clone().unwrap(),
        w.temp.path().join("started"),
    );
    let script = fs::read_to_string(&ssh).unwrap();
    let script = script.replace(
        "#!/bin/sh\n",
        &format!("#!/bin/sh\ntouch '{}'\n", started.display()),
    );
    fs::write(&ssh, script).unwrap();
    // Also written the short way.
    let short = format!("made-up-host:{}", w.fixture.repo().display());
    for url in [location.url.clone(), short] {
        location.url = url;
        for plain in [false, true] {
            let home = w.fixture.dir.join("home");
            let env = vec![
                ("HOME".into(), home.clone().into()),
                ("BORG_BASE_DIR".into(), home.join("borg").into()),
                ("XDG_RUNTIME_DIR".into(), w.temp.path().into()),
            ];
            let secret =
                backups_core::Fixed(backups_core::Secret::new(backups_fixture::PASSPHRASE));
            let session =
                Session::with_env(w.dirs.clone(), location.clone(), Arc::new(secret), env);
            if plain {
                session.use_command("a test").unwrap();
            }
            let cancel = Cancel::new();
            assert!(matches!(session.check(&cancel), Err(Error::SshNotAllowed)));
            let said = session.update(None, &cancel, &mut |_| {});
            assert!(matches!(said, Err(Error::SshNotAllowed)), "{said:?}");
            assert!(!started.exists());
            if location.url.starts_with("ssh:") {
                session.allow_ssh();
                session.check(&cancel).unwrap();
                drop(session);
                fs::remove_file(&started).unwrap();
            }
        }
    }
}

#[test]
fn an_unfinished_repository_is_left_alone() {
    for damage in ["cut", "gone"] {
        let w = world();
        let repo = w.fixture.repo();
        let names = fs::read_dir(&repo).unwrap().map(|f| f.unwrap().path());
        for path in names.collect::<Vec<_>>() {
            let name = path.file_name().unwrap().to_str().unwrap();
            if damage == "cut" && name.starts_with("index.") {
                let len = fs::metadata(&path).unwrap().len();
                fs::File::options()
                    .write(true)
                    .open(&path)
                    .unwrap()
                    .set_len(len / 2)
                    .unwrap();
            }
            if damage == "gone"
                && ["index.", "hints.", "integrity."]
                    .iter()
                    .any(|s| name.starts_with(s))
            {
                fs::remove_file(&path).unwrap();
            }
        }
        let before = files(&repo);
        let session = w.session();
        let said = session.update(None, &Cancel::new(), &mut |_| {});
        assert!(
            matches!(said, Err(Error::NeedsRecovery)),
            "{damage}: {said:?}"
        );
        assert!(
            before == files(&repo),
            "{damage}: the repository was changed"
        );
        // The next backup repairs it, and then all is well.
        w.fixture.backup("repaired", "2027-06-01T00:00:00");
        assert_eq!(w.update(&session).indexed, 13);
    }
}

#[test]
fn the_cause_is_said() {
    let w = world();
    let cancel = Cancel::new();
    let check =
        |location: Location, passphrase: &str| w.session_at(location, passphrase).check(&cancel);
    for (place, far) in [(w.location(), false), (remote(&w), true)] {
        let mut nowhere = place.clone();
        nowhere.url.push_str("-nowhere");
        assert!(
            matches!(check(place.clone(), "wrong"), Err(Error::PassphraseWrong)),
            "{far}"
        );
        assert!(matches!(check(nowhere, "x"), Err(Error::NotThere)), "{far}");
        let mut other = place.clone();
        other.url = other.url.replace("fixture/repo", "fixture/live");
        assert!(
            matches!(check(other, "x"), Err(Error::NotARepository { .. })),
            "{far}"
        );
    }
    // Another try says the same, since the passphrase is asked for again.
    let wrong = w.session_at(w.location(), "wrong");
    for _ in 0..2 {
        assert!(matches!(wrong.check(&cancel), Err(Error::PassphraseWrong)));
    }
    let mut dead = remote(&w);
    dead.ssh_command = Some("/bin/false".into());
    assert!(matches!(check(dead, "x"), Err(Error::ServerAway { .. })));

    let home = w.fixture.dir.join("home");
    let env = vec![
        ("HOME".into(), home.clone().into()),
        ("BORG_BASE_DIR".into(), home.join("borg").into()),
    ];
    let none = Session::with_env(w.dirs.clone(), w.location(), Arc::new(NoPassphrase), env);
    assert!(matches!(none.check(&cancel), Err(Error::PassphraseNeeded)));
}

/// Linux shows the environment of a process to its user, unless the process has asked for no core dumps.
#[test]
fn the_reader_leaves_no_core_dump() {
    let w = world();
    let session = w.session();
    session.check(&Cancel::new()).unwrap();
    let id = session.helper_id().unwrap();
    let said = fs::read(format!("/proc/{id}/environ"));
    assert_eq!(
        said.unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );
}

#[test]
fn only_the_user_can_read_the_index() {
    let w = world();
    let (_session, _index) = w.ready();
    let mut files = 0;
    for top in [&w.dirs.data, &w.dirs.cache] {
        for (path, d) in walk(top) {
            assert_eq!(d.mode & 0o077, 0, "{}", String::from_utf8_lossy(&path));
            files += 1;
        }
        assert_eq!(fs::metadata(top).unwrap().permissions().mode() & 0o077, 0);
    }
    assert!(files >= 4);
}

#[test]
fn an_index_that_is_broken_or_of_another_edition_is_built_again() {
    let w = world();
    let (session, index) = w.ready();
    drop(index);
    fs::File::create(index_file(&w))
        .unwrap()
        .write_all(b"this is not a database, only some text")
        .unwrap();
    assert!(backups_core::Index::open(&w.dirs, &w.location()).is_err());
    assert_eq!(w.update(&session).indexed, 12);
    assert_eq!(archives(&w.index()).len(), 12);
}

/// A program from before an update may still be running: the index is the newer version's to use.
#[test]
fn an_index_of_a_newer_version_is_left_alone() {
    use std::os::unix::fs::MetadataExt;
    let w = world();
    let (session, index) = w.ready();
    drop(index);
    let file = index_file(&w);
    let db = rusqlite::Connection::open(&file).unwrap();
    db.execute("UPDATE info SET value = 1000 WHERE name = 'edition'", [])
        .unwrap();
    let before = fs::metadata(&file).unwrap().ino();
    let said = backups_core::Index::open(&w.dirs, &w.location()).err();
    assert!(matches!(said, Some(Error::IndexNewer)), "{said:?}");
    let said = session.update(None, &Cancel::new(), &mut |_| {});
    assert!(matches!(said, Err(Error::IndexNewer)), "{said:?}");
    assert_eq!(fs::metadata(&file).unwrap().ino(), before);
    let kept = db.query_row("SELECT value FROM info WHERE name = 'edition'", [], |r| {
        r.get::<_, i64>(0)
    });
    assert_eq!(kept.unwrap(), 1000);
}

/// The file of the only index.
fn index_file(w: &World) -> std::path::PathBuf {
    let mut all = walk(&w.dirs.data).into_keys();
    let file = all.find(|p| p.ends_with(b"index.sqlite")).unwrap();
    w.dirs.data.join(String::from_utf8(file).unwrap())
}
