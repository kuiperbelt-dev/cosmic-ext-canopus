//! What is where: backups as folders, and what each number of the file system stands for.

use std::collections::HashMap;
use std::ffi::{CString, OsStr, OsString};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use backups_core::{
    AppDirs, Archive, ArchiveId, ArchiveState, Attributes, BackupPath, Entry, Error, Index, Kind,
    Location, Result, SeriesId, Time,
};
use fuser::{FileAttr, FileType, INodeNo};

use crate::names::Names;

/// A folder that no listing shows. In it, the id of a backup is a link to the backup's folder.
pub const BY_ID: &str = ".by-id";

/// How long a list of backups is used before it is read again.
const FRESH: Duration = Duration::from_secs(2);

/// The folder of a backup that is shown first: below the folders that are only the way to what was chosen.
pub fn start(index: &Index, backup: ArchiveId) -> Result<BackupPath> {
    let mut folder = BackupPath::root();
    loop {
        match &index.list(backup, &folder)?[..] {
            // A folder that is only the way has no time.
            [only] if only.kind == Kind::Folder && only.mtime.is_none() => {
                folder = only.path.clone();
            }
            _ => return Ok(folder),
        }
    }
}

/// Where `folder` of a backup is when the backups are shown at `point`. A folder above the first one shown is that one.
pub fn folder_at(
    point: &Path,
    index: &Index,
    backup: ArchiveId,
    folder: &BackupPath,
) -> Result<PathBuf> {
    // By its name, not by its number.
    let mut path = point.join(BY_ID).join(backup.to_string()).canonicalize()?;
    let start = start(index, backup)?;
    if folder.is_in(&start) {
        let below = folder.parts().skip(start.parts().count());
        path.extend(below.map(OsStr::from_bytes));
    }
    Ok(path)
}

/// What a number stands for.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum What {
    Top,
    ById,
    Link(ArchiveId),
    Series(SeriesId),
    /// Something in a backup.
    Item(ArchiveId, BackupPath),
}

struct Node {
    what: What,
    /// How many times the kernel was told of it and did not forget.
    known: u64,
}

/// The backups of one series, newest first.
struct Backups {
    read: Instant,
    list: Vec<Archive>,
}

pub struct Tree {
    dirs: AppDirs,
    location: Location,
    /// Connections to the index that nobody uses now.
    idle: Mutex<Vec<Index>>,
    /// The series with the names of their folders. A single one has none: its backups are at the top.
    series: Vec<(SeriesId, String)>,
    /// The host and label of each. A series that is made after another was deleted may get its number.
    made_of: HashMap<SeriesId, (String, String)>,
    backups: Mutex<HashMap<SeriesId, Backups>>,
    names: Mutex<Names>,
    starts: Mutex<HashMap<ArchiveId, BackupPath>>,
    nodes: Mutex<HashMap<u64, Node>>,
    users: Mutex<HashMap<(bool, String), Option<u32>>>,
    me: (u32, u32),
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Something in a folder.
pub struct Child {
    pub name: OsString,
    pub what: What,
    pub attr: FileAttr,
}

impl Tree {
    /// With `label`, only the series of that name.
    pub fn new(dirs: AppDirs, location: Location, label: Option<&str>) -> Result<Tree> {
        let index = Index::open(&dirs, &location)?;
        let mut series: Vec<(SeriesId, String)> = Vec::new();
        let mut made_of = HashMap::new();
        for s in index.series()? {
            if label.is_some_and(|l| l != s.label) {
                continue;
            }
            // A label may hold anything that an archive's name may.
            let plain = s.label.replace('/', "-");
            let mut name = if plain.is_empty() || plain.starts_with('.') {
                format!("{} {plain}", s.host.replace('/', "-"))
            } else {
                plain
            };
            if series.iter().any(|(_, n)| *n == name) {
                name = format!("{name} ({})", s.host.replace('/', "-"));
            }
            while series.iter().any(|(_, n)| *n == name) {
                name.push('+');
            }
            made_of.insert(s.id, (s.host, s.label));
            series.push((s.id, name));
        }
        if series.is_empty() {
            return Err(Error::NoIndex);
        }
        // SAFETY: plain calls.
        let me = unsafe { (libc::getuid(), libc::getgid()) };
        Ok(Tree {
            dirs,
            location,
            idle: Mutex::new(vec![index]),
            series,
            made_of,
            backups: Mutex::default(),
            names: Mutex::default(),
            starts: Mutex::default(),
            nodes: Mutex::default(),
            users: Mutex::default(),
            me,
        })
    }

