//! Pictures of files this app cannot show itself, made by the programs the system has for that: the thumbnailers
//! that file managers use.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};

use backups_core::{Cancel, exec};

const SIZE: &str = "1024";

/// The programs that make pictures of one type of file, as their `Exec` lines. One can be broken where the next works,
/// so all are tried.
pub struct Thumbnailers(Vec<String>);

/// The thumbnailers for files with this lower case extension; `None` without any.
pub fn for_extension(extension: &str) -> Option<Thumbnailers> {
    if extension.is_empty() {
        return None;
    }
    let shared = std::env::var_os("XDG_DATA_DIRS").unwrap_or("/usr/local/share:/usr/share".into());
    let dirs: Vec<PathBuf> = std::env::split_paths(&shared).collect();
    let types: HashSet<String> = dirs
        .iter()
        .filter_map(|dir| fs::read_to_string(dir.join("mime/globs2")).ok())
        .flat_map(|globs| types_of(&globs, extension))
        .collect();
    let mut entries: Vec<PathBuf> = dirs
        .iter()
        .filter_map(|dir| fs::read_dir(dir.join("thumbnailers")).ok())
        .flatten()
        .filter_map(|file| Some(file.ok()?.path()))
        .filter(|file| file.extension() == Some(OsStr::new("thumbnailer")))
        .collect();
    entries.sort();
    let programs: Vec<String> = entries
        .iter()
        .filter_map(|file| exec_for(&fs::read_to_string(file).ok()?, &types))
        .collect();
    (!programs.is_empty()).then_some(Thumbnailers(programs))
}

/// The types of `*.extension` in a `globs2` file, whose lines are `weight:type:pattern`.
fn types_of(globs: &str, extension: &str) -> Vec<String> {
    let pattern = format!("*.{extension}");
    let fields = |line: &str| {
        let mut fields = line.split(':').skip(1);
        let kind = fields.next()?;
        (fields.next()?.eq_ignore_ascii_case(&pattern)).then(|| kind.to_owned())
    };
    globs.lines().filter_map(fields).collect()
}

fn exec_for(entry: &str, types: &HashSet<String>) -> Option<String> {
    let value = |key: &str| {
        entry.lines().find_map(|line| {
            let (name, value) = line.split_once('=')?;
            (name.trim() == key).then(|| value.trim())
        })
    };
    let ours = value("MimeType")?.split(';').any(|t| types.contains(t));
    let there = value("TryExec").is_none_or(is_program);
    (ours && there).then(|| value("Exec").map(str::to_owned))?
}

fn is_program(name: &str) -> bool {
    let path = std::env::var_os("PATH").unwrap_or_default();
    // An absolute name replaces the folder.
    std::env::split_paths(&path).any(|dir| dir.join(name).is_file())
}

impl Thumbnailers {
    /// A PNG of the file with these contents. The copy it is made from is in a folder only this user can open, and
    /// gone afterward.
    pub fn picture(&self, contents: &[u8], extension: &str, cancel: &Cancel) -> Option<Vec<u8>> {
        // Ubuntu lets the thumbnailer for PDF files write only under names like this one.
        let dir = tempfile::Builder::new()
            .prefix("evince-thumbnailer")
            .tempdir_in("/tmp")
            .ok()?;
        let from = dir.path().join(format!("file.{extension}"));
        let to = dir.path().join("picture.png");
        fs::write(&from, contents).ok()?;
        self.0.iter().find_map(|line| {
            let words: Vec<OsString> = line
                .split_whitespace()
                .map(|word| filled(word, &from, &to))
                .collect();
            let (program, arguments) = words.split_first()?;
            if cancel.is_canceled() || !exec::thumbnail(program, arguments, dir.path(), cancel) {
                return None;
            }
            fs::read(&to).ok().filter(|png| !png.is_empty())
        })
    }
}

fn filled(word: &str, from: &Path, to: &Path) -> OsString {
    match word {
        "%i" => from.into(),
        "%u" => {
            let mut address = OsString::from("file://");
            address.push(from);
            address
        }
        "%o" => to.into(),
        "%s" => SIZE.into(),
        word => word.replace("%%", "%").into(),
    }
}
