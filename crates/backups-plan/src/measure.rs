//! How much a backup would take, by the backup's own rules, and the git repositories inside what it leaves out.

use std::collections::{BTreeMap, HashSet};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use backups_core::Cancel;

use crate::pattern::{Matcher, matcher};
use crate::skip::{ENVIRONMENT, relative, tagged, user_lines};
use crate::{Group, Mounts, Skip, real};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Size {
    pub bytes: u64,
    pub files: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sizes {
    /// What a backup takes.
    pub included: Size,
    /// What each group that is on leaves out.
    pub per_group: BTreeMap<Group, Size>,
    /// Git repositories inside what the groups leave out, for `Skip::kept`.
    pub kept_repos: Vec<PathBuf>,
    /// Folders that something in them leaves out: a cache's tag, a Python environment, a file the user named.
    pub marked: Vec<PathBuf>,
    /// False when it was canceled: the rest is what had been counted.
    pub complete: bool,
}

/// How often `progress` is told.
const TELL: Duration = Duration::from_millis(200);

/// Walks `roots` and counts what a backup of them takes and what it leaves out. `progress` is told what has been counted
/// so far, now and then, on the caller's thread. The walk is on a thread of its own, with the lowest priority for the
/// processor and the disk.
pub fn measure(
    skip: &Skip,
    home: &Path,
    roots: &[PathBuf],
    mounts: &Mounts,
    cancel: &Cancel,
    progress: &mut dyn FnMut(&Sizes),
) -> Sizes {
    std::thread::scope(|scope| {
        let (send, told) = mpsc::channel();
        let walk = scope.spawn(move || {
            give_way();
            let roots: Vec<PathBuf> = roots.iter().filter_map(|r| real(r)).collect();
            let mut walk = Walk::new(skip, home, &roots, mounts, cancel, send);
            for root in &roots {
                walk.root(root);
            }
            walk.sizes.complete = !cancel.is_canceled();
            walk.sizes.kept_repos.sort();
            walk.sizes
        });
        for sizes in told {
            progress(&sizes);
        }
        walk.join().unwrap_or_default()
    })
}

/// Which of the chosen folders a backup of all of them takes any file of. Files of a chosen folder inside another one are
/// not that one's. Ends in each at the first file found. All as `real` has them.
pub fn with_files<'a>(
    skip: &Skip,
    home: &Path,
    roots: &'a [PathBuf],
    mounts: &Mounts,
) -> Vec<&'a PathBuf> {
    let (send, _) = mpsc::channel();
    let cancel = Cancel::new();
    let mut walk = Walk::new(skip, home, roots, mounts, &cancel, send);
    walk.first = true;
    let mut holds = |root: &PathBuf| {
        walk.sizes = Sizes::default();
        walk.linked.clear();
        walk.root(root);
        walk.sizes.included.files > 0 || skip.kept.iter().any(|k| k.starts_with(root) && k.is_dir())
    };
    roots.iter().filter(|root| holds(root)).collect()
}

/// Whether a backup of the chosen folders takes any file of the folder `inside` one of them; `None` when the rules leave
/// it out. All as `real` has them.
pub fn takes_files_of(
    skip: &Skip,
    home: &Path,
    roots: &[PathBuf],
    mounts: &Mounts,
    inside: &Path,
) -> Option<bool> {
    let root = holder(roots, inside)?;
    let (send, _) = mpsc::channel();
    let cancel = Cancel::new();
    let mut walk = Walk::new(skip, home, roots, mounts, &cancel, send);
    walk.first = true;
    let but = walk.way_to(root, inside)?;
    walk.folder(inside, To::Included, &but);
    Some(walk.sizes.included.files > 0)
}

/// The chosen folder that `inside` is in.
fn holder<'a>(roots: &'a [PathBuf], inside: &Path) -> Option<&'a PathBuf> {
    let holding = roots.iter().filter(|r| inside.starts_with(r));
    holding.max_by_key(|r| r.as_os_str().len())
}

