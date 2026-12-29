//! With real OpenSSH and an `sshd` of the test's own on 127.0.0.1. The settings name every file, so nothing of the
//! user's own `~/.ssh` is read.

use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::process::Child;
use std::time::Duration;

use super::*;
use crate::{AppDirs, Location};

struct Ended(Child);

impl Drop for Ended {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Real {
    dir: tempfile::TempDir,
    _sshd: Ended,
}

impl Real {
    /// The server takes `server-ok` only. `ssh` on the `PATH` is the real one with these settings and `client_extra`.
    fn new(client_extra: &str) -> Real {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name).display().to_string();
        for name in ["bin", "home", "runtime"] {
            fs::create_dir(at(name)).unwrap();
        }
        for name in ["host", "server-ok"] {
            let made = Command::new("ssh-keygen")
                .args(["-q", "-t", "ed25519", "-N", "", "-f"])
                .arg(at(name))
                .status()
                .unwrap();
            assert!(made.success());
        }
        fs::copy(at("server-ok.pub"), at("authorized")).unwrap();
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        fs::write(
            at("sshd"),
            format!(
                "Port {port}\nListenAddress 127.0.0.1\nHostKey {}\nPidFile none\nAuthorizedKeysFile {}\n\
                 StrictModes no\nUsePAM no\nPasswordAuthentication no\nKbdInteractiveAuthentication no\n\
                 PermitUserRC no\n",
                at("host"),
                at("authorized")
            ),
        )
        .unwrap();
        let host = fs::read_to_string(at("host.pub")).unwrap();
        fs::write(at("known"), format!("testhost {host}")).unwrap();
        fs::write(
            at("config"),
            format!(
                "Host testhost\nHostName 127.0.0.1\nPort {port}\nHostKeyAlias testhost\nUserKnownHostsFile {}\n\
                 GlobalKnownHostsFile /dev/null\nUpdateHostKeys no\nIdentityFile none\n{}\n",
                at("known"),
                client_extra.replace("@DIR@", &at(""))
            ),
        )
        .unwrap();
        fs::write(
            at("bin/ssh"),
            format!(
                "#!/bin/sh\nexec /usr/bin/ssh -F '{}' \"$@\"\n",
                at("config")
            ),
        )
        .unwrap();
        fs::set_permissions(at("bin/ssh"), fs::Permissions::from_mode(0o700)).unwrap();
        let child = Command::new("/usr/sbin/sshd")
            .args(["-D", "-e", "-f", &at("sshd")])
            .stdin(Stdio::null())
            .stderr(fs::File::create(at("log")).unwrap())
            .spawn()
            .unwrap();
        let sshd = Ended(child);
        let start = std::time::Instant::now();
        while TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(start.elapsed() < Duration::from_secs(10), "no server");
            std::thread::sleep(Duration::from_millis(50));
        }
        Real { dir, _sshd: sshd }
    }

    fn at(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn exec(&self, agent: &Path) -> Exec {
        let path = format!("{}:/usr/bin:/bin", self.at("bin").display());
        let env = vec![
            ("PATH".into(), path.into()),
            ("HOME".into(), self.at("home").into()),
            ("XDG_RUNTIME_DIR".into(), self.at("runtime").into()),
            ("SSH_AUTH_SOCK".into(), agent.into()),
        ];
        let location = Location::new("ssh://testhost/srv/b");
        let exec = Exec::new(location, AppDirs::below(&self.at("app")), env);
        exec.allow_ssh();
        exec
    }
}

impl Drop for Real {
    /// A shared connection that was left open is ended through its socket, which is in this test's folder.
    fn drop(&mut self) {
        crate::exec::end_ssh(&self.at("cm"));
    }
}

#[test]
fn a_shared_connection_of_the_users_settings_does_not_answer_for_a_key() {
    let real = Real::new("ControlMaster auto\nControlPath @DIR@/cm\nControlPersist 20");
    let socket = real.at("agent");
    let agent = Command::new("ssh-agent")
        .args(["-D", "-a"])
        .arg(&socket)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let _agent = Ended(agent);
    while !socket.exists() {
        std::thread::sleep(Duration::from_millis(20));
    }
    let added = Command::new("ssh-add")
        .arg("-q")
        .arg(real.at("server-ok"))
        .env("SSH_AUTH_SOCK", &socket)
        .status()
        .unwrap();
    assert!(added.success());
    let exec = real.exec(&socket);
    assert_eq!(exec.sign_in().unwrap(), SignIn::NeedsAgent);
    // A key that the server does not have.
    let other = exec.dirs.data.join(KEYS).join("other");
    crate::exec::private_dir(other.parent().unwrap()).unwrap();
    let made = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(&other)
        .status()
        .unwrap();
    assert!(made.success());
    let tried = exec.try_key(&other);
    assert!(matches!(tried, Err(KeyError::StillRefused)), "{tried:?}");
    assert!(!real.at("cm").exists(), "a connection was left open");
}
