//! The password manager on this computer, for the recovery key to be kept in. Only its desktop entry is read.

use std::fs;
use std::path::PathBuf;

use crate::{Homes, rivals::runs_one};

/// An installed password manager and how the desktop starts it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manager {
    pub name: &'static str,
    /// Its desktop entry, without `.desktop`.
    pub id: &'static str,
    /// The entry's `Exec` line.
    pub exec: String,
}

/// Name, desktop entries (Flatpak, package, snap) and the names its process goes by. The first that is installed is
/// taken when none runs. A store that lives on this computer only, such as Passwords and Keys, has no place here.
const TABLE: &[(&str, &[&str], &[&str])] = &[
    (
        "Bitwarden",
        &["com.bitwarden.desktop", "bitwarden", "bitwarden_bitwarden"],
        &["bitwarden", "bitwarden-app"],
    ),
    (
        "1Password",
        &[
            "com.onepassword.OnePassword",
            "1password",
            "1password_1password",
        ],
        &["1password"],
    ),
    (
        "KeePassXC",
        &["org.keepassxc.KeePassXC", "keepassxc_keepassxc"],
        &["keepassxc"],
    ),
    (
        "Proton Pass",
        &["me.proton.Pass", "proton-pass", "proton-pass_proton-pass"],
        &["Proton Pass", "proton-pass"],
    ),
    (
        "Enpass",
        &["io.enpass.Enpass", "enpass", "enpass_enpass"],
        &["Enpass"],
    ),
    (
        "KeePass",
        &["keepass2", "keepass2_keepass2"],
        &["keepass2", "KeePass.exe"],
    ),
];

/// The installed one that runs, else the first of the table.
pub fn password_manager(homes: &Homes) -> Option<Manager> {
    let folders = [
        homes.data.join("applications"),
        homes.data.join("flatpak/exports/share/applications"),
        homes.root.join("usr/local/share/applications"),
        homes.root.join("usr/share/applications"),
        homes
            .root
            .join("var/lib/flatpak/exports/share/applications"),
        homes.root.join("var/lib/snapd/desktop/applications"),
    ];
    let installed: Vec<_> = TABLE
        .iter()
        .filter_map(|&(name, ids, processes)| {
            let (id, exec) = ids
                .iter()
                .find_map(|id| Some((*id, exec_of(&folders, id)?)))?;
            Some((Manager { name, id, exec }, processes))
        })
        .collect();
    let running = installed
        .iter()
        .position(|(_, processes)| runs_one(homes, processes) == Some(true));
    installed
        .into_iter()
        .nth(running.unwrap_or(0))
        .map(|(manager, _)| manager)
}

/// The `Exec` line of the first entry with this name. One that says `Hidden` takes the program away.
fn exec_of(folders: &[PathBuf], id: &str) -> Option<String> {
    let file = format!("{id}.desktop");
    let text = folders
        .iter()
        .find_map(|folder| fs::read_to_string(folder.join(&file)).ok())?;
    let mut lines = text
        .lines()
        .skip_while(|line| line.trim() != "[Desktop Entry]")
        .skip(1)
        .take_while(|line| !line.starts_with('['));
    let mut exec = None;
    lines.try_for_each(|line| {
        let (key, value) = line.split_once('=').unwrap_or_default();
        match key.trim() {
            "Hidden" if value.trim() == "true" => return None,
            "Exec" => exec = Some(value.trim().to_owned()),
            _ => {}
        }
        Some(())
    })?;
    exec.filter(|exec| !exec.is_empty())
}