    /// Asks the index. Each thread has a connection for itself meanwhile.
    pub fn ask<T>(&self, work: impl FnOnce(&Index) -> Result<T>) -> Result<T> {
        let idle = lock(&self.idle).pop();
        let index = match idle {
            Some(index) => index,
            None => Index::open(&self.dirs, &self.location)?,
        };
        let out = work(&index);
        lock(&self.idle).push(index);
        out
    }

    fn one_series(&self) -> Option<SeriesId> {
        match &self.series[..] {
            [(id, _)] => Some(*id),
            _ => None,
        }
    }

    /// The backups of a series that can be browsed, newest first.
    fn backups(&self, series: SeriesId) -> Result<Vec<Archive>> {
        if let Some(b) = lock(&self.backups).get(&series)
            && b.read.elapsed() < FRESH
        {
            return Ok(b.list.clone());
        }
        // An index that was deleted and made again is another file.
        lock(&self.idle).clear();
        let (mut list, same) = self.ask(|i| {
            let now = i.series()?.into_iter().find(|s| s.id == series);
            let made_of = self.made_of.get(&series);
            let same = now.is_some_and(|s| made_of == Some(&(s.host, s.label)));
            Ok((i.archives(series)?, same))
        })?;
        if !same {
            list.clear();
        }
        list.retain(|a| a.state == ArchiveState::Ready);
        lock(&self.names).give(list.iter().rev().map(|a| (a.id, a.time)), &chrono::Local);
        let read = Instant::now();
        let kept = list.clone();
        lock(&self.backups).insert(series, Backups { read, list });
        Ok(kept)
    }

    fn name(&self, backup: ArchiveId) -> String {
        let names = lock(&self.names);
        names.of(backup).unwrap_or_default().to_string()
    }

    /// The backup with its series.
    fn backup(&self, id: ArchiveId) -> Result<(SeriesId, Archive)> {
        for (series, _) in &self.series {
            if let Some(a) = self.backups(*series)?.into_iter().find(|a| a.id == id) {
                return Ok((*series, a));
            }
        }
        Err(Error::NoSuchArchive(id))
    }

    fn start(&self, backup: ArchiveId) -> Result<BackupPath> {
        if let Some(path) = lock(&self.starts).get(&backup) {
            return Ok(path.clone());
        }
        let path = self.ask(|i| start(i, backup))?;
        lock(&self.starts).insert(backup, path.clone());
        Ok(path)
    }

    // Numbers

    fn number(&self, what: &What, shared: Option<i64>) -> u64 {
        if *what == What::Top {
            return INodeNo::ROOT.0;
        }
        let mut hasher = DefaultHasher::new();
        match (what, shared) {
            // All names of one file have its number.
            (What::Item(backup, _), Some(shared)) => (backup, shared).hash(&mut hasher),
            _ => what.hash(&mut hasher),
        }
        hasher.finish().max(2)
    }

    /// The kernel is told of `what` under the number `ino` now.
    pub fn told(&self, ino: INodeNo, what: What) {
        let mut nodes = lock(&self.nodes);
        nodes.entry(ino.0).or_insert(Node { what, known: 0 }).known += 1;
    }

