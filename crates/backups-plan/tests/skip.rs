//! The rules, tried with borg itself on made-up folders.
#![allow(clippy::disallowed_methods)]

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use backups_fixture::Fixture;
use backups_plan::*;

/// Every one of these files is made below the home; those that must be left out start with `-`.
const FILES: &[&str] = &[
    "-.cache/x",
    "-.var/app/org.a/cache/x",
    "+.var/app/org.a/data/x",
    "+.var/app/org.a/config/x",
    "-.npm/_cacache/x",
    "-.npm/_npx/1/node_modules/x",
    "-.cargo/registry/x",
    "+.cargo/credentials.toml",
    "+.cargo/bin/tool",
    "-.gradle/caches/x",
    "-.m2/repository/x",
    "+.m2/settings.xml",
    "-go/pkg/mod/x",
    "-.config/chromium/Default/Cache/x",
    "-.config/chromium/ShaderCache/x",
    "-.config/google-chrome/Default/Code Cache/x",
    "-.config/BraveSoftware/Brave/Default/GPUCache/x",
    "-.config/chromium/Default/Service Worker/CacheStorage/x",
    "-.var/app/org.b/config/chromium/Default/Cache/x",
    "+.config/chromium/Default/Local Storage/x",
    "+.config/chromium/Default/Service Worker/Database/x",
    "+.config/other/Cache/x",
    "-.mozilla/firefox/abc.default/cache2/x",
    "+.mozilla/firefox/abc.default/places.sqlite",
    "-.local/share/Trash/x",
    "-disk/.Trash-1000/x",
    "-code/p/node_modules/x",
    "-code/p/.worktrees/w/node_modules/x",
    "-node_modules/x",
    "+.var/app/org.a/data/program/node_modules/x",
    "+Games/fusion/drive_c/Program Files/node_modules/x",
    "-code/p/__pycache__/x",
    "+code/p/target/x",
    "+code/p/build/x",
    "-.local/share/flatpak/repo/x",
    "-.local/share/flatpak/runtime/x",
    "+.local/share/flatpak/overrides/x",
    "-.local/share/containers/storage/overlay/x",
    "-.local/share/containers/storage/overlay-images/x",
    "+.local/share/containers/storage/volumes/x",
    "-.local/share/docker/overlay2/x",
    "-tmp mine/x",
    "+Documents/x.txt",
    "-nas/x",
    "-ends with space /x",
    "+ends with space/x",
    "+VMs/disk.img",
];

/// The paths borg would back up with these rules, without the leading folders of the temp folder.
fn kept(skip: &Skip, mounts: &[&str]) -> Vec<String> {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let f = Fixture { dir: root.clone() };
    let home = root.join("live/h");
    fs::create_dir_all(root.join("home")).unwrap();
    for file in FILES {
        let path = home.join(&file[1..]);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "x").unwrap();
    }
    f.run(&["init", "--encryption", "none", f.repo().to_str().unwrap()]);
    let mounts = Mounts {
        list: mounts
            .iter()
            .map(|p| Mount {
                point: home.join(p),
                root: "/".into(),
                fstype: "nfs4".into(),
                source: "nas:/x".into(),
                uuid: None,
            })
            .collect(),
        ..Mounts::default()
    };
    let lines = taking(skip, &home, std::slice::from_ref(&home), &mounts, &[]).rules;
    for line in &lines {
        assert!(!line.contains(&b'\n'), "one rule, one line");
    }
    let file = root.join("rules");
    fs::write(&file, lines.join(&b'\n')).unwrap();
    let out = f
        .command("borg")
        .args(["create", "--dry-run", "--list", "--exclude-from"])
        .arg(&file)
        .arg(f.archive("try"))
        .arg(&home)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let start = format!("- {}/", home.display());
    let mut files: Vec<String> = String::from_utf8(out.stderr)
        .unwrap()
        .lines()
        .filter_map(|l| l.strip_prefix(&start))
        .filter(|p| home.join(p).is_file())
        .map(str::to_string)
        .collect();
    files.sort();
    files
}

