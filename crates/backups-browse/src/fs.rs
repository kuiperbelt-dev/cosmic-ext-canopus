//! The answers to the kernel.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use backups_core::{ArchiveId, BackupPath, Cancel, Error, Result};
use fuser::{
    AccessFlags, Errno, FileHandle, FileType, Filesystem, FopenFlags, Generation, INodeNo,
    InitFlags, KernelConfig, LockOwner, OpenFlags, ReplyAttr, ReplyData, ReplyDirectory,
    ReplyDirectoryPlus, ReplyEmpty, ReplyEntry, ReplyOpen, ReplyXattr, Request, RequestId,
};

use crate::reading::{OpenFile, Reading};
use crate::tree::{Child, Tree, What};

/// What is in a backup never changes.
const FOREVER: Duration = Duration::from_secs(3600);
/// Backups come and go.
const SHORT: Duration = Duration::from_secs(2);
/// Threads that read from the repository, so that listings go on while they wait.
const READERS: usize = 8;
/// How far the kernel asks ahead of a program that goes through a file.
const READAHEAD: u32 = 1 << 20;
/// A signal ends a read only when it takes this long: a program that gets one for another reason goes on.
const HEEDS_SIGNALS: Duration = Duration::from_secs(2);

/// What the file system shares with the one that decides when it ends.
pub struct Shared {
    start: Instant,
    /// Milliseconds from `start` to the last request.
    last: AtomicU64,
    handles: Mutex<Handles>,
}

#[derive(Default)]
struct Handles {
    next: u64,
    files: HashMap<u64, Arc<OpenFile>>,
    folders: HashMap<u64, Arc<Vec<Child>>>,
}

impl Shared {
    pub fn new() -> Arc<Shared> {
        Arc::new(Shared {
            start: Instant::now(),
            last: AtomicU64::new(0),
            handles: Mutex::default(),
        })
    }

    fn touch(&self) {
        let now = self.start.elapsed().as_millis() as u64;
        self.last.store(now, Ordering::Relaxed);
    }

    /// How long nobody asked for anything. Zero while something is open.
    pub fn idle(&self) -> Duration {
        let handles = self.handles();
        if !handles.files.is_empty() || !handles.folders.is_empty() {
            return Duration::ZERO;
        }
        let last = Duration::from_millis(self.last.load(Ordering::Relaxed));
        self.start.elapsed().saturating_sub(last)
    }

    /// Whether anything was asked for after `then`.
    pub fn used_since(&self, then: Instant) -> bool {
        let last = Duration::from_millis(self.last.load(Ordering::Relaxed));
        self.start + last > then
    }

    fn add_file(&self, file: Arc<OpenFile>) -> FileHandle {
        let mut handles = self.handles();
        handles.next += 1;
        let fh = handles.next;
        handles.files.insert(fh, file);
        FileHandle(fh)
    }

