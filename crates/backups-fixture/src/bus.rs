//! A message bus of a test's own, with a made-up logind and a made-up notification service. Never the real buses.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::os::fd::OwnedFd;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;

use zbus::object_server::SignalEmitter;

/// A `dbus-daemon` that ends with this.
pub struct Bus {
    daemon: Child,
    pub address: String,
    _dir: tempfile::TempDir,
}

impl Bus {
    pub fn start() -> Bus {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("bus.conf");
        std::fs::write(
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

    fn serve<I: zbus::object_server::Interface>(
        &self,
        name: &str,
        path: &str,
        interface: I,
    ) -> zbus::Connection {
        zruntime::block_on(async {
            zbus::connection::Builder::address(self.address.as_str())
                .name(name.to_string())
                .serve_at(path.to_string(), interface)
                .build()
                .await
        })
        .unwrap()
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}

/// An inhibitor that was taken: what was asked, and the end of a pipe that reaches its end when it is closed.
pub struct Taken {
    pub asked: [String; 4],
    pipe: std::io::PipeReader,
}

impl Taken {
    /// Waits for the inhibitor to be closed, on a thread of its own.
    pub fn closed(mut self) -> mpsc::Receiver<()> {
        let (send, closed) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = self.pipe.read_to_end(&mut Vec::new());
            let _ = send.send(());
        });
        closed
    }
}

struct Manager(mpsc::Sender<Taken>);

#[zbus::interface(name = "org.freedesktop.login1.Manager")]
impl Manager {
    fn inhibit(
        &self,
        what: String,
        who: String,
        why: String,
        mode: String,
    ) -> zbus::fdo::Result<zbus::OwnedFd> {
        let (pipe, theirs) = std::io::pipe().unwrap();
        let asked = [what, who, why, mode];
        self.0.send(Taken { asked, pipe }).unwrap();
        Ok(zbus::OwnedFd::from(OwnedFd::from(theirs)))
    }

    #[zbus(property, name = "InhibitDelayMaxUSec")]
    fn inhibit_delay_max_usec(&self) -> u64 {
        5_000_000
    }

    #[zbus(signal)]
    async fn prepare_for_sleep(emitter: &SignalEmitter<'_>, start: bool) -> zbus::Result<()>;
}

const LOGIND: &str = "/org/freedesktop/login1";

pub struct Logind {
    connection: zbus::Connection,
    /// Each inhibitor as it is taken.
    pub taken: mpsc::Receiver<Taken>,
}

impl Logind {
    pub fn on(bus: &Bus) -> Logind {
        let (send, taken) = mpsc::channel();
        let connection = bus.serve("org.freedesktop.login1", LOGIND, Manager(send));
        Logind { connection, taken }
    }

    /// `PrepareForSleep`: `true` before the computer sleeps, `false` when it is awake again.
    pub fn sleeping(&self, start: bool) {
        zruntime::block_on(async {
            let server = self.connection.object_server();
            let manager = server.interface::<_, Manager>(LOGIND).await?;
            Manager::prepare_for_sleep(manager.signal_emitter(), start).await
        })
        .unwrap();
    }
}

struct Notify(mpsc::Sender<(String, String)>);

#[zbus::interface(name = "org.freedesktop.Notifications")]
impl Notify {
    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        _app: String,
        _replaces: u32,
        _icon: String,
        title: String,
        body: String,
        _actions: Vec<String>,
        _hints: HashMap<String, zbus::OwnedVariant>,
        _timeout: i32,
    ) -> u32 {
        self.0.send((title, body)).unwrap();
        1
    }
}

pub struct Notifications {
    _connection: zbus::Connection,
    /// Title and text of each notification.
    pub sent: mpsc::Receiver<(String, String)>,
}

impl Notifications {
    pub fn on(bus: &Bus) -> Notifications {
        let (send, sent) = mpsc::channel();
        let path = "/org/freedesktop/Notifications";
        let connection = bus.serve("org.freedesktop.Notifications", path, Notify(send));
        Notifications {
            _connection: connection,
            sent,
        }
    }
}
