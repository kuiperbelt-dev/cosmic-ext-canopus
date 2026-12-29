//! What the tests of this crate share.
#![allow(dead_code, clippy::disallowed_methods)]

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::net::{TcpListener, TcpStream};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use backups_core::{
    AppDirs, Archive, ArchiveId, BackupPath, Cancel, Changes, Fixed, Index, LifeChange, Location,
    Mark, Secret, SeriesId, Session, Updated,
};
use backups_fixture::{Fixture, PASSPHRASE};

pub struct World {
    pub fixture: Fixture,
    pub dirs: AppDirs,
    pub temp: tempfile::TempDir,
}

/// A private copy of the fixture, with folders for the app beside it.
pub fn world() -> World {
    let temp = tempfile::tempdir().unwrap();
    World {
        fixture: Fixture::copy(&temp.path().join("fixture")),
        dirs: AppDirs::below(&temp.path().join("app")),
        temp,
    }
}

impl World {
    pub fn location(&self) -> Location {
        Location::new(self.fixture.repo().to_str().unwrap())
    }

    pub fn session(&self) -> Session {
        self.session_at(self.location(), PASSPHRASE)
    }

    pub fn session_at(&self, location: Location, passphrase: &str) -> Session {
        self.session_with(location, passphrase, &[])
    }

    /// Like `session_at`, with more variables for borg.
    pub fn session_with(
        &self,
        location: Location,
        passphrase: &str,
        more: &[(&str, &str)],
    ) -> Session {
        let home = self.fixture.dir.join("home");
        let mut env: Vec<(std::ffi::OsString, std::ffi::OsString)> = vec![
            ("HOME".into(), home.clone().into()),
            ("BORG_BASE_DIR".into(), home.join("borg").into()),
            ("XDG_RUNTIME_DIR".into(), self.temp.path().into()),
        ];
        env.extend(more.iter().map(|(k, v)| (k.into(), v.into())));
        let secret = Arc::new(Fixed(Secret::new(passphrase)));
        let session = Session::with_env(self.dirs.clone(), location, secret, env);
        session.allow_ssh();
        session
    }

    pub fn update(&self, session: &Session) -> Updated {
        session.update(None, &Cancel::new(), &mut |_| {}).unwrap()
    }

    pub fn index(&self) -> Index {
        Index::open(&self.dirs, &self.location()).unwrap()
    }

    /// A session with everything indexed, and the index.
    pub fn ready(&self) -> (Session, Index) {
        let session = self.session();
        self.update(&session);
        (session, self.index())
    }

    /// Extracts a whole archive with borg itself.
    pub fn borg_extract(&self, name: &str, into: &Path) {
        fs::create_dir_all(into).unwrap();
        let status = self
            .fixture
            .command("borg")
            .args(["extract", &self.fixture.archive(name)])
            .current_dir(into)
            .status()
            .unwrap();
        assert!(status.success());
    }
}

/// The archives of the only series, oldest first.
pub fn archives(index: &Index) -> Vec<Archive> {
    let mut all = index.archives(only_series(index)).unwrap();
    all.reverse();
    all
}

pub fn only_series(index: &Index) -> SeriesId {
    let series = index.series().unwrap();
    assert_eq!(series.len(), 1, "{series:?}");
    series[0].id
}

pub fn ids(index: &Index) -> Vec<ArchiveId> {
    archives(index).iter().map(|a| a.id).collect()
}

/// A file as it is on the disk. Hard-linked files have the path of the first of their names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OnDisk {
    pub mode: u32,
    pub size: u64,
    pub mtime: i64,
    pub target: Option<Vec<u8>>,
    pub first_name: Option<Vec<u8>>,
    pub contents: Vec<u8>,
    pub note: Option<Vec<u8>>,
}

