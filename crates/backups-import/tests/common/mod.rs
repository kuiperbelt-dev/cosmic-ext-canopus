//! A made-up Vorta database with the tables of Vorta's schema 23, and homes in a temp folder.
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};

use backups_import::Homes;
use rusqlite::Connection;

pub const TABLES: &str = r#"
CREATE TABLE repomodel (id INTEGER NOT NULL PRIMARY KEY, url VARCHAR(255) NOT NULL, name VARCHAR(255) NOT NULL,
  added_at DATETIME NOT NULL, encryption VARCHAR(255), unique_size INTEGER, unique_csize INTEGER, total_size INTEGER,
  total_unique_chunks INTEGER, create_backup_cmd VARCHAR(255) NOT NULL, extra_borg_arguments VARCHAR(255) NOT NULL);
CREATE TABLE repopassword (id INTEGER NOT NULL PRIMARY KEY, url VARCHAR(255) NOT NULL, password VARCHAR(255) NOT NULL);
CREATE TABLE backupprofilemodel (id INTEGER NOT NULL PRIMARY KEY, name VARCHAR(255) NOT NULL, added_at DATETIME NOT NULL,
  repo_id INTEGER, ssh_key VARCHAR(255), compression VARCHAR(255) NOT NULL, exclude_patterns TEXT,
  exclude_if_present TEXT, schedule_mode VARCHAR(255) NOT NULL, schedule_interval_count INTEGER NOT NULL,
  schedule_interval_unit VARCHAR(255) NOT NULL, schedule_fixed_hour INTEGER NOT NULL,
  schedule_fixed_minute INTEGER NOT NULL, schedule_interval_hours INTEGER NOT NULL,
  schedule_interval_minutes INTEGER NOT NULL, schedule_make_up_missed INTEGER NOT NULL, validation_on INTEGER NOT NULL,
  validation_weeks INTEGER NOT NULL, compaction_on INTEGER NOT NULL, compaction_weeks INTEGER NOT NULL,
  prune_on INTEGER NOT NULL, prune_hour INTEGER NOT NULL, prune_day INTEGER NOT NULL, prune_week INTEGER NOT NULL,
  prune_month INTEGER NOT NULL, prune_year INTEGER NOT NULL, prune_keep_within VARCHAR(255),
  new_archive_name VARCHAR(255) NOT NULL, prune_prefix VARCHAR(255) NOT NULL, pre_backup_cmd VARCHAR(255) NOT NULL,
  post_backup_cmd VARCHAR(255) NOT NULL, dont_run_on_metered_networks INTEGER NOT NULL);
CREATE TABLE exclusionmodel (id INTEGER NOT NULL PRIMARY KEY, profile_id INTEGER NOT NULL, name VARCHAR(255) NOT NULL,
  enabled INTEGER NOT NULL, source VARCHAR(255) NOT NULL);
CREATE TABLE sourcedirmodel (id INTEGER NOT NULL PRIMARY KEY, dir VARCHAR(255) NOT NULL, dir_size INTEGER NOT NULL,
  dir_files_count INTEGER NOT NULL, path_isdir INTEGER NOT NULL, profile_id INTEGER NOT NULL, added_at DATETIME NOT NULL);
CREATE TABLE settingsmodel (id INTEGER NOT NULL PRIMARY KEY, "key" VARCHAR(255) NOT NULL, value INTEGER NOT NULL,
  str_value VARCHAR(255) NOT NULL, label VARCHAR(255) NOT NULL, "group" VARCHAR(255) NOT NULL,
  tooltip VARCHAR(255) NOT NULL, type VARCHAR(255) NOT NULL);
CREATE TABLE archivemodel (id INTEGER NOT NULL PRIMARY KEY, snapshot_id VARCHAR(255) NOT NULL,
  name VARCHAR(255) NOT NULL, repo_id INTEGER NOT NULL, time DATETIME NOT NULL, duration REAL, size INTEGER);
CREATE TABLE schemaversion (id INTEGER NOT NULL PRIMARY KEY, version INTEGER NOT NULL, changed_at DATETIME NOT NULL);
"#;

/// Two profiles on two repositories, one profile without a repository, one repository nobody uses.
pub const ROWS: &str = r#"
INSERT INTO schemaversion VALUES (1, 23, '2027-01-01');
INSERT INTO repomodel VALUES
  (1, 'ssh://ada@nas.example:2222/./borg', 'On the NAS', '2027-01-01', 'repokey-blake2', NULL, NULL, NULL, NULL, '',
   '--remote-path /usr/local/bin/borg1 --upload-ratelimit=500 --rsh "ssh -v"'),
  (2, '/media/ada/usb/borg', '', '2027-01-01', 'none', NULL, NULL, NULL, NULL, '--paths-from-command -- find /x', ''),
  (3, '/srv/old', '', '2027-01-01', NULL, NULL, NULL, NULL, NULL, '', '');
INSERT INTO backupprofilemodel VALUES
  (1, 'Home', '2027-01-01', 1, 'id_backup', 'zstd,3',
   '# a comment' || char(10) || '*.iso' || char(10) || char(10) || '  /home/ada/tmp  ',
   '[x] .nobackup' || char(10) || '[] CACHEDIR.TAG', 'interval', 3, 'hours', 3, 42, 3, 42, 1, 1, 3, 0, 3,
   1, 2, 7, 4, 6, 0, '10H', '{hostname}-home-{now:%Y}', '{hostname}-home-', 'notify-send go', '', 1),
  (2, 'Photos', '2027-01-01', 2, NULL, 'lz4', NULL, NULL, 'fixed', 3, 'hours', 23, 5, 3, 42, 1, 1, 3, 0, 3,
   0, 2, 7, 4, 6, 2, NULL, '{hostname}-{now}', '{hostname}-', '', 'umount /x', 1),
  (3, 'Empty', '2027-01-01', NULL, '../evil', 'lz4', NULL, NULL, 'sometimes', 3, 'fortnights', 3, 42, 3, 42, 1, 1, 3,
   0, 3, 0, 2, 7, 4, 6, 2, '', 'x', '', '', '', 1);
INSERT INTO sourcedirmodel VALUES
  (1, '/home/ada/Documents', -1, -1, 1, 1, '2027-01-01'),
  (2, '/home/ada/Pictures of Zoë', -1, -1, 1, 2, '2027-01-01'),
  (3, '/home/ada/notes.txt', -1, -1, 0, 1, '2027-01-01');
INSERT INTO exclusionmodel VALUES
  (1, 1, '*.bak', 1, 'custom'),
  (2, 1, '*.old', 0, 'custom'),
  (3, 1, 'python-cache', 1, 'preset'),
  (4, 1, 'from-a-later-vorta', 1, 'preset');
INSERT INTO settingsmodel VALUES (1, 'use_system_keyring', 1, '', 'x', '', '', 'checkbox');
"#;

pub struct Temp {
    pub dir: tempfile::TempDir,
    pub homes: Homes,
}

pub fn temp() -> Temp {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let homes = Homes {
        data: home.join(".local/share"),
        config: home.join(".config"),
        root: dir.path().join("root"),
        scratch: dir.path().join("scratch"),
        home,
    };
    Temp { dir, homes }
}

/// Makes the database of the Debian package's Vorta and returns its path.
pub fn database(folder: &Path, extra: &str) -> PathBuf {
    fs::create_dir_all(folder).unwrap();
    let path = folder.join("settings.db");
    let db = Connection::open(&path).unwrap();
    db.execute_batch(TABLES).unwrap();
    db.execute_batch(ROWS).unwrap();
    db.execute_batch(extra).unwrap();
    path
}
