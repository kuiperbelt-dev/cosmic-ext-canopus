//! The only place that starts programs. What can be started is the list in [`Run`], which only reads, and the list in
//! [`Write`], which only [`crate::Writer`] uses, and the app's own program that shows backups as folders.

#![allow(clippy::disallowed_methods)]

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

pub use key::{KeyError, SignIn};
pub use server::HostKey;

mod key;
mod limited;
mod server;

use crate::command::connection;
use crate::line::Line;
use crate::{AppDirs, BackupPath, Error, Location, NewArchive, Result, Secret, Write as Writing};

/// Every way this app may start borg. There is no way to pass a subcommand or an option as text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Run {
    /// `borg --version`
    Version,
    /// The reader helper on borg's own Python modules, with this interpreter. The helper refuses to write by itself, see
    /// `helper/reader.py`.
    Helper { python: Vec<OsString> },
    /// The archives of the repository.
    ListArchives,
    /// Everything in one archive.
    ListFiles { archive: String },
    /// One file, to standard output.
    ReadFile { archive: String, path: BackupPath },
    /// Files and folders, into the folder `into`.
    Extract {
        archive: String,
        paths: Vec<BackupPath>,
        into: PathBuf,
    },
}

/// The fields of `Run::ListFiles`, each followed by a NUL. The path comes last.
pub(crate) const LIST_FORMAT: &str = "{mode}{NUL}{uid}{NUL}{gid}{NUL}{user}{NUL}{group}{NUL}{size}{NUL}\
     {isomtime}{NUL}{source}{NUL}{health}{NUL}{bpath}{NUL}";

/// Seconds the plain borg command waits for another program to finish.
const LOCK_WAIT: &str = "5";

impl Run {
    /// Everything after the program name. `None` for the helper, which is not the borg command.
    pub fn arguments(&self, url: &str) -> Option<Vec<OsString>> {
        let url = escaped(url);
        let archive = |name: &str| OsString::from(format!("{url}::{}", escaped(name)));
        let mut out: Vec<OsString> = Vec::new();
        match self {
            Run::Version => out.push("--version".into()),
            Run::Helper { .. } => return None,
            Run::ListArchives => {
                out.extend(
                    [
                        "list",
                        "--lock-wait",
                        LOCK_WAIT,
                        "--json",
                        "--consider-checkpoints",
                    ]
                    .map(Into::into),
                );
                out.extend(["--format", "{hostname}{username}{end}"].map(Into::into));
                out.push(url.into());
            }
            Run::ListFiles { archive: name } => {
                out.extend(
                    ["list", "--lock-wait", LOCK_WAIT, "--format", LIST_FORMAT].map(Into::into),
                );
                out.push(archive(name));
            }
            Run::ReadFile {
                archive: name,
                path,
            } => {
                out.extend(["extract", "--lock-wait", LOCK_WAIT, "--stdout"].map(Into::into));
                out.push(archive(name));
                out.push(full_path(path));
            }
            Run::Extract {
                archive: name,
                paths,
                ..
            } => {
                out.extend(["extract", "--lock-wait", LOCK_WAIT].map(Into::into));
                out.push(archive(name));
                out.extend(paths.iter().map(prefix));
            }
        }
        Some(out)
    }
}

/// Text in an address or an archive's name, where borg fills in what is in `{...}`.
pub(crate) fn escaped(text: &str) -> String {
    text.replace('{', "{{").replace('}', "}}")
}

/// Seconds borg waits for another program before it gives up a write, looking every tenth of them. The writer then
/// starts it again, for as long as its patience lasts.
const WRITE_LOCK_WAIT: &str = "5";
/// The room kept free on a local disk, so that archives can still be removed from a full one.
const RESERVE: &str = "2G";

impl Writing {
    /// Everything after the program name. `rules` is the file `create` reads what to leave out from.
    pub(crate) fn arguments(&self, url: &str, rules: &Path) -> Result<Vec<OsString>> {
        // Borg would take such an address for an option or for the name of an archive.
        if url.is_empty() || url.starts_with('-') || url.contains("::") {
            return Err(refused("an address that borg would read as something else"));
        }
        let mut out: Vec<OsString> = Vec::new();
        let words: &[&str] = match self {
            Writing::Init => &["init"],
            Writing::Reserve(_) => &["config"],
            Writing::ExportKey => &["key", "export"],
            Writing::Create(_) => &["create"],
            Writing::Delete(_) => &["delete"],
            Writing::Compact => &["compact"],
            Writing::CheckPart | Writing::CheckNewest => &["check"],
        };
        out.extend(words.iter().map(Into::into));
        out.extend(["--log-json", "--lock-wait", WRITE_LOCK_WAIT].map(Into::into));
        let url = escaped(url);
        match self {
            Writing::Init => {
                out.extend(["--encryption", "repokey-blake2"].map(Into::into));
                out.push(url.into());
            }
            Writing::Reserve(keep) => {
                out.push(url.into());
                out.push("additional_free_space".into());
                out.push(if *keep { RESERVE } else { "0" }.into());
            }
            Writing::ExportKey | Writing::Compact => out.push(url.into()),
            Writing::Create(new) => create(new, &url, rules, &mut out)?,
            Writing::Delete(doomed) => {
                out.push("--list".into());
                for (n, name) in doomed.names().enumerate() {
                    // An empty name would stand for the whole repository.
                    if name.is_empty() || name.starts_with('-') || name.contains('/') {
                        return Err(refused("an archive name that cannot be removed by name"));
                    }
                    out.push(match n {
                        0 => format!("{url}::{}", escaped(name)).into(),
                        _ => name.into(),
                    });
                }
            }
            Writing::CheckPart => {
                out.extend(
                    ["--verbose", "--repository-only", "--max-duration", "600"].map(Into::into),
                );
                out.push(url.into());
            }
            Writing::CheckNewest => {
                out.extend(["--archives-only", "--last", "1"].map(Into::into));
                out.push(url.into());
            }
        }
        Ok(out)
    }
}

