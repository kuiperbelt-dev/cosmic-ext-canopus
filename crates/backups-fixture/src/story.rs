//! The files, and what happens to them.

use std::collections::HashMap;
use std::ffi::{CString, OsStr};
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};

/// The home folder inside every archive.
pub const HOME: &str = "home/ada";

/// Name and start (UTC) of each backup, oldest first.
pub const ARCHIVES: [(&str, &str); 12] = [
    ("tern-home-2027-01-24T11:00:00", "2027-01-24T11:00:00"),
    ("tern-home-2027-02-07T11:00:00", "2027-02-07T11:00:00"),
    ("tern-home-2027-03-02T23:00:00", "2027-03-02T23:00:00"),
    ("tern-home-2027-03-05T23:00:00", "2027-03-05T23:00:00"),
    ("tern-home-2027-03-06T23:00:00", "2027-03-06T23:00:00"),
    ("tern-home-2027-03-07T23:00:00", "2027-03-07T23:00:00"),
    ("tern-home-2027-03-08T23:00:00", "2027-03-08T23:00:00"),
    ("tern-home-2027-03-09T23:00:00", "2027-03-09T23:00:00"),
    ("tern-home-2027-03-10T11:00:00", "2027-03-10T11:00:00"),
    ("tern-home-2027-03-10T12:00:00", "2027-03-10T12:00:00"),
    ("tern-home-2027-03-10T13:00:00", "2027-03-10T13:00:00"),
    ("tern-home-2027-03-10T14:00:00", "2027-03-10T14:00:00"),
];

/// What is new in each backup, in words. Paths are below `home/ada`. `step` does exactly this.
pub const STORY: [&str; 12] = [
    "everything below home/ada for the first time",
    "changed: Documents/Garden/Garden plan.md, Projects/robin/src/part_03.rs",
    "nothing",
    "added: Documents/Garden/Seed order 2027.ods. New time, same contents: Documents/Garden/Frost dates.csv",
    "deleted: Pictures/2026/img_000.jpg to img_004.jpg. Permissions 0600 to 0640: .config/keys/api.key",
    "moved: Projects/robin to Projects/wren (40 files and 2 folders)",
    "changed: Documents/Garden/Garden plan.md. Notes: was a file, is a folder with Notes/first.md. \
     Links/current points to part_02.rs, was part_01.rs",
    "deleted: Documents/Garden/Frost dates.csv. Changed: Videos/clip.bin (6 MB)",
    "deleted: Documents/Garden/Soil test results.pdf, Links/a first.txt (one of three hard links)",
    "changed: Documents/Garden/Garden plan.md. Added: 40 pictures in Pictures/2027. \
     Documents/Garden/Frost dates.csv is back exactly as it was",
    "deleted: Documents/Garden/Garden plan.md. Documents/Garden/Compost notes.md: was a file, is a symlink",
    "Documents/Garden/Garden plan.md is back with other contents. Changed: Documents/Garden/Bed layout.svg. \
     Permissions 0755 to 0644: Projects/run.sh",
];

/// What differs on the disk from the newest backup.
pub const LIVE_CHANGES: &str = "changed: Documents/Garden/Garden plan.md. Deleted: Documents/Garden/Seed order 2027.ods. \
     New: Documents/Garden/Todo today.md";

/// 2027-01-01T00:00:00Z.
const YEAR: i64 = 1_798_761_600;
const DAY: i64 = 86_400;

/// When the changes of backup `n` were made: always before that backup.
fn when(n: usize) -> i64 {
    const HOURS: [i64; 13] = [
        23 * 24,
        37 * 24,
        60 * 24,
        63 * 24,
        64 * 24,
        65 * 24,
        66 * 24,
        67 * 24,
        68 * 24 + 10,
        68 * 24 + 11,
        68 * 24 + 12,
        68 * 24 + 13,
        68 * 24 + 15,
    ];
    YEAR + HOURS[n] * 3600 + 754
}