    fn handles(&self) -> std::sync::MutexGuard<'_, Handles> {
        self.handles.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Reads that are under way.
type Pending = Mutex<HashMap<RequestId, (Instant, Cancel)>>;

/// Contents never change, so what the kernel has of a file stays good.
const KEEP: FopenFlags = FopenFlags::FOPEN_KEEP_CACHE;

/// Before the answer to a request: its number may be used again right after that.
fn done(pending: &Pending, id: RequestId) {
    let mut pending = pending.lock().unwrap_or_else(|e| e.into_inner());
    pending.remove(&id);
}

enum Job {
    /// Open the repository, then a file.
    Open(RequestId, Cancel, Arc<OpenFile>, ReplyOpen),
    Read(Read),
    /// Fetch what comes next in a file.
    Fill(Arc<OpenFile>),
    Attributes(Wanted),
}

/// Extended attributes: the value of one, or without a name the list of them.
struct Wanted {
    id: RequestId,
    backup: ArchiveId,
    path: BackupPath,
    name: Option<Vec<u8>>,
    size: u32,
    cancel: Cancel,
    reply: ReplyXattr,
}

impl Wanted {
    fn answer(reply: ReplyXattr, size: u32, data: &[u8]) {
        match size {
            0 => reply.size(data.len() as u32),
            _ if data.len() > size as usize => reply.error(Errno::ERANGE),
            _ => reply.data(data),
        }
    }
}

struct Read {
    id: RequestId,
    file: Arc<OpenFile>,
    offset: u64,
    size: u32,
    cancel: Cancel,
    reply: ReplyData,
}

pub struct Fs {
    tree: Arc<Tree>,
    reading: Arc<Reading>,
    shared: Arc<Shared>,
    pending: Arc<Pending>,
    jobs: mpsc::Sender<Job>,
}

fn errno(e: &Error) -> Errno {
    match e {
        Error::NoSuchPath | Error::NoSuchArchive(_) | Error::NoIndex => Errno::ENOENT,
        Error::NotAFile => Errno::EINVAL,
        Error::Busy => Errno::EBUSY,
        Error::Canceled => Errno::EINTR,
        Error::NotThere => Errno::ENODEV,
        Error::PassphraseNeeded
        | Error::PassphraseWrong
        | Error::PassphraseUnavailable { .. }
        | Error::KeyMissing => Errno::EACCES,
        Error::ServerAway { .. } | Error::ServerRefused { .. } => Errno::EHOSTUNREACH,
        Error::Io(e) if e.kind() == std::io::ErrorKind::FileTooLarge => Errno::EFBIG,
        _ => Errno::EIO,
    }
}

/// Notes what is no plain answer about a name.
fn failed(e: &Error) -> Errno {
    if !matches!(e, Error::NoSuchPath | Error::Canceled) {
        // Once: a reader may ask for thousands of files.
        static TOLD: std::sync::Once = std::sync::Once::new();
        TOLD.call_once(|| {
            cosmic_ext_log::error!(
                "read-failed",
                "A file of a past backup could not be read: {}",
                e.code()
            )
        });
        cosmic_ext_log::debug!("read-failed", "Not read: {}", e.code());
    }
    errno(e)
}

/// How long the kernel may keep what it knows of something, and of the names in it.
fn lasts(what: &What) -> Duration {
    match what {
        What::Item(..) => FOREVER,
        _ => SHORT,
    }
}

impl Fs {
    pub fn new(tree: Tree, reading: Reading, shared: Arc<Shared>) -> std::io::Result<Fs> {
        let (jobs, todo) = mpsc::channel::<Job>();
        let todo = Arc::new(Mutex::new(todo));
        let fs = Fs {
            tree: Arc::new(tree),
            reading: Arc::new(reading),
            shared,
            pending: Arc::default(),
            jobs,
        };
        for _ in 0..READERS {
            let (tree, reading) = (fs.tree.clone(), fs.reading.clone());
            let (pending, todo) = (fs.pending.clone(), todo.clone());
            let shared = fs.shared.clone();
            std::thread::Builder::new()
                .name("reader".into())
                .spawn(move || {
                    loop {
                        let job = todo.lock().unwrap_or_else(|e| e.into_inner()).recv();
                        let Ok(job) = job else { return };
                        let job = match job {
                            Job::Read(job) => job,
                            Job::Fill(file) => {
                                reading.fill(&file);
                                continue;
                            }
                            Job::Attributes(w) => {
                                let found = reading.attributes(&tree, w.backup, &w.path, &w.cancel);
                                done(&pending, w.id);
                                match (found, &w.name) {
                                    (Ok(all), None) => {
                                        let names = all
                                            .iter()
                                            .flat_map(|(n, _)| n.iter().copied().chain([0]));
                                        let names: Vec<u8> = names.collect();
                                        Wanted::answer(w.reply, w.size, &names);
                                    }
                                    (Ok(all), Some(name)) => {
                                        match all.iter().find(|(n, _)| n == name) {
                                            Some((_, value)) => {
                                                Wanted::answer(w.reply, w.size, value);
                                            }
                                            None => w.reply.error(Errno::NO_XATTR),
                                        }
                                    }
                                    (Err(e), _) => w.reply.error(failed(&e)),
                                }
                                continue;
                            }
                            Job::Open(id, cancel, file, reply) => {
                                let opened =
                                    reading.open(&cancel).and_then(|()| reading.admit(&file));
                                done(&pending, id);
                                match opened {
                                    Ok(()) => reply.opened(shared.add_file(file), KEEP),
                                    Err(e) => {
                                        reading.failed(&e);
                                        reply.error(failed(&e));
                                    }
                                }
                                continue;
                            }
                        };
                        let part =
                            reading.read(&tree, &job.file, job.offset, job.size, &job.cancel);
                        done(&pending, job.id);
                        match part {
                            Ok(part) => job.reply.data_vectored(&part.slices()),
                            Err(e) => {
                                // Said first: when the disk is gone this process soon ends.
                                reading.failed(&e);
                                job.reply.error(failed(&e));
                            }
                        }
                        if reading.should_fill(&job.file) {
                            reading.fill(&job.file);
                        }
                    }
                })?;
        }
        Ok(fs)
    }

