//! Lets go of a repository before the computer sleeps, so that no lock stays on a server until it drops the
//! connection. logind waits for that while a delay inhibitor is held, which it is while a repository is open. The window
//! and the program that shows backups as folders share this.

use backups_core::say;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::StreamExt;
use zbus::OwnedFd;

use crate::APP_NAME;
use crate::logind::{self, DELAY, within};

/// What has a repository to let go of.
pub trait Holds: Send + Sync + 'static {
    /// There is a repository that may be open.
    fn is_open(&self) -> bool;
    /// Lets go within this long, and opens nothing until `resume`.
    fn suspend(&self, within: Duration);
    fn resume(&self);
}

#[derive(Default)]
struct Inner {
    /// The inhibitor. Closing it lets the computer sleep.
    held: Option<OwnedFd>,
    /// Between the two `PrepareForSleep` signals.
    asleep: bool,
    within: Duration,
    /// A failed call was logged.
    said: bool,
}

struct Watch<T> {
    holds: Weak<T>,
    logind: OnceLock<zbus::Proxy<'static>>,
    inner: Mutex<Inner>,
}

impl<T: Holds> Watch<T> {
    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn failed(inner: &mut Inner, what: &str) {
        if !std::mem::replace(&mut inner.said, true) {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default();
            let secs = now.as_secs() % 86_400;
            say!(
                "{:02}:{:02}:{:02}.{:03}Z sleep is not held back: {what} failed",
                secs / 3600,
                secs / 60 % 60,
                secs % 60,
                now.subsec_millis()
            );
        }
    }

    /// Takes or gives back the inhibitor, as there is a repository to let go of or not.
    fn settle(&self) {
        let (Some(logind), Some(holds)) = (self.logind.get(), self.holds.upgrade()) else {
            return;
        };
        let mut inner = self.inner();
        if inner.asleep {
            return;
        }
        if !holds.is_open() {
            inner.held = None;
        } else if inner.held.is_none() {
            inner.within = within(zruntime::block_on(logind::delay(logind)));
            let why = "Closing the backup repository";
            match zruntime::block_on(logind::inhibit(logind, "sleep", APP_NAME, why, "delay")) {
                Ok(held) => inner.held = Some(held),
                Err(_) => Self::failed(&mut inner, "Inhibit"),
            }
        }
    }

    /// What `PrepareForSleep` says: `true` before the computer sleeps, `false` when it is awake again.
    fn sleeping(&self, sleeping: bool) {
        let Some(holds) = self.holds.upgrade() else {
            return;
        };
        if sleeping {
            let within = {
                let mut inner = self.inner();
                inner.asleep = true;
                match inner.within {
                    Duration::ZERO => within(DELAY),
                    within => within,
                }
            };
            holds.suspend(within);
            self.inner().held = None;
        } else {
            holds.resume();
            self.inner().asleep = false;
            self.settle();
        }
    }
}

/// Watches for sleep on a thread of its own, on the system bus or on the one at `bus`. Without logind nothing is
/// different, but for one line in the log. The answer is to be called whenever a repository is opened or given up.
pub fn watch<T: Holds>(holds: Weak<T>, bus: Option<&str>) -> impl Fn() + Send + Sync + 'static {
    let watch = Arc::new(Watch {
        holds,
        logind: OnceLock::new(),
        inner: Mutex::default(),
    });
    let told = watch.clone();
    let bus = bus.map(str::to_owned);
    std::thread::spawn(move || {
        let listening = zruntime::block_on(async {
            let logind = logind::connect(bus).await?;
            let signals = logind.receive_signal("PrepareForSleep").await?;
            zbus::Result::Ok((logind, signals))
        });
        let Ok((logind, mut signals)) = listening else {
            Watch::<T>::failed(&mut watch.inner(), "listening to logind");
            return;
        };
        let _ = watch.logind.set(logind);
        watch.settle();
        while let Some(signal) = zruntime::block_on(signals.next()) {
            if let Ok(sleeping) = signal.body().deserialize::<bool>() {
                watch.sleeping(sleeping);
            }
        }
        let mut inner = watch.inner();
        inner.held = None;
        Watch::<T>::failed(&mut inner, "listening to logind");
    });
    move || told.settle()
}