/// Tells `found` each file and link that a backup of the chosen folders takes below the folder `inside`, with its
/// size. All as `real` has them. The calling thread gets the lowest priority and keeps it.
pub fn files_below(
    skip: &Skip,
    home: &Path,
    roots: &[PathBuf],
    mounts: &Mounts,
    inside: &Path,
    cancel: &Cancel,
    found: &mut dyn FnMut(&Path, u64),
) {
    give_way();
    let roots: Vec<PathBuf> = roots.iter().filter_map(|r| real(r)).collect();
    let roots = &roots[..];
    let Some(inside) = real(inside) else {
        return;
    };
    let inside = &inside;
    let (send, _) = mpsc::channel();
    let mut walk = Walk::new(skip, home, roots, mounts, cancel, send);
    walk.found = Some(found);
    match holder(roots, inside) {
        Some(root) => {
            if let Some(but) = walk.way_to(root, inside) {
                walk.folder(inside, To::Included, &but);
            }
        }
        None => {
            for root in roots.iter().filter(|r| r.starts_with(inside)) {
                walk.root(root);
            }
        }
    }
}

/// The calling thread gets the lowest priority. It stays so, which is why the walk has a thread of its own.
fn give_way() {
    const WHO_PROCESS: libc::c_int = 1;
    const IDLE: libc::c_long = 3 << 13;
    // SAFETY: plain calls on numbers; on Linux both change the calling thread only.
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, 0, 19);
        libc::syscall(libc::SYS_ioprio_set, WHO_PROCESS, 0, IDLE);
    }
}

/// Where what is found is counted.
#[derive(Clone, Copy, PartialEq)]
enum To {
    Included,
    Left(Group),
    /// Left out by the user's own rules, or not there for the backup at all.
    Nowhere,
}

/// Told a file of the backup and its size.
type Found<'a> = &'a mut dyn FnMut(&Path, u64);

struct Walk<'a> {
    /// The user's rules, then those of the groups that are on, and where they put what they match.
    rules: Vec<(To, Matcher)>,
    roots: &'a [PathBuf],
    /// Ends at the first file of the backup.
    first: bool,
    if_present: &'a [String],
    caches: bool,
    far: Vec<&'a Path>,
    cancel: &'a Cancel,
    send: mpsc::Sender<Sizes>,
    told: Instant,
    /// Files with more than one name that were counted.
    linked: HashSet<(u64, u64)>,
    sizes: Sizes,
    /// Told the files of the backup one by one.
    found: Option<Found<'a>>,
}