/// No `--chunker-params` and no `--read-special`: with them borg can cut files short without a word.
fn create(new: &NewArchive, url: &str, rules: &Path, out: &mut Vec<OsString>) -> Result<()> {
    let plain = |root: &PathBuf| {
        let bytes = root.as_os_str().as_bytes();
        // Borg takes `/./` as the place to cut the stored path.
        root.is_absolute() && !bytes.windows(3).any(|w| w == b"/./") && !bytes.ends_with(b"/.")
    };
    if new.roots.is_empty() || !new.roots.iter().all(plain) {
        return Err(refused(
            "a folder to back up that is not a plain absolute path",
        ));
    }
    if new.name.is_empty() || new.name.contains('/') {
        return Err(refused("an archive name that borg would not take"));
    }
    out.extend(["--json", "--list", "--filter=E", "--progress"].map(Into::into));
    if new.exclude_caches {
        out.push("--exclude-caches".into());
    }
    for name in &new.if_present {
        // Leaving such a name aside backs up more, not less.
        if !name.is_empty() && !name.starts_with('-') && !name.contains('/') {
            out.extend(["--exclude-if-present".into(), name.into()]);
        }
    }
    // The first pattern that matches holds, so these come before the rules.
    for always in new.always.iter().filter(|a| plain(&a.file)) {
        let path = always.file.as_os_str().as_bytes();
        let path = path.strip_prefix(b"/").unwrap_or(path);
        out.push("--pattern".into());
        out.push(OsString::from_vec([b"+pf:", path].concat()));
    }
    out.extend(["--exclude-from".into(), rules.into()]);
    out.extend(["--compression".into(), (&new.compression).into()]);
    out.extend(["--checkpoint-interval", "900"].map(Into::into));
    out.push(format!("{url}::{}", escaped(&new.name)).into());
    out.extend(new.roots.iter().map(Into::into));
    let named = new.always.iter().filter(|a| a.named && plain(&a.file));
    out.extend(named.map(|a| a.file.clone().into()));
    Ok(())
}

fn refused(what: &str) -> Error {
    Error::Borg {
        code: None,
        message: format!("not started: {what}"),
    }
}

/// The text of the file for `--exclude-from`. Borg reads it as UTF-8 and ends lines at either line end, so a rule that
/// is not text or holds one is left aside: that backs up more, not less.
fn exclude_file(rules: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    for rule in rules {
        if std::str::from_utf8(rule).is_ok() && !rule.contains(&b'\n') && !rule.contains(&b'\r') {
            out.extend_from_slice(rule);
            out.push(b'\n');
        }
    }
    out
}

/// `pf:` and `pp:` keep borg from reading a file name as a pattern.
fn full_path(path: &BackupPath) -> OsString {
    OsString::from_vec([b"pf:", path.as_bytes()].concat())
}

fn prefix(path: &BackupPath) -> OsString {
    OsString::from_vec([b"pp:", path.as_bytes()].concat())
}

/// The app's own borg. The package brings it for a system whose borg is too old to make backups, with modules for that
/// system's Python only.
const OWN_BORG: &str = "/usr/lib/cosmic-ext-canopus/borg/bin/borg";

/// The app's own borg where it can run, and the first one on `path` everywhere else.
fn find_borg(own: &Path, path: &OsStr) -> Option<PathBuf> {
    // The interpreter beside it is a link to the Python that its modules are for, which another system does not have.
    if own.is_file() && own.with_file_name("python3").exists() {
        return Some(own.to_path_buf());
    }
    std::env::split_paths(path)
        .map(|dir| dir.join("borg"))
        .find(|p| p.is_file())
}

/// Borg settings of the user's environment that are kept: where the keys are, and who this computer is.
const KEPT: [&str; 6] = [
    "BORG_BASE_DIR",
    "BORG_CONFIG_DIR",
    "BORG_KEYS_DIR",
    "BORG_KEY_FILE",
    "BORG_HOST_ID",
    "BORG_FUSE_IMPL",
];

/// Starts programs from a thread of its own, so that they get the priority of whoever made it, not of whoever asks.
/// The thread that reads backups into the index has a low one.
#[derive(Clone, Debug)]
struct Starter(mpsc::Sender<(Command, mpsc::Sender<std::io::Result<Child>>)>);