    pub fn forget(&self, ino: INodeNo, times: u64) {
        let mut nodes = lock(&self.nodes);
        if let Some(node) = nodes.get_mut(&ino.0) {
            node.known = node.known.saturating_sub(times);
            if node.known == 0 {
                nodes.remove(&ino.0);
            }
        }
    }

    pub fn what(&self, ino: INodeNo) -> Result<What> {
        if ino == INodeNo::ROOT {
            return Ok(What::Top);
        }
        let nodes = lock(&self.nodes);
        let node = nodes.get(&ino.0).ok_or(Error::NoSuchPath)?;
        Ok(node.what.clone())
    }

    // Attributes

    /// The user or group of this name here, as `borg extract` picks it; else the number from the backup.
    fn owner(&self, group: bool, name: &str, number: u32) -> u32 {
        if name.is_empty() {
            return number;
        }
        let key = (group, name.to_string());
        if let Some(known) = lock(&self.users).get(&key) {
            return known.unwrap_or(number);
        }
        let found = CString::new(name).ok().and_then(|n| look_up(group, &n));
        lock(&self.users).insert(key, found);
        found.unwrap_or(number)
    }

    fn plain(&self, what: &What, kind: FileType, time: Time) -> FileAttr {
        let time = time.to_system_time();
        FileAttr {
            ino: INodeNo(self.number(what, None)),
            size: 0,
            blocks: 0,
            atime: time,
            mtime: time,
            ctime: time,
            crtime: time,
            kind,
            perm: if kind == FileType::Symlink {
                0o777
            } else {
                0o555
            },
            nlink: 1,
            uid: self.me.0,
            gid: self.me.1,
            rdev: 0,
            blksize: 4096,
            flags: 0,
        }
    }

    fn item(&self, backup: &Archive, entry: &Entry, shared: Option<i64>) -> FileAttr {
        let what = What::Item(backup.id, entry.path.clone());
        let Some(time) = entry.mtime else {
            return self.plain(&what, FileType::Directory, backup.time);
        };
        let kind = match entry.mode & libc::S_IFMT {
            libc::S_IFDIR => FileType::Directory,
            libc::S_IFLNK => FileType::Symlink,
            libc::S_IFIFO => FileType::NamedPipe,
            libc::S_IFSOCK => FileType::Socket,
            libc::S_IFCHR => FileType::CharDevice,
            libc::S_IFBLK => FileType::BlockDevice,
            _ => FileType::RegularFile,
        };
        // As in a restore: a copy must not run as somebody else.
        let kept = if entry.kind == Kind::Folder {
            0o7777
        } else {
            0o1777
        };
        let size = match (&entry.target, entry.kind) {
            (Some(target), _) => target.0.len() as u64,
            // The size of a folder is that of all it holds, which nobody expects here.
            (None, Kind::Folder) => 0,
            (None, _) => entry.size,
        };
        FileAttr {
            ino: INodeNo(self.number(&what, shared)),
            size,
            blocks: size.div_ceil(512),
            perm: (entry.mode & kept) as u16,
            // How many names there are is not known without looking for them.
            nlink: if entry.hard_link { 2 } else { 1 },
            uid: self.owner(false, &entry.user, entry.uid),
            gid: self.owner(true, &entry.group, entry.gid),
            ..self.plain(&what, kind, time)
        }
    }

    /// The folder of a backup itself has the time of the backup.
    fn top_of(&self, backup: &Archive) -> Result<(What, FileAttr)> {
        let what = What::Item(backup.id, self.start(backup.id)?);
        let attr = self.plain(&what, FileType::Directory, backup.time);
        Ok((what, attr))
    }

    fn newest(&self, series: Option<SeriesId>) -> Result<Time> {
        let mut newest = Time(0);
        for (id, _) in &self.series {
            if series.is_none_or(|s| s == *id) {
                let first = self.backups(*id)?.first().map(|a| a.time);
                newest = newest.max(first.unwrap_or_default());
            }
        }
        Ok(newest)
    }

