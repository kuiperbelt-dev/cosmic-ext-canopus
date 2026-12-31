//! Which chosen folders have files, which disks belong inside them, and what is missing.

use super::*;

/// The folders that a backup made now would have files of.
pub(super) struct Found {
    /// Chosen ones, as they were chosen.
    pub folders: Vec<PathBuf>,
    /// Those that a disk is mounted on, inside a chosen one.
    disks: Vec<PathBuf>,
}

impl Found {
    pub fn both(mut self, other: &Found) -> Found {
        self.folders.retain(|f| other.folders.contains(f));
        self.disks.retain(|d| other.disks.contains(d));
        self
    }
}

impl Tick<'_> {
    pub(super) fn look(&self) -> Found {
        let home = &self.world.folders.homes.home;
        let mounts = self.world.sense.mounts();
        let skip = &self.named().skip;
        let there: Vec<(&PathBuf, PathBuf)> = self
            .saved
            .roots
            .iter()
            .filter_map(|r| Some((r, real(r)?)))
            .collect();
        let roots: Vec<PathBuf> = there.iter().map(|(_, real)| real.clone()).collect();
        let with = with_files(skip, home, &roots, &mounts);
        let mut disks = mounts.disks_in(&roots);
        disks.retain(|d| takes_files_of(skip, home, &roots, &mounts, d) == Some(true));
        Found {
            folders: there
                .iter()
                .filter(|(_, real)| with.contains(&real))
                .map(|(chosen, _)| (*chosen).clone())
                .collect(),
            disks,
        }
    }

    /// Notes what is missing when the folders in `found` have files. `made` is the time of the backup that was just made
    /// of them. A chosen folder that never had files may be empty.
    pub(super) fn note(&mut self, found: &Found, made: Option<Time>) {
        let roots = &self.saved.roots;
        let mem = &mut self.mem;
        mem.folders.retain(|folder, _| roots.contains(folder));
        mem.unsure
            .retain(|folder, _| roots.contains(folder) && !found.folders.contains(folder));
        if let Some(made) = made {
            let at = |f: &PathBuf| (f.clone(), made);
            mem.folders.extend(found.folders.iter().map(at));
            mem.disks.extend(found.disks.iter().map(at));
        }
        let before = std::mem::take(&mut self.mem.missing);
        let mut missing = Vec::new();
        for folder in roots.iter().filter(|r| !found.folders.contains(r)) {
            let last = self.mem.folders.get(folder).copied();
            let unsure = self.mem.unsure.get(folder).copied();
            let gone = real(folder).is_none();
            if gone || last.or(unsure).is_some() {
                missing.push(Missing {
                    folder: folder.clone(),
                    gone,
                    disk: false,
                    last,
                    before: unsure.filter(|_| last.is_none()),
                    since: self.now,
                });
            }
        }
        missing.extend(self.disks_away());
        missing.retain(|m| !tell::excused(&self.saved, m));
        for missing in &mut missing {
            if let Some(known) = before.iter().find(|b| b.folder == missing.folder) {
                missing.since = known.since;
            }
        }
        self.mem.missing = missing;
        if made.is_some() {
            let all = self.mem.folders.iter().chain(&self.mem.disks);
            let all = all.map(|(folder, last)| (folder.clone(), *last)).collect();
            if Seen::note(&self.world.folders, &self.saved.id.0, all).is_err() {
                cosmic_ext_log::warning!("folders-save-failed", "folders.json cannot be written");
            }
        }
    }

    /// The disks inside chosen folders that were in a backup and are not mounted now. Forgets those that are no longer
    /// backed up, and those whose files are now in the folder itself.
    fn disks_away(&mut self) -> Vec<Missing> {
        let home = &self.world.folders.homes.home;
        let mounts = self.world.sense.mounts();
        let real = |r: &PathBuf| real(r).unwrap_or_else(|| r.clone());
        let roots: Vec<PathBuf> = self.saved.roots.iter().map(real).collect();
        let skip = self.named().skip.clone();
        let mut away = Vec::new();
        self.mem.disks.retain(|disk, last| {
            if roots.contains(disk) || self.saved.may_be_away.contains(disk) {
                return false;
            }
            let belongs = mounts.always.contains(disk);
            match takes_files_of(&skip, home, &roots, &mounts, disk) {
                None => return false,
                Some(_) if mounts.is_mounted(disk) => return true,
                // What is in the folder below a disk that belongs there is not the disk's.
                Some(files) if files && !belongs => return false,
                Some(_) => {}
            }
            away.push(Missing {
                folder: disk.clone(),
                gone: true,
                disk: true,
                last: Some(*last),
                before: None,
                since: self.now,
            });
            true
        });
        away
    }
}
