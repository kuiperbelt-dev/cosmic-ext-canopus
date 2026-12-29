//! The line that the app adds to a server's `authorized_keys`, used by this computer's own `sshd` with keys made for
//! the test: borg works with it, in its folder and nowhere else.

#![allow(clippy::disallowed_methods)]

mod common;

use std::fs;
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use backups_core::{Cancel, Error, KeyError, Location, NoPassphrase, Secret, Session};
use backups_fixture::PASSPHRASE;
use common::*;

/// Ended by its own id.
struct Sshd(Child);

impl Drop for Sshd {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn keygen(at: &Path) {
    let made = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-C", "made-up", "-f"])
        .arg(at)
        .status()
        .unwrap();
    assert!(made.success());
}

/// Has the app put its key into `server/.ssh/authorized_keys`, through a stand-in for `ssh` that takes any password
/// and runs the script here. It asks for the password of `account`, `user@host` as SSH names the server. Everything
/// else it does is `otherwise`, a line of shell. It never runs itself.
fn installer(w: &World, server: &Path, otherwise: &str, account: &str, url: String) -> Session {
    let bin = server.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let ssh = bin.join("ssh");
    fs::write(
        &ssh,
        format!(
            "#!/bin/sh\nfor a in \"$@\"; do last=$a; done\n\
             case \" $* \" in *' -G '*) last= ;; esac\n\
             if [ \"$last\" != 'sh -s' ]; then {otherwise}; fi\n\
             \"$SSH_ASKPASS\" \"{account}'s password: \" >/dev/null || exit 255\n\
             HOME='{}' exec sh -s\n",
            server.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&ssh, fs::Permissions::from_mode(0o700)).unwrap();
    let env = vec![
        (
            "PATH".into(),
            format!("{}:/usr/bin:/bin", bin.display()).into(),
        ),
        ("HOME".into(), server.join("here").into()),
        ("XDG_RUNTIME_DIR".into(), w.temp.path().into()),
    ];
    let session = Session::with_env(
        w.dirs.clone(),
        Location::new(url),
        Arc::new(NoPassphrase),
        env,
    );
    session.allow_ssh();
    session
}

/// A server that lets in whoever its `authorized_keys` says, with what that says they may do.
fn serve(w: &World, server: &Path, passwords: &str) -> (Sshd, u16) {
    let at = |name: &str| server.join(name).display().to_string();
    keygen(&server.join("host"));
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let borg = w.temp.path().join("server-borg");
    fs::write(
        server.join("sshd"),
        format!(
            "Port {port}\nListenAddress 127.0.0.1\nHostKey {}\nPidFile none\nAuthorizedKeysFile {}\nStrictModes no\n\
             UsePAM no\nPasswordAuthentication {passwords}\nKbdInteractiveAuthentication no\nPermitUserRC no\n\
             SetEnv BORG_BASE_DIR={}\n",
            at("host"),
            at(".ssh/authorized_keys"),
            borg.display()
        ),
    )
    .unwrap();
    let host = fs::read_to_string(server.join("host.pub")).unwrap();
    fs::write(server.join("known"), format!("testhost {host}")).unwrap();
    let child = Command::new("/usr/sbin/sshd")
        .args(["-D", "-e", "-f", &at("sshd")])
        .stdin(Stdio::null())
        .stderr(fs::File::create(server.join("log")).unwrap())
        .spawn()
        .unwrap();
    let sshd = Sshd(child);
    let start = Instant::now();
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(start.elapsed() < Duration::from_secs(10), "no server");
        std::thread::sleep(Duration::from_millis(50));
    }
    (sshd, port)
}

/// SSH with only `keys`, offered in this order, and the settings of this test.
fn with_key(server: &Path, port: u16, key: &Path, path: &Path) -> Location {
    with_keys(server, port, &[key], path)
}

fn with_keys(server: &Path, port: u16, keys: &[&Path], path: &Path) -> Location {
    let config = server.join("client-config");
    fs::write(
        &config,
        format!(
            "Host testhost\nHostName 127.0.0.1\nPort {port}\nHostKeyAlias testhost\n{}\
             IdentitiesOnly yes\nIdentityAgent none\nUserKnownHostsFile {}\nGlobalKnownHostsFile /dev/null\n\
             StrictHostKeyChecking yes\nUpdateHostKeys no\nBatchMode yes\n",
            keys.iter()
                .map(|key| format!("IdentityFile {}\n", key.display()))
                .collect::<String>(),
            server.join("known").display()
        ),
    )
    .unwrap();
    let mut location = Location::new(format!("ssh://testhost{}", path.display()));
    location.ssh_command = Some(format!("ssh -F {}", config.display()));
    location
}

#[test]
fn borg_works_with_the_apps_key_in_its_folder_only() {
    let w = world();
    let folder = w.fixture.repo().parent().unwrap().to_path_buf();
    let server = w.temp.path().join("server");
    fs::create_dir_all(server.join(".ssh")).unwrap();
    let (_sshd, port) = serve(&w, &server, "no");
    // Added, tried and then used for the place it is for, all with the app's own SSH command.
    let config = server.join("own-config");
    fs::write(
        &config,
        format!(
            "Host testhost\nHostName 127.0.0.1\nPort {port}\nHostKeyAlias testhost\nUserKnownHostsFile {}\n\
             GlobalKnownHostsFile /dev/null\nIdentityFile none\nUpdateHostKeys no\n",
            server.join("known").display()
        ),
    )
    .unwrap();
    let said = Command::new("/usr/bin/ssh")
        .arg("-F")
        .arg(&config)
        .args(["-G", "testhost"])
        .output()
        .unwrap();
    let said = String::from_utf8(said.stdout).unwrap();
    let user = said.lines().find_map(|l| l.strip_prefix("user ")).unwrap();
    let otherwise = format!("exec /usr/bin/ssh -F '{}' \"$@\"", config.display());
    let account = format!("{user}@127.0.0.1");
    let url = format!("ssh://testhost{}", w.fixture.repo().display());
    let key = installer(&w, &server, &otherwise, &account, url.clone())
        .install_key(
            &Secret::new("made up"),
            folder.to_str().unwrap(),
            &Cancel::new(),
        )
        .unwrap();
    let mut location = Location::new(url);
    location.ssh_key = Some(key.clone());
    let path = format!("{}:/usr/bin:/bin", server.join("bin").display());
    let env = [("PATH", path.as_str()), ("SSH_AUTH_SOCK", "")];
    let session = w.session_with(location, PASSPHRASE, &env);
    session.check(&Cancel::new()).expect("the key serves borg");

    let check = |key: &Path, repo: &Path| {
        let location = with_key(&server, port, key, repo);
        w.session_at(location, PASSPHRASE).check(&Cancel::new())
    };
    // A repository that is not made yet, in the folder.
    let new = check(&key, &folder.join("Backups-tern"));
    assert!(matches!(new, Err(Error::NotThere)), "{new:?}");
    let outside = check(&key, &w.temp.path().join("other"));
    assert!(
        matches!(outside, Err(Error::ServerFolderNotAllowed { .. })),
        "{outside:?}"
    );

    // Asked for something else, the server runs borg all the same.
    check(&key, &w.fixture.repo()).expect("the key serves borg");
    let config = server.join("client-config");
    let marker = w.temp.path().join("marker");
    let out = Command::new("ssh")
        .arg("-F")
        .arg(&config)
        .args(["testhost", "touch"])
        .arg(&marker)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!marker.exists(), "{out:?}");

