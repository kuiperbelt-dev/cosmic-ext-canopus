//! What is installed, read from the files of the package manager and of Flatpak. No program is started.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use super::{APP_LIST, App, AppList, Kind, Scope, VERSION, read};
use crate::{host, write_private};

/// A run of the runner does not wait longer than this for the list.
const PATIENCE: Duration = Duration::from_secs(2);

/// Where a computer keeps what is installed.
#[derive(Clone, Debug)]
pub struct Computer {
    /// `/`, unless a test makes up a computer.
    pub root: PathBuf,
    /// The user's `XDG_DATA_HOME`.
    pub data: PathBuf,
}

impl Computer {
    /// The apps for the list, in order of kind and ID.
    pub fn apps(&self) -> Vec<App> {
        let mut apps = self.flatpaks();
        apps.extend(self.packages());
        apps.sort_by(|a, b| (a.kind, &a.id).cmp(&(b.kind, &b.id)));
        apps
    }

    /// Everything that is installed, also what came along with something else: what [`super::missing`] is asked with.
    pub fn installed(&self) -> Vec<App> {
        let mut apps = self.flatpaks();
        let packages = self.status();
        apps.extend(
            packages
                .keys()
                .map(|name| App::new(Kind::Package, name, "")),
        );
        apps
    }

    /// Whether packages are installed here with apt.
    pub fn has_apt(&self) -> bool {
        self.root.join("var/lib/dpkg/status").is_file()
    }

    fn flatpaks(&self) -> Vec<App> {
        let mut apps = BTreeMap::new();
        let places = [
            (self.data.join("flatpak"), Scope::User),
            (self.root.join("var/lib/flatpak"), Scope::System),
        ];
        for (place, scope) in places {
            let Ok(folders) = fs::read_dir(place.join("app")) else {
                continue;
            };
            let remotes = remotes(&place.join("repo/config"));
            for folder in folders.flatten() {
                let Ok(id) = folder.file_name().into_string() else {
                    continue;
                };
                // A base for building others is not an app anybody uses.
                if id.ends_with(".BaseApp") {
                    continue;
                }
                let deployed = folder.path().join("current/active");
                // The record of a deployment begins with the name of its remote.
                let Ok(record) = fs::read(deployed.join("deploy")) else {
                    continue;
                };
                let origin = record.split(|&b| b == 0).next().unwrap_or_default();
                let origin = String::from_utf8_lossy(origin).into_owned();
                let entry = format!("export/share/applications/{id}.desktop");
                let name = entry_name(&deployed.join(entry), false);
                let mut app = App::new(Kind::Flatpak, &id, name.as_deref().unwrap_or(&id));
                app.source_url = remotes.get(&origin).cloned();
                app.source = (!origin.is_empty()).then_some(origin);
                app.scope = Some(scope);
                if app.plain() {
                    apps.entry(id).or_insert(app);
                }
            }
        }
        apps.into_values().collect()
    }

    /// The installed packages, each with the first line of its description.
    fn status(&self) -> BTreeMap<String, String> {
        let text = read_text(&self.root.join("var/lib/dpkg/status"));
        text.split("\n\n")
            .filter_map(|block| {
                if field(block, "Status") != Some("install ok installed") {
                    return None;
                }
                let summary = field(block, "Description").unwrap_or_default();
                Some((field(block, "Package")?.into(), summary.into()))
            })
            .collect()
    }

