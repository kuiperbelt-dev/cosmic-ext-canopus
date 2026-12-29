mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;

use backups_core::Location;
use backups_plan::*;
use common::*;

#[test]
fn settings_come_back_as_they_were_saved() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("config/backups.json");
    assert!(Settings::load(&file).unwrap().is_none());
    let mut set = set();
    set.keep = Keep::LESS;
    set.schedule = Schedule::Daily {
        hour: 12,
        minute: 30,
    };
    set.continues = Some(("laptop".into(), "laptop".into()));
    let settings = Settings {
        version: 1,
        sets: vec![set],
    };
    settings.save(&file).unwrap();
    assert_eq!(Settings::load(&file).unwrap().unwrap(), settings);
    let mode = |p: &std::path::Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&file), 0o600);
    assert_eq!(mode(file.parent().unwrap()), 0o700);
}

#[test]
fn a_broken_or_newer_file_is_not_taken_for_none() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("backups.json");
    for text in [
        "",
        "{",
        "[]",
        r#"{"version":1}"#,
        r#"{"version":0,"sets":[]}"#,
    ] {
        fs::write(&file, text).unwrap();
        assert!(
            matches!(Settings::load(&file), Err(Broken::Unreadable(_))),
            "{text}"
        );
    }
    fs::write(&file, r#"{"version":2,"sets":"of another shape"}"#).unwrap();
    assert!(matches!(Settings::load(&file), Err(Broken::Newer(2))));
    // A folder in its place cannot be read.
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    assert!(matches!(Settings::load(&file), Err(Broken::Unreadable(_))));
}

fn mounts() -> Mounts {
    let text = b"\
23 1 8:2 / / rw,relatime shared:1 - ext4 /dev/sda2 rw
40 23 8:17 / /media/ada/Field\\040Disk rw,nosuid - ext4 /dev/sdb1 rw
41 23 0:45 / /home/ada/nas rw shared:9 - nfs4 nas:/srv rw
42 23 0:46 / /home/ada/remote rw - fuse.sshfs ada@nas:/x rw
43 23 0:47 / /home/ada/photos\\040new rw - cifs //nas/photos rw
44 23 8:33 / /home/ada/usb rw - fuseblk /dev/sdc1 rw
45 23 0:48 / /run/user/1000/gvfs rw - fuse.gvfsd-fuse gvfsd-fuse rw
";
    Mounts::parse(text, &|device| {
        (device == std::path::Path::new("/dev/sdb1")).then(|| "1234-abcd".to_string())
    })
}

#[test]
fn a_disk_is_found_wherever_it_is_mounted() {
    let place = Place {
        location: Location::new("/media/ada/old/Backups-laptop"),
        disk: Some(Disk {
            uuid: "1234-abcd".into(),
            label: "Field Disk".into(),
            folder: "/Backups-laptop".into(),
        }),
        on: None,
    };
    let found = place.find(&mounts()).unwrap();
    assert_eq!(found.url, "/media/ada/Field Disk/Backups-laptop");
    let elsewhere = Mounts::parse(b"40 23 8:49 / /mnt/x rw - ext4 /dev/sdd1 rw\n", &|_| {
        Some("1234-abcd".into())
    });
    let again = place.find(&elsewhere).unwrap();
    assert_eq!(again.url, "/mnt/x/Backups-laptop");
    assert_eq!(again.name, found.name, "one index for both");
    assert!(found.name.is_some());
    assert_eq!(place.find(&Mounts::default()), None);
    let plain = Place {
        location: Location::new("ada@nas:borg"),
        disk: None,
        on: None,
    };
    assert_eq!(plain.find(&Mounts::default()), Some(plain.location.clone()));
}
