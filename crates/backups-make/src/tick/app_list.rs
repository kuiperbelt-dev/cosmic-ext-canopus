//! The list of installed apps, brought up to date and put into the backup.

use std::path::Path;

use backups_core::Always;
use backups_plan::apps::{APP_LIST, Computer, Kind, save};

use super::*;

impl Tick<'_> {
    /// The list, as a file that the backup holds whatever the rules say. Without a list the backup goes on.
    pub(super) fn list_apps(&self, skip: &Skip, chosen: &[PathBuf]) -> Vec<Always> {
        let folders = &self.world.folders;
        let computer = Computer {
            root: folders.homes.root.clone(),
            data: folders.homes.data.clone(),
        };
        let data = &folders.app.data;
        match save(&computer, data) {
            Ok(list) => {
                let flatpaks = list.apps.iter().filter(|a| a.kind == Kind::Flatpak).count();
                let packages = list.apps.len() - flatpaks;
                cosmic_ext_log::debug!(
                    "app-list",
                    "App list: {flatpaks} flatpaks, {packages} packages"
                );
            }
            Err(e) => {
                cosmic_ext_log::warning!("app-list-failed", "No new list of apps: {:?}", e.kind())
            }
        }
        let file = data.join(APP_LIST);
        if !file.is_file() {
            return Vec::new();
        }
        let home = &folders.homes.home;
        let mounts = self.world.sense.mounts();
        // Borg takes a link on the way as a link and does not go on behind it.
        let linked = data
            .ancestors()
            .take_while(|a| !chosen.iter().any(|root| root == a))
            .any(Path::is_symlink);
        let named = linked || takes_files_of(skip, home, chosen, &mounts, data).is_none();
        vec![Always { file, named }]
    }
}