    /// Packages installed by hand that bring an entry for the menu.
    fn packages(&self) -> Vec<App> {
        let states = read_text(&self.root.join("var/lib/apt/extended_states"));
        let came_along: HashSet<&str> = states
            .split("\n\n")
            .filter(|block| field(block, "Auto-Installed") == Some("1"))
            .filter_map(|block| field(block, "Package"))
            .collect();
        let info = self.root.join("var/lib/dpkg/info");
        // A package for another architecture has it in the name of its file.
        let mut lists: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
        for file in fs::read_dir(&info).into_iter().flatten().flatten() {
            let name = file.file_name();
            let Some(name) = name.to_str().and_then(|n| n.strip_suffix(".list")) else {
                continue;
            };
            let package = name.split(':').next().unwrap_or(name);
            lists.entry(package.into()).or_default().push(file.path());
        }
        let mut apps = Vec::new();
        for (package, summary) in self.status() {
            if came_along.contains(package.as_str()) {
                continue;
            }
            let mut entries = BTreeSet::new();
            for list in lists.get(&package).into_iter().flatten() {
                let text = read_text(list);
                let here = text.lines().filter_map(|line| {
                    let name = line.strip_prefix("/usr/share/applications/")?;
                    name.ends_with(".desktop").then(|| name.to_string())
                });
                entries.extend(here);
            }
            // The entry that is named like the package stands for it, else the one with the shortest name.
            let mut entries: Vec<String> = entries.into_iter().collect();
            entries.sort_by_key(|e| {
                let stem = e.trim_end_matches(".desktop");
                (!stem.eq_ignore_ascii_case(&package), e.len())
            });
            let folder = self.root.join("usr/share/applications");
            let name = entries
                .iter()
                .find_map(|e| entry_name(&folder.join(e), true));
            let Some(name) = name else { continue };
            let mut app = App::new(Kind::Package, &package, &name);
            app.summary = (!summary.is_empty()).then_some(summary);
            apps.push(app);
        }
        apps
    }

    /// The name of the system, as `os-release` has it.
    fn system(&self) -> String {
        let mut text = read_text(&self.root.join("etc/os-release"));
        if text.is_empty() {
            text = read_text(&self.root.join("usr/lib/os-release"));
        }
        let name = text.lines().find_map(|l| l.strip_prefix("PRETTY_NAME="));
        name.unwrap_or_default()
            .trim()
            .trim_matches(['"', '\''])
            .into()
    }

    fn list(&self) -> AppList {
        AppList {
            version: VERSION,
            taken: chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
            computer: host(),
            system: self.system(),
            apps: self.apps(),
        }
    }
}

/// Brings the list in `folder` up to date. The file stays as it is, with its time, when nothing changed, and also when
/// reading takes too long. Returns the list that the file has now.
pub fn save(computer: &Computer, folder: &Path) -> io::Result<AppList> {
    let (send, gathered) = mpsc::channel();
    let computer = computer.clone();
    std::thread::spawn(move || {
        let _ = send.send(computer.list());
    });
    let file = folder.join(APP_LIST);
    let before = fs::read(&file).ok().and_then(|bytes| read(&bytes).ok());
    let Ok(now) = gathered.recv_timeout(PATIENCE) else {
        return before.ok_or_else(|| io::ErrorKind::TimedOut.into());
    };
    let same = |b: &AppList| {
        (b.version, &b.computer, &b.system, &b.apps)
            == (now.version, &now.computer, &now.system, &now.apps)
    };
    match before {
        Some(before) if same(&before) => Ok(before),
        _ => {
            let bytes = serde_json::to_vec_pretty(&now).map_err(io::Error::other)?;
            write_private(&file, &bytes)?;
            Ok(now)
        }
    }
}

fn read_text(file: &Path) -> String {
    fs::read(file)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default()
}

/// A field of a block of dpkg's and apt's files.
fn field<'a>(block: &'a str, name: &str) -> Option<&'a str> {
    let mut lines = block.lines();
    lines.find_map(|line| line.strip_prefix(name)?.strip_prefix(": "))
}

/// The `Name` of a desktop entry. With `shown`, only of one that menus show.
fn entry_name(file: &Path, shown: bool) -> Option<String> {
    let text = read_text(file);
    let mut lines = text.lines().map(str::trim);
    lines.find(|l| *l == "[Desktop Entry]")?;
    let mut name = None;
    for line in lines.take_while(|l| !l.starts_with('[')) {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match (key.trim(), value.trim()) {
            ("Name", value) => name = Some(value.to_string()),
            ("NoDisplay" | "Hidden", "true") if shown => return None,
            _ => {}
        }
    }
    name.filter(|n| !n.is_empty())
}

/// The address of each remote in a Flatpak repository's settings.
fn remotes(config: &Path) -> BTreeMap<String, String> {
    let mut remote = None;
    let mut out = BTreeMap::new();
    for line in read_text(config).lines().map(str::trim) {
        if line.starts_with('[') {
            let name = line.strip_prefix("[remote \"");
            remote = name.and_then(|n| n.strip_suffix("\"]")).map(String::from);
        } else if let (Some(remote), Some(url)) = (&remote, line.strip_prefix("url=")) {
            out.insert(remote.clone(), url.to_string());
        }
    }
    out
}
