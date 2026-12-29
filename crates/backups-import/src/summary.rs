//! The text of the summary screen.

use crate::{NotTaken, Profile, Schedule, Unit};

/// What an import of one profile does, in plain sentences.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    /// What comes over, one line each.
    pub comes: Vec<String>,
    /// What stays behind, each with why.
    pub stays: Vec<Left>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Left {
    pub what: String,
    pub why: String,
}

const NOT_YET: &str = "This app does not make backups yet. Vorta keeps making them.";

fn many(n: u32, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

fn when(schedule: &Schedule) -> String {
    match schedule {
        Schedule::Off => "only by hand".into(),
        Schedule::Every { count, unit } => {
            let unit = match unit {
                Unit::Minutes => "minute",
                Unit::Hours => "hour",
                Unit::Days => "day",
                Unit::Weeks => "week",
            };
            match count {
                1 => format!("every {unit}"),
                n => format!("every {n} {unit}s"),
            }
        }
        Schedule::DailyAt { hour, minute } => format!("every day at {hour:02}:{minute:02}"),
        Schedule::Unknown(_) => "in a way this app does not know".into(),
    }
}

pub fn summary(profile: &Profile) -> Summary {
    let mut comes = Vec::new();
    let mut stays = Vec::new();
    let mut leave = |what: String, why: &str| {
        stays.push(Left {
            what,
            why: why.into(),
        })
    };

    if let Some(location) = &profile.location {
        comes.push(format!("Past backups at {}", location.url));
        if let Some(key) = location.ssh_key.as_ref().and_then(|k| k.file_name()) {
            comes.push(format!("Key for the server {}", key.to_string_lossy()));
        }
        if let Some(program) = &location.remote_borg {
            comes.push(format!("Borg on the server: {program}"));
        }
        if profile.encrypted != Some(false) {
            comes.push("The passphrase, if the keyring gives it. Otherwise you type it.".into());
        }
    }
    if !profile.folders.is_empty() {
        let n = profile.folders.len() as u32;
        comes.push(format!("{} to back up", many(n, "folder")));
    }
    comes.push(format!("Schedule: {}", when(&profile.schedule)));
    let keep = &profile.keep;
    if keep.remove_old {
        let mut kept: Vec<String> = [
            (keep.hourly, "hourly"),
            (keep.daily, "daily"),
            (keep.weekly, "weekly"),
            (keep.monthly, "monthly"),
            (keep.yearly, "yearly"),
        ]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, kind)| format!("{n} {kind}"))
        .collect();
        if let Some(within) = &keep.within {
            kept.push(format!("everything within {within}"));
        }
        comes.push(format!("Old backups kept: {}", kept.join(", ")));
    } else {
        comes.push("Old backups are all kept".into());
    }

    let e = &profile.exclusions;
    let rules = e.custom.iter().filter(|r| r.enabled).count()
        + e.patterns.len()
        + e.presets.iter().filter(|p| p.enabled).count()
        + e.if_present.iter().filter(|r| r.enabled).count();
    if rules > 0 {
        comes.push(format!(
            "{} for what to exclude, to look at",
            many(rules as u32, "rule")
        ));
    }
    for preset in e.presets.iter().filter(|p| p.enabled && p.name.is_none()) {
        leave(
            format!("Exclusion set {}", preset.id),
            "This app does not know what it excludes.",
        );
    }

    for item in &profile.not_taken {
        match item {
            NotTaken::Argument(word) => leave(
                format!("Extra option {word}"),
                "Only the program path on the server is passed on.",
            ),
            NotTaken::Arguments => leave(
                "Extra options".into(),
                "A quote is left open, so they cannot be read.",
            ),
            NotTaken::RemotePath => leave(
                "Where the backup program is on the server".into(),
                "It holds characters that a server's shell could misread.",
            ),
            NotTaken::SshKey => leave(
                "Key for the server".into(),
                "It is not a file in your SSH folder. SSH picks a key itself.",
            ),
            NotTaken::Address => leave(
                "Backup location".into(),
                "It cannot be used. Open the backups by their address instead.",
            ),
            NotTaken::NoRepository => {
                leave("Past backups".into(), "This profile has no repository.")
            }
            NotTaken::CommandBeforeBackup => leave(
                "A command in Vorta ran before each backup. It won't run here.".into(),
                NOT_YET,
            ),
            NotTaken::CommandAfterBackup => leave(
                "A command in Vorta ran after each backup. It won't run here.".into(),
                NOT_YET,
            ),
            NotTaken::CreateCommand => leave("Added backup options".into(), NOT_YET),
            NotTaken::Compression(kind) => leave(format!("Compression type {kind}"), NOT_YET),
        }
    }
    Summary { comes, stays }
}
