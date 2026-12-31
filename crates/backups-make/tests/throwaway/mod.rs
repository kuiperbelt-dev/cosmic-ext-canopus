//! A throwaway world for `Borg`: files, a repository and every folder of the app below one temporary folder.

#![allow(dead_code, clippy::disallowed_methods)]

use std::ffi::OsString;
use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use backups_core::{
    AppDirs, ArchiveId, ArchiveInfo, Fixed, Location, NewArchive, RepositoryId, RunLock, Secret,
    Stop, Time,
};
use backups_fixture::{Fixture, PASSPHRASE};
use backups_import::Homes;
use backups_make::engine::Borg;
use backups_make::{Engine, Job};
use backups_plan::{
    Folders, Keep, Maker, Mount, Mounts, Place, Schedule, Set, SetId, Settings, Skip, StateDir,
};

pub const NAME: &str = "Backups-tern-aaaaaaaa-2027-03-10T14:00:05";
pub const LATER: &str = "Backups-tern-aaaaaaaa-2027-03-10T15:00:05";

pub struct World {
    pub fixture: Fixture,
    pub temp: tempfile::TempDir,
    set: Set,
}

impl World {
    pub fn new() -> World {
        // Borg would take these from whoever runs the tests.
        for name in [
            "BORG_BASE_DIR",
            "BORG_CONFIG_DIR",
            "BORG_KEYS_DIR",
            "BORG_KEY_FILE",
        ] {
            assert!(std::env::var_os(name).is_none(), "{name} is set");
        }
        let temp = tempfile::tempdir().unwrap();
        let fixture = Fixture {
            dir: temp.path().to_path_buf(),
        };
        fs::create_dir_all(fixture.live()).unwrap();
        fs::create_dir_all(temp.path().join("home")).unwrap();
        let set = Set {
            id: SetId("aaaaaaaa".into()),
            former: Vec::new(),
            machine: "machine".into(),
            hosts: vec!["tern".into()],
            prefix: "Backups".into(),
            place: Place {
                location: Location::new(fixture.repo().to_str().unwrap()),
                disk: None,
                on: None,
            },
            roots: vec![fixture.live()],
            skip: Skip::default(),
            schedule: Schedule::Hourly,
            keep: Keep::STANDARD,
            keep_confirmed: None,
            keep_changed: None,
            fewer_ok: None,
            maker: Maker::Us,
            compression: "zstd,3".into(),
            metered: false,
            unencrypted: false,
            continues: None,
            key_saved: false,
            made: false,
            empty_ok: Vec::new(),
            may_be_away: Vec::new(),
            not_counted: Vec::new(),
            unwanted: Vec::new(),
        };
        World { fixture, temp, set }
    }

    /// Saves settings that back up by hand only and ask for `unwanted` to be deleted.
    pub fn ask_to_delete(&self, unwanted: Vec<ArchiveId>) {
        let mut set = self.set.clone();
        (set.schedule, set.unwanted) = (Schedule::Manual, unwanted);
        let settings = Settings {
            version: 1,
            sets: vec![set],
        };
        settings.save(&self.folders().settings()).unwrap();
    }

    /// The repository is at `path`, on the disk with this id.
    pub fn on_disk(&mut self, path: PathBuf, uuid: &str) {
        assert!(path.starts_with(std::env::temp_dir()));
        self.set.place.location = Location::new(path.to_str().unwrap());
        self.set.place.disk = Some(backups_plan::Disk {
            uuid: uuid.into(),
            label: "Field Disk".into(),
            folder: "Backups-tern".into(),
        });
    }

    /// The repository is the folder `path`.
    pub fn at(&mut self, path: &Path) {
        assert!(path.starts_with(self.temp.path()));
        self.set.place.location = Location::new(path.to_str().unwrap());
    }

    /// The folder was chosen on the file system `on`.
    pub fn chosen_on(&mut self, on: &str) {
        self.set.place.on = Some(on.into());
    }

    pub fn repo(&self) -> PathBuf {
        match self.set.place.location.is_remote() {
            true => self.fixture.repo(),
            false => PathBuf::from(&self.set.place.location.url),
        }
    }

