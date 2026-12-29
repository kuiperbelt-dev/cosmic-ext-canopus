//! Vorta's settings: an SQLite file, read from a private copy.

use std::fs;
use std::io;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use backups_core::Location;
use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags, Row};

use crate::*;

/// The settings version that can be read.
const SCHEMA: i64 = 23;

const PRESETS: &str = include_str!("../data/vorta-presets.json");

/// The settings files that are looked for, found or not.
pub fn looked_for(homes: &Homes) -> Vec<Source> {
    let source = |install, path| Source {
        program: Program::Vorta,
        install,
        path,
    };
    vec![
        source(Install::Package, homes.data.join("Vorta/settings.db")),
        source(
            Install::Flatpak,
            homes
                .home
                .join(".var/app/com.borgbase.Vorta/data/Vorta/settings.db"),
        ),
    ]
}

/// The settings files that are there.
pub fn find(homes: &Homes) -> Vec<Source> {
    looked_for(homes)
        .into_iter()
        .filter(|s| s.path.is_file())
        .collect()
}

pub fn read(source: &Source, homes: &Homes) -> Result<Imported, ImportError> {
    with_copy(&source.path, &homes.scratch, |db| {
        imported(db, source, homes)
    })
}

fn sql(e: rusqlite::Error) -> ImportError {
    ImportError::Unreadable(e.to_string())
}

/// The database and the files SQLite keeps beside it.
fn parts(path: &Path) -> impl Iterator<Item = (&'static str, PathBuf)> + '_ {
    ["", "-wal", "-shm", "-journal"].into_iter().map(|suffix| {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        (suffix, PathBuf::from(name))
    })
}

/// Size and time of the files that hold data, to see whether they changed during a copy.
fn state(path: &Path) -> Vec<Option<(u64, i64, i64)>> {
    parts(path)
        .filter(|(suffix, _)| *suffix != "-shm")
        .map(|(_, p)| {
            fs::metadata(p)
                .ok()
                .map(|m| (m.len(), m.mtime(), m.mtime_nsec()))
        })
        .collect()
}

/// Copies the database into a new private folder below `scratch`, reads the copy, and removes it.
fn with_copy<T>(
    path: &Path,
    scratch: &Path,
    read: impl FnOnce(&Connection) -> Result<T, ImportError>,
) -> Result<T, ImportError> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(scratch)?;
    let dir = tempfile::Builder::new()
        .prefix("backups-import-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(scratch)?;
    let copy = dir.path().join("settings.db");

    let mut steady = false;
    for _ in 0..3 {
        let before = state(path);
        for ((_, from), (_, to)) in parts(path).zip(parts(&copy)) {
            match fs::copy(&from, &to) {
                Ok(_) => fs::set_permissions(&to, fs::Permissions::from_mode(0o600))?,
                Err(e) if e.kind() == io::ErrorKind::NotFound && from != path => {
                    match fs::remove_file(&to) {
                        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
                        _ => {}
                    }
                }
                Err(e) => return Err(e.into()),
            }
        }
        if state(path) == before {
            steady = true;
            break;
        }
    }
    if !steady {
        return Err(ImportError::Changing);
    }

    // An unfinished write leaves a journal that SQLite can only undo when it may write: to the copy.
    let journal = parts(&copy).any(|(suffix, p)| suffix == "-journal" && p.exists());
    let flags = if journal {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    };
    let db =
        Connection::open_with_flags(&copy, flags | OpenFlags::SQLITE_OPEN_NO_MUTEX).map_err(sql)?;
    read(&db)
}

fn check_schema(db: &Connection) -> Result<(), ImportError> {
    let found = db
        .query_row(
            "SELECT version FROM schemaversion ORDER BY id LIMIT 1",
            [],
            |row| Ok(number(row, 0)),
        )
        .map_err(sql)?;
    if found != SCHEMA {
        return Err(ImportError::UnknownSchema {
            program: Program::Vorta,
            found,
            known: SCHEMA,
        });
    }
    Ok(())
}

// Columns are read by what they hold, not by their declared type, which SQLite does not enforce.

fn bytes(row: &Row, column: usize) -> Vec<u8> {
    match row.get_ref(column) {
        Ok(ValueRef::Text(t) | ValueRef::Blob(t)) => t.to_vec(),
        Ok(ValueRef::Integer(n)) => n.to_string().into_bytes(),
        _ => Vec::new(),
    }
}

fn text(row: &Row, column: usize) -> String {
    String::from_utf8_lossy(&bytes(row, column)).into_owned()
}

fn number(row: &Row, column: usize) -> i64 {
    match row.get_ref(column) {
        Ok(ValueRef::Integer(n)) => n,
        _ => text(row, column).trim().parse().unwrap_or(0),
    }
}

fn count(row: &Row, column: usize) -> u32 {
    u32::try_from(number(row, column)).unwrap_or(0)
}

fn rows<T>(
    db: &Connection,
    query: &str,
    params: impl rusqlite::Params,
    mut each: impl FnMut(&Row) -> T,
) -> Result<Vec<T>, ImportError> {
    let mut statement = db.prepare(query).map_err(sql)?;
    let found = statement
        .query_map(params, |row| Ok(each(row)))
        .map_err(sql)?;
    found.collect::<Result<_, _>>().map_err(sql)
}

struct Repo {
    id: i64,
    url: String,
    name: String,
    encrypted: Option<bool>,
    create_command: String,
    extra: String,
}

/// Splits like a shell does for words and quotes, as Vorta does. `None` when a quote is left open.
fn words(line: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut word: Option<String> = None;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            c if c.is_whitespace() => out.extend(word.take()),
            '\\' => word.get_or_insert_default().push(chars.next()?),
            '\'' => {
                let w = word.get_or_insert_default();
                loop {
                    match chars.next()? {
                        '\'' => break,
                        c => w.push(c),
                    }
                }
            }
            '"' => {
                let w = word.get_or_insert_default();
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' => match chars.next()? {
                            c @ ('"' | '\\') => w.push(c),
                            c => w.extend(['\\', c]),
                        },
                        c => w.push(c),
                    }
                }
            }
            c => word.get_or_insert_default().push(c),
        }
    }
    out.extend(word);
    Some(out)
}

