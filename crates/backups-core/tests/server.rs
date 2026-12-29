//! A server used for the first time, with a stand-in for `ssh`: no server, and nothing of the user's SSH setup.

#![allow(clippy::disallowed_methods)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use backups_core::{AppDirs, Location, NoPassphrase, Session};

/// An `ssh` whose known hosts and keys are in `dir`, and whose server has the key `dir/host.pub`.
fn session(dir: &Path) -> Session {
    let ssh = dir.join("ssh");
    let script = format!(
        "#!/bin/sh\nd='{}'\n\
         case \" $* \" in *\" -G \"*) printf 'hostname nas\\nport 2222\\nuserknownhostsfile ~/known_hosts\\n\
         identityfile ~/.ssh/id_made_up\\n'; exit 0 ;; esac\n\
         for a in \"$@\"; do case \"$a\" in UserKnownHostsFile=*) \
         printf '[nas]:2222 %s\\n' \"$(cut -d' ' -f1,2 \"$d/host.pub\")\" > \"${{a#*=}}\" ;; esac; done\n",
        dir.display()
    );
    fs::write(&ssh, script).unwrap();
    fs::set_permissions(&ssh, fs::Permissions::from_mode(0o755)).unwrap();
    let mut location = Location::new("ssh://ada@nas:2222/srv/backups");
    location.ssh_command = Some(ssh.display().to_string());
    let env = vec![("HOME".into(), dir.into())];
    let session = Session::with_env(
        AppDirs::below(&dir.join("app")),
        location,
        Arc::new(NoPassphrase),
        env,
    );
    session.allow_ssh();
    session
}

fn server() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let made = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-C", "made-up", "-f"])
        .arg(dir.path().join("host"))
        .status()
        .unwrap();
    assert!(made.success());
    dir
}

#[test]
fn a_new_servers_key_is_shown_and_known_only_after_a_yes() {
    let dir = server();
    let session = session(dir.path());
    let key = session.server_key().expect("a key to show");
    let real = Command::new("ssh-keygen")
        .args(["-l", "-f"])
        .arg(dir.path().join("host.pub"))
        .output()
        .unwrap();
    let real = String::from_utf8(real.stdout).unwrap();
    let hash = real.split(' ').nth(1).unwrap();
    assert_eq!(key.fingerprint, format!("ED25519 {hash}"));
    let known = dir.path().join("known_hosts");
    assert!(!known.exists(), "nothing is trusted by looking");

    fs::write(&known, "other ssh-ed25519 AAAA").unwrap();
    session.trust(&key).unwrap();
    let lines: Vec<String> = fs::read_to_string(&known)
        .unwrap()
        .lines()
        .map(String::from)
        .collect();
    assert_eq!(lines[0], "other ssh-ed25519 AAAA");
    assert!(lines[1].starts_with("[nas]:2222 ssh-ed25519 "), "{lines:?}");
    // A key is known now: another one is a change, which is never offered.
    assert_eq!(session.server_key(), None);
}

#[test]
fn this_computers_key_is_made_once_and_never_over_another() {
    let dir = server();
    let session = session(dir.path());
    let first = session.public_key().unwrap();
    assert!(first.starts_with("ssh-ed25519 "), "{first}");
    let private = fs::read(dir.path().join(".ssh/id_ed25519")).unwrap();
    assert_eq!(session.public_key().unwrap(), first);
    assert_eq!(
        fs::read(dir.path().join(".ssh/id_ed25519")).unwrap(),
        private
    );
    // A key that SSH would use goes before a new one.
    fs::write(dir.path().join(".ssh/id_made_up.pub"), "ssh-rsa BBBB own\n").unwrap();
    assert_eq!(session.public_key().unwrap(), "ssh-rsa BBBB own");
}