    pub fn attr(&self, what: &What) -> Result<FileAttr> {
        Ok(match what {
            What::Top => self.plain(what, FileType::Directory, self.newest(None)?),
            What::ById => self.plain(what, FileType::Directory, self.newest(None)?),
            What::Series(id) => self.plain(what, FileType::Directory, self.newest(Some(*id))?),
            What::Link(id) => {
                let time = self.backup(*id)?.1.time;
                let size = self.target(what)?.len() as u64;
                FileAttr {
                    size,
                    ..self.plain(what, FileType::Symlink, time)
                }
            }
            What::Item(id, path) => {
                let backup = self.backup(*id)?.1;
                if *path == self.start(*id)? {
                    return Ok(self.top_of(&backup)?.1);
                }
                self.ask(|i| {
                    let entry = i.entry(*id, path)?;
                    let shared = match entry.hard_link {
                        true => i.shared_name(*id, path)?,
                        false => None,
                    };
                    Ok(self.item(&backup, &entry, shared))
                })?
            }
        })
    }

    pub fn child(&self, folder: &What, name: &OsStr) -> Result<(What, FileAttr)> {
        let bytes = name.as_bytes();
        match folder {
            What::Top if bytes == BY_ID.as_bytes() => Ok((What::ById, self.attr(&What::ById)?)),
            What::Top if self.one_series().is_none() => {
                let series = self.series.iter().find(|(_, n)| n.as_bytes() == bytes);
                let what = What::Series(series.ok_or(Error::NoSuchPath)?.0);
                let attr = self.attr(&what)?;
                Ok((what, attr))
            }
            What::Top | What::Series(_) => {
                let series = match folder {
                    What::Series(id) => *id,
                    _ => self.series[0].0,
                };
                let list = self.backups(series)?;
                let backup = list
                    .iter()
                    .find(|a| self.name(a.id).as_bytes() == bytes)
                    .ok_or(Error::NoSuchPath)?;
                self.top_of(backup)
            }
            What::ById => {
                let id = std::str::from_utf8(bytes).ok().and_then(|t| t.parse().ok());
                let what = What::Link(id.ok_or(Error::NoSuchPath)?);
                let attr = self.attr(&what)?;
                Ok((what, attr))
            }
            What::Item(id, path) => {
                let what = What::Item(*id, path.join(bytes));
                let attr = self.attr(&what)?;
                Ok((what, attr))
            }
            What::Link(_) => Err(Error::NoSuchPath),
        }
    }

    pub fn children(&self, folder: &What) -> Result<Vec<Child>> {
        let backups = |series| -> Result<Vec<Child>> {
            let list = self.backups(series)?;
            list.iter()
                .map(|a| {
                    let (what, attr) = self.top_of(a)?;
                    let name = self.name(a.id).into();
                    Ok(Child { name, what, attr })
                })
                .collect()
        };
        match folder {
            What::Top => match self.one_series() {
                Some(series) => backups(series),
                None => self
                    .series
                    .iter()
                    .map(|(id, name)| {
                        let what = What::Series(*id);
                        let attr = self.attr(&what)?;
                        let name = name.into();
                        Ok(Child { name, what, attr })
                    })
                    .collect(),
            },
            What::Series(series) => backups(*series),
            What::Item(id, path) => {
                let backup = self.backup(*id)?.1;
                self.ask(|i| {
                    let list = i.list(*id, path)?;
                    let shared = match list.iter().any(|e| e.hard_link) {
                        true => i.shared_names(*id, path)?,
                        false => HashMap::new(),
                    };
                    Ok(list
                        .into_iter()
                        .map(|e| Child {
                            name: OsString::from_vec(e.name().to_vec()),
                            attr: self.item(&backup, &e, shared.get(e.name()).copied()),
                            what: What::Item(*id, e.path),
                        })
                        .collect())
                })
            }
            What::ById => Ok(Vec::new()),
            What::Link(_) => Err(Error::NoSuchPath),
        }
    }

