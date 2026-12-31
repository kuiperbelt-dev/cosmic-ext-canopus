//! `cosmic-ext-canopus-browse`: shows past backups as folders until nobody uses them. Started by the window.
//!
//! Prints the folder on standard output once it is there, then closes it.

use backups_core::{answer, say};
use std::ffi::OsString;
use std::io::{Read, Write};
use std::os::fd::{FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use backups_browse::{Options, Served, serve};
use backups_core::{AppDirs, Error, FromFd, Location, NoPassphrase, PassphraseSource, Session};
use backups_plan::{Folders, Keyring, Mounts, Settings};

const HELP: &str = "\
Shows past backups as folders, one per backup, until nobody uses them.

  cosmic-ext-canopus-browse --set ID [OPTIONS]      a place from the settings, with its passphrase from the keyring
  cosmic-ext-canopus-browse --repo URL [OPTIONS]    a repository that was read before

  --passphrase-fd N   read the passphrase from this open file
  --series LABEL      only the backups of this name
  --continue PREFIX HOST LABEL
                      new backups whose names start so go on the series of this host and label
  --name NAME         the name of the folder (Backups)
  --idle SECONDS      end after this long unused (900)
  --look-every SECONDS  how often a server is asked for new backups while the folders are used (120)
  --patience SECONDS  how long reading a file waits for a running backup (120)
  --allow-ssh         open a repository on a server
  --plain-agreed      the plain borg command may be used where borg's modules cannot: the person agreed to it
  --ssh-key FILE, --remote-borg PROGRAM, --ssh-command COMMAND
";

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn end(_: libc::c_int) {
    STOP.store(true, Ordering::Relaxed);
}

struct Args {
    set: Option<String>,
    location: Location,
    passphrase_fd: Option<RawFd>,
    series: Option<String>,
    continues: Option<[String; 3]>,
    name: String,
    idle: Duration,
    look_every: Duration,
    patience: Duration,
    allow_ssh: bool,
    plain_agreed: bool,
}

fn parse(mut words: impl Iterator<Item = OsString>) -> Result<Args, String> {
    let mut args = Args {
        set: None,
        location: Location::default(),
        passphrase_fd: None,
        series: None,
        continues: None,
        name: "Backups".into(),
        idle: Duration::from_secs(900),
        look_every: Duration::from_secs(120),
        patience: Duration::from_secs(120),
        allow_ssh: false,
        plain_agreed: false,
    };
    while let Some(word) = words.next() {
        let option = word.to_string_lossy().into_owned();
        let mut value = || words.next().ok_or(format!("{option} needs a value"));
        let text = |v: OsString| v.into_string().map_err(|_| format!("{option}: not UTF-8"));
        let number = |v: OsString| -> Result<u32, String> {
            let v = v.to_string_lossy().parse();
            v.map_err(|_| format!("{option} needs a number"))
        };
        let seconds = |v| Ok::<_, String>(Duration::from_secs(number(v)?.into()));
        match option.as_str() {
            "--set" => args.set = Some(text(value()?)?),
            "--repo" => args.location.url = text(value()?)?,
            "--passphrase-fd" => args.passphrase_fd = Some(number(value()?)? as RawFd),
            "--series" => args.series = Some(text(value()?)?),
            "--continue" => {
                args.continues = Some([text(value()?)?, text(value()?)?, text(value()?)?]);
            }
            "--name" => args.name = text(value()?)?,
            "--idle" => args.idle = seconds(value()?)?,
            "--look-every" => args.look_every = seconds(value()?)?,
            "--patience" => args.patience = seconds(value()?)?,
            "--allow-ssh" => args.allow_ssh = true,
            "--plain-agreed" => args.plain_agreed = true,
            "--ssh-key" => args.location.ssh_key = Some(value()?.into()),
            "--remote-borg" => args.location.remote_borg = Some(text(value()?)?),
            "--ssh-command" => args.location.ssh_command = Some(text(value()?)?),
            _ => return Err(format!("there is no option {option}")),
        }
    }
    if args.set.is_none() == args.location.url.is_empty() {
        return Err("either --set or --repo is needed".into());
    }
    Ok(args)
}

type IsThere = Box<dyn Fn() -> bool + Send>;

/// For a repository in a folder: the same folder as now. A disk that is mounted anew is another one.
fn folder_is_there(location: &Location) -> IsThere {
    let Some(path) = location.local_path().map(PathBuf::from) else {
        return Box::new(|| true);
    };
    let id = move || std::fs::metadata(&path).map(|m| (m.dev(), m.ino())).ok();
    let first = id();
    Box::new(move || first.is_some() && id() == first)
}

/// Ends this when the desktop session does. A connection to the compositor that says nothing is closed by its end.
fn end_with_session() -> Option<()> {
    let name = PathBuf::from(std::env::var_os("WAYLAND_DISPLAY")?);
    let path = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join(name);
    let mut line = UnixStream::connect(path).ok()?;
    let wait = move || {
        while matches!(line.read(&mut [0; 64]), Ok(1..)) {}
        STOP.store(true, Ordering::Relaxed);
    };
    let thread = std::thread::Builder::new().name("session".into());
    thread.spawn(wait).ok().map(|_| ())
}

fn run(args: Args) -> backups_core::Result<()> {
    let no_home = || Error::Io(std::io::Error::other("no home folder"));
    let dirs = AppDirs::from_env().ok_or_else(no_home)?;
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| Error::Io(std::io::Error::other("XDG_RUNTIME_DIR is not set")))?;

    let mut secrets: Arc<dyn PassphraseSource> = Arc::new(NoPassphrase);
    let mut location = args.location;
    let mut is_there = folder_is_there(&location);
    if let Some(id) = args.set {
        let folders = Folders::from_env().ok_or_else(no_home)?;
        let set = Settings::load(&folders.settings())
            .ok()
            .flatten()
            .and_then(|s| s.sets.into_iter().find(|s| s.id.0 == id))
            .ok_or(Error::NoIndex)?;
        location = set.place.find(&Mounts::read()).ok_or(Error::NotThere)?;
        if !set.unencrypted {
            secrets = Arc::new(Keyring::new(set.id));
        }
        let (place, at) = (set.place, location.clone());
        is_there = Box::new(move || place.is_there(&at, &Mounts::read()));
    }
    if let Some(fd) = args.passphrase_fd {
        // SAFETY: the caller names a descriptor that it opened for this program, and nothing else here uses it.
        secrets = Arc::new(FromFd::new(unsafe { OwnedFd::from_raw_fd(fd) }));
    }
    let mut session = Session::new(dirs.clone(), location.clone(), secrets);
    session.set_patience(args.patience);
    if let Some([ours, host, label]) = &args.continues {
        session.continue_series(ours, (host, label));
    }
    if args.allow_ssh {
        session.allow_ssh();
    }
    let options = Options {
        dirs,
        location,
        label: args.series,
        name: args.name,
        runtime,
        idle: args.idle,
        look_every: args.look_every,
        is_there,
        largest_without_modules: 256 << 20,
        plain_agreed: args.plain_agreed,
        busy_for: Duration::from_secs(10),
    };
    let served = serve(options, session)?;
    let point = match &served {
        Served::Here(mounted) => &mounted.point,
        Served::Elsewhere(point) => point,
    };
    let mut out = std::io::stdout();
    let _ = out.write_all(&[point.as_os_str().as_bytes(), b"\n"].concat());
    let _ = out.flush();
    if let Served::Here(mounted) = served {
        end_with_session();
        let settle = backups_plan::sleep::watch(Arc::downgrade(&mounted.reading), None);
        let _ = mounted.reading.on_asked.set(Box::new(settle));
        let _ = mounted
            .reading
            .on_failed
            .set(Box::new(backups_browse::notify));
        // Whoever waits for the end of the output is not kept waiting.
        // SAFETY: plain calls; nothing is printed from here on.
        unsafe {
            let null = libc::open(c"/dev/null".as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC);
            libc::dup2(null, 1);
        }
        let reading = mounted.reading.clone();
        let why = mounted.run(&STOP);
        let read = reading.bytes_read();
        cosmic_ext_log::debug!(
            "browse-ended",
            "Ended: {why:?}, {read} bytes of contents read"
        );
    }
    Ok(())
}