    /// Extended attributes come from the repository, so a reader answers. A link has none of the kinds shown.
    fn wanted(
        &self,
        req: &Request,
        ino: INodeNo,
        name: Option<Vec<u8>>,
        size: u32,
        reply: ReplyXattr,
    ) {
        self.shared.touch();
        match self.tree.what(ino) {
            Ok(What::Item(backup, path)) => {
                let (id, cancel) = self.start(req);
                let _ = self.jobs.send(Job::Attributes(Wanted {
                    id,
                    backup,
                    path,
                    name,
                    size,
                    cancel,
                    reply,
                }));
            }
            Ok(_) if name.is_none() => Wanted::answer(reply, size, b""),
            Ok(_) => reply.error(Errno::NO_XATTR),
            Err(e) => reply.error(failed(&e)),
        }
    }

    pub fn reading(&self) -> Arc<Reading> {
        self.reading.clone()
    }

    fn open_file(&self, ino: INodeNo) -> Result<OpenFile> {
        let What::Item(backup, path) = self.tree.what(ino)? else {
            return Err(Error::NotAFile);
        };
        let contents = self.tree.ask(|i| i.contents(backup, &path))?;
        OpenFile::new(backup, path, contents)
    }

    /// Notes a request that may take long, so that it can be canceled.
    fn start(&self, req: &Request) -> (RequestId, Cancel) {
        let (id, cancel) = (req.request_id(), Cancel::new());
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        pending.insert(id, (Instant::now(), cancel.clone()));
        (id, cancel)
    }

    fn folder(&self, fh: FileHandle) -> Option<Arc<Vec<Child>>> {
        self.shared.handles().folders.get(&fh.0).cloned()
    }
}

impl Filesystem for Fs {
    fn init(&mut self, _: &Request, config: &mut KernelConfig) -> std::io::Result<()> {
        // Sizes and times always come with the names: file managers show both.
        let _ = config.add_capabilities(InitFlags::FUSE_DO_READDIRPLUS);
        config.remove_capabilities(InitFlags::FUSE_READDIRPLUS_AUTO);
        let _ = config.set_max_readahead(READAHEAD);
        Ok(())
    }

    fn interrupt(&self, _: &Request, id: RequestId) -> std::result::Result<(), Errno> {
        let pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        match pending.get(&id) {
            Some((since, cancel)) if since.elapsed() >= HEEDS_SIGNALS => {
                cancel.cancel();
                Ok(())
            }
            // Asked again a little later, as long as the request is under way.
            _ => Err(Errno::EAGAIN),
        }
    }

    fn lookup(&self, _: &Request, parent: INodeNo, name: &OsStr, reply: ReplyEntry) {
        self.shared.touch();
        let found = self.tree.what(parent).and_then(|folder| {
            let (what, attr) = self.tree.child(&folder, name)?;
            Ok((folder, what, attr))
        });
        match found {
            Ok((folder, what, attr)) => {
                let (attr_ttl, name_ttl) = (lasts(&what), lasts(&folder));
                self.tree.told(attr.ino, what);
                reply.entry_with_ttls(&attr_ttl, &name_ttl, &attr, Generation(0));
            }
            Err(e) => reply.error(failed(&e)),
        }
    }

    fn forget(&self, _: &Request, ino: INodeNo, times: u64) {
        self.tree.forget(ino, times);
    }

    fn getattr(&self, _: &Request, ino: INodeNo, _: Option<FileHandle>, reply: ReplyAttr) {
        self.shared.touch();
        let attr = self.tree.what(ino).and_then(|what| {
            let attr = self.tree.attr(&what)?;
            Ok((lasts(&what), attr))
        });
        match attr {
            // Under the number it was asked by.
            Ok((ttl, attr)) => reply.attr(&ttl, &fuser::FileAttr { ino, ..attr }),
            Err(e) => reply.error(failed(&e)),
        }
    }

    fn readlink(&self, _: &Request, ino: INodeNo, reply: ReplyData) {
        self.shared.touch();
        match self.tree.what(ino).and_then(|w| self.tree.target(&w)) {
            Ok(target) => reply.data(&target),
            Err(e) => reply.error(failed(&e)),
        }
    }

    fn access(&self, _: &Request, _: INodeNo, _: AccessFlags, reply: ReplyEmpty) {
        // Only the user who mounted it gets this far, and may read everything. Writing is refused by the kernel.
        reply.ok();
    }

    fn open(&self, req: &Request, ino: INodeNo, _: OpenFlags, _: bool, reply: ReplyOpen) {
        self.shared.touch();
        match self.open_file(ino).map(Arc::new) {
            Ok(file) if self.reading.was_opened() || file.is_empty() => {
                match self.reading.admit(&file) {
                    Ok(()) => reply.opened(self.shared.add_file(file), KEEP),
                    Err(e) => {
                        // Telling waits for the notification service.
                        let reading = self.reading.clone();
                        std::thread::spawn(move || {
                            reading.failed(&e);
                            reply.error(failed(&e));
                        });
                    }
                }
            }
            Ok(file) => {
                let (id, cancel) = self.start(req);
                let _ = self.jobs.send(Job::Open(id, cancel, file, reply));
            }
            Err(e) => reply.error(failed(&e)),
        }
    }

