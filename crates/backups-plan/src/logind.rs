//! logind: a delay inhibitor, so that there is time to let go of a repository before the computer sleeps.

use std::time::Duration;

use zbus::OwnedFd;

const NAME: &str = "org.freedesktop.login1";
const PATH: &str = "/org/freedesktop/login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";
/// logind's delay where it cannot be read, which is its own default.
pub const DELAY: Duration = Duration::from_secs(5);
/// The longest a suspension takes, also when logind would wait longer.
const MOST: Duration = Duration::from_secs(4);

/// How long letting go may take: well below how long logind waits.
pub fn within(delay: Duration) -> Duration {
    (delay * 3 / 5).min(MOST)
}

/// logind's manager, on the system bus or on the one at `bus`.
pub async fn connect(bus: Option<String>) -> zbus::Result<zbus::Proxy<'static>> {
    let builder = match bus {
        Some(address) => zbus::connection::Builder::address(address.as_str()),
        None => zbus::connection::Builder::system(),
    };
    let connection = builder
        .method_timeout(Duration::from_secs(2))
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

/// How long logind waits for those who hold it back.
pub async fn delay(logind: &zbus::Proxy<'_>) -> Duration {
    let delay = logind.get_property::<u64>("InhibitDelayMaxUSec").await;
    delay.map_or(DELAY, Duration::from_micros)
}

/// Holds `what` (`sleep`, or `idle` for sleep that comes by itself) back (`mode` `delay`) or off (`block`) until the
/// descriptor is closed.
pub async fn inhibit(
    logind: &zbus::Proxy<'_>,
    what: &str,
    who: &str,
    why: &str,
    mode: &str,
) -> zbus::Result<OwnedFd> {
    logind.call("Inhibit", &(what, who, why, mode)).await
}