const PLAN: [&str; 6] = [
    "# Garden plan\n\n## North beds\n- Bed 1: peas\n",
    "# Garden plan\n\n## North beds\n- Bed 1: peas, then beans\n- Bed 2: carrots\n",
    "# Garden plan\n\n## North beds\n- Bed 1: peas, then beans\n- Bed 2: carrots\n- Bed 3: garlic (planted Oct 18)\n\n\
     ## To do\n- Order seed potatoes\n- Fix the hose reel\n",
    "# Garden plan\n\n## North beds\n- Bed 1: peas, then beans\n- Bed 2: carrots and radishes\n\n\
     ## South beds\n- Bed 5: tomatoes, 6 plants\n\n## To do\n- Order seed potatoes\n",
    "# Garden plan, new\n\n- Bed 1: beans\n",
    "# Garden plan, new\n\n- Bed 1: beans\n- Bed 7: squash along the fence\n",
];

/// Brings the files from backup `n - 1` to backup `n`.
pub fn step(live: &Path, n: usize) {
    let h = live.join(HOME);
    let t = when(n);
    let garden = h.join("Documents/Garden");
    keep_folder_times(live, t, || match n {
        0 => first(&h, t),
        1 => {
            write(&garden.join("Garden plan.md"), PLAN[1].as_bytes(), t);
            write(
                &h.join("Projects/robin/src/part_03.rs"),
                b"pub fn part_03() -> u32 {\n    33\n}\n",
                t,
            );
        }
        2 => {}
        3 => {
            write(&garden.join("Seed order 2027.ods"), &noise(48_000, 3), t);
            touch(&garden.join("Frost dates.csv"), t);
        }
        4 => {
            for i in 0..5 {
                fs::remove_file(h.join(format!("Pictures/2026/img_{i:03}.jpg"))).unwrap();
            }
            chmod(&h.join(".config/keys/api.key"), 0o640);
        }
        5 => fs::rename(h.join("Projects/robin"), h.join("Projects/wren")).unwrap(),
        6 => {
            write(&garden.join("Garden plan.md"), PLAN[2].as_bytes(), t);
            fs::remove_file(h.join("Notes")).unwrap();
            write(&h.join("Notes/first.md"), b"now a folder\n", t);
            fs::remove_file(h.join("Links/current")).unwrap();
            link(
                b"../Projects/wren/src/part_02.rs",
                &h.join("Links/current"),
                t,
            );
        }
        7 => {
            fs::remove_file(garden.join("Frost dates.csv")).unwrap();
            let mut clip = noise(6_000_000, 9);
            clip[5_500_000..5_500_100].fill(7);
            write(&h.join("Videos/clip.bin"), &clip, t);
        }
        8 => {
            fs::remove_file(garden.join("Soil test results.pdf")).unwrap();
            fs::remove_file(h.join("Links/a first.txt")).unwrap();
        }
        9 => {
            write(&garden.join("Garden plan.md"), PLAN[3].as_bytes(), t);
            write(&garden.join("Frost dates.csv"), FROST, when(3));
            for i in 0..40 {
                write(
                    &h.join(format!("Pictures/2027/img_{i:03}.jpg")),
                    &noise(3000 + i * 10, 5000 + i as u64),
                    t,
                );
            }
        }
        10 => {
            fs::remove_file(garden.join("Garden plan.md")).unwrap();
            fs::remove_file(garden.join("Compost notes.md")).unwrap();
            link(b"Garden plan.md", &garden.join("Compost notes.md"), t);
        }
        11 => {
            write(&garden.join("Garden plan.md"), PLAN[4].as_bytes(), t);
            write(
                &garden.join("Bed layout.svg"),
                b"<svg><rect width=\"30\"/></svg>\n",
                t,
            );
            chmod(&h.join("Projects/run.sh"), 0o644);
        }
        _ => panic!("the story has twelve parts"),
    });
}

