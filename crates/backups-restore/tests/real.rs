//! Restores with the real index and the real extractor, from the shared fixture.

#![allow(clippy::disallowed_methods)]

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use backups_core::*;
use backups_fixture::{Fixture, PASSPHRASE};
use backups_restore::*;

struct World {
    temp: tempfile::TempDir,
    fixture: Fixture,
}

fn world() -> World {
    let temp = tempfile::tempdir().unwrap();
    World {
        fixture: Fixture::copy(&temp.path().join("fixture")),
        temp,
    }
}

impl World {
    fn dirs(&self) -> AppDirs {
        AppDirs::below(&self.temp.path().join("app"))
    }

    fn location(&self) -> Location {
        Location::new(self.fixture.repo().to_str().unwrap())
    }

    /// A session that has read everything, its index, and the newest archive.
    fn ready(&self) -> (Session, Index, ArchiveId) {
        let home = self.fixture.dir.join("home");
        let env = vec![
            ("HOME".into(), home.clone().into()),
            ("BORG_BASE_DIR".into(), home.join("borg").into()),
        ];
        let secret = Arc::new(Fixed(Secret::new(PASSPHRASE)));
        let session = Session::with_env(self.dirs(), self.location(), secret, env);
        session.update(None, &Cancel::new(), &mut |_| {}).unwrap();
        let index = Index::open(&self.dirs(), &self.location()).unwrap();
        let series = index.series().unwrap()[0].id;
        let newest = index.archives(series).unwrap()[0].id;
        (session, index, newest)
    }

    fn restore(
        &self,
        (session, index, archive): &(Session, Index, ArchiveId),
        root: &Path,
        paths: &[&str],
    ) -> Report {
        let request = Request {
            archive: *archive,
            paths: paths.iter().map(|p| BackupPath::from(*p)).collect(),
            target: Target::Original,
            label: "then".into(),
        };
        let mut plan = plan(index, &LiveRoot::new(root), &request, &Cancel::new()).unwrap();
        plan.choose_all(Choice::Replace);
        Restorer::new(&self.dirs(), self.temp.path().join("data"))
            .run(session, &plan, &Cancel::new(), &mut |_| {})
            .unwrap()
    }
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            out.extend(walk(&entry.path()));
        } else {
            out.push(entry.path());
        }
    }
    out
}

#[test]
fn a_damaged_file_is_named_and_the_rest_comes_back() {
    let w = world();
    let ready = w.ready();
    // The largest segment holds parts of the 6 MB file, which is nearly all of the repository.
    let largest = walk(&w.fixture.repo().join("data"))
        .into_iter()
        .max_by_key(|p| fs::metadata(p).unwrap().len())
        .unwrap();
    let mut data = fs::read(&largest).unwrap();
    let middle = data.len() / 2;
    data[middle..middle + 16].fill(0x55);
    fs::write(&largest, data).unwrap();

    let videos = BackupPath::from("home/ada/Videos");
    let clip = videos.join("clip.bin");
    // Of the two versions of the file, the one that lies in the damaged segment.
    let archives = {
        let series = ready.1.series().unwrap()[0].id;
        ready.1.archives(series).unwrap()
    };
    let damaged = [archives[0].id, archives.last().unwrap().id]
        .into_iter()
        .find(|id| {
            let mut sink = Vec::new();
            let read = ready
                .0
                .read_file(*id, &clip, None, &mut sink, &Cancel::new());
            matches!(read, Err(Error::Damaged { .. }))
        })
        .expect("neither version is damaged");
    let ready = (ready.0, ready.1, damaged);

    let root = w.temp.path().join("root");
    fs::create_dir_all(root.join("home/ada")).unwrap();
    for chosen in ["home/ada/Videos", "home/ada/Videos/clip.bin"] {
        let report = w.restore(&ready, &root, &[chosen]);
        let bad: Vec<_> = report
            .outcomes
            .iter()
            .filter(|o| matches!(o.done, Done::Failed(Failure::Extract(_))))
            .collect();
        assert_eq!(bad.len(), 1, "{chosen}: {:?}", report.outcomes);
        assert_eq!(bad[0].path, clip);
        assert!(!root.join(clip.to_path()).exists(), "{chosen}");
    }
    assert!(root.join(videos.to_path()).is_dir());
}

