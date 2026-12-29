//! The passphrase lookup against a stand-in Secret Service, and against gnome-keyring, each on a private bus that knows
//! no service folders, so nothing of the user's session can be reached or started.

#![allow(clippy::disallowed_methods)]

mod common;

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use backups_core::Location;
use backups_import::{KeyringProblem, Lookup, VortaKeyring, find};
use common::*;
use zbus::object_server::SignalEmitter;
use zbus::{ObjectServer, interface};
use zbus::{OwnedObjectPath, OwnedVariant, Variant};
use zruntime::block_on;

const URL: &str = "/media/ada/usb/borg";

/// A secret as the service sends it: session, parameters, value, content type.
type SecretStruct = (OwnedObjectPath, Vec<u8>, Vec<u8>, String);

struct Bus {
    daemon: Child,
    address: String,
    _dir: tempfile::TempDir,
}

impl Bus {
    fn start() -> Bus {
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
            .arg("--nofork")
            .arg("--print-address")
            .arg(format!("--config-file={}", config.display()))
            .stdout(Stdio::piped())
            .spawn()
            .expect("dbus-daemon is needed for these tests");
        let mut address = String::new();
        BufReader::new(daemon.stdout.take().unwrap())
            .read_line(&mut address)
            .unwrap();
        Bus {
            daemon,
            address: address.trim().to_owned(),
            _dir: dir,
        }
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}

/// What the stand-in does when asked to unlock.
#[derive(Clone, Copy, PartialEq)]
enum OnUnlock {
    Opens,
    Dismissed,
}

#[derive(Clone)]
struct State {
    locked: Arc<AtomicBool>,
    on_unlock: OnUnlock,
    /// A locked keyring shows its items in a search, or nothing.
    shows_locked: bool,
    attributes: HashMap<String, String>,
    asked: Arc<Mutex<Vec<HashMap<String, String>>>>,
}

fn path(p: &str) -> OwnedObjectPath {
    OwnedObjectPath::try_from(p).unwrap()
}

const SESSION: &str = "/org/freedesktop/secrets/session/1";
const COLLECTION: &str = "/org/freedesktop/secrets/collection/login";
const ITEM: &str = "/org/freedesktop/secrets/collection/login/1";
const PROMPT: &str = "/org/freedesktop/secrets/prompt/1";

struct Service(State);

#[interface(name = "org.freedesktop.Secret.Service")]
impl Service {
    fn open_session(
        &self,
        algorithm: &str,
        _input: Variant<'_>,
    ) -> zbus::fdo::Result<(OwnedVariant, OwnedObjectPath)> {
        assert_eq!(algorithm, "plain");
        Ok((Variant::from("").try_to_owned().unwrap(), path(SESSION)))
    }

    fn search_items(
        &self,
        attributes: HashMap<String, String>,
    ) -> (Vec<OwnedObjectPath>, Vec<OwnedObjectPath>) {
        self.0.asked.lock().unwrap().push(attributes.clone());
        let matches = attributes
            .iter()
            .all(|(k, v)| self.0.attributes.get(k) == Some(v));
        match (matches, self.0.locked.load(Ordering::SeqCst)) {
            (false, _) => (vec![], vec![]),
            (true, false) => (vec![path(ITEM)], vec![]),
            (true, true) if self.0.shows_locked => (vec![], vec![path(ITEM)]),
            (true, true) => (vec![], vec![]),
        }
    }

    fn unlock(&self, _objects: Vec<OwnedObjectPath>) -> (Vec<OwnedObjectPath>, OwnedObjectPath) {
        (vec![], path(PROMPT))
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
        self.0.locked.load(Ordering::SeqCst)
    }
}

struct Item(State);

#[interface(name = "org.freedesktop.Secret.Item")]
impl Item {
    #[zbus(property(emits_changed_signal = "false"))]
    fn locked(&self) -> bool {
        self.0.locked.load(Ordering::SeqCst)
    }