/// Brings the files from the newest backup to now.
pub fn now(live: &Path) {
    let garden = live.join(HOME).join("Documents/Garden");
    let t = when(12);
    keep_folder_times(live, t, || {
        write(&garden.join("Garden plan.md"), PLAN[5].as_bytes(), t);
        fs::remove_file(garden.join("Seed order 2027.ods")).unwrap();
        write(&garden.join("Todo today.md"), b"- Water the peas\n", t);
    });
}

const FROST: &[u8] = b"year,last frost\n2025,May 3\n2026,April 28\n";

fn first(h: &Path, t: i64) {
    let old = |days: i64| t - days * DAY;
    let garden = h.join("Documents/Garden");
    write(&garden.join("Garden plan.md"), PLAN[0].as_bytes(), old(1));
    write(
        &garden.join("Bed layout.svg"),
        b"<svg><rect width=\"20\"/></svg>\n",
        old(9),
    );
    write(
        &garden.join("Compost notes.md"),
        b"Turn it every two weeks.\n",
        old(30),
    );
    write(&garden.join("Frost dates.csv"), FROST, old(20));
    write(
        &garden.join("Soil test results.pdf"),
        &noise(110_000, 1),
        old(5),
    );
    write(
        &garden.join("Watering schedule.pdf"),
        &noise(21_200, 2),
        old(12),
    );
    for i in 0..20 {
        write(
            &garden.join(format!("Photos/bed_{i:02}.jpg")),
            &noise(2000 + i * 31, 100 + i as u64),
            old(40),
        );
    }
    for i in 0..5 {
        write(
            &garden.join(format!("Plans from last year/plan_{i}.md")),
            format!("Plan {i}\n").as_bytes(),
            old(70),
        );
    }
    for i in 0..40 {
        write(
            &h.join(format!("Projects/robin/src/part_{i:02}.rs")),
            format!("pub fn part_{i:02}() -> u32 {{\n    {i}\n}}\n").as_bytes(),
            old(3 + i % 7),
        );
    }
    write(&h.join("Projects/run.sh"), b"#!/bin/sh\necho run\n", old(8));
    chmod(&h.join("Projects/run.sh"), 0o755);
    for i in 0..60 {
        write(
            &h.join(format!(
                "Music/Album {}/{:02} Track.ogg",
                i / 12,
                i % 12 + 1
            )),
            &noise(1500 + i * 7, 300 + i as u64),
            old(50),
        );
    }
    for i in 0..80 {
        write(
            &h.join(format!("Pictures/2026/img_{i:03}.jpg")),
            &noise(2500 + i * 11, 700 + i as u64),
            old(25),
        );
    }
    for i in 0..60 {
        write(
            &h.join(format!(
                "Mail/{}/cur/{i:04}.eml",
                ["Inbox", "Sent", "Lists"][i % 3]
            )),
            format!("Subject: made-up message {i}\n\nHello.\n").as_bytes(),
            old(1 + i as i64 % 20),
        );
    }
    write(&h.join("Videos/clip.bin"), &noise(6_000_000, 9), old(15));
    write(&h.join("Notes"), b"a file for now\n", old(15));
    write(&h.join(".config/keys/api.key"), b"made-up key\n", old(33));
    chmod(&h.join(".config/keys/api.key"), 0o600);
    chmod(&h.join(".config/keys"), 0o700);
    write(&h.join(".config/read only.conf"), b"x=1\n", old(33));
    chmod(&h.join(".config/read only.conf"), 0o444);
    write(&h.join("empty file"), b"", old(33));

    let odd = h.join("Documents/Odd names");
    for (i, name) in ODD.iter().enumerate() {
        write(
            &odd.join(OsStr::from_bytes(name)),
            format!("odd {i}\n").as_bytes(),
            old(11),
        );
    }
    write(
        &odd.join(OsStr::from_bytes(b"dir \xfe\xff/inside.txt")),
        b"inside\n",
        old(11),
    );

    fs::create_dir_all(h.join("Documents/Empty/Emptier")).unwrap();

    let links = h.join("Links");
    write(
        &links.join("a first.txt"),
        b"one file, three names\n",
        old(6),
    );
    fs::hard_link(links.join("a first.txt"), links.join("b second.txt")).unwrap();
    fs::hard_link(links.join("a first.txt"), h.join("Music/z third.txt")).unwrap();
    link(
        b"../Projects/robin/src/part_01.rs",
        &links.join("current"),
        old(6),
    );
    link(b"/nowhere/at all", &links.join("dangling"), old(6));
    link(b"../Pictures", &links.join("folder"), old(6));
    link(b"odd \xff target", &links.join("odd target"), old(6));
    let pipe = links.join("pipe");
    let c = CString::new(pipe.as_os_str().as_bytes()).unwrap();
    // SAFETY: `c` is a path that ends in NUL.
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o644) }, 0);
    touch(&pipe, old(6));

    let noted = h.join("Documents/noted.txt");
    write(&noted, b"has an extended attribute\n", old(4));
    let c = CString::new(noted.as_os_str().as_bytes()).unwrap();
    // SAFETY: both names end in NUL and the value has the length given.
    let set = unsafe {
        libc::setxattr(
            c.as_ptr(),
            c"user.note".as_ptr(),
            b"hi".as_ptr().cast(),
            2,
            0,
        )
    };
    assert_eq!(
        set, 0,
        "the file system of the tests needs extended attributes"
    );
}