    fn read(
        &self,
        req: &Request,
        _: INodeNo,
        fh: FileHandle,
        offset: u64,
        size: u32,
        _: OpenFlags,
        _: Option<LockOwner>,
        reply: ReplyData,
    ) {
        self.shared.touch();
        let file = self.shared.handles().files.get(&fh.0).cloned();
        let Some(file) = file else {
            return reply.error(Errno::EBADF);
        };
        if let Some(part) = self.reading.at_hand(&file, offset, size) {
            reply.data_vectored(&part.slices());
            if self.reading.should_fill(&file) {
                let _ = self.jobs.send(Job::Fill(file));
            }
            return;
        }
        let (id, cancel) = self.start(req);
        // Without a reader the reply is dropped, which answers with an error.
        let _ = self.jobs.send(Job::Read(Read {
            id,
            file,
            offset,
            size,
            cancel,
            reply,
        }));
    }

    fn release(
        &self,
        _: &Request,
        _: INodeNo,
        fh: FileHandle,
        _: OpenFlags,
        _: Option<LockOwner>,
        _: bool,
        reply: ReplyEmpty,
    ) {
        self.shared.touch();
        self.shared.handles().files.remove(&fh.0);
        reply.ok();
    }

    fn opendir(&self, _: &Request, ino: INodeNo, _: OpenFlags, reply: ReplyOpen) {
        self.shared.touch();
        match self.tree.what(ino).and_then(|w| self.tree.children(&w)) {
            Ok(children) => {
                let mut handles = self.shared.handles();
                handles.next += 1;
                let fh = handles.next;
                handles.folders.insert(fh, Arc::new(children));
                drop(handles);
                reply.opened(FileHandle(fh), FopenFlags::empty());
            }
            Err(e) => reply.error(failed(&e)),
        }
    }

    fn readdir(
        &self,
        _: &Request,
        ino: INodeNo,
        fh: FileHandle,
        offset: u64,
        mut reply: ReplyDirectory,
    ) {
        let Some(children) = self.folder(fh) else {
            return reply.error(Errno::EBADF);
        };
        for (n, name) in [".", ".."].iter().enumerate().skip(offset as usize) {
            if reply.add(ino, n as u64 + 1, FileType::Directory, name) {
                return reply.ok();
            }
        }
        let from = offset.saturating_sub(2) as usize;
        for (n, c) in children.iter().enumerate().skip(from) {
            if reply.add(c.attr.ino, n as u64 + 3, c.attr.kind, &c.name) {
                break;
            }
        }
        reply.ok();
    }

    fn readdirplus(
        &self,
        _: &Request,
        ino: INodeNo,
        fh: FileHandle,
        offset: u64,
        mut reply: ReplyDirectoryPlus,
    ) {
        let what = self.tree.what(ino);
        let (Some(children), Ok(what)) = (self.folder(fh), what) else {
            return reply.error(Errno::EBADF);
        };
        for (n, name) in [".", ".."].iter().enumerate().skip(offset as usize) {
            if reply.add_without_attr(ino, n as u64 + 1, FileType::Directory, name) {
                return reply.ok();
            }
        }
        let from = offset.saturating_sub(2) as usize;
        let name_ttl = lasts(&what);
        for (n, c) in children.iter().enumerate().skip(from) {
            let ttl = lasts(&c.what);
            // Told first: the kernel may ask about it as soon as it has the answer.
            self.tree.told(c.attr.ino, c.what.clone());
            let at = n as u64 + 3;
            if reply.add_with_ttls(at, &c.name, &ttl, &name_ttl, &c.attr, Generation(0)) {
                self.tree.forget(c.attr.ino, 1);
                break;
            }
        }
        reply.ok();
    }

    fn releasedir(&self, _: &Request, _: INodeNo, fh: FileHandle, _: OpenFlags, reply: ReplyEmpty) {
        self.shared.touch();
        self.shared.handles().folders.remove(&fh.0);
        reply.ok();
    }

    fn getxattr(&self, req: &Request, ino: INodeNo, name: &OsStr, size: u32, reply: ReplyXattr) {
        let name = name.as_bytes();
        // No others are shown, and the kernel asks for some of them often.
        if !name.starts_with(b"user.") && !name.starts_with(b"system.posix_acl_") {
            return reply.error(Errno::NO_XATTR);
        }
        self.wanted(req, ino, Some(name.to_vec()), size, reply);
    }

    fn listxattr(&self, req: &Request, ino: INodeNo, size: u32, reply: ReplyXattr) {
        self.wanted(req, ino, None, size, reply);
    }
}