fn wanted(extra: &[&str]) -> Vec<String> {
    let mut files: Vec<String> = FILES
        .iter()
        .filter_map(|f| f.strip_prefix('+'))
        .chain(extra.iter().copied())
        .map(str::to_string)
        .collect();
    files.sort();
    files
}

#[test]
fn borg_leaves_out_what_the_switches_say() {
    let mut skip = Skip::usual();
    let rule = |text: &str, enabled| backups_import::Rule {
        text: text.into(),
        enabled,
    };
    skip.rules = vec![rule("*/tmp mine", true), rule("*/Documents", false)];
    assert_eq!(kept(&skip, &["nas", "ends with space "]), wanted(&[]));
}

#[test]
fn a_group_that_is_off_keeps_its_files() {
    let mut skip = Skip::usual();
    for group in Group::ALL {
        skip.groups.insert(group, false);
    }
    let all: Vec<&str> = FILES.iter().map(|f| &f[1..]).collect();
    let mut all: Vec<String> = all.iter().map(|s| s.to_string()).collect();
    all.sort();
    assert_eq!(kept(&skip, &[]), all);
}

#[test]
fn a_repository_inside_a_skipped_folder_is_backed_up_all_the_same() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let f = Fixture { dir: root.clone() };
    let home = root.join("live/h");
    fs::create_dir_all(root.join("home")).unwrap();
    let files = [
        ".cache/a (1)+[x]/repo/.git/HEAD",
        ".cache/a (1)+[x]/repo/file",
        ".cache/a (1)+[x]/repo/node_modules/dep",
        ".cache/a (1)+[x]/beside",
        ".cache/repo2/file",
        "code/node_modules/dep/.git/HEAD",
        "code/node_modules/other",
    ];
    for file in files {
        let path = home.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "x").unwrap();
    }
    f.run(&["init", "--encryption", "none", f.repo().to_str().unwrap()]);
    let mut skip = Skip::usual();
    skip.kept = vec![
        home.join(".cache/a (1)+[x]/repo"),
        home.join("code/node_modules/dep"),
        // Gone, and outside what is left out: neither is given to borg twice.
        home.join(".cache/gone"),
        home.join("code"),
    ];
    let roots = [home.clone()];
    let taking = taking(&skip, &home, &roots, &Mounts::default(), &[]);
    assert_eq!(taking.roots[1..], skip.kept[..2]);
    let mut got = made(&f, &taking, &home);
    got.sort();
    assert_eq!(
        got,
        [
            ".cache/a (1)+[x]/repo/.git/HEAD",
            ".cache/a (1)+[x]/repo/file",
            // Below a hidden folder, node_modules may belong to an installed program.
            ".cache/a (1)+[x]/repo/node_modules/dep",
            "code/node_modules/dep/.git/HEAD",
        ]
    );
}

/// The files of an archive that borg makes with this, below `home`, one line for each time that one is in it.
fn made(f: &Fixture, taking: &Taking, home: &Path) -> Vec<String> {
    let file = f.dir.join("rules");
    fs::write(&file, taking.rules.join(&b'\n')).unwrap();
    let archive = f.archive("made");
    let mut borg = f.command("borg");
    borg.args(["create", "--exclude-from"]).arg(&file);
    if taking.exclude_caches {
        borg.arg("--exclude-caches");
    }
    for name in &taking.if_present {
        borg.args(["--exclude-if-present", name]);
    }
    let out = borg.arg(&archive).args(&taking.roots).output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}");
    let listed = f.run(&["list", "--format", "{type}{path}{NL}", &archive]);
    f.run(&["delete", &archive]);
    let start = format!("-{}/", &home.to_str().unwrap()[1..]);
    let mut got: Vec<String> = String::from_utf8(listed)
        .unwrap()
        .lines()
        .filter_map(|l| l.strip_prefix(&start))
        .map(str::to_string)
        .collect();
    got.sort();
    got
}

struct Home {
    _temp: tempfile::TempDir,
    f: Fixture,
    home: PathBuf,
}

