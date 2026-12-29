//! What the window remembers: where the backups are and how it shows them. Never a passphrase.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use backups_core::Location;
use backups_import::Program;
use serde::{Deserialize, Serialize};

const NAME: &str = "window.json";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub location: Option<Location>,
    /// The Vorta settings file the backups were imported from; the passphrase is looked up as Vorta saved it.
    pub vorta: Option<PathBuf>,
    pub vorta_flatpak: bool,
    /// The series on screen, by its label.
    pub series: Option<String>,
    pub show_hidden: bool,
    /// The past of a folder as cards in perspective, in place of the list.
    pub history_3d: bool,
    /// Other backup programs whose line on the Overview was dismissed.
    pub quiet: Vec<Program>,
    /// `Details` of the run under way is open.
    pub run_details: bool,
}

impl Settings {
    /// The defaults when there is no file or it cannot be read.
    pub fn load(folder: &Path) -> Settings {
        fs::read(folder.join(NAME))
            .ok()
            .and_then(|text| serde_json::from_slice(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, folder: &Path) -> io::Result<()> {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder)?;
        let part = folder.join(format!("{NAME}.part"));
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&part)?;
        io::Write::write_all(&mut file, &serde_json::to_vec_pretty(self)?)?;
        fs::rename(part, folder.join(NAME))
    }
}