    fn get_secret(&self, _session: OwnedObjectPath) -> zbus::fdo::Result<(SecretStruct,)> {
        if self.0.locked.load(Ordering::SeqCst) {
            return Err(zbus::fdo::Error::AccessDenied("locked".into()));
        }
        Ok(((
            path(SESSION),
            vec![],
            b"made-up passphrase".to_vec(),
            "text/plain".into(),
        ),))
    }
}

struct Prompt(State);

#[interface(name = "org.freedesktop.Secret.Prompt")]
impl Prompt {
    async fn prompt(
        &self,
        _window: &str,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> zbus::fdo::Result<()> {
        if self.0.on_unlock == OnUnlock::Opens {
            self.0.locked.store(false, Ordering::SeqCst);
        }
        Prompt::completed(
            &emitter,
            self.0.on_unlock == OnUnlock::Dismissed,
            Variant::from(""),
        )
        .await?;
        Ok(())
    }

    #[zbus(signal)]
    async fn completed(
        emitter: &SignalEmitter<'_>,
        dismissed: bool,
        result: Variant<'_>,
    ) -> zbus::Result<()>;
}

fn state(locked: bool, on_unlock: OnUnlock) -> State {
    let attributes = [
        ("application", "Vorta"),
        ("service", "vorta-repo"),
        ("repo_url", URL),
        ("xdg:schema", "org.freedesktop.Secret.Generic"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .collect();
    State {
        locked: Arc::new(AtomicBool::new(locked)),
        on_unlock,
        shows_locked: true,
        attributes,
        asked: Arc::default(),
    }
}

fn serve(bus: &Bus, state: &State) -> zbus::Connection {
    block_on(async {
        let connection = zbus::connection::Builder::address(bus.address.as_str())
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
        server.at(PROMPT, Prompt(state.clone())).await.unwrap();
        connection
            .request_name("org.freedesktop.secrets")
            .await
            .unwrap();
        connection
    })
}

/// The lookup for `URL` with no Vorta file beside the keyring.
fn look(state: &State) -> Lookup {
    let bus = Bus::start();
    let _service = serve(&bus, state);
    let t = temp();
    VortaKeyring::new(&t.homes, None)
        .on_bus(&bus.address, false)
        .lookup(&Location::new(URL))
}

fn found(lookup: Lookup) -> Vec<u8> {
    match lookup {
        Lookup::Found(secret) => secret.expose().to_vec(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_saved_passphrase_is_asked_for_as_vorta_saves_it() {
    let state = state(false, OnUnlock::Opens);
    assert_eq!(found(look(&state)), b"made-up passphrase");
    let asked = state.asked.lock().unwrap();
    let mut keys: Vec<_> = asked[0].iter().collect();
    keys.sort();
    assert_eq!(
        keys,
        [
            (&"application".to_owned(), &"Vorta".to_owned()),
            (&"repo_url".to_owned(), &URL.to_owned()),
            (&"service".to_owned(), &"vorta-repo".to_owned()),
        ]
    );
}

#[test]
fn a_locked_keyring_is_unlocked_first() {
    for shows_locked in [true, false] {
        let mut state = state(true, OnUnlock::Opens);
        state.shows_locked = shows_locked;
        assert_eq!(found(look(&state)), b"made-up passphrase", "{shows_locked}");
    }
}

/// The passphrase Vorta keeps in its own file, with the keyring as `use_keyring` says and as `bus` answers.
fn with_vorta_file(use_keyring: bool, service: Option<State>) -> Lookup {
    let bus = Bus::start();
    let _service = service.map(|s| serve(&bus, &s));
    let t = temp();
    database(
        &t.homes.data.join("Vorta"),
        &format!(
            "UPDATE settingsmodel SET value = {} WHERE key = 'use_system_keyring';
             INSERT INTO repopassword VALUES (1, '{URL}', 'from vorta');",
            u8::from(use_keyring)
        ),
    );
    VortaKeyring::new(&t.homes, Some(find(&t.homes)[0].clone()))
        .on_bus(&bus.address, false)
        .lookup(&Location::new(URL))
}

#[test]
fn vortas_own_file_is_used_as_vorta_uses_it() {
    let open = || state(false, OnUnlock::Opens);
    let mut without_entry = open();
    without_entry.attributes.clear();
    // Vorta set not to use the keyring.
    assert_eq!(found(with_vorta_file(false, Some(open()))), b"from vorta");
    // The keyring comes first otherwise.
    assert_eq!(
        found(with_vorta_file(true, Some(open()))),
        b"made-up passphrase"
    );
    assert_eq!(
        found(with_vorta_file(true, Some(without_entry))),
        b"from vorta"
    );
    assert_eq!(found(with_vorta_file(true, None)), b"from vorta");
    // A locked keyring stays a locked keyring.
    assert!(matches!(
        with_vorta_file(true, Some(state(true, OnUnlock::Dismissed))),
        Lookup::Problem(KeyringProblem::Dismissed)
    ));
}

/// The encrypted exchange, against a real keyring with its files in a temp folder.
#[test]
fn gnome_keyring_gives_the_passphrase_over_an_encrypted_session() {
    let bus = Bus::start();
    let dir = tempfile::tempdir().unwrap();
    let folder = |name: &str| -> PathBuf {
        let p = dir.path().join(name);
        fs::create_dir_all(&p).unwrap();
        p
    };
    let mut daemon = Command::new("gnome-keyring-daemon")
        .args(["--foreground", "--components=secrets", "--unlock"])
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", folder("home"))
        .env("XDG_DATA_HOME", folder("data"))
        .env("XDG_RUNTIME_DIR", folder("run"))
        .env("DBUS_SESSION_BUS_ADDRESS", &bus.address)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("gnome-keyring-daemon is needed for this test");
    daemon
        .stdin
        .take()
        .unwrap()
        .write_all(b"keyring-password")
        .unwrap();
    let outcome = std::panic::catch_unwind(|| store_and_look(&bus.address));
    let _ = daemon.kill();
    let _ = daemon.wait();
    outcome.unwrap();
}

fn store_and_look(address: &str) {
    use secret_service::{EncryptionType, SecretService};
    block_on(async {
        let connection = zbus::connection::Builder::address(address)
            .build()
            .await
            .unwrap();
        // Bounded wait for the daemon to take its name.
        let dbus = zbus::fdo::DBusProxy::new(&connection).await.unwrap();
        let name = zbus::names::BusName::try_from("org.freedesktop.secrets").unwrap();
        for _ in 0..200 {
            if dbus.name_has_owner(name.clone()).await.unwrap() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let service = SecretService::connect_with_existing(EncryptionType::Dh, connection)
            .await
            .unwrap();
        let collection = service.get_default_collection().await.unwrap();
        collection
            .create_item(
                "Vorta Backup Repo",
                HashMap::from([
                    ("application", "Vorta"),
                    ("service", "vorta-repo"),
                    ("repo_url", URL),
                    ("xdg:schema", "org.freedesktop.Secret.Generic"),
                ]),
                "clé ünïcode".as_bytes(),
                true,
                "text/plain",
            )
            .await
            .unwrap();
    });
    let t = temp();
    let keyring = VortaKeyring::new(&t.homes, None).on_bus(address, true);
    assert_eq!(
        found(keyring.lookup(&Location::new(URL))),
        "clé ünïcode".as_bytes()
    );
    assert!(matches!(
        keyring.lookup(&Location::new("/nothing")),
        Lookup::NoEntry
    ));
}
