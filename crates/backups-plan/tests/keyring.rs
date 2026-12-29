//! Against gnome-keyring on a private bus that knows no service folders, with its files in a temp folder.
#![allow(clippy::disallowed_methods)]

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};

use backups_core::{Location, PassphraseSource, Secret};
use backups_import::KeyringProblem;
use backups_plan::{Keyring, SetId};
use zruntime::block_on;

struct Private {
    bus: Child,
    keyring: Option<Child>,
    address: String,
    _dir: tempfile::TempDir,
}

impl Private {
    fn start() -> Private {
        let dir = tempfile::tempdir().unwrap();
        let folder = |name: &str| {
            let p = dir.path().join(name);
            fs::create_dir_all(&p).unwrap();
            p
        };
        let config = dir.path().join("bus.conf");
        fs::write(
            &config,
            format!(
                "<busconfig><type>session</type><listen>unix:dir={}</listen><auth>EXTERNAL</auth>\
                 <policy context=\"default\"><allow send_destination=\"*\" eavesdrop=\"true\"/>\
                 <allow eavesdrop=\"true\"/><allow own=\"*\"/></policy></busconfig>",
                dir.path().display()
            ),
        )
        .unwrap();
        let mut bus = Command::new("dbus-daemon")
            .args(["--nofork", "--print-address"])
            .arg(format!("--config-file={}", config.display()))
            .stdout(Stdio::piped())
            .spawn()
            .expect("dbus-daemon is needed for these tests");
        let mut address = String::new();
        BufReader::new(bus.stdout.take().unwrap())
            .read_line(&mut address)
            .unwrap();
        let address = address.trim().to_owned();
        let mut keyring = Command::new("gnome-keyring-daemon")
            .args(["--foreground", "--components=secrets", "--unlock"])
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", folder("home"))
            .env("XDG_DATA_HOME", folder("data"))
            .env("XDG_RUNTIME_DIR", folder("run"))
            .env("DBUS_SESSION_BUS_ADDRESS", &address)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("gnome-keyring-daemon is needed for these tests");
        keyring
            .stdin
            .take()
            .unwrap()
            .write_all(b"made-up-keyring-password")
            .unwrap();
        wait_for_name(&address);
        Private {
            bus,
            keyring: Some(keyring),
            address,
            _dir: dir,
        }
    }
}

fn wait_for_name(address: &str) {
    block_on(async {
        let connection = zbus::connection::Builder::address(address)
            .build()
            .await
            .unwrap();
        let dbus = zbus::fdo::DBusProxy::new(&connection).await.unwrap();
        let name = zbus::names::BusName::try_from("org.freedesktop.secrets").unwrap();
        for _ in 0..200 {
            if dbus.name_has_owner(name.clone()).await.unwrap() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("the keyring did not start");
    })
}

impl Drop for Private {
    fn drop(&mut self) {
        for child in self.keyring.iter_mut().chain([&mut self.bus]) {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// The items as the keyring holds them: label and attributes.
fn items(address: &str) -> Vec<(String, HashMap<String, String>)> {
    use secret_service::{EncryptionType, SecretService};
    block_on(async {
        let connection = zbus::connection::Builder::address(address)
            .build()
            .await
            .unwrap();
        let service = SecretService::connect_with_existing(EncryptionType::Dh, connection)
            .await
            .unwrap();
        let collection = service.get_default_collection().await.unwrap();
        let mut out = Vec::new();
        for item in collection.get_all_items().await.unwrap() {
            out.push((
                item.get_label().await.unwrap(),
                item.get_attributes().await.unwrap(),
            ));
        }
        out
    })
}

#[test]
fn a_key_is_saved_and_given_back() {
    let private = Private::start();
    let keyring = |set: &str| Keyring::new(SetId(set.into())).on_bus(private.address.clone(), true);
    let here = Location::new("/x");
    assert!(keyring("aaaaaaaa").passphrase(&here).unwrap().is_none());
    keyring("aaaaaaaa")
        .save("Field Disk", &Secret::new("ABCD-EFGH"))
        .unwrap();
    keyring("bbbbbbbb")
        .save("nas", &Secret::new("JKMN-PQRS"))
        .unwrap();
    let got = keyring("aaaaaaaa").passphrase(&here).unwrap().unwrap();
    assert_eq!(got.expose(), b"ABCD-EFGH");
    // Saved again, it takes the place of the first.
    keyring("aaaaaaaa")
        .save("Field Disk", &Secret::new("TVWX-YZ01"))
        .unwrap();
    let got = keyring("aaaaaaaa").never_ask().passphrase(&here).unwrap();
    assert_eq!(got.unwrap().expose(), b"TVWX-YZ01");
    let mut saved = items(&private.address);
    saved.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(saved.len(), 2);
    assert_eq!(saved[0].0, "Canopus: Field Disk");
    assert_eq!(saved[0].1["application"], "cosmic-ext-canopus");
    assert_eq!(saved[0].1["set"], "aaaaaaaa");
}

#[test]
fn no_service_is_a_problem_and_not_an_empty_keyring() {
    let keyring = Keyring::new(SetId("aaaaaaaa".into())).on_bus("unix:path=/nonexistent", false);
    let error = keyring.passphrase(&Location::new("/x")).unwrap_err();
    assert_eq!(KeyringProblem::of(&error), Some(KeyringProblem::NoService));
    let saved = keyring.save("x", &Secret::new("k"));
    assert_eq!(saved, Err(KeyringProblem::NoService));
}
