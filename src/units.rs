//! The user's systemd, over the session bus: the timer that starts the runner, and the run itself.

use zbus::OwnedObjectPath;

pub const TIMER: &str = "cosmic-ext-canopus.timer";
pub const SERVICE: &str = "cosmic-ext-canopus.service";

const NAME: &str = "org.freedesktop.systemd1";
const PATH: &str = "/org/freedesktop/systemd1";
const MANAGER: &str = "org.freedesktop.systemd1.Manager";

async fn manager() -> zbus::Result<zbus::Proxy<'static>> {
    let connection = zbus::connection::Builder::session()
        .method_timeout(std::time::Duration::from_secs(20))
        .build()
        .await?;
    zbus::proxy::Builder::new(&connection)
        .destination(NAME)
        .path(PATH)
        .interface(MANAGER)
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
        .await
}

async fn unit(method: &str, name: &str) -> zbus::Result<()> {
    let manager = manager().await?;
    let _job: OwnedObjectPath = manager.call(method, &(name, "replace")).await?;
    Ok(())
}

pub fn start() -> zbus::Result<()> {
    zruntime::block_on(unit("StartUnit", SERVICE))
}

/// Asks the runner for a backup now: says so in its folder `state`, then starts the service.
pub fn run_now(state: &std::path::Path) -> Result<(), String> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(state)
        .and_then(|()| backups_plan::ask_now(&backups_plan::StateDir(state.to_owned())))
        .map_err(|e| e.kind().to_string())?;
    start().map_err(|e| e.to_string())
}

/// The user's `Stop`: says that it was asked for, so that the runner tells it as one, then stops the run.
pub fn stop_run(state: &std::path::Path) -> Result<(), String> {
    // Without the note the run still ends, only silently.
    let _ = backups_plan::ask_stop(&backups_plan::StateDir(state.to_owned()));
    stop().map_err(|e| e.to_string())
}

/// Stops the run; borg writes a checkpoint and ends.
pub fn stop() -> zbus::Result<()> {
    zruntime::block_on(unit("StopUnit", SERVICE))
}

/// Turns the timer on, now and at each login, or off.
pub fn timer(on: bool) -> zbus::Result<()> {
    type Changes = Vec<(String, String, String)>;
    let files = [TIMER];
    zruntime::block_on(async {
        let manager = manager().await?;
        if on {
            let _: (bool, Changes) = manager
                .call("EnableUnitFiles", &(&files[..], false, false))
                .await?;
        } else {
            let _: Changes = manager
                .call("DisableUnitFiles", &(&files[..], false))
                .await?;
        }
        let _: () = manager.call("Reload", &()).await?;
        unit(if on { "StartUnit" } else { "StopUnit" }, TIMER).await
    })
}