/// File names that programs get wrong.
pub const ODD: [&[u8]; 10] = [
    b"caf\xe9.txt",
    b"new\nline.txt",
    b"tab\there.txt",
    b" space first.txt",
    b"quote\"'.txt",
    b"-rf",
    b"back\\slash.txt",
    "日本語.txt".as_bytes(),
    "Übung Straße.txt".as_bytes(),
    b"%percent*star?.txt",
];

pub(crate) fn write(path: &Path, contents: &[u8], mtime: i64) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
    chmod(path, 0o644);
    touch(path, mtime);
}

fn link(target: &[u8], at: &Path, mtime: i64) {
    symlink(OsStr::from_bytes(target), at).unwrap();
    touch(at, mtime);
}

fn chmod(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

/// Sets the modified time, with nanoseconds that a rounding mistake would show in. Does not follow links.
fn touch(path: &Path, secs: i64) {
    let c = CString::new(path.as_os_str().as_bytes()).unwrap();
    let t = libc::timespec {
        tv_sec: secs,
        tv_nsec: 123_456_789,
    };
    // SAFETY: `c` ends in NUL and both times are filled in.
    let done = unsafe {
        libc::utimensat(
            libc::AT_FDCWD,
            c.as_ptr(),
            [t, t].as_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    assert_eq!(done, 0, "{}", std::io::Error::last_os_error());
}

/// Runs `change`, then gives every folder it made or changed the time `t`, and new folders the mode 0755.
fn keep_folder_times(live: &Path, t: i64, change: impl FnOnce()) {
    let before = folders(live);
    change();
    for (path, (time, _)) in folders(live) {
        let old = before.get(&path);
        if old.is_none() && !path.ends_with("keys") {
            chmod(&path, 0o755);
        }
        if old.is_none_or(|(o, _)| *o != time) {
            touch(&path, t);
        }
    }
}

fn folders(top: &Path) -> HashMap<PathBuf, ((i64, i64), u32)> {
    let mut found = HashMap::new();
    let mut todo = vec![top.to_path_buf()];
    while let Some(dir) = todo.pop() {
        let Ok(meta) = fs::symlink_metadata(&dir) else {
            continue;
        };
        for entry in fs::read_dir(&dir).unwrap().flatten() {
            if entry.file_type().unwrap().is_dir() {
                todo.push(entry.path());
            }
        }
        found.insert(dir, ((meta.mtime(), meta.mtime_nsec()), meta.mode()));
    }
    found
}

/// Bytes that do not compress and are the same every time.
fn noise(len: usize, seed: u64) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut out = Vec::with_capacity(len + 8);
    while out.len() < len {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        out.extend_from_slice(&x.to_le_bytes());
    }
    out.truncate(len);
    out
}
