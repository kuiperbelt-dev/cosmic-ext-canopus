//! Against a stand-in Secret Service on a private bus, for what a real keyring cannot be made to do.
#![allow(clippy::disallowed_methods)]

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use backups_core::{Location, PassphraseSource, Secret};
use backups_import::KeyringProblem;
use backups_plan::{Keyring, SetId};
use zbus::{ObjectServer, OwnedObjectPath, OwnedVariant, Variant, interface};
use zruntime::block_on;

const COLLECTION: &str = "/org/freedesktop/secrets/collection/login";
const ITEM: &str = "/org/freedesktop/secrets/collection/login/1";
const SESSION: &str = "/org/freedesktop/secrets/session/1";

type SecretStruct = (OwnedObjectPath, Vec<u8>, Vec<u8>, String);

fn path(p: &str) -> OwnedObjectPath {
    OwnedObjectPath::try_from(p).unwrap()
}

/// Takes every secret and gives back another one.
#[derive(Clone)]
struct State {
    locked: bool,
    unlocks: Arc<AtomicUsize>,
}

struct Service(State);

#[interface(name = "org.freedesktop.Secret.Service")]
impl Service {
    fn open_session(
        &self,
        _algorithm: &str,
        _input: Variant<'_>,
    ) -> zbus::fdo::Result<(OwnedVariant, OwnedObjectPath)> {
        Ok((Variant::from("").try_to_owned().unwrap(), path(SESSION)))
    }

    fn search_items(
        &self,
        _attributes: HashMap<String, String>,
    ) -> (Vec<OwnedObjectPath>, Vec<OwnedObjectPath>) {
        match self.0.locked {
            true => (vec![], vec![path(ITEM)]),
            false => (vec![path(ITEM)], vec![]),
        }
    }

    fn unlock(&self, _objects: Vec<OwnedObjectPath>) -> (Vec<OwnedObjectPath>, OwnedObjectPath) {
        self.0.unlocks.fetch_add(1, Ordering::SeqCst);
        (vec![], path("/"))
    }

    fn read_alias(&self, _name: &str) -> OwnedObjectPath {
        path(COLLECTION)
    }
}

struct Collection(State);

#[interface(name = "org.freedesktop.Secret.Collection")]
impl Collection {
    #[zbus(property(emits_changed_signal = "false"))]
    fn locked(&self) -> bool {
        self.0.locked
    }

    fn create_item(
        &self,
        _properties: HashMap<String, OwnedVariant>,
        _secret: SecretStruct,
        _replace: bool,
    ) -> (OwnedObjectPath, OwnedObjectPath) {
        (path(ITEM), path("/"))
    }
}

struct Item(State);

#[interface(name = "org.freedesktop.Secret.Item")]
impl Item {
    #[zbus(property(emits_changed_signal = "false"))]
    fn locked(&self) -> bool {
        self.0.locked
    }

    fn get_secret(&self, _session: OwnedObjectPath) -> (SecretStruct,) {
        ((
            path(SESSION),
            vec![],
            b"something else".to_vec(),
            "text/plain".into(),
        ),)
    }
}

struct Bus {
    daemon: Child,
    _service: zbus::Connection,
    address: String,
    _dir: tempfile::TempDir,
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}

/// A bus that knows no service folders, so that nothing of the user's can be reached or started.
fn bus(state: &State) -> Bus {
    let dir = tempfile::tempdir().unwrap();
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
    let mut daemon = Command::new("dbus-daemon")
        .args(["--nofork", "--print-address"])
        .arg(format!("--config-file={}", config.display()))
        .stdout(Stdio::piped())
        .spawn()
        .expect("dbus-daemon is needed for these tests");
    let mut address = String::new();
    BufReader::new(daemon.stdout.take().unwrap())
        .read_line(&mut address)
        .unwrap();
    let address = address.trim().to_owned();
    let service = block_on(async {
        let connection = zbus::connection::Builder::address(address.as_str())
            .build()
            .await
            .unwrap();
        let server: &ObjectServer = connection.object_server();
        server
            .at("/org/freedesktop/secrets", Service(state.clone()))
            .await
            .unwrap();
        server
            .at(COLLECTION, Collection(state.clone()))
            .await
            .unwrap();
        server.at(ITEM, Item(state.clone())).await.unwrap();
        connection
            .request_name("org.freedesktop.secrets")
            .await
            .unwrap();
        connection
    });
    Bus {
        daemon,
        _service: service,
        address,
        _dir: dir,
    }
}

fn keyring(bus: &Bus) -> Keyring {
    Keyring::new(SetId("aaaaaaaa".into())).on_bus(bus.address.clone(), false)
}

#[test]
fn a_key_that_does_not_read_back_is_not_saved() {
    let state = State {
        locked: false,
        unlocks: Arc::default(),
    };
    let bus = bus(&state);
    let saved = keyring(&bus).save("x", &Secret::new("ABCD"));
    assert_eq!(saved, Err(KeyringProblem::Failed));
}

#[test]
fn in_the_background_a_locked_keyring_is_waited_for() {
    let state = State {
        locked: true,
        unlocks: Arc::default(),
    };
    let bus = bus(&state);
    let error = keyring(&bus)
        .never_ask()
        .passphrase(&Location::new("/x"))
        .unwrap_err();
    assert_eq!(KeyringProblem::of(&error), Some(KeyringProblem::Locked));
    let saved = keyring(&bus).never_ask().save("x", &Secret::new("ABCD"));
    assert_eq!(saved, Err(KeyringProblem::Locked));
    assert_eq!(state.unlocks.load(Ordering::SeqCst), 0, "nothing was asked");
}
