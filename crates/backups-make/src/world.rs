//! What the runner sees of the computer, so that a test can stand in for it.

use std::any::Any;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use backups_core::Stop;
use backups_plan::{APP_NAME, Folders, Line, Mounts, StateDir, host, logind, machine};
use chrono::{DateTime, Local};

/// The charge in percent while on battery; `None` on mains power.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Power {
    pub battery: Option<u8>,
}

pub trait Sense {
    fn now(&self) -> DateTime<Local>;
    fn mounts(&self) -> Mounts;
    fn power(&self) -> Power;
    /// Whether the network is one that is paid by the amount.
    fn metered(&self) -> bool;
    /// Free bytes on the disk that `path` is on.
    fn free(&self, path: &Path) -> Option<u64>;
    /// A notification with the title `title` and the text of `line`, with a button `Open` while the applet runs, which
    /// is told of it in the folder `state`.
    fn notify(&self, title: &str, line: &Line, state: &StateDir);
    /// The machine hash and the host name.
    fn machine(&self) -> (String, String);
    /// Holds off sleep that would come by itself, for as long as the answer lives.
    fn keep_awake(&self) -> Option<Box<dyn Any>>;
}

pub struct World<'a> {
    pub folders: Folders,
    pub sense: &'a dyn Sense,
    /// Set from outside to end the run: a signal, or sleep.
    pub stop: Stop,
}

/// This computer.
pub struct Real;

impl Sense for Real {
    fn now(&self) -> DateTime<Local> {
        Local::now()
    }

    fn mounts(&self) -> Mounts {
        Mounts::read()
    }

    fn power(&self) -> Power {
        Power {
            battery: charge(Path::new("/sys/class/power_supply")),
        }
    }

    fn metered(&self) -> bool {
        // NetworkManager: 1 is metered, 3 is a guess that it is.
        let asked: zbus::Result<u32> = zruntime::block_on(async {
            let connection = zbus::Connection::system().await?;
            let proxy = zbus::Proxy::new(
                &connection,
                "org.freedesktop.NetworkManager",
                "/org/freedesktop/NetworkManager",
                "org.freedesktop.NetworkManager",
            )
            .await?;
            proxy.get_property("Metered").await
        });
        matches!(asked, Ok(1 | 3))
    }

    fn free(&self, path: &Path) -> Option<u64> {
        // A folder that is not there yet is on the disk of the nearest one above that is.
        let there: PathBuf = path.ancestors().find(|p| p.exists())?.into();
        let name = std::ffi::CString::new(there.as_os_str().as_bytes()).ok()?;
        // SAFETY: the name ends in NUL, and the struct is filled by the call before it is read.
        unsafe {
            let mut disk: libc::statvfs = std::mem::zeroed();
            (libc::statvfs(name.as_ptr(), &mut disk) == 0)
                .then(|| disk.f_bavail as u64 * disk.f_frsize as u64)
        }
    }

    fn notify(&self, title: &str, line: &Line, state: &StateDir) {
        crate::notify::send(title, line, state);
    }

    fn machine(&self) -> (String, String) {
        (machine().unwrap_or_default(), host())
    }

    fn keep_awake(&self) -> Option<Box<dyn Any>> {
        let held = zruntime::block_on(async {
            let logind = logind::connect(None).await?;
            logind::inhibit(&logind, "idle", APP_NAME, "Backing up", "block").await
        });
        Some(Box::new(held.ok()?))
    }
}

/// The charge of the battery that is being used up, from `/sys/class/power_supply`.
fn charge(supplies: &Path) -> Option<u8> {
    let read = |dir: &Path, name: &str| {
        std::fs::read_to_string(dir.join(name))
            .map(|t| t.trim().to_string())
            .unwrap_or_default()
    };
    std::fs::read_dir(supplies)
        .ok()?
        .flatten()
        .map(|e| e.path())
        // A mouse or a headset has a battery of its own, with the scope of a device.
        .filter(|d| read(d, "type") == "Battery" && read(d, "scope") != "Device")
        .filter(|d| read(d, "status") == "Discharging")
        .filter_map(|d| read(&d, "capacity").parse::<u8>().ok())
        .max()
}