impl Home {
    fn with(files: &[&str]) -> Home {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let f = Fixture { dir: root.clone() };
        let home = root.join("live/h");
        fs::create_dir_all(root.join("home")).unwrap();
        for file in files {
            let path = home.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let tag = "Signature: 8a477f597d28d172789f06886806bc55\n";
            let text = if file.ends_with("CACHEDIR.TAG") {
                tag
            } else {
                "x"
            };
            fs::write(path, text).unwrap();
        }
        f.run(&["init", "--encryption", "none", f.repo().to_str().unwrap()]);
        Home {
            _temp: temp,
            f,
            home,
        }
    }

    /// What a backup of these chosen folders has, after the measurement that goes before it. The measurement must have
    /// counted as many files.
    fn backed_up(&self, skip: &Skip, chosen: &[&str]) -> Vec<String> {
        let roots: Vec<PathBuf> = chosen.iter().map(|c| self.home.join(c)).collect();
        let (mounts, cancel) = (Mounts::default(), backups_core::Cancel::new());
        let sizes = measure(skip, &self.home, &roots, &mounts, &cancel, &mut |_| {});
        let mut skip = skip.clone();
        skip.kept.extend(sizes.kept_repos);
        let real: Vec<PathBuf> = roots.iter().filter_map(|r| backups_plan::real(r)).collect();
        let taking = taking(&skip, &self.home, &real, &mounts, &sizes.marked);
        let made = made(&self.f, &taking, &self.home);
        assert_eq!(sizes.included.files, made.len() as u64, "{made:?}");
        let with = with_files(&skip, &self.home, &real, &mounts);
        assert_eq!(with.len(), real.len());
        made
    }
}

#[test]
fn a_chosen_folder_is_in_whatever_would_skip_it() {
    let rule = |text: &str| backups_import::Rule {
        text: text.into(),
        enabled: true,
    };
    let h = Home::with(&[
        "code/node_modules/dep/file",
        "code/node_modules/dep/node_modules/inner",
        "code/node_modules/other",
        "tagged/CACHEDIR.TAG",
        "tagged/file",
        "tagged/target/CACHEDIR.TAG",
        "tagged/target/object",
        "venv/pyvenv.cfg",
        "venv/file",
        ".cache/mine/file",
        ".cache/mine/__pycache__/x",
        ".cache/other",
        "tmp/file",
        "tmp/tmp/file",
        "Documents/a",
    ]);
    let mut skip = Skip::usual();
    skip.rules = vec![rule("sh:**/tmp")];
    for (chosen, wanted) in [
        (
            vec!["code/node_modules"],
            vec!["code/node_modules/dep/file", "code/node_modules/other"],
        ),
        (
            vec!["code/node_modules/dep"],
            vec!["code/node_modules/dep/file"],
        ),
        (vec!["tagged"], vec!["tagged/CACHEDIR.TAG", "tagged/file"]),
        (vec!["venv"], vec!["venv/file", "venv/pyvenv.cfg"]),
        (vec![".cache/mine"], vec![".cache/mine/file"]),
        (vec!["tmp"], vec!["tmp/file"]),
        // Beside or below another one, and never twice.
        (
            vec!["", ".cache/mine", "tagged", "Documents"],
            vec![
                ".cache/mine/file",
                "Documents/a",
                "tagged/CACHEDIR.TAG",
                "tagged/file",
            ],
        ),
    ] {
        let made = h.backed_up(&skip, &chosen);
        let missing: Vec<_> = wanted
            .iter()
            .filter(|w| !made.iter().any(|m| m == *w))
            .collect();
        assert!(
            missing.is_empty(),
            "{chosen:?}: {missing:?} not in {made:?}"
        );
        let mut once = made.clone();
        once.dedup();
        assert_eq!(once, made, "{chosen:?}");
        for out in ["tagged/target/object", ".cache/other", "venv/file"] {
            if !wanted.contains(&out) {
                assert!(!made.iter().any(|m| m == out), "{chosen:?}: {out}");
            }
        }
    }
}