impl Starter {
    fn new() -> Starter {
        let (send, asked) = mpsc::channel::<(Command, mpsc::Sender<std::io::Result<Child>>)>();
        std::thread::spawn(move || {
            for (mut command, back) in asked {
                let child = command.spawn();
                // Its ends of the pipes close with it.
                drop(command);
                let _ = back.send(child);
            }
        });
        Starter(send)
    }
}

/// What is needed to start borg for one repository.
#[derive(Clone, Debug)]
pub(crate) struct Exec {
    starter: Starter,
    pub location: Location,
    pub dirs: AppDirs,
    /// Set on top of the environment. For tests.
    pub env: Vec<(OsString, OsString)>,
    /// The SSH connection, made when it is first needed and ended with the last copy of this.
    line: Arc<OnceLock<Option<Line>>>,
    /// Whether a repository behind SSH may be opened. The same for all copies.
    ssh_allowed: Arc<AtomicBool>,
    /// Set for the one that writes: whether the repository was imported without encryption.
    writing: Option<bool>,
    /// How long one SSH or one `ssh-keygen` by itself may take.
    patience: Duration,
}

impl Exec {
    pub fn new(location: Location, dirs: AppDirs, env: Vec<(OsString, OsString)>) -> Exec {
        Exec {
            starter: Starter::new(),
            location,
            dirs,
            env,
            line: Arc::default(),
            ssh_allowed: Arc::default(),
            writing: None,
            patience: limited::PATIENCE,
        }
    }

    /// Makes every program started from now on one of the writer's: SSH marks its traffic as background, and borg
    /// refuses an unencrypted repository it does not know unless `unencrypted` says that it is one.
    pub fn for_writing(&mut self, unencrypted: bool) {
        self.writing = Some(unencrypted);
    }