impl<'a> Walk<'a> {
    fn new(
        skip: &'a Skip,
        home: &Path,
        roots: &'a [PathBuf],
        mounts: &'a Mounts,
        cancel: &'a Cancel,
        send: mpsc::Sender<Sizes>,
    ) -> Walk<'a> {
        let home = &real(home).unwrap_or_else(|| home.into());
        let on = Group::ALL.into_iter().filter(|g| skip.on(*g));
        let groups = on.flat_map(|g| g.patterns(home).into_iter().map(move |l| (To::Left(g), l)));
        let user = user_lines(skip).into_iter().map(|l| (To::Nowhere, l));
        Walk {
            rules: user
                .chain(groups)
                .filter_map(|(to, line)| Some((to, matcher(&line)?)))
                .collect(),
            roots,
            first: false,
            if_present: &skip.if_present,
            caches: skip.on(Group::BuildFolders),
            far: mounts.far().map(|m| m.point.as_path()).collect(),
            cancel,
            send,
            told: Instant::now(),
            linked: HashSet::new(),
            sizes: Sizes::default(),
            found: None,
        }
    }

    /// Which rules do not hold on the way from the chosen folder `root` to `inside` it; `None` when the rules leave
    /// `inside` out.
    fn way_to(&mut self, root: &Path, inside: &Path) -> Option<HashSet<usize>> {
        let but = self.matching(root).map(|(i, _)| i).collect();
        let mut way: Vec<&Path> = inside.ancestors().take_while(|a| *a != root).collect();
        way.reverse();
        for folder in way {
            let to = self.goes(folder, To::Included, &but);
            if self.marked(folder, to) != To::Included {
                return None;
            }
        }
        Some(but)
    }

    /// A chosen folder: what would leave it out does not hold in it.
    fn root(&mut self, root: &Path) {
        let but = self.matching(root).map(|(i, _)| i).collect();
        let Ok(meta) = std::fs::symlink_metadata(root) else {
            return;
        };
        if meta.is_dir() {
            self.folder(root, To::Included, &but);
        } else if meta.is_file() {
            self.count(To::Included, meta.len());
        }
    }

    fn over(&self) -> bool {
        self.cancel.is_canceled() || (self.first && self.sizes.included.files > 0)
    }

    fn matching(&self, path: &Path) -> impl Iterator<Item = (usize, To)> {
        let relative = relative(path);
        self.rules
            .iter()
            .enumerate()
            .filter(move |(_, (_, r))| r.is_match(relative))
            .map(|(i, (to, _))| (i, *to))
    }

    /// Where the path goes by the rules, when the folder it is in goes to `above`. `but` are the rules that do not hold
    /// here.
    fn goes(&self, path: &Path, above: To, but: &HashSet<usize>) -> To {
        if above == To::Nowhere {
            return above;
        }
        let first = self.matching(path).find(|(i, _)| !but.contains(i));
        match (above, first) {
            (_, Some((_, To::Nowhere))) => To::Nowhere,
            (To::Included, Some((_, to))) => to,
            _ => above,
        }
    }

    fn visit(&mut self, path: &Path, above: To, but: &HashSet<usize>) {
        // A network folder is looked at before anything of it is asked for: a dead one does not answer. A chosen folder
        // is counted on its own.
        if self.over() || self.far.contains(&path) || self.roots.iter().any(|r| r == path) {
            return;
        }
        let to = self.goes(path, above, but);
        if self.first && to != To::Included {
            return;
        }
        let Ok(meta) = std::fs::symlink_metadata(path) else {
            return;
        };
        if meta.is_dir() {
            let to = self.marked(path, to);
            self.folder(path, to, but);
            return;
        }
        if to == To::Included
            && (meta.is_file() || meta.is_symlink())
            && let Some(found) = &mut self.found
        {
            found(path, meta.len());
        }
        if meta.is_file() && (meta.nlink() < 2 || self.linked.insert((meta.dev(), meta.ino()))) {
            self.count(to, meta.len());
        }
    }

    /// Where a folder goes by what is in it, when the rules put it to `to`.
    fn marked(&mut self, path: &Path, to: To) -> To {
        let to = match to {
            To::Included if self.if_present.iter().any(|n| path.join(n).exists()) => To::Nowhere,
            To::Included if self.caches && (tagged(path) || path.join(ENVIRONMENT).exists()) => {
                To::Left(Group::BuildFolders)
            }
            _ => return to,
        };
        self.sizes.marked.push(path.to_path_buf());
        to
    }

    fn folder(&mut self, path: &Path, to: To, but: &HashSet<usize>) {
        if self.first && to != To::Included {
            return;
        }
        let Ok(entries) = std::fs::read_dir(path) else {
            return;
        };
        // A git repository in what a group leaves out is backed up all the same. What is in the trash was thrown away.
        // Borg cannot be given a folder whose name is not UTF-8.
        if matches!(to, To::Left(group) if group != Group::Trash)
            && path.to_str().is_some()
            && path.join(".git").exists()
        {
            self.sizes.kept_repos.push(path.to_path_buf());
            let mut but = but.clone();
            let groups = self.matching(path).filter(|(_, to)| *to != To::Nowhere);
            but.extend(groups.map(|(i, _)| i));
            // Its own marks count, not the ones above it.
            for entry in entries.flatten() {
                self.visit(&entry.path(), To::Included, &but);
            }
            return;
        }
        for entry in entries {
            if self.over() {
                return;
            }
            if let Ok(entry) = entry {
                self.visit(&entry.path(), to, but);
            }
        }
    }

    fn count(&mut self, to: To, bytes: u64) {
        let size = match to {
            To::Included => &mut self.sizes.included,
            To::Left(group) => self.sizes.per_group.entry(group).or_default(),
            To::Nowhere => return,
        };
        size.bytes += bytes;
        size.files += 1;
        if self.told.elapsed() >= TELL {
            self.told = Instant::now();
            let _ = self.send.send(self.sizes.clone());
        }
    }
}