    /// The attributes as the file system gives them out: names and values.
    pub fn named(&self, found: Attributes) -> Vec<(Vec<u8>, Vec<u8>)> {
        let mut all = found.user;
        for (name, text) in [
            (&b"system.posix_acl_access"[..], found.access),
            (b"system.posix_acl_default", found.default),
        ] {
            if let Some(list) = access_list(&text, |group, name, id| self.owner(group, name, id)) {
                all.push((name.to_vec(), list));
            }
        }
        all
    }

    /// What a link points to.
    pub fn target(&self, what: &What) -> Result<Vec<u8>> {
        match what {
            What::Link(id) => {
                let series = self.backup(*id)?.0;
                let mut path = String::from("../");
                if self.one_series().is_none()
                    && let Some((_, name)) = self.series.iter().find(|s| s.0 == series)
                {
                    path.push_str(name);
                    path.push('/');
                }
                path.push_str(&self.name(*id));
                Ok(path.into_bytes())
            }
            What::Item(id, path) => {
                let entry = self.ask(|i| i.entry(*id, path))?;
                Ok(entry.target.ok_or(Error::NoSuchPath)?.0)
            }
            _ => Err(Error::NoSuchPath),
        }
    }
}

/// Borg's text of an access list, a line per entry such as `user:ada:rw-:1000`, in the form the kernel has for it.
/// `id` gives the number here of a named user (`false`) or group (`true`). `None` without a list.
fn access_list(text: &[u8], id: impl Fn(bool, &str, u32) -> u32) -> Option<Vec<u8>> {
    let mut list = 2u32.to_le_bytes().to_vec();
    let text = std::str::from_utf8(text).ok()?;
    for line in text.lines().filter(|l| !l.is_empty()) {
        let mut fields = line.split(':');
        let (kind, name, allowed) = (fields.next()?, fields.next()?, fields.next()?);
        let number = fields.next().and_then(|n| n.parse().ok());
        let tag: u16 = match (kind, name.is_empty() && number.is_none()) {
            ("user", true) => 0x01,
            ("user", false) => 0x02,
            ("group", true) => 0x04,
            ("group", false) => 0x08,
            ("mask", _) => 0x10,
            ("other", _) => 0x20,
            _ => return None,
        };
        let named = match tag {
            0x02 | 0x08 => {
                // A name that no user has here keeps the number it had.
                let had = number.or_else(|| name.parse().ok()).unwrap_or(u32::MAX);
                id(tag == 0x08, name, had)
            }
            _ => u32::MAX,
        };
        let bits = allowed.bytes().zip([4u16, 2, 1]);
        let allowed: u16 = bits.filter(|(c, _)| *c != b'-').map(|(_, b)| b).sum();
        list.extend(tag.to_le_bytes());
        list.extend(allowed.to_le_bytes());
        list.extend(named.to_le_bytes());
    }
    (list.len() > 4).then_some(list)
}

/// The number of a user or group of this computer.
fn look_up(group: bool, name: &CString) -> Option<u32> {
    let mut buf = vec![0 as libc::c_char; 1 << 16];
    // SAFETY: the structures are filled by the calls only, and read only when a call says that it found something; the
    // buffer has the length that is given.
    unsafe {
        if group {
            let mut entry: libc::group = std::mem::zeroed();
            let mut found = std::ptr::null_mut();
            libc::getgrnam_r(
                name.as_ptr(),
                &mut entry,
                buf.as_mut_ptr(),
                buf.len(),
                &mut found,
            );
            (!found.is_null()).then_some(entry.gr_gid)
        } else {
            let mut entry: libc::passwd = std::mem::zeroed();
            let mut found = std::ptr::null_mut();
            libc::getpwnam_r(
                name.as_ptr(),
                &mut entry,
                buf.as_mut_ptr(),
                buf.len(),
                &mut found,
            );
            (!found.is_null()).then_some(entry.pw_uid)
        }
    }
}
