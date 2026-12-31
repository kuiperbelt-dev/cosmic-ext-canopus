//! What is left out of a backup.

use std::collections::BTreeMap;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use backups_import::Rule;
use serde::{Deserialize, Serialize};

use crate::Mounts;
use crate::pattern::{except, matcher, outside_programs};

/// The common things that are left out, each with a switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Group {
    Caches,
    BrowserCaches,
    Trash,
    BuildFolders,
    /// Flatpak and container downloads.
    Downloads,
}

impl Group {
    pub const ALL: [Group; 5] = [
        Group::Caches,
        Group::BrowserCaches,
        Group::Trash,
        Group::BuildFolders,
        Group::Downloads,
    ];

    /// What it leaves out, as borg patterns of paths below `home`.
    pub fn patterns(self, home: &Path) -> Vec<Vec<u8>> {
        // Borg's paths have no leading slash.
        let home = home.as_os_str().as_bytes();
        let home = home.strip_prefix(b"/").unwrap_or(home);
        let below = |style: &str, rest: &str| {
            let mut line = format!("{style}:").into_bytes();
            line.extend_from_slice(&escape(style, home));
            line.push(b'/');
            line.extend_from_slice(rest.as_bytes());
            line
        };
        let folders = |list: &[&str]| list.iter().map(|f| below("pp", f)).collect::<Vec<_>>();
        match self {
            Group::Caches => {
                let mut out = folders(&[
                    ".cache",
                    ".npm/_cacache",
                    ".npm/_npx",
                    ".cargo/registry",
                    ".gradle/caches",
                    ".m2/repository",
                    "go/pkg/mod",
                ]);
                out.push(below("sh", ".var/app/*/cache"));
                out
            }
            Group::BrowserCaches => {
                let mut out = folders(&[".cache/mozilla"]);
                for base in [".config", ".var/app/*/config"] {
                    for browser in ["chromium", "google-chrome", "BraveSoftware/*"] {
                        for cache in [
                            "Cache",
                            "Code Cache",
                            "GPUCache",
                            "Service Worker/CacheStorage",
                            "ShaderCache",
                            "GrShaderCache",
                        ] {
                            out.push(below("sh", &format!("{base}/{browser}/**/{cache}")));
                        }
                    }
                }
                out.push(below("sh", ".mozilla/firefox/*/cache2"));
                out.push(below("sh", ".var/app/*/.mozilla/firefox/*/cache2"));
                out
            }
            Group::Trash => vec![
                below("pp", ".local/share/Trash"),
                b"sh:**/.Trash-*".to_vec(),
            ],
            // Folders tagged as caches and Python environments are left out by options of `create`.
            Group::BuildFolders => vec![
                outside_programs("node_modules", home),
                b"sh:**/__pycache__".to_vec(),
            ],
            Group::Downloads => {
                let mut out = folders(&[
                    ".local/share/flatpak/repo",
                    ".local/share/flatpak/app",
                    ".local/share/flatpak/runtime",
                    ".local/share/docker/overlay2",
                ]);
                out.push(below("sh", ".local/share/containers/storage/overlay*"));
                out
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skip {
    /// A group that is not in the map is on.
    pub groups: BTreeMap<Group, bool>,
    /// The user's own patterns.
    pub rules: Vec<Rule>,
    /// Folders inside skipped ones that are backed up all the same: git repositories.
    pub kept: Vec<PathBuf>,
    /// Folders holding a file of one of these names are left out.
    pub if_present: Vec<String>,
}

impl Skip {
    /// The groups on by themselves for a new set.
    pub fn usual() -> Skip {
        Skip::default()
    }

    pub fn on(&self, group: Group) -> bool {
        self.groups.get(&group).copied().unwrap_or(true)
    }
}

/// A path as it is meant in a pattern of the style: in `sh:` some characters stand for others.
fn escape(style: &str, path: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(path.len());
    for b in path {
        match (style, b) {
            ("sh", b'*' | b'?' | b'[') => out.extend([b'[', *b, b']']),
            _ => out.push(*b),
        }
    }
    out
}

/// The line that leaves out the folder at `path` and all below it. Borg takes a line as it is but for the space at its
/// ends, so a path with such space or a line end is written as a regular expression.
pub fn folder_rule(path: &Path) -> Vec<u8> {
    let path = path.as_os_str().as_bytes();
    let path = path.strip_prefix(b"/").unwrap_or(path);
    let plain = !path.contains(&b'\n')
        && !path.contains(&b'\r')
        && !path.last().is_some_and(u8::is_ascii_whitespace);
    if plain {
        return [b"pp:", path].concat();
    }
    let mut out = b"re:^".to_vec();
    for b in path {
        match b {
            b'\n' => out.extend_from_slice(br"\n"),
            b'\r' => out.extend_from_slice(br"\r"),
            b' ' => out.extend_from_slice(br"\x20"),
            b'\t' => out.extend_from_slice(br"\t"),
            b if b.is_ascii_punctuation() => out.extend([b'\\', *b]),
            b => out.push(*b),
        }
    }
    out.extend_from_slice(b"(/|$)");
    out
}

/// A path as borg's patterns see it: without the leading slash.
pub(crate) fn relative(path: &Path) -> &[u8] {
    let path = path.as_os_str().as_bytes();
    path.strip_prefix(b"/").unwrap_or(path)
}

/// The line that marks a folder as a cache. `--exclude-caches` leaves such a folder out.
const TAG: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";

/// Whether `folder` holds a `CACHEDIR.TAG`.
pub(crate) fn tagged(folder: &Path) -> bool {
    let mut start = [0; TAG.len()];
    std::fs::File::open(folder.join("CACHEDIR.TAG"))
        .and_then(|mut file| std::io::Read::read_exact(&mut file, &mut start))
        .is_ok()
        && start == TAG
}

/// Where a chosen folder is: borg would back up a link as a link, without what it points to. `None` when nothing is there.
pub fn real(chosen: &Path) -> Option<PathBuf> {
    // A slash at the end would hide that it is a link.
    let plain: PathBuf = chosen.components().collect();
    match plain.symlink_metadata() {
        Ok(meta) if meta.is_symlink() => plain.canonicalize().ok(),
        Ok(_) => Some(plain),
        Err(_) => None,
    }
}

/// The lines that leave out the folder `at` under each name that borg comes to it by from one of `roots`, also when one
/// of the two is reached through a link.
pub fn never_in(roots: &[PathBuf], at: &Path) -> Vec<Vec<u8>> {
    let mut out = vec![folder_rule(at)];
    if let Ok(at) = at.canonicalize() {
        let names = roots.iter().filter_map(|root| {
            let below = at.strip_prefix(root.canonicalize().ok()?).ok()?;
            Some(folder_rule(&root.join(below)))
        });
        out.extend(names);
    }
    out.dedup();
    out
}

/// What borg is given so that a backup has the chosen folders.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Taking {
    pub roots: Vec<PathBuf>,
    /// The lines for `--exclude-from`.
    pub rules: Vec<Vec<u8>>,
    /// Folders holding a file of one of these names are left out.
    pub if_present: Vec<String>,
    /// Folders tagged as caches are left out.
    pub exclude_caches: bool,
}

/// What a backup of the folders `roots`, given as `real` has them, takes. `marked` are the folders in `Sizes::marked`.
///
/// A chosen folder is always in, whatever would leave it out. That does not hold inside it any more; everything else does.
pub fn taking(
    skip: &Skip,
    home: &Path,
    roots: &[PathBuf],
    mounts: &Mounts,
    marked: &[PathBuf],
) -> Taking {
    let home = &real(home).unwrap_or_else(|| home.into());
    let mut marks = Marks::of(skip);
    let mut lines = lines(skip, home, roots, mounts);
    if roots.iter().chain(&skip.kept).any(|root| marks.on(root)) {
        // Borg's options for these leave out a chosen folder too, so the others are named one by one.
        marks = Marks::default();
        lines.extend(marked.iter().map(|m| (Of::Marked, folder_rule(m))));
    }
    // One that only borg can read may leave out anything.
    let matchers: Vec<_> = lines.iter().map(|(of, l)| (*of, matcher(l))).collect();
    // Whether borg comes to the folder by itself on its way through a chosen one. Given all the same, it would be in
    // the backup twice.
    let reached = |path: &Path, only: &dyn Fn(Of) -> bool| {
        let around = roots.iter().filter(|r| path != *r && path.starts_with(r));
        let Some(from) = around.max_by_key(|r| r.as_os_str().len()) else {
            return false;
        };
        let left_out = |folder: &Path| {
            let (folder, from) = (relative(folder), relative(from));
            matchers.iter().any(|(of, m)| {
                only(*of)
                    && m.as_ref()
                        .is_none_or(|m| m.is_match(folder) && !m.is_match(from))
            })
        };
        path.ancestors()
            .skip(1)
            .take_while(|a| a != from)
            .all(|a| !a.is_symlink() && !marks.on(a) && !left_out(a))
    };
    let mut given: Vec<PathBuf> = Vec::new();
    for root in roots {
        if !given.contains(root) && !reached(root, &|_| true) {
            given.push(root.clone());
        }
    }
    for kept in &skip.kept {
        let inside = roots.iter().any(|r| kept.starts_with(r));
        if inside && !roots.contains(kept) && kept.is_dir() && !reached(kept, &ours) {
            given.push(kept.clone());
        }
    }
    Taking {
        roots: given,
        rules: spared(lines, skip, roots),
        if_present: marks.names,
        exclude_caches: marks.caches,
    }
}

/// What in a folder says that it is left out.
#[derive(Clone, Debug, Default)]
struct Marks {
    /// A `CACHEDIR.TAG`.
    caches: bool,
    /// A file of one of these names.
    names: Vec<String>,
}

impl Marks {
    fn of(skip: &Skip) -> Marks {
        let caches = skip.on(Group::BuildFolders);
        let mut names = skip.if_present.clone();
        if caches {
            names.push(ENVIRONMENT.into());
        }
        Marks { caches, names }
    }

    fn on(&self, folder: &Path) -> bool {
        (self.caches && tagged(folder)) || self.names.iter().any(|n| folder.join(n).exists())
    }
}

/// The file that marks a folder as a Python environment.
pub(crate) const ENVIRONMENT: &str = "pyvenv.cfg";

/// Where a line comes from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Of {
    Group,
    /// The user's own.
    User,
    /// A folder that is mounted over a network.
    Far,
    /// A folder that says itself that it is left out.
    Marked,
}

/// Whether a folder of `Skip::kept` is stronger than the line.
fn ours(of: Of) -> bool {
    matches!(of, Of::Group | Of::Marked)
}

/// The user's own patterns that are on, as lines for `--exclude-from`.
pub(crate) fn user_lines(skip: &Skip) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    for rule in skip.rules.iter().filter(|r| r.enabled) {
        let text = rule.text.trim();
        // Borg's rules have no leading slash, whatever the style they begin with.
        let (style, pattern) = match text.split_once(':') {
            Some((style @ ("fm" | "sh" | "pp" | "pf"), pattern)) => (Some(style), pattern),
            _ => (None, text),
        };
        let pattern = pattern.trim_start_matches('/');
        if pattern.is_empty() || pattern.contains(['\n', '\r']) || text.starts_with('#') {
            continue;
        }
        out.push(match style {
            Some(style) => format!("{style}:{pattern}").into_bytes(),
            None => pattern.as_bytes().to_vec(),
        });
    }
    out
}

fn lines(skip: &Skip, home: &Path, roots: &[PathBuf], mounts: &Mounts) -> Vec<(Of, Vec<u8>)> {
    let on = Group::ALL.into_iter().filter(|g| skip.on(*g));
    let groups = on.flat_map(|g| g.patterns(home)).map(|l| (Of::Group, l));
    let user = user_lines(skip).into_iter().map(|l| (Of::User, l));
    let far = mounts
        .far()
        // A folder to back up that is itself on the network is what the user chose.
        .filter(|m| {
            roots
                .iter()
                .any(|r| m.point.starts_with(r) && m.point != *r)
        })
        .map(|m| (Of::Far, folder_rule(&m.point)));
    groups.chain(user).chain(far).collect()
}

/// The lines, changed so that none reaches into a chosen folder that it would leave out, nor one of ours into a folder
/// of `Skip::kept`. Borg tries every rule on every path, also on those of a folder it is given by name.
fn spared(lines: Vec<(Of, Vec<u8>)>, skip: &Skip, roots: &[PathBuf]) -> Vec<Vec<u8>> {
    lines
        .into_iter()
        .map(|(of, line)| {
            let kept = skip.kept.iter().filter(|_| ours(of));
            let covered: Vec<&[u8]> = match matcher(&line) {
                Some(m) => roots
                    .iter()
                    .chain(kept)
                    .map(|k| relative(k))
                    .filter(|k| m.is_match(k))
                    .collect(),
                None => Vec::new(),
            };
            if covered.is_empty() {
                line
            } else {
                except(&line, &covered)
            }
        })
        .collect()
}