    // A key that the server does not know is an error at once: nothing waits for a password.
    let other = server.join("other-key");
    keygen(&other);
    let start = Instant::now();
    let refused = check(&other, &w.fixture.repo());
    assert!(
        matches!(refused, Err(Error::ServerRefused { .. })),
        "{refused:?}"
    );
    assert!(start.elapsed() < Duration::from_secs(10));
}

/// Real SSH with the real question for a password. This `sshd` runs as the user, so it takes none.
#[test]
fn ssh_asks_for_the_password_under_the_name_its_settings_give() {
    let w = world();
    let server = w.temp.path().join("server");
    fs::create_dir_all(server.join(".ssh")).unwrap();
    fs::write(server.join(".ssh/authorized_keys"), "").unwrap();
    let (_sshd, port) = serve(&w, &server, "yes");
    let config = server.join("client-config");
    let host = fs::read_to_string(server.join("host.pub")).unwrap();
    let known = format!("[127.0.0.1]:{port} {host}");
    fs::write(server.join("known"), known).unwrap();
    fs::write(
        &config,
        format!(
            "Host testhost\nHostName 127.0.0.1\nPort {port}\nUserKnownHostsFile {}\n\
             GlobalKnownHostsFile /dev/null\nIdentityAgent none\n",
            server.join("known").display()
        ),
    )
    .unwrap();
    let bin = server.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let ssh = bin.join("ssh");
    let script = format!(
        "#!/bin/sh\nexec /usr/bin/ssh -F '{}' \"$@\"\n",
        config.display()
    );
    fs::write(&ssh, script).unwrap();
    fs::set_permissions(&ssh, fs::Permissions::from_mode(0o700)).unwrap();
    let env = vec![
        (
            "PATH".into(),
            format!("{}:/usr/bin:/bin", bin.display()).into(),
        ),
        ("HOME".into(), server.join("here").into()),
        ("XDG_RUNTIME_DIR".into(), w.temp.path().into()),
    ];
    let session = Session::with_env(
        w.dirs.clone(),
        Location::new("ssh://testhost/srv/b"),
        Arc::new(NoPassphrase),
        env,
    );
    session.allow_ssh();
    let result = session.install_key(&Secret::new("made up"), "/srv/b", &Cancel::new());
    // Wrong, and not "never asked".
    assert!(matches!(result, Err(KeyError::WrongPassword)), "{result:?}");
}
