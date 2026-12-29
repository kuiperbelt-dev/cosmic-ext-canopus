//! What an extract does with files it cannot write as they are in the backup.

mod common;

use std::fs;
use std::path::Path;

use backups_core::Cancel;
use common::*;

/// Runs the test of this name again in namespaces of its own, with a disk that ignores case on `$CASELESS`.
fn again_with_a_caseless_disk(name: &str, at: &Path) {
    let run = r#"mount -t tmpfs -o casefold none "$CASELESS" && mkdir "$CASELESS/into" &&
        chattr +F "$CASELESS/into" && exec "$0" --exact "$1" --nocapture"#;
    #[allow(clippy::disallowed_methods)]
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

/// Folders above the ones chosen for a backup have no entry of their own.
#[test]
fn no_file_vanishes_without_a_word_when_folders_have_no_entries() {
    let w = world();
    let Some(disk) = std::env::var_os("CASELESS") else {
        return again_with_a_caseless_disk(
            "no_file_vanishes_without_a_word_when_folders_have_no_entries",
            w.temp.path(),
        );
    };
    let files = [
        "Sub/deep/x",
        "sub/deep/x",
        "sub/deep/y",
        "Docs/a",
        "docs/a",
        "zed",
    ];
    for name in files {
        let path = format!("home/ada/Case/{name}");
        w.fixture
            .write(&path, format!("it is {name}").as_bytes(), 1_800_000_000);
    }
    let archive = w.fixture.archive("chosen-1");
    let chosen =
        ["Sub/deep", "sub/deep", "Docs/a", "docs/a", "zed"].map(|n| format!("home/ada/Case/{n}"));
    let mut run = vec!["create", "--timestamp", "2027-06-01T00:00:00", &archive];
    run.extend(chosen.iter().map(String::as_str));
    w.fixture.run(&run);

    for plain in [false, true] {
        let session = w.session();
        if plain {
            session.use_command("a test").unwrap();
        }
        w.update(&session);
        let index = w.index();
        let series = index
            .series()
            .unwrap()
            .into_iter()
            .find(|s| s.label == "chosen")
            .unwrap();
        let id = index.archives(series.id).unwrap()[0].id;
        let into = Path::new(&disk)
            .join("into")
            .join(if plain { "plain" } else { "modules" });
        fs::create_dir(&into).unwrap();
        let done = session
            .extract(id, &[at("Case")], &into, &Cancel::new(), &mut |_| {})
            .unwrap();
        // What a caller does with it.
        for f in done.failed.iter().filter(|f| f.left) {
            fs::remove_file(into.join(f.path.to_path())).unwrap();
        }
        let failed = |name: &str| {
            done.failed
                .iter()
                .any(|f| f.path == at(&format!("Case/{name}")))
        };
        let good: Vec<&str> = files.into_iter().filter(|n| !failed(n)).collect();
        for name in &good {
            let text = fs::read_to_string(into.join("home/ada/Case").join(name)).unwrap();
            assert_eq!(text, format!("it is {name}"), "{plain} {:?}", done.failed);
        }
        assert!(good.contains(&"zed"));
        if !plain {
            // One of each pair, and `sub/deep/y` when its folder came first.
            let ones = good.iter().filter(|n| **n != "sub/deep/y").count();
            assert_eq!(ones, 3, "{:?}", done.failed);
        }
    }
}
