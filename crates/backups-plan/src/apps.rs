//! The list of installed apps that each backup holds, as `installed-apps.json` in the app's data folder.

use serde::{Deserialize, Serialize};

mod gather;
mod stored;

pub use gather::*;
pub use stored::in_backup;

/// The name of the file in the app's data folder.
pub const APP_LIST: &str = "installed-apps.json";

const VERSION: u32 = 1;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppList {
    pub version: u32,
    /// When the list last changed, RFC 3339.
    #[serde(default)]
    pub taken: String,
    #[serde(default)]
    pub computer: String,
    #[serde(default)]
    pub system: String,
    #[serde(default)]
    pub apps: Vec<App>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Flatpak,
    Package,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    User,
    System,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct App {
    pub kind: Kind,
    /// The Flatpak's application ID, or the package's name.
    pub id: String,
    #[serde(default)]
    pub name: String,
    /// The Flatpak remote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<Scope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// A package without a menu entry.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tool: bool,
}

impl App {
    pub fn new(kind: Kind, id: &str, name: &str) -> App {
        App {
            kind,
            id: id.into(),
            name: name.into(),
            source: None,
            source_url: None,
            scope: None,
            summary: None,
            tool: false,
        }
    }

    /// Whether the ID is one that such a thing can have. An ID goes into a command for a terminal and into a link for
    /// the store, so no other character gets through. To apt, a name with `-` at its end is a package to remove.
    fn plain(&self) -> bool {
        let start = self.id.bytes().next();
        let others: &[u8] = match self.kind {
            Kind::Flatpak => b"._-",
            Kind::Package => b"+.-",
        };
        start.is_some_and(|b| b.is_ascii_alphanumeric())
            && !self.id.ends_with('-')
            && self
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || others.contains(&b))
    }
}

/// Reads a list, also one of a newer version: unknown fields are passed over, and so is each app that cannot be
/// understood.
pub fn read(bytes: &[u8]) -> Result<AppList, serde_json::Error> {
    #[derive(Deserialize)]
    struct Loose {
        version: u32,
        #[serde(default)]
        taken: String,
        #[serde(default)]
        computer: String,
        #[serde(default)]
        system: String,
        #[serde(default)]
        apps: Vec<serde_json::Value>,
    }
    let loose: Loose = serde_json::from_slice(bytes)?;
    let apps = loose.apps.into_iter();
    Ok(AppList {
        version: loose.version,
        taken: loose.taken,
        computer: loose.computer,
        system: loose.system,
        apps: apps
            .filter_map(|app| serde_json::from_value::<App>(app).ok())
            .filter(App::plain)
            .collect(),
    })
}

/// The apps of `list` that are not among `installed_now`, which is everything that is installed here
/// (see [`Computer::installed`]).
pub fn missing(list: &AppList, installed_now: &[App]) -> Vec<App> {
    let here: std::collections::HashSet<(Kind, &str)> = installed_now
        .iter()
        .map(|app| (app.kind, app.id.as_str()))
        .collect();
    let apps = list.apps.iter();
    apps.filter(|app| !here.contains(&(app.kind, app.id.as_str())))
        .cloned()
        .collect()
}

/// The command that installs the packages among `apps`; `None` when there are none.
pub fn install_command(apps: &[App]) -> Option<String> {
    let packages: Vec<&str> = apps
        .iter()
        .filter(|a| a.kind == Kind::Package && a.plain())
        .map(|a| a.id.as_str())
        .collect();
    (!packages.is_empty()).then(|| format!("sudo apt install {}", packages.join(" ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_from_a_backup_puts_nothing_but_names_into_the_command() {
        let list = read(
            br#"{"version":2,"new":1,"apps":[
                {"kind":"package","id":"gimp","name":"GIMP","more":true},
                {"kind":"package","id":"x; rm -rf ~","name":"X"},
                {"kind":"package","id":"--reinstall","name":"Y"},
                {"kind":"package","id":"sudo-","name":"Sudo"},
                {"kind":"later","id":"z","name":"Z"},
                {"kind":"package","id":"inkscape","name":"Inkscape"}]}"#,
        )
        .unwrap();
        let here = [App::new(Kind::Package, "inkscape", "")];
        let gone = missing(&list, &here);
        assert_eq!(install_command(&gone).unwrap(), "sudo apt install gimp");
    }
}