    pub fn var(&self, name: &str) -> Option<OsString> {
        let set = self
            .env
            .iter()
            .rev()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone());
        set.or_else(|| std::env::var_os(name))
    }

    /// The borg program: the app's own, or the one on PATH. A test that sets PATH gets the one it put there.
    pub fn borg(&self) -> Result<PathBuf> {
        let path = self.var("PATH").unwrap_or_default();
        let set = self.env.iter().any(|(name, _)| name == "PATH");
        let own = Path::new(if set { "" } else { OWN_BORG });
        find_borg(own, &path).ok_or(Error::BorgMissing)
    }

    /// The interpreter that borg itself runs on, from the first line of the program: the one that has its modules.
    /// `None` when borg is not a Python script.
    pub fn borg_python(borg: &Path) -> Option<Vec<OsString>> {
        let mut line = Vec::new();
        BufReader::new(File::open(borg).ok()?.take(1024))
            .read_until(b'\n', &mut line)
            .ok()?;
        let line = line.strip_prefix(b"#!")?;
        let words: Vec<OsString> = line
            .split(|b| b.is_ascii_whitespace())
            .filter(|w| !w.is_empty())
            .map(|w| OsStr::from_bytes(w).to_owned())
            .collect();
        let python = words.iter().any(|w| {
            let name = Path::new(w).file_name().unwrap_or_default();
            name.as_bytes().starts_with(b"python") || name.as_bytes().starts_with(b"pypy")
        });
        python.then_some(words)
    }

    /// Starts a command made by `command`.
    pub fn start(&self, command: Command) -> std::io::Result<Child> {
        let (back, child) = mpsc::channel();
        let gone = || std::io::Error::other("nothing starts programs");
        self.starter.0.send((command, back)).map_err(|_| gone())?;
        child.recv().map_err(|_| gone())?
    }

    /// Ends the SSH connection, which may be dead. The next program makes a new one.
    pub fn end_line(&self) {
        if let Some(Some(line)) = self.line.get() {
            line.end();
        }
    }

    pub fn allow_ssh(&self) {
        self.ssh_allowed.store(true, Ordering::Relaxed);
    }

    /// The command, ready to start: own session, so that nothing can ask on a terminal, and the passphrase in a pipe.
    pub fn command(&self, run: &Run, secret: Option<&Secret>) -> Result<Command> {
        let allowed = self.ssh_allowed.load(Ordering::Relaxed);
        if *run != Run::Version && self.location.is_remote() && !allowed {
            return Err(Error::SshNotAllowed);
        }
        let mut kept: Vec<OwnedFd> = Vec::new();
        let mut command = match run {
            Run::Helper { python } => {
                let script = helper_file()?;
                let mut c = Command::new(&python[0]);
                c.args(&python[1..]).args(["-I", "-B"]);
                c.arg(format!("/proc/self/fd/{}", script.as_raw_fd()));
                kept.push(script);
                c.stdin(Stdio::piped()).stderr(Stdio::null());
                c
            }
            _ => {
                let mut c = Command::new(self.borg()?);
                c.args(run.arguments(&self.location.url).unwrap_or_default());
                c.stdin(Stdio::null()).stderr(Stdio::piped());
                if let Run::Extract { into, .. } = run {
                    c.current_dir(into);
                }
                c
            }
        };
        command.stdout(Stdio::piped());
        self.dress(&mut command, kept, secret)?;
        Ok(command)
    }

    /// The command of one write, ready to start.
    pub fn write_command(&self, write: &Writing, secret: Option<&Secret>) -> Result<Command> {
        if self.location.is_remote() && !self.ssh_allowed.load(Ordering::Relaxed) {
            return Err(Error::SshNotAllowed);
        }
        let rules = match write {
            Writing::Create(new) => Some(memory_file(c"backups-rules", &exclude_file(&new.rules))?),
            _ => None,
        };
        let rules_path = rules
            .as_ref()
            .map(|f| PathBuf::from(format!("/proc/self/fd/{}", f.as_raw_fd())));
        let arguments = write.arguments(
            &self.location.url,
            rules_path.as_deref().unwrap_or(Path::new("")),
        )?;
        let mut command = Command::new(self.borg()?);
        command.args(arguments);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        self.dress(&mut command, rules.into_iter().collect(), secret)?;
        // SAFETY: only an async-signal-safe call between fork and exec. When the thread that started borg ends, as when
        // the runner is killed, borg saves a checkpoint and ends too.
        unsafe {
            command.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGINT);
                Ok(())
            });
        }
        Ok(command)
    }

    /// The environment of every borg, the passphrase in a pipe, and a session of its own.
    fn dress(
        &self,
        command: &mut Command,
        mut kept: Vec<OwnedFd>,
        secret: Option<&Secret>,
    ) -> Result<()> {
        for (name, _) in std::env::vars_os().chain(self.env.iter().cloned()) {
            if name.as_bytes().starts_with(b"BORG_") && !KEPT.iter().any(|k| name == *k) {
                command.env_remove(name);
            }
        }
        for (name, value) in &self.env {
            if !name.as_bytes().starts_with(b"BORG_") || KEPT.iter().any(|k| name == *k) {
                command.env(name, value);
            }
        }
        let security = self.dirs.data.join("known");
        let cache = self.dirs.cache.join("borg");
        for dir in [&self.dirs.data, &self.dirs.cache, &security, &cache] {
            private_dir(dir)?;
        }
        command
            .env("BORG_SECURITY_DIR", security)
            .env("BORG_CACHE_DIR", cache)
            .env("BORG_EXIT_CODES", "modern")
            // The user chose this address, and nothing is sent to it. A repository that was encrypted and is not any
            // more is still refused.
            .env("BORG_RELOCATED_REPO_ACCESS_IS_OK", "yes")
            .env("BORG_UNKNOWN_UNENCRYPTED_REPO_ACCESS_IS_OK", "yes")
            .env("BORG_RSH", self.ssh(true).unwrap_or_default())
            .env("LC_ALL", "C.UTF-8")
            .env("TZ", "UTC");
        if self.writing == Some(false) {
            command.env("BORG_UNKNOWN_UNENCRYPTED_REPO_ACCESS_IS_OK", "no");
        }
        if let Some(remote) = &self.location.remote_borg {
            command.env("BORG_REMOTE_PATH", remote);
        }
        if let Some(secret) = secret {
            let (read, mut write) = std::io::pipe()?;
            write.write_all(secret.expose())?;
            drop(write);
            let read = OwnedFd::from(read);
            command.env("BORG_PASSPHRASE_FD", read.as_raw_fd().to_string());
            kept.push(read);
        }
        // SAFETY: only async-signal-safe calls between fork and exec. The descriptors are owned by the closure, so they
        // are open for as long as the command exists.
        unsafe {
            command.pre_exec(move || {
                libc::setsid();
                no_core_dump();
                for fd in &kept {
                    inherit(fd.as_raw_fd())?;
                }
                Ok(())
            });
        }
        Ok(())
    }

    /// `error`, unless it says that a server is away and SSH, asked by itself, says something else. Borg ends a
    /// connection without reading what SSH said last when both come at once, so a server that answered and was turned
    /// down can look like one that does not answer.
    pub(crate) fn settle(&self, error: Error) -> Error {
        let Error::ServerAway { detail } = error else {
            return error;
        };
        match self.ask_ssh() {
            Some(said) => connection(&said, detail, self.location.remote_borg.as_deref()),
            None => Error::ServerAway { detail },
        }
    }

    /// What SSH prints when it connects to the server to run `true`. `None` where that cannot be tried.
    fn ask_ssh(&self) -> Option<String> {
        let ended = self.run_ssh(&[], Some("true"))?;
        Some(String::from_utf8_lossy(&ended.stderr).into_owned())
    }

    /// The SSH command. It never asks anything, and gives up a server that is silent: see `LIMITS`. With `shared` it
    /// uses the session's one connection. `None` for a command that is not SSH's and is not to be `shared`.
    fn ssh(&self, shared: bool) -> Option<OsString> {
        let mut c = match (&self.location.ssh_command, &self.location.ssh_key) {
            (Some(own), _) => {
                let program = own.split_whitespace().next().unwrap_or_default();
                if Path::new(program).file_name() != Some(OsStr::new("ssh")) {
                    // It may not know SSH's options.
                    return shared.then(|| own.into());
                }
                format!("{own}{LIMITS}").into()
            }
            (None, key) => {
                let mut c = OsString::from(format!("ssh -o BatchMode=yes{LIMITS}"));
                if let Some(key) = key {
                    c.push(" -i ");
                    c.push(quote(key.as_os_str()));
                    // The app's own key is the one for its place. An agent could offer so many others first that
                    // the server gives up, or stop to ask for something while nobody is there.
                    if key.starts_with(self.dirs.data.join(key::KEYS)) {
                        c.push(" -o IdentitiesOnly=yes -o IdentityAgent=none");
                    }
                }
                c
            }
        };
        // SSH takes the first value, so the user's own command wins here too.
        if self.writing.is_some() {
            c.push(BACKGROUND);
        }
        let runtime = self.var("XDG_RUNTIME_DIR").map(PathBuf::from);
        if shared
            && self.location.is_remote()
            && let Some(line) = self.line.get_or_init(|| Line::new(runtime.as_deref()))
        {
            for option in line.options() {
                c.push(" -o ");
                c.push(quote(&option));
            }
        }
        Some(c)
    }
}

