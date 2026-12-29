//! A restore of the shared fixture, with borg itself doing the extracting.

#![allow(clippy::disallowed_methods)]

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use backups_core::*;
use backups_fixture::{ARCHIVES, Fixture};
use backups_restore::*;
use common::World;

struct Borg<'a>(&'a Fixture);

impl Extract for Borg<'_> {
    fn extract(
        &self,
        _: ArchiveId,
        paths: &[BackupPath],
        staging: &Path,
        _: &Cancel,
        _: &mut dyn FnMut(ExtractProgress),
    ) -> Result<Extracted> {
        let done = self
            .0
            .command("borg")
            .arg("extract")
            .arg(self.0.archive(ARCHIVES[11].0))
            .args(paths.iter().map(|p| p.to_path()))
            .current_dir(fs::canonicalize(staging).unwrap())
            .status()
            .unwrap();
        assert!(done.success());
        Ok(Extracted::default())
    }
}

/// Every file and link below `dir`: its bytes or target, permissions and time.
fn tree(dir: &Path) -> BTreeMap<PathBuf, (Vec<u8>, u32, i64)> {
    let mut out = BTreeMap::new();
    let mut folders = vec![dir.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            let m = fs::symlink_metadata(&path).unwrap();
            if m.is_dir() {
                folders.push(path);
                continue;
            }
            let contents = if m.is_symlink() {
                fs::read_link(&path)
                    .unwrap()
                    .as_os_str()
                    .as_bytes()
                    .to_vec()
            } else {
                fs::read(&path).unwrap()
            };
            let relative = path.strip_prefix(dir).unwrap().to_path_buf();
            out.insert(relative, (contents, m.mode(), m.mtime()));
        }
    }
    out
}

#[test]
fn a_folder_of_the_fixture_comes_back_as_borg_has_it() {
    let w = World::new();
    let fixture = Fixture::copy(&w.dir.path().join("fixture"));
    let borg = Borg(&fixture);
    borg.extract(
        ArchiveId([0; 32]),
        &[BackupPath::from("home")],
        &w.snap(""),
        &Cancel::new(),
        &mut |_| {},
    )
    .unwrap();

    let garden = "home/ada/Documents/Garden";
    let live = fixture.live().join(garden);
    let before = tree(&live);
    let request = Request {
        archive: ArchiveId([0; 32]),
        paths: vec![BackupPath::from(garden)],
        target: Target::Original,
        label: "Mar 10".into(),
    };
    let root = LiveRoot::new(fixture.live());
    let mut plan = plan(&w, &root, &request, &Cancel::new()).unwrap();
    plan.choose_all(Choice::Replace);
    let report = w
        .restorer()
        .run(&borg, &plan, &Cancel::new(), &mut |_| {})
        .unwrap();
    assert!(
        report
            .outcomes
            .iter()
            .all(|o| matches!(o.done, Done::Restored | Done::Skipped)),
        "{:?}",
        report.outcomes
    );

    // Every backed-up file is as borg extracts it; what is only on the disk stays.
    let after = tree(&live);
    let backup = tree(&w.snap(garden));
    for (path, entry) in &backup {
        assert_eq!(after.get(path), Some(entry), "{}", path.display());
    }
    let todo = Path::new("Todo today.md");
    assert!(!backup.contains_key(todo));
    assert_eq!(after.get(todo), before.get(todo));
    assert_eq!(after.len(), backup.len() + 1);
    let trashed = w.data_home().join("Trash/files/Garden plan.md");
    assert_eq!(
        fs::read(trashed).unwrap(),
        before[Path::new("Garden plan.md")].0
    );
}