/// Everything below a folder, by path in bytes.
pub fn walk(top: &Path) -> BTreeMap<Vec<u8>, OnDisk> {
    let mut found = BTreeMap::new();
    let mut names: BTreeMap<u64, Vec<Vec<u8>>> = BTreeMap::new();
    let mut todo = vec![top.to_path_buf()];
    while let Some(dir) = todo.pop() {
        for file in fs::read_dir(&dir).unwrap() {
            let path = file.unwrap().path();
            let meta = fs::symlink_metadata(&path).unwrap();
            let kind = meta.file_type();
            if kind.is_dir() {
                todo.push(path.clone());
            }
            let name = path
                .strip_prefix(top)
                .unwrap()
                .as_os_str()
                .as_bytes()
                .to_vec();
            if kind.is_file() && meta.nlink() > 1 {
                names.entry(meta.ino()).or_default().push(name.clone());
            }
            let one = OnDisk {
                mode: meta.mode(),
                size: if kind.is_dir() { 0 } else { meta.size() },
                mtime: meta.mtime() * 1_000_000_000 + meta.mtime_nsec(),
                target: kind.is_symlink().then(|| {
                    fs::read_link(&path)
                        .unwrap()
                        .as_os_str()
                        .as_bytes()
                        .to_vec()
                }),
                first_name: None,
                contents: if kind.is_file() {
                    fs::read(&path).unwrap()
                } else {
                    Vec::new()
                },
                note: if kind.is_file() { note(&path) } else { None },
            };
            found.insert(name, one);
        }
    }
    for mut same in names.into_values() {
        same.sort();
        for name in &same {
            found.get_mut(name).unwrap().first_name = Some(same[0].clone());
        }
    }
    found
}

/// The extended attribute `user.note`.
fn note(path: &Path) -> Option<Vec<u8>> {
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    let mut value = vec![0u8; 100];
    // SAFETY: both names end in NUL and the buffer has the length given.
    let n = unsafe {
        libc::getxattr(
            c.as_ptr(),
            c"user.note".as_ptr(),
            value.as_mut_ptr().cast(),
            value.len(),
        )
    };
    (n >= 0).then(|| value[..n as usize].to_vec())
}

/// All an index can say about a series, without what depends on the order things were read in.
pub fn told(index: &Index, series: SeriesId) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    let mut paths = std::collections::BTreeSet::new();
    let archives = index.archives(series).unwrap();
    for a in &archives {
        let mut todo = vec![BackupPath::root()];
        while let Some(folder) = todo.pop() {
            for e in index.list(a.id, &folder).unwrap() {
                writeln!(out, "{} {e:?}", a.name).unwrap();
                if e.kind == backups_core::Kind::Folder {
                    todo.push(e.path.clone());
                }
                paths.insert(e.path);
            }
        }
    }
    for p in &paths {
        let marks: Vec<Changes> = index
            .marks(series, p)
            .unwrap()
            .iter()
            .map(|m: &Mark| m.changes)
            .collect();
        let life: Vec<LifeChange> = index
            .life(series, p)
            .unwrap()
            .events
            .iter()
            .map(|e| e.what)
            .collect();
        let versions = index.versions(series, p).unwrap();
        writeln!(out, "{p:?} {marks:?} {life:?} {versions:?}").unwrap();
    }
    out
}