/// A core dump would hold the passphrase or password. With a limit of 0 the kernel still gives it to a program that
/// collects them, with 1 it does not. Where 0 is all that is allowed, that is what it is. Only async-signal-safe
/// calls: it runs between fork and exec.
fn no_core_dump() {
    for bytes in [1, 0] {
        let limit = libc::rlimit {
            rlim_cur: bytes,
            rlim_max: bytes,
        };
        // SAFETY: a plain call.
        if unsafe { libc::setrlimit(libc::RLIMIT_CORE, &limit) } == 0 {
            break;
        }
    }
}

/// Ten seconds to connect, and about twenty of silence. Without them a dead connection is noticed after a quarter of an
/// hour. SSH takes the first value it sees on the command line, so those of a command of the user's own win.
const LIMITS: &str = " -o ConnectTimeout=10 -o ServerAliveInterval=5 -o ServerAliveCountMax=3";

/// Backups give way to other traffic.
const BACKGROUND: &str = " -o IPQoS=cs1";

/// Asks a program to end, and ends it and everything it started when it does not within `patience`. It must be one
/// started by `Exec::command`, which gives it a session of its own.
pub(crate) fn stop(child: &mut Child, patience: Duration) -> std::io::Result<ExitStatus> {
    let id = child.id() as i32;
    if let Some(status) = child.try_wait()? {
        return Ok(status);
    }
    // SAFETY: the child has not been waited for, so the id is still its own.
    unsafe { libc::kill(id, libc::SIGTERM) };
    if let Some(status) = ends_within(child, patience)? {
        return Ok(status);
    }
    // SAFETY: as above; the session of the child is a group with the same number.
    unsafe { libc::kill(-id, libc::SIGKILL) };
    child.wait()
}