/// Runs the test of this name again in namespaces of its own, with a disk that ignores case on `$CASELESS`.
fn again_with_a_caseless_disk(name: &str, at: &Path) {
    let run = r#"mount -t tmpfs -o casefold none "$CASELESS" && mkdir "$CASELESS/root" &&
        chattr +F "$CASELESS/root" && exec "$0" --exact "$1" --nocapture"#;
    let out = std::process::Command::new("unshare")
        .args(["-Urm", "sh", "-c", run])
        .arg(std::env::current_exe().unwrap())
        .arg(name)
        .env("CASELESS", at)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && said.contains("1 passed"),
        "{said}{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

const FILES: [(&str, &str); 7] = [
    ("Readme", "one"),
    ("README", "two"),
    ("zed", "three"),
    ("Plans/a", "four"),
    ("plans/b", "five"),
    ("Twin", "six"),
    ("TWIN", "seven"),
];

#[test]
fn names_that_differ_only_in_case_all_come_back() {
    let Some(disk) = std::env::var_os("CASELESS") else {
        let temp = tempfile::tempdir().unwrap();
        return again_with_a_caseless_disk(
            "names_that_differ_only_in_case_all_come_back",
            temp.path(),
        );
    };
    let w = world();
    for (name, text) in FILES {
        w.fixture.write(
            &format!("home/ada/Case/{name}"),
            text.as_bytes(),
            1_800_000_000,
        );
    }
    w.fixture
        .backup("tern-home-2027-06-01T00:00:00", "2027-06-01T00:00:00");
    let ready = w.ready();

    // As a whole folder that is not there, merged into one that is, and file by file.
    let files: Vec<String> = FILES
        .iter()
        .map(|(n, _)| format!("home/ada/Case/{n}"))
        .collect();
    let files: Vec<&str> = files.iter().map(String::as_str).collect();
    let cases: [(&str, &[&str], bool); 3] = [
        ("whole", &["home/ada/Case"], false),
        ("merged", &["home/ada/Case"], true),
        ("files", &files, true),
    ];
    for (how, chosen, exists) in cases {
        let root = Path::new(&disk).join("root").join(how);
        let case = root.join("home/ada/Case");
        fs::create_dir_all(if exists {
            &case
        } else {
            case.parent().unwrap()
        })
        .unwrap();
        let report = w.restore(&ready, &root, chosen);

        let there: BTreeSet<String> = walk(&case)
            .iter()
            .map(|p| fs::read_to_string(p).unwrap())
            .collect();
        let all: BTreeSet<String> = FILES.iter().map(|f| f.1.to_string()).collect();
        assert_eq!(there, all, "{how}: {:?}", report.outcomes);
        assert_eq!(walk(&case).len(), FILES.len(), "{how}");
        // What the report says about each renamed one is where it is.
        let renamed: Vec<_> = report
            .outcomes
            .iter()
            .filter(|o| o.done == Done::Renamed)
            .collect();
        assert!(renamed.len() >= 3, "{how}: {:?}", report.outcomes);
        for o in renamed {
            assert!(o.dest.exists(), "{how}: {}", o.dest.display());
        }
        assert!(
            !report
                .outcomes
                .iter()
                .any(|o| matches!(o.done, Done::Failed(_) | Done::NotDone)),
            "{how}: {:?}",
            report.outcomes
        );
        let left: Vec<_> = walk(&root)
            .into_iter()
            .filter(|p| p.to_string_lossy().contains(".backups-restore-"))
            .collect();
        assert_eq!(left, Vec::<PathBuf>::new(), "{how}");
        // The last restore knows the folder as it left it.
        let last = Restorer::new(&w.dirs(), w.temp.path().join("data"))
            .last()
            .unwrap()
            .unwrap();
        assert_eq!(last.edited, Vec::<PathBuf>::new(), "{how}");
    }

    // Only the folder restored into ignores case: both names get as far as the move.
    let root = Path::new(&disk).join("mixed");
    let case = root.join("home/ada/Case");
    fs::create_dir_all(&case).unwrap();
    let done = std::process::Command::new("chattr")
        .arg("+F")
        .arg(&case)
        .status()
        .unwrap();
    assert!(done.success());
    // The first of the chosen is outside it, so that the staging folder is too.
    let chosen = [
        "home/ada/.config/keys/api.key",
        "home/ada/Case/README",
        "home/ada/Case/Readme",
    ];
    let report = w.restore(&ready, &root, &chosen);
    let done: Vec<&Done> = report.outcomes.iter().map(|o| &o.done).collect();
    assert_eq!(done, [&Done::Restored, &Done::Restored, &Done::Renamed]);
    let texts: BTreeSet<String> = walk(&case)
        .iter()
        .map(|p| fs::read_to_string(p).unwrap())
        .collect();
    assert_eq!(texts, ["one", "two"].map(String::from).into());
}
