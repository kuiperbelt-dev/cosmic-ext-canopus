//! `cosmic-ext-canopus-run`: started by the timer every few minutes, and by "Back up now".

use std::process::ExitCode;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use backups_core::{Location, PassphraseSource, Result, RunLock, Secret, Stop};
use backups_make::{Real, World, engine::Borg, tick};
use backups_plan::{APP_NAME, Folders, Keyring, Settings, logind};
use futures_util::StreamExt;

/// The patience borg gets after SIGINT before SIGTERM, when the service is stopped.
const PATIENCE: Duration = Duration::from_secs(60);

static STOP: OnceLock<Stop> = OnceLock::new();

extern "C" fn end(_: libc::c_int) {
    // Only an atomic is touched.
    if let Some(stop) = STOP.get() {
        stop.stop(PATIENCE);
    }
}

fn catch(stop: &Stop) {
    let _ = STOP.set(stop.clone());
    let handler: extern "C" fn(libc::c_int) = end;
    for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        // SAFETY: the handler only touches an atomic, and calls that it interrupts go on.
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = handler as usize;
            action.sa_flags = libc::SA_RESTART;
            libc::sigaction(signal, &action, std::ptr::null_mut());
        }
    }
}

/// Ends the run before the computer sleeps. logind waits while the inhibitor is held, which is as long as this process
/// runs. Without logind the run goes on as it is.
fn watch_sleep(stop: Stop) {
    std::thread::spawn(move || {
        let _ = zruntime::block_on(async {
            let logind = logind::connect(None).await?;
            let mut signals = logind.receive_signal("PrepareForSleep").await?;
            let why = "Ending the backup";
            let held = logind::inhibit(&logind, "sleep", APP_NAME, why, "delay").await?;
            let patience = logind::within(logind::delay(&logind).await);
            while let Some(signal) = signals.next().await {
                if signal.body().deserialize::<bool>().unwrap_or(false) {
                    stop.stop(patience);
                }
            }
            drop(held);
            zbus::Result::Ok(())
        });
    });
}

/// The passphrase of the set in the settings, asked of the keyring without asking the user.
struct Ours(Folders);

impl PassphraseSource for Ours {
    fn passphrase(&self, location: &Location) -> Result<Option<Secret>> {
        let set = Settings::load(&self.0.settings())
            .ok()
            .flatten()
            .and_then(|s| s.sets.into_iter().next());
        match set {
            Some(set) if !set.unencrypted => Keyring::new(set.id).never_ask().passphrase(location),
            _ => Ok(None),
        }
    }
}

fn main() -> ExitCode {
    // It runs every few minutes and mostly finds nothing to do.
    cosmic_ext_log::start_quietly("cosmic-ext-canopus-run", env!("CARGO_PKG_VERSION"));
    // A core dump would hold the passphrase.
    // SAFETY: a plain call on numbers.
    unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0) };
    let Some(folders) = Folders::from_env() else {
        cosmic_ext_log::error!("no-home", "No home folder for Canopus's own files");
        return ExitCode::FAILURE;
    };
    let lock = match RunLock::take(&folders.state.0) {
        Ok(Some(lock)) => lock,
        // Another run is going on, and does what is due.
        Ok(None) => return ExitCode::SUCCESS,
        Err(e) => {
            cosmic_ext_log::error!(
                "lock-failed",
                "A backup run could not take its lock: {:?}",
                e.kind()
            );
            return ExitCode::FAILURE;
        }
    };
    let stop = Stop::new();
    catch(&stop);
    backups_plan::clock::take_up();
    let mut engine = Borg::new(folders.clone(), Arc::new(Ours(folders.clone())), lock);
    let world = World {
        folders,
        sense: &Real,
        stop: stop.clone(),
    };
    watch_sleep(stop);
    tick(&world, &mut engine);
    ExitCode::SUCCESS
}
