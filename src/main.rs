use backups_core::say;
use std::path::PathBuf;
use std::sync::Arc;

use backups_core::{AppDirs, BackupPath, LiveRoot, Time};
use backups_import::Homes;
use backups_plan::{Folders, Settings as Settings_, host, read_status};
use cosmic_ext_canopus::engine::Engine;
use cosmic_ext_canopus::files_menu::FilesMenu;
use cosmic_ext_canopus::fl;
use cosmic_ext_canopus::model::{Model, picked_target};
use cosmic_ext_canopus::settings::Settings;
use cosmic_ext_canopus::ui::{App, Flags};

const USAGE: &str = "usage: cosmic-ext-canopus [--past | --path FILE...]";

/// `--path FILE...`, `--past`, and nothing else. `--past` opens on the past backups.
fn arguments() -> Result<(Vec<PathBuf>, bool), ()> {
    let mut args = std::env::args_os().skip(1);
    let first = args.next();
    let rest: Vec<PathBuf> = args.map(PathBuf::from).collect();
    match first {
        None => Ok((rest, false)),
        Some(a) if a == "--past" && rest.is_empty() => Ok((rest, true)),
        Some(a) if a == "--path" && !rest.is_empty() => Ok((rest, false)),
        Some(_) => Err(()),
    }
}

fn absolute(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

/// `BACKUPS_NOW` in seconds since 1970 stops the clock there, for tests and screenshots.
fn fixed_now() -> Option<Time> {
    let secs = std::env::var("BACKUPS_NOW").ok()?.parse().ok()?;
    Some(Time::from_secs(secs))
}

fn main() {
    cosmic_ext_log::start("cosmic-ext-canopus", env!("CARGO_PKG_VERSION"));
    let Ok((paths, past)) = arguments() else {
        say!("{USAGE}");
        std::process::exit(2);
    };
    cosmic_ext_canopus::fl::init();
    backups_plan::clock::take_up();
    let home = absolute("HOME");
    let Some(dirs) = AppDirs::from_env() else {
        cosmic_ext_log::error!("no-home", "No home folder for Canopus's own files");
        std::process::exit(1);
    };
    // `BACKUPS_LIVE_ROOT`: where the backed up files are now, when that is not `/`.
    let live = absolute("BACKUPS_LIVE_ROOT").map_or_else(LiveRoot::default, LiveRoot::new);
    let data_home = absolute("XDG_DATA_HOME")
        .or_else(|| home.as_ref().map(|h| h.join(".local/share")))
        .unwrap_or_else(|| dirs.data.clone());
    let home_in_backups = home
        .as_deref()
        .and_then(|h| live.backup_path(h))
        .unwrap_or_else(BackupPath::root);
    let settings = Settings::load(&dirs.data);
    let fixed = fixed_now();
    let now = fixed.unwrap_or_else(|| {
        let since = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        Time::from_secs(since.as_secs() as i64)
    });
    let folders = Folders::from_env();
    let (set, broken) = match folders.as_ref().map(|f| Settings_::load(&f.settings())) {
        Some(Ok(settings)) => (settings.and_then(|s| s.sets.into_iter().next()), false),
        Some(Err(_)) => {
            cosmic_ext_log::error!("settings-unreadable", "The backup settings cannot be used");
            (None, true)
        }
        None => (None, false),
    };
    let mut model = Model::new(settings, home_in_backups, now).with_set(set, broken);
    model.host = host();
    // Before the first look at the backups: the window opens on how they are.
    if let Some(folders) = &folders {
        model.backups.status = read_status(&folders.state);
    }
    if past {
        model.show_past();
    }
    if !paths.is_empty() {
        let paths: Vec<PathBuf> = paths
            .into_iter()
            .map(|p| std::path::absolute(&p).unwrap_or(p))
            .collect();
        match picked_target(&live, paths) {
            Some((path, folder)) => model.show_path(path, folder),
            None => say!("{}", fl!("path-not-backed-up")),
        }
    }
    let mut engine = Engine::new(dirs, live, data_home, Homes::from_env());
    // `BACKUPS_STEP_MS` slows reading and restoring down, to try progress and Cancel on small made-up files.
    if let Some(ms) = std::env::var("BACKUPS_STEP_MS")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        engine.step_delay = std::time::Duration::from_millis(ms);
    }
    // Earlier versions kept their own log of the readings here.
    let state =
        absolute("XDG_STATE_HOME").or_else(|| absolute("HOME").map(|h| h.join(".local/state")));
    if let Some(state) = state {
        for name in ["reading.log", "reading.log.1"] {
            let _ = std::fs::remove_file(state.join("cosmic-ext-canopus").join(name));
        }
    }
    engine.folders = folders;
    engine.panel = true;
    engine.files_menu = FilesMenu::from_env();
    let engine = Arc::new(engine);
    cosmic_ext_canopus::sleep::watch(&engine, None);
    let flags = Flags {
        engine,
        model,
        fixed_now: fixed.is_some(),
    };
    cosmic_ext_parts::motion::follow_preference();
    let size = cosmic::iced::Size::new(1100.0, 720.0);
    let settings = cosmic::app::Settings::default().size(size).size_limits(
        cosmic::iced::Limits::NONE
            .min_width(360.0)
            .min_height(420.0),
    );
    if cosmic::app::run::<App>(settings, flags).is_err() {
        cosmic_ext_log::error!("window-failed", "The window stopped with an error");
        std::process::exit(1);
    }
}