fn main() -> ExitCode {
    // Contents of files and perhaps the passphrase are in memory: no core dump, and no other program may look.
    // SAFETY: plain calls; the handler only touches an atomic.
    unsafe {
        libc::prctl(libc::PR_SET_DUMPABLE, 0);
        libc::umask(0o077);
        // Pieces of contents are large and come and go. Kept by themselves they go back to the system at once; in the
        // heaps of many threads they would add up to gigabytes.
        libc::mallopt(libc::M_MMAP_THRESHOLD, 128 << 10);
        libc::mallopt(libc::M_ARENA_MAX, 2);
        let handler: extern "C" fn(libc::c_int) = end;
        for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            libc::signal(signal, handler as usize);
        }
    }
    let words: Vec<OsString> = std::env::args_os().skip(1).collect();
    if words.iter().any(|w| w == "--help") {
        answer!("{}", HELP.trim_end());
        return ExitCode::SUCCESS;
    }
    let args = match parse(words.into_iter()) {
        Ok(args) => args,
        Err(e) => {
            say!("{e}\n\n{HELP}");
            return ExitCode::from(2);
        }
    };
    match run(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            cosmic_ext_log::error!(
                "browse-failed",
                "A past backup could not be shown as a folder: {}",
                e.code()
            );
            ExitCode::FAILURE
        }
    }
}