/// A program path that means the same to every shell on a server.
fn plain_program(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('-')
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._/~+-".contains(&b))
}

/// Whether borg takes this as a value of `--compression`: methods, levels and `auto`, `obfuscate`, between commas.
fn usable_compression(text: &str) -> bool {
    !text.is_empty()
        && text.split(',').all(|part| {
            let method = ["none", "lz4", "zstd", "zlib", "lzma", "auto", "obfuscate"];
            method.contains(&part) || (!part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
        })
}

fn usable_address(url: &str) -> bool {
    !url.is_empty() && !url.starts_with('-') && !url.chars().any(char::is_control)
}

/// The repository as this app reaches it. Of the extra arguments only `--remote-path` is passed on.
fn location(repo: &Repo, not_taken: &mut Vec<NotTaken>) -> Option<Location> {
    let mut remote_borg = None;
    match words(&repo.extra) {
        None => not_taken.push(NotTaken::Arguments),
        Some(words) => {
            let mut words = words.into_iter();
            while let Some(word) = words.next() {
                let path = match word.strip_prefix("--remote-path=") {
                    Some(path) => Some(path.to_owned()),
                    None if word == "--remote-path" => words.next(),
                    None => {
                        not_taken.push(NotTaken::Argument(word));
                        continue;
                    }
                };
                match path {
                    Some(path) if plain_program(&path) => remote_borg = Some(path),
                    _ => not_taken.push(NotTaken::RemotePath),
                }
            }
        }
    }
    if !usable_address(&repo.url) {
        not_taken.push(NotTaken::Address);
        return None;
    }
    Some(Location {
        remote_borg,
        ..Location::new(repo.url.clone())
    })
}

fn presets(rows: Vec<(String, bool)>) -> Vec<Preset> {
    #[derive(serde::Deserialize)]
    struct Known {
        slug: String,
        name: String,
        patterns: Vec<String>,
    }
    let known: Vec<Known> = serde_json::from_str(PRESETS).expect("the shipped presets are valid");
    rows.into_iter()
        .map(|(id, enabled)| {
            let preset = known.iter().find(|k| k.slug == id);
            Preset {
                name: preset.map(|p| p.name.clone()),
                patterns: preset.map(|p| p.patterns.clone()).unwrap_or_default(),
                id,
                enabled,
            }
        })
        .collect()
}

/// `[x] name` is on, `[] name` is off.
fn if_present(lines: &str) -> Vec<Rule> {
    lines
        .lines()
        .map(str::trim)
        .filter_map(|line| {
            let (enabled, name) = match line.strip_prefix("[x]") {
                Some(name) => (true, name),
                None => (false, line.strip_prefix("[]").unwrap_or(line)),
            };
            let name = name.trim();
            (!name.is_empty()).then(|| Rule {
                text: name.into(),
                enabled,
            })
        })
        .collect()
}

fn schedule(row: &Row, first: usize) -> Schedule {
    let mode = text(row, first);
    let unit = match text(row, first + 2).as_str() {
        "minutes" => Some(Unit::Minutes),
        "hours" => Some(Unit::Hours),
        "days" => Some(Unit::Days),
        "weeks" => Some(Unit::Weeks),
        _ => None,
    };
    let time = (number(row, first + 3), number(row, first + 4));
    match mode.as_str() {
        "off" => Schedule::Off,
        "interval" => match unit {
            Some(unit) if number(row, first + 1) > 0 => Schedule::Every {
                count: count(row, first + 1),
                unit,
            },
            _ => Schedule::Unknown(mode),
        },
        "fixed" => match time {
            (hour @ 0..24, minute @ 0..60) => Schedule::DailyAt {
                hour: hour as u8,
                minute: minute as u8,
            },
            _ => Schedule::Unknown(mode),
        },
        _ => Schedule::Unknown(mode),
    }
}

fn imported(db: &Connection, source: &Source, homes: &Homes) -> Result<Imported, ImportError> {
    check_schema(db)?;
    let repos = rows(
        db,
        "SELECT id, url, name, encryption, create_backup_cmd, extra_borg_arguments \
         FROM repomodel ORDER BY id",
        [],
        |row| {
            let encryption = text(row, 3);
            Repo {
                id: number(row, 0),
                url: text(row, 1),
                name: text(row, 2),
                encrypted: (!encryption.is_empty()).then(|| encryption != "none"),
                create_command: text(row, 4),
                extra: text(row, 5),
            }
        },
    )?;

    struct Found {
        id: i64,
        repo: Option<i64>,
        ssh_key: String,
        compression: String,
        before: String,
        after: String,
        profile: Profile,
    }
    let found = rows(
        db,
        "SELECT id, name, repo_id, ssh_key, compression, pre_backup_cmd, post_backup_cmd, \
         exclude_patterns, exclude_if_present, new_archive_name, \
         schedule_mode, schedule_interval_count, schedule_interval_unit, \
         schedule_fixed_hour, schedule_fixed_minute, \
         prune_on, prune_hour, prune_day, prune_week, prune_month, prune_year, \
         prune_keep_within, prune_prefix \
         FROM backupprofilemodel ORDER BY id",
        [],
        |row| {
            let within = text(row, 21);
            Found {
                id: number(row, 0),
                repo: (!bytes(row, 2).is_empty()).then(|| number(row, 2)),
                ssh_key: text(row, 3),
                compression: text(row, 4),
                before: text(row, 5),
                after: text(row, 6),
                profile: Profile {
                    name: text(row, 1),
                    location: None,
                    repository_name: String::new(),
                    encrypted: None,
                    folders: Vec::new(),
                    archive_name: text(row, 9),
                    compression: String::new(),
                    schedule: schedule(row, 10),
                    keep: Keep {
                        remove_old: number(row, 15) != 0,
                        hourly: count(row, 16),
                        daily: count(row, 17),
                        weekly: count(row, 18),
                        monthly: count(row, 19),
                        yearly: count(row, 20),
                        within: (!within.is_empty()).then_some(within),
                        prefix: text(row, 22),
                    },
                    exclusions: Exclusions {
                        patterns: text(row, 7)
                            .lines()
                            .map(str::trim)
                            .filter(|l| !l.is_empty() && !l.starts_with('#'))
                            .map(str::to_owned)
                            .collect(),
                        if_present: if_present(&text(row, 8)),
                        ..Exclusions::default()
                    },
                    not_taken: Vec::new(),
                },
            }
        },
    )?;

    let mut used = Vec::new();
    let mut profiles = Vec::new();
    for found in found {
        let mut profile = found.profile;
        profile.folders = rows(
            db,
            "SELECT dir FROM sourcedirmodel WHERE profile_id = ?1 ORDER BY id",
            [found.id],
            |row| PathBuf::from(std::ffi::OsString::from_vec(bytes(row, 0))),
        )?;
        let exclusions = rows(
            db,
            "SELECT source, name, enabled FROM exclusionmodel WHERE profile_id = ?1 ORDER BY id",
            [found.id],
            |row| (text(row, 0), text(row, 1), number(row, 2) != 0),
        )?;
        let mut chosen = Vec::new();
        for (kind, name, enabled) in exclusions {
            if kind == "preset" {
                chosen.push((name, enabled));
            } else {
                profile.exclusions.custom.push(Rule {
                    text: name,
                    enabled,
                });
            }
        }
        profile.exclusions.presets = presets(chosen);

        match repos.iter().find(|r| Some(r.id) == found.repo) {
            None => profile.not_taken.push(NotTaken::NoRepository),
            Some(repo) => {
                used.push(repo.id);
                profile.repository_name = repo.name.clone();
                profile.encrypted = repo.encrypted;
                profile.location = location(repo, &mut profile.not_taken);
                if !repo.create_command.trim().is_empty() {
                    profile.not_taken.push(NotTaken::CreateCommand);
                }
            }
        }
        // Vorta stores the name of a key file in ~/.ssh.
        let key = found.ssh_key;
        if !key.is_empty() {
            if key.contains('/') || key.starts_with(['.', '-']) {
                profile.not_taken.push(NotTaken::SshKey);
            } else if let Some(location) = &mut profile.location {
                location.ssh_key = Some(homes.home.join(".ssh").join(key));
            }
        }
        if !found.before.trim().is_empty() {
            profile.not_taken.push(NotTaken::CommandBeforeBackup);
        }
        if !found.after.trim().is_empty() {
            profile.not_taken.push(NotTaken::CommandAfterBackup);
        }
        if usable_compression(&found.compression) {
            profile.compression = found.compression;
        } else if !found.compression.is_empty() {
            profile
                .not_taken
                .push(NotTaken::Compression(found.compression));
        }
        profiles.push(profile);
    }

    let unused = repos
        .iter()
        .filter(|r| !used.contains(&r.id))
        .filter_map(|r| location(r, &mut Vec::new()))
        .collect();
    Ok(Imported {
        source: source.clone(),
        profiles,
        unused,
    })
}

/// What Vorta's own file says about passphrases for one repository.
pub(crate) struct Fallback {
    /// Vorta asks the desktop keyring, not only its own file.
    pub(crate) use_keyring: bool,
    pub(crate) password: Option<backups_core::Secret>,
}

/// When Vorta last listed a new backup in the repository at `location`, in seconds since 1970. Its times are local.
pub fn last_backup(
    source: &Source,
    location: &Location,
    homes: &Homes,
) -> Result<Option<i64>, ImportError> {
    with_copy(&source.path, &homes.scratch, |db| {
        check_schema(db)?;
        let newest = rows(
            db,
            "SELECT r.url, CAST(strftime('%s', max(a.time), 'utc') AS INTEGER) FROM archivemodel a \
             JOIN repomodel r ON a.repo_id = r.id GROUP BY r.id",
            [],
            |row| {
                let time = row.get::<_, Option<i64>>(1).ok().flatten();
                (Location::new(text(row, 0)), time)
            },
        )?;
        let here = newest.into_iter().filter(|(l, _)| l.same_place(location));
        Ok(here.filter_map(|(_, time)| time).max())
    })
}

pub(crate) fn fallback(source: &Source, homes: &Homes, url: &str) -> Result<Fallback, ImportError> {
    with_copy(&source.path, &homes.scratch, |db| {
        check_schema(db)?;
        let setting = rows(
            db,
            "SELECT value FROM settingsmodel WHERE key = 'use_system_keyring'",
            [],
            |row| number(row, 0) != 0,
        )?;
        let password = rows(
            db,
            "SELECT password FROM repopassword WHERE url = ?1",
            [url],
            |row| backups_core::Secret::new(bytes(row, 0)),
        )?;
        Ok(Fallback {
            use_keyring: setting.first().copied().unwrap_or(true),
            password: password.into_iter().next(),
        })
    })
}