/// Fails unless the index says the same as one made from nothing.
pub fn same_as_new(w: &World) {
    let now = w.index();
    let other = World {
        fixture: backups_fixture::Fixture {
            dir: w.fixture.dir.clone(),
        },
        dirs: backups_core::AppDirs::below(&w.temp.path().join("again")),
        temp: tempfile::tempdir().unwrap(),
    };
    other.update(&other.session());
    let new = other.index();
    let (a, b) = (now.series().unwrap(), new.series().unwrap());
    let names = |s: &[backups_core::Series]| {
        s.iter()
            .map(|s| (s.host.clone(), s.label.clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&a), names(&b));
    for (a, b) in a.iter().zip(&b) {
        let (a, b) = (told(&now, a.id), told(&new, b.id));
        let differ = a.lines().zip(b.lines()).find(|(a, b)| a != b);
        assert!(a == b, "{:?}", differ);
    }
    std::fs::remove_dir_all(w.temp.path().join("again")).unwrap();
}

pub fn at(path: &str) -> BackupPath {
    BackupPath::from("home/ada").join(path)
}

/// A place reached through `borg serve`, with a program in place of SSH that runs it on this computer.
pub fn remote(w: &World) -> Location {
    let ssh = w.temp.path().join("ssh");
    // Called as: ssh [-p port] host borg serve ...
    fs::write(
        &ssh,
        "#!/bin/sh\nwhile [ \"$1\" != \"made-up-host\" ]; do shift; done\nshift\nexec \"$@\"\n",
    )
    .unwrap();
    fs::set_permissions(&ssh, fs::Permissions::from_mode(0o755)).unwrap();
    let mut location = Location::new(format!("ssh://made-up-host{}", w.fixture.repo().display()));
    location.ssh_command = Some(ssh.to_str().unwrap().into());
    location
}

/// A real SSH server of this computer's own `sshd`, with keys made for the test, serving the made-up repository.
pub struct Server {
    child: Child,
    /// The processes behind a connection that was frozen.
    frozen: RefCell<Vec<i32>>,
    log: PathBuf,
    pub location: Location,
}

impl Drop for Server {
    fn drop(&mut self) {
        for id in self.frozen.take() {
            // SAFETY: a process of this test, stopped by `freeze`, so it cannot have ended.
            unsafe { libc::kill(id, libc::SIGKILL) };
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Server {
    pub fn start(w: &World) -> Server {
        let dir = w.temp.path().join("server");
        fs::create_dir(&dir).unwrap();
        let at = |name: &str| dir.join(name).to_str().unwrap().to_string();
        let write = |name: &str, text: String| fs::write(dir.join(name), text).unwrap();
        for key in ["host", "client"] {
            let made = Command::new("ssh-keygen")
                .args(["-q", "-t", "ed25519", "-N", "", "-C", key, "-f", &at(key)])
                .status()
                .unwrap();
            assert!(made.success());
        }
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let home = w.fixture.dir.join("home");
        write(
            "serve",
            format!(
                "#!/bin/sh\nexport HOME='{0}' BORG_BASE_DIR='{0}/borg'\nexec borg serve\n",
                home.display()
            ),
        );
        fs::set_permissions(at("serve"), fs::Permissions::from_mode(0o700)).unwrap();
        write(
            "sshd",
            format!(
                "Port {port}\nListenAddress 127.0.0.1\nHostKey {}\nPidFile none\nAuthorizedKeysFile {}\nStrictModes no\n\
                 UsePAM no\nPasswordAuthentication no\nKbdInteractiveAuthentication no\nPermitUserRC no\n\
                 LogLevel VERBOSE\nForceCommand {}\n",
                at("host"),
                at("client.pub"),
                at("serve")
            ),
        );
        let key = fs::read_to_string(at("host.pub")).unwrap();
        write("known", format!("testhost {key}"));
        write(
            "ssh",
            format!(
                "Host testhost\nHostName 127.0.0.1\nPort {port}\nHostKeyAlias testhost\nIdentityFile {}\n\
                 IdentitiesOnly yes\nIdentityAgent none\nUserKnownHostsFile {}\nGlobalKnownHostsFile /dev/null\n\
                 StrictHostKeyChecking yes\nUpdateHostKeys no\nBatchMode yes\n",
                at("client"),
                at("known")
            ),
        );
        let log = dir.join("log");
        let child = Command::new("/usr/sbin/sshd")
            .args(["-D", "-e", "-f", &at("sshd")])
            .stdin(Stdio::null())
            .stderr(fs::File::create(&log).unwrap())
            .spawn()
            .unwrap();
        let mut location = Location::new(format!("ssh://testhost{}", w.fixture.repo().display()));
        location.ssh_command = Some(format!("ssh -F {}", at("ssh")));
        let server = Server {
            child,
            frozen: RefCell::default(),
            log,
            location,
        };
        let start = Instant::now();
        while TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "{}",
                server.said()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        server
    }

    /// The connections there are go silent, as after a change of network. New ones work.
    pub fn freeze(&self) {
        let field = |id: i32, n: usize| {
            let stat = fs::read_to_string(format!("/proc/{id}/stat")).ok()?;
            let (before, after) = stat.rsplit_once(") ")?;
            let after: Vec<&str> = after.split(' ').collect();
            Some(if n == 0 {
                before.split_once(" (")?.1.to_string()
            } else {
                after[n].to_string()
            })
        };
        let all: Vec<i32> = fs::read_dir("/proc")
            .unwrap()
            .filter_map(|f| f.ok()?.file_name().to_str()?.parse().ok())
            .collect();
        let mut below = vec![self.child.id() as i32];
        let mut n = 0;
        while n < below.len() {
            let parent = below[n].to_string();
            below.extend(
                all.iter()
                    .filter(|id| field(**id, 1).as_ref() == Some(&parent)),
            );
            n += 1;
        }
        let mut frozen = self.frozen.borrow_mut();
        for id in below.into_iter().skip(1) {
            if !frozen.contains(&id) && field(id, 0).is_some_and(|name| name.starts_with("sshd")) {
                // SAFETY: a process that the server of this test started.
                assert_eq!(unsafe { libc::kill(id, libc::SIGSTOP) }, 0);
                frozen.push(id);
            }
        }
        assert!(!frozen.is_empty());
    }

    pub fn said(&self) -> String {
        fs::read_to_string(&self.log).unwrap()
    }

    pub fn connections(&self) -> usize {
        self.said().matches("Accepted publickey").count()
    }
}