    /// The repository is on a server, which is this computer reached through a script in SSH's place.
    pub fn on_a_server(&mut self) {
        let ssh = self.temp.path().join("ssh");
        // Called as: ssh [options] host borg serve ...
        fs::write(
            &ssh,
            "#!/bin/sh\nwhile [ \"$1\" != made-up-host ]; do shift; done\nshift\nexec \"$@\"\n",
        )
        .unwrap();
        fs::set_permissions(&ssh, fs::Permissions::from_mode(0o755)).unwrap();
        let mut location = Location::new(format!(
            "ssh://made-up-host{}",
            self.fixture.repo().display()
        ));
        location.ssh_command = Some(ssh.to_str().unwrap().into());
        self.set.place.location = location;
    }

    pub fn live(&self) -> PathBuf {
        self.fixture.live()
    }

    /// The live folder as archives have it.
    pub fn stored_live(&self) -> String {
        self.live().to_str().unwrap().trim_start_matches('/').into()
    }

    pub fn write(&self, name: &str, contents: &[u8]) {
        let path = self.live().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    pub fn write_at(&self, name: &str, contents: &[u8], mtime: i64) {
        self.write(name, contents);
        let file = File::options()
            .write(true)
            .open(self.live().join(name))
            .unwrap();
        file.set_modified(UNIX_EPOCH + Duration::from_secs(mtime as u64))
            .unwrap();
    }

    /// A backup by another program, made with borg itself.
    pub fn theirs(&self, name: &str, time: &str) {
        self.write("home/ada/theirs", b"theirs");
        self.fixture.backup(name, time);
    }

    pub fn job<'a>(&'a self, known: Option<&'a RepositoryId>) -> Job<'a> {
        Job {
            set: &self.set,
            location: &self.set.place.location,
            known,
            make: known.is_none(),
        }
    }

    pub fn folders(&self) -> Folders {
        let top = self.temp.path();
        Folders {
            config: top.join("config"),
            state: StateDir(top.join("state")),
            app: AppDirs::below(&top.join("app")),
            homes: Homes {
                home: top.join("home"),
                data: top.join("home/share"),
                config: top.join("home/.config"),
                root: PathBuf::from("/nonexistent"),
                scratch: top.join("home/scratch"),
            },
        }
    }

    fn env(&self) -> Vec<(OsString, OsString)> {
        let home = self.temp.path().join("home");
        vec![
            ("HOME".into(), home.clone().into()),
            ("BORG_BASE_DIR".into(), home.join("borg").into()),
            ("XDG_RUNTIME_DIR".into(), self.temp.path().into()),
        ]
    }

    pub fn borg_with_passphrase(&self, passphrase: &str) -> Borg {
        let lock = RunLock::take(&self.temp.path().join("state")).unwrap();
        // A test may hold two, one after the other; each has a lock folder of its own then.
        let lock = lock.unwrap_or_else(|| {
            let other = tempfile::tempdir_in(self.temp.path()).unwrap().keep();
            RunLock::take(&other).unwrap().unwrap()
        });
        let secret = Arc::new(Fixed(Secret::new(passphrase)));
        Borg::new(self.folders(), secret, lock).with_env(self.env())
    }

    pub fn borg(&self) -> Borg {
        self.borg_with_passphrase(PASSPHRASE)
    }

    /// A `Borg` whose repository is made and open.
    pub fn ready(&self) -> Borg {
        let mut borg = self.borg();
        borg.prepare(&self.job(None), false, &Stop::new()).unwrap();
        borg
    }

    pub fn new_archive(&self, name: &str) -> NewArchive {
        NewArchive {
            always: Vec::new(),
            name: name.into(),
            roots: vec![self.live()],
            rules: Vec::new(),
            if_present: Vec::new(),
            exclude_caches: true,
            compression: "zstd,3".into(),
        }
    }

    /// The files of an archive, as borg lists them, below the live folder.
    pub fn files_in(&self, archive: &str) -> Vec<String> {
        let at = self.fixture.archive(archive);
        let out = self
            .fixture
            .run(&["list", "--format", "{type}{path}{NL}", &at]);
        let below = format!("-{}/", self.stored_live());
        String::from_utf8(out)
            .unwrap()
            .lines()
            .filter_map(|l| l.strip_prefix(&below))
            .map(String::from)
            .collect()
    }

    /// One file of an archive, as borg extracts it.
    pub fn file_in(&self, archive: &str, name: &str) -> Vec<u8> {
        let at = format!("{}::{archive}", self.repo().display());
        let path = format!("{}/{name}", self.stored_live());
        self.fixture.run(&["extract", "--stdout", &at, &path])
    }

    /// Every file of the repository with its contents.
    pub fn repository_files(&self) -> Vec<(PathBuf, Vec<u8>)> {
        let mut all = Vec::new();
        let mut folders = vec![self.repo()];
        while let Some(folder) = folders.pop() {
            for file in fs::read_dir(folder).unwrap() {
                let path = file.unwrap().path();
                let name = path.file_name().unwrap().to_str().unwrap().to_string();
                if name.starts_with("lock.") {
                    continue;
                }
                match path.is_dir() {
                    true => folders.push(path),
                    false => all.push((path.clone(), fs::read(path).unwrap())),
                }
            }
        }
        all.sort();
        all
    }

    /// Changes bytes in the middle of the largest file of the repository's data.
    pub fn damage(&self) {
        let (path, mut contents) = self
            .repository_files()
            .into_iter()
            .filter(|(p, _)| p.starts_with(self.repo().join("data")))
            .max_by_key(|(_, c)| c.len())
            .unwrap();
        assert!(path.starts_with(self.temp.path()));
        let middle = contents.len() / 2;
        contents[middle..middle + 64]
            .iter_mut()
            .for_each(|b| *b ^= 0x55);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(path, contents).unwrap();
    }

    /// A `Borg` whose program is a script: `list` answers for the repository `stand_in_id`, `create` runs `create`, with
    /// the temporary folder as `$T`. It writes down how it was started.
    pub fn stand_in(&self, create: &str) -> Borg {
        self.stand_in_of("1.4.4", create)
    }

    pub fn stand_in_of(&self, version: &str, create: &str) -> Borg {
        let top = self.temp.path().display().to_string();
        let bin = self.temp.path().join("bin");
        fs::create_dir(&bin).unwrap();
        let id = stand_in_id().0;
        let script = format!(
            r#"#!/bin/sh
T='{top}'
case "$1" in
--version) echo 'borg {version}' ;;
list) echo '{{"repository":{{"id":"{id}"}},"archives":[]}}' ;;
create)
    {{ echo "$@"; env; }} > "$T/seen"
    cat "/proc/self/fd/$BORG_PASSPHRASE_FD" > "$T/got"
    {create} ;;
esac
"#
        );
        fs::write(bin.join("borg"), script).unwrap();
        fs::set_permissions(bin.join("borg"), fs::Permissions::from_mode(0o755)).unwrap();
        let mut env = self.env();
        env.push((
            "PATH".into(),
            format!("{}:/usr/bin:/bin", bin.display()).into(),
        ));
        let lock = RunLock::take(&self.temp.path().join("state"))
            .unwrap()
            .unwrap();
        let secret = Arc::new(Fixed(Secret::new(PASSPHRASE)));
        Borg::new(self.folders(), secret, lock).with_env(env)
    }
}

pub fn stand_in_id() -> RepositoryId {
    RepositoryId("ab".repeat(32))
}

pub fn mounts(list: &[(&str, &str)]) -> Mounts {
    Mounts {
        list: list
            .iter()
            .map(|(point, uuid)| Mount {
                point: point.into(),
                root: "/".into(),
                fstype: "ext4".into(),
                source: Path::new("/dev/made-up").into(),
                uuid: Some(uuid.to_string()),
            })
            .collect(),
        ..Mounts::default()
    }
}

pub fn info(name: &str) -> ArchiveInfo {
    ArchiveInfo {
        id: ArchiveId([0; 32]),
        name: name.into(),
        host: "tern".into(),
        user: "ada".into(),
        time: Time(0),
        end: None,
    }
}

/// Bytes that do not compress.
pub fn noise(len: usize, seed: u64) -> Vec<u8> {
    let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    let mut out = Vec::with_capacity(len + 8);
    while out.len() < len {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        out.extend_from_slice(&state.to_le_bytes());
    }
    out.truncate(len);
    out
}

pub fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}