pub(crate) fn ends_within(
    child: &mut Child,
    patience: Duration,
) -> std::io::Result<Option<ExitStatus>> {
    let start = Instant::now();
    loop {
        let status = child.try_wait()?;
        if status.is_some() || start.elapsed() >= patience {
            return Ok(status);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Ends the SSH connection behind a socket. Asks no server for anything.
pub(crate) fn end_ssh(socket: &Path) {
    let mut c = Command::new("ssh");
    c.args(["-F", "/dev/null", "-O", "exit", "-S"]).arg(socket);
    // SSH wants a name here, and does not use it.
    c.arg("nobody").stdin(Stdio::null());
    if let Ok(mut child) = c.stdout(Stdio::null()).stderr(Stdio::null()).spawn()
        && !matches!(ends_within(&mut child, Duration::from_secs(2)), Ok(Some(_)))
    {
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// Whether there is a program of this name on the `PATH` of `env`, or else of this process.
pub fn on_path(name: &str, env: &[(OsString, OsString)]) -> bool {
    let set = env.iter().rev().find(|(n, _)| n == "PATH");
    let path = set
        .map(|(_, v)| v.clone())
        .or_else(|| std::env::var_os("PATH"));
    std::env::split_paths(&path.unwrap_or_default()).any(|dir| dir.join(name).is_file())
}

/// Starts `cosmic-ext-canopus-browse`, which goes on by itself, and answers with the folder where it shows the backups.
/// The passphrase goes to it through a pipe.
pub fn show_as_folders(
    program: &Path,
    location: &Location,
    secret: Option<&Secret>,
    continues: Option<&(String, (String, String))>,
    plain_agreed: bool,
    env: &[(OsString, OsString)],
) -> Result<PathBuf> {
    let mut c = Command::new(program);
    c.envs(env.iter().cloned());
    c.arg("--repo").arg(&location.url);
    if location.is_remote() {
        c.arg("--allow-ssh");
    }
    if let Some(key) = &location.ssh_key {
        c.arg("--ssh-key").arg(key);
    }
    if let Some(remote) = &location.remote_borg {
        c.arg("--remote-borg").arg(remote);
    }
    if let Some(command) = &location.ssh_command {
        c.arg("--ssh-command").arg(command);
    }
    if let Some((ours, (host, label))) = continues {
        c.args(["--continue", ours, host, label]);
    }
    if plain_agreed {
        c.arg("--plain-agreed");
    }
    let mut pass = None;
    if let Some(secret) = secret {
        let (read, mut write) = std::io::pipe()?;
        write.write_all(secret.expose())?;
        c.arg("--passphrase-fd").arg(read.as_raw_fd().to_string());
        pass = Some(read);
    }
    let fd = pass.as_ref().map(|p| p.as_raw_fd());
    // SAFETY: only async-signal-safe calls between fork and exec.
    unsafe {
        c.pre_exec(move || {
            // Ctrl+C in a terminal that started the window is not meant for it.
            libc::setsid();
            if let Some(fd) = fd
                && libc::fcntl(fd, libc::F_SETFD, 0) == -1
            {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = c.stdin(Stdio::null()).stdout(Stdio::piped()).spawn()?;
    drop(pass);
    let mut line = Vec::new();
    let out = child.stdout.take().expect("it is a pipe");
    let read = BufReader::new(out).read_until(b'\n', &mut line);
    // Waits for its end, so that no dead process is left.
    std::thread::spawn(move || child.wait());
    read?;
    if line.pop() != Some(b'\n') {
        return Err(Error::Io(std::io::Error::other(
            "the backups cannot be shown as folders",
        )));
    }
    Ok(PathBuf::from(OsString::from_vec(line)))
}

/// Takes away what is left of the folders where their program was killed: every access there fails until then.
pub fn clear_dead_folders(runtime: &Path) {
    let folder = runtime.join("cosmic-ext-canopus").join("browse");
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let point = entry.path();
        let dead =
            std::fs::metadata(&point).is_err_and(|e| e.raw_os_error() == Some(libc::ENOTCONN));
        if dead {
            unmount(&point);
            let _ = std::fs::remove_dir(&point);
        }
    }
}

/// Restarts the desktop's service for connected servers and drives, which starts its folder of them again.
pub fn restart_gvfs() -> bool {
    let mut c = Command::new("systemctl");
    c.args(["--user", "restart", "gvfs-daemon.service"]);
    c.stdin(Stdio::null()).stdout(Stdio::null());
    let Ok(mut child) = c.stderr(Stdio::null()).spawn() else {
        return false;
    };
    match ends_within(&mut child, Duration::from_secs(20)) {
        Ok(Some(status)) => status.success(),
        _ => {
            let _ = child.kill();
            let _ = child.wait();
            false
        }
    }
}

/// Whether the desktop's service holds a connection to a server or a device, which its restart would end. `None`
/// when it cannot be asked.
pub fn gvfs_connected() -> Option<bool> {
    let mut c = Command::new("busctl");
    c.args(["--user", "--auto-start=no", "--json=short", "call"])
        .args([
            "org.gtk.vfs.Daemon",
            "/org/gtk/vfs/mounttracker",
            "org.gtk.vfs.MountTracker",
            "ListMounts",
        ]);
    c.stdin(Stdio::null());
    c.stdout(Stdio::piped()).stderr(Stdio::null());
    // SAFETY: only an async-signal-safe call between fork and exec.
    unsafe {
        c.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let ended = limited::to_the_end(
        c.spawn().ok()?,
        &[],
        Duration::from_secs(10),
        &crate::Cancel::new(),
    )
    .ok()?;
    ended.status.success().then(|| connected(&ended.stdout))?
}

/// Whether a mount of `ListMounts`, as `busctl` prints it, is one that the user sees: the trash and the like are
/// there without anybody connecting to anything.
fn connected(answer: &[u8]) -> Option<bool> {
    let answer: serde_json::Value = serde_json::from_slice(answer).ok()?;
    let mounts = answer["data"][0].as_array()?;
    // The one yes or no of a mount says whether it is shown.
    let shown = |mount: &serde_json::Value| mount.as_array()?.iter().find_map(|v| v.as_bool());
    let shown: Option<Vec<bool>> = mounts.iter().map(shown).collect();
    Some(shown?.contains(&true))
}

/// Runs one of the system's thumbnailers in `dir`, for ten seconds at most. Whether it says that it made its picture.
pub fn thumbnail(
    program: &OsStr,
    arguments: &[OsString],
    dir: &Path,
    cancel: &crate::Cancel,
) -> bool {
    let mut c = Command::new(program);
    c.args(arguments).current_dir(dir);
    c.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // SAFETY: only an async-signal-safe call between fork and exec.
    unsafe {
        c.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let Ok(child) = c.spawn() else { return false };
    limited::to_the_end(child, &[], Duration::from_secs(10), cancel)
        .is_ok_and(|end| end.status.success())
}

/// Whether `fusermount3` can take away a folder of ours when its process is killed. It can since 3.15; asked for it, an
/// older one, such as the 3.14 of Ubuntu 24.04, is refused.
pub fn unmounts_after_a_kill() -> bool {
    let mut c = Command::new("fusermount3");
    c.arg("-V").stdin(Stdio::null()).stderr(Stdio::null());
    let Ok(out) = c.output() else { return false };
    let text = String::from_utf8_lossy(&out.stdout);
    let Some((_, version)) = text.split_once("version:") else {
        return false;
    };
    let mut parts = version.trim().split('.').map_while(|n| n.parse().ok());
    (parts.next(), parts.next()) >= (Some(3u32), Some(15u32))
}

/// Takes away a file system of this app whose process was killed, so that its folder can be used again.
pub fn unmount(point: &Path) {
    let mut c = Command::new("fusermount3");
    c.args(["-u", "-z", "-q", "--"]).arg(point);
    c.stdin(Stdio::null()).stdout(Stdio::null());
    if let Ok(mut child) = c.stderr(Stdio::null()).spawn()
        && !matches!(ends_within(&mut child, Duration::from_secs(2)), Ok(Some(_)))
    {
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// One word of a command line, in single quotes. Borg splits the SSH command like a shell does.
fn quote(text: &OsStr) -> OsString {
    let mut out = vec![b'\''];
    for b in text.as_bytes() {
        match b {
            b'\'' => out.extend_from_slice(b"'\\''"),
            b => out.push(*b),
        }
    }
    out.push(b'\'');
    OsString::from_vec(out)
}

/// Makes a folder that only the user can open.
pub(crate) fn private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

/// The helper as a file in memory, so that it always fits this program and needs no place on the disk.
fn helper_file() -> std::io::Result<OwnedFd> {
    memory_file(c"backups-reader", include_bytes!("../helper/reader.py"))
}

fn memory_file(name: &std::ffi::CStr, contents: &[u8]) -> std::io::Result<OwnedFd> {
    // SAFETY: the name ends in NUL; the returned descriptor is checked and owned here.
    let fd = unsafe {
        let fd = libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC);
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        OwnedFd::from_raw_fd(fd)
    };
    File::from(fd.try_clone()?).write_all(contents)?;
    Ok(fd)
}

fn inherit(fd: RawFd) -> std::io::Result<()> {
    // SAFETY: a plain call on a descriptor number.
    match unsafe { libc::fcntl(fd, libc::F_SETFD, 0) } {
        -1 => Err(std::io::Error::last_os_error()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ArchiveId, ArchiveInfo, Doomed, Time};

    fn every_run() -> Vec<Run> {
        let archive = "a".to_string();
        let path = BackupPath::from("-rf");
        vec![
            Run::Version,
            Run::ListArchives,
            Run::ListFiles {
                archive: archive.clone(),
            },
            Run::ReadFile {
                archive: archive.clone(),
                path: path.clone(),
            },
            Run::Extract {
                archive,
                paths: vec![path],
                into: "/".into(),
            },
        ]
    }

    #[test]
    fn only_reading_subcommands_can_be_started() {
        for run in every_run() {
            let args = run.arguments("/repo").unwrap();
            let first = args[0].to_str().unwrap();
            assert!(
                ["--version", "list", "extract"].contains(&first),
                "{args:?}"
            );
            assert!(!args.iter().any(|a| a == "--bypass-lock"), "{args:?}");
        }
    }

    #[test]
    fn a_file_name_is_never_an_option_or_a_pattern() {
        for run in every_run() {
            assert!(!run.arguments("/repo").unwrap().contains(&"-rf".into()));
        }
    }

    fn words(write: &Writing, url: &str) -> Vec<String> {
        let args = write.arguments(url, Path::new("/proc/self/fd/9")).unwrap();
        args.into_iter().map(|a| a.into_string().unwrap()).collect()
    }

    fn new_archive() -> NewArchive {
        NewArchive {
            name: "Backups-tern-k3j9x2ma-2027-03-10T14:00:05".into(),
            roots: vec!["/home/ada".into(), "/srv/music".into()],
            always: Vec::new(),
            rules: vec![b"pp:home/ada/.cache".to_vec()],
            if_present: vec![".nobackup".into()],
            exclude_caches: true,
            compression: "zstd,3".into(),
        }
    }

    fn doomed(names: &[&str]) -> Doomed {
        let all: Vec<ArchiveInfo> = names
            .iter()
            .map(|name| ArchiveInfo {
                id: ArchiveId([0; 32]),
                name: name.to_string(),
                host: String::new(),
                user: String::new(),
                time: Time(0),
                end: None,
            })
            .collect();
        Doomed::pick(&all, &|_| true).unwrap()
    }

    fn every_write() -> Vec<(Writing, &'static str)> {
        vec![
            (
                Writing::Init,
                "init --log-json --lock-wait 5 --encryption repokey-blake2 /srv/repo",
            ),
            (
                Writing::Reserve(true),
                "config --log-json --lock-wait 5 /srv/repo additional_free_space 2G",
            ),
            (
                Writing::Reserve(false),
                "config --log-json --lock-wait 5 /srv/repo additional_free_space 0",
            ),
            (
                Writing::ExportKey,
                "key export --log-json --lock-wait 5 /srv/repo",
            ),
            (
                Writing::Create(new_archive()),
                "create --log-json --lock-wait 5 --json --list --filter=E --progress --exclude-caches \
                 --exclude-if-present .nobackup --exclude-from /proc/self/fd/9 \
                 --compression zstd,3 --checkpoint-interval 900 \
                 /srv/repo::Backups-tern-k3j9x2ma-2027-03-10T14:00:05 /home/ada /srv/music",
            ),
            (
                Writing::Delete(doomed(&["one-2027", "two-2027", "three-2027"])),
                "delete --log-json --lock-wait 5 --list /srv/repo::one-2027 two-2027 three-2027",
            ),
            (
                Writing::Compact,
                "compact --log-json --lock-wait 5 /srv/repo",
            ),
            (
                Writing::CheckPart,
                "check --log-json --lock-wait 5 --verbose --repository-only --max-duration 600 /srv/repo",
            ),
            (
                Writing::CheckNewest,
                "check --log-json --lock-wait 5 --archives-only --last 1 /srv/repo",
            ),
        ]
    }

    #[test]
    fn the_arguments_of_every_write() {
        for (write, by_hand) in every_write() {
            let by_hand: Vec<&str> = by_hand.split_whitespace().collect();
            assert_eq!(words(&write, "/srv/repo"), by_hand);
        }
    }

    #[test]
    fn a_delete_always_names_an_archive() {
        let location = "/srv/repo";
        for name in ["", "-x", "a/b"] {
            let write = Writing::Delete(doomed(&["fine-2027", name]));
            assert!(write.arguments(location, Path::new("")).is_err(), "{name}");
            let write = Writing::Delete(doomed(&[name]));
            assert!(write.arguments(location, Path::new("")).is_err(), "{name}");
        }
        for url in ["", "-n", "/srv/repo::x"] {
            assert!(
                Writing::Compact.arguments(url, Path::new("")).is_err(),
                "{url}"
            );
        }
    }

    #[test]
    fn braces_are_not_placeholders() {
        let args = words(
            &Writing::Delete(doomed(&["a-{now}", "b-{now}"])),
            "/srv/{x}",
        );
        assert_eq!(args[args.len() - 2..], ["/srv/{{x}}::a-{{now}}", "b-{now}"]);
    }

    #[test]
    fn a_folder_that_borg_would_cut_is_not_backed_up() {
        for root in ["home/ada", "/home/./ada", "/home/ada/."] {
            let mut new = new_archive();
            new.roots.push(root.into());
            let write = Writing::Create(new);
            assert!(
                write.arguments("/srv/repo", Path::new("")).is_err(),
                "{root}"
            );
        }
        let mut new = new_archive();
        new.roots.clear();
        assert!(Writing::Create(new).arguments("/r", Path::new("")).is_err());
    }

    fn env_of(command: &Command, name: &str) -> Option<String> {
        let found = command.get_envs().find(|(k, _)| *k == name)?;
        Some(found.1?.to_str()?.to_string())
    }

    #[test]
    fn what_writing_changes_in_the_environment() {
        let temp = tempfile::tempdir().unwrap();
        let bin = temp.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        std::fs::write(bin.join("borg"), "").unwrap();
        let env: Vec<(OsString, OsString)> = vec![
            ("PATH".into(), bin.into()),
            ("BORG_DELETE_I_KNOW_WHAT_I_AM_DOING".into(), "YES".into()),
            ("BORG_PASSPHRASE".into(), "open sesame".into()),
        ];
        let location = Location::new("ada@nas:borg");
        let mut exec = Exec::new(location, AppDirs::below(temp.path()), env);
        exec.allow_ssh();
        let unknown = "BORG_UNKNOWN_UNENCRYPTED_REPO_ACCESS_IS_OK";
        let read = exec.command(&Run::ListArchives, None).unwrap();
        assert_eq!(env_of(&read, unknown).as_deref(), Some("yes"));
        assert!(!env_of(&read, "BORG_RSH").unwrap().contains("IPQoS"));
        for (unencrypted, said) in [(false, "no"), (true, "yes")] {
            exec.for_writing(unencrypted);
            let write = exec
                .write_command(&Writing::Compact, Some(&Secret::new("open sesame")))
                .unwrap();
            assert_eq!(env_of(&write, unknown).as_deref(), Some(said));
            assert!(
                env_of(&write, "BORG_RSH")
                    .unwrap()
                    .contains(" -o IPQoS=cs1")
            );
            assert_eq!(env_of(&write, "BORG_DELETE_I_KNOW_WHAT_I_AM_DOING"), None);
            assert_eq!(env_of(&write, "BORG_PASSPHRASE"), None);
            let all: Vec<_> = write.get_envs().filter_map(|(_, v)| v).collect();
            assert!(
                !all.iter()
                    .any(|v| v.as_bytes().windows(6).any(|w| w == b"sesame"))
            );
            assert!(
                !write
                    .get_args()
                    .any(|a| a.as_bytes().windows(6).any(|w| w == b"sesame"))
            );
        }
    }
}
