//! Times of day on the clock the person reads: 12 or 24 hours, as COSMIC's time applet has it, else as the region of
//! the locale writes them. The rule is the one of `clock.rs` in the other apps.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Where cosmic-config keeps the time applet's choice, under the config folder.
const APPLET_KEY: &str = "cosmic/com.system76.CosmicAppletTime/v1/military_time";

/// Regions that write the time of day with AM and PM.
const TWELVE_HOUR: &[&str] = &[
    "AU", "BD", "CA", "CO", "EG", "IN", "MX", "MY", "NZ", "PH", "PK", "SA", "US",
];

/// 12 hours until a program has taken up the choice.
static HOURS_24: AtomicBool = AtomicBool::new(false);

/// The choice in `config_home`; `locale` is a name such as `en_US.UTF-8`, used when the applet says nothing.
fn read(config_home: &Path, locale: &str) -> bool {
    let chosen = std::fs::read_to_string(config_home.join(APPLET_KEY)).ok();
    match chosen.as_deref().map(str::trim) {
        Some("true") => true,
        Some("false") => false,
        _ => {
            let name = locale.split(['.', '@']).next().unwrap_or_default();
            name.split_once('_')
                .is_some_and(|(_, region)| !TWELVE_HOUR.contains(&region))
        }
    }
}

/// Takes up the desktop's choice as it is now.
pub fn take_up() {
    let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let config = var("XDG_CONFIG_HOME")
        .filter(|p| p.is_absolute())
        .or_else(|| Some(var("HOME")?.join(".config")))
        .unwrap_or_default();
    let locale = ["LC_ALL", "LC_TIME", "LANG"]
        .into_iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|value| !value.is_empty())
        .unwrap_or_default();
    HOURS_24.store(read(&config, &locale), Ordering::Relaxed);
}

fn on(hour: u32, minute: u32, hours_24: bool) -> String {
    if hours_24 {
        return format!("{hour:02}:{minute:02}");
    }
    let half = if hour < 12 { "AM" } else { "PM" };
    format!("{}:{minute:02} {half}", (hour + 11) % 12 + 1)
}

/// `2:00 PM` or `14:00`.
pub fn written(hour: u32, minute: u32) -> String {
    on(hour, minute, HOURS_24.load(Ordering::Relaxed))
}
