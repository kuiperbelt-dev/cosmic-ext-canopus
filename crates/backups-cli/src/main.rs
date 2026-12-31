//! `backups`: the command line of the Canopus app, for scripts and tests.

mod args;
mod show;

use backups_core::{answer, say};
use std::io::{IsTerminal, Write};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Instant;

use args::{Args, Command};
use backups_core::{
    AppDirs, Archive, ArchiveState, BackupPath, Cancel, Changes, Error, FromFd, Index, LifeChange,
    Location, PassphraseSource, Progress, Reader, Result, Search, Secret, Series, Session, clock,
};
use show::{bytes, name, time};

const HELP: &str = "\
Usage: backups --repo PLACE [options] COMMAND

Shows what is in the backups of a borg repository. Never changes it.

  index                        read new backups into the index; do this first
  archives                     the backups, newest first
  ls BACKUP [FOLDER]           what is in a folder
  versions PATH                all versions of a file or folder, and what happened to it
  find WORD...                 files by name, also deleted ones
  changes [FOLDER]             what changed in each backup
  cat BACKUP FILE              writes the contents of a file to the output
  info                         the repository, the index and how it is read

BACKUP is a name, the start of an id, or `newest`. A path is `home/ada/x` or `/home/ada/x`.

  --repo PLACE                 as borg writes it; or set BACKUPS_REPO
  --series LABEL               which backups, when there are several kinds; the newest kind if not given
  --passphrase-fd N            read the passphrase from this open file; otherwise it is asked for when needed
  --ssh-key FILE, --ssh-command COMMAND, --remote-borg PROGRAM
  --data FOLDER                keep the index and everything else below this folder
  --limit N                    for find: at most this many (100). For index: read at most this many backups
  --in FOLDER                  for find: only below this folder
  --allow-ssh                  open backups on a server; borg there can write, to finish a backup that was cut off
                               and to remove locks that it takes for left over
  --plain                      allow the plain borg command in place of borg's modules: slow, and borg removes
                               locks that it takes for left over
  --version, --help

In names, bytes that are not text are shown as \\xNN.
";

fn main() -> ExitCode {
    cosmic_ext_log::start_quietly("cosmic-ext-canopus-cli", env!("CARGO_PKG_VERSION"));
    // A closed pipe, as in `backups ls ... | head`, ends the program quietly.
    // SAFETY: no other thread runs yet.
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
    let args = match args::parse(std::env::args_os().skip(1)) {
        Ok(args) => args,
        Err(why) => {
            say!("backups: {why}. See `backups --help`.");
            return ExitCode::from(2);
        }
    };
    match args.command {
        Command::Help => answer!("{}", HELP.trim_end()),
        Command::Version => answer!("backups {}", env!("CARGO_PKG_VERSION")),
        _ => {
            if let Err(e) = run(&args) {
                say!("backups: {e}");
                if matches!(e, Error::NoIndex) {
                    say!("Run `backups index` first.");
                }
                if matches!(e, Error::ModulesUnusable { .. }) {
                    say!("Give --plain to allow it.");
                }
                if matches!(e, Error::SshNotAllowed) {
                    say!("Give --allow-ssh to allow it.");
                }
                return ExitCode::FAILURE;
            }
        }
    }
    ExitCode::SUCCESS
}

/// Asks at the terminal, once, when borg needs it.
struct Ask(std::sync::Mutex<Option<Secret>>);

impl PassphraseSource for Ask {
    fn passphrase(&self, _: &Location) -> Result<Option<Secret>> {
        let mut known = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if known.is_none() && std::io::stdin().is_terminal() {
            *known = Some(show::ask("Passphrase of the backups: ")?);
        }
        Ok(known.clone())
    }
}

struct Job<'a> {
    args: &'a Args,
    dirs: AppDirs,
    location: Location,
}

fn run(args: &Args) -> Result<()> {
    let dirs = match &args.data {
        Some(folder) => AppDirs::below(folder),
        None => {
            AppDirs::from_env().ok_or_else(|| std::io::Error::other("there is no home folder"))?
        }
    };
    let job = Job {
        args,
        dirs,
        location: args.location.clone(),
    };
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    match &args.command {
        Command::Index => job.index()?,
        Command::Archives => job.archives(&mut out)?,
        Command::Ls { backup, folder } => job.ls(&mut out, backup, folder)?,
        Command::Versions(path) => job.versions(&mut out, path)?,
        Command::Find(text) => job.find(&mut out, text)?,
        Command::Changes(folder) => job.changes(&mut out, folder)?,
        Command::Cat { backup, file } => job.cat(&mut out, backup, file)?,
        Command::Info => job.info(&mut out)?,
        Command::Help | Command::Version => {}
    }
    out.flush()?;
    Ok(())
}

impl Job<'_> {
    fn open(&self) -> Result<Index> {
        Index::open(&self.dirs, &self.location)
    }

    fn session(&self) -> Result<Session> {
        let secrets: Arc<dyn PassphraseSource> = match args::passphrase_fd(self.args)? {
            Some(fd) => Arc::new(FromFd::new(fd)),
            None => Arc::new(Ask(None.into())),
        };
        let session = Session::new(self.dirs.clone(), self.location.clone(), secrets);
        if self.args.allow_ssh {
            session.allow_ssh();
        }
        if self.args.plain {
            session.use_command("asked for")?;
        }
        Ok(session)
    }

    /// The series asked for, or the one with the newest backup.
    fn series(&self, index: &Index) -> Result<Series> {
        let all = index.series()?;
        let wanted = self.args.series.as_deref();
        let found = all
            .into_iter()
            .find(|s| wanted.is_none_or(|w| w == s.label));
        found.ok_or_else(|| match wanted {
            Some(w) => std::io::Error::other(format!("no backups are called `{w}`")).into(),
            None => Error::NoIndex,
        })
    }

    fn backup(&self, index: &Index, wanted: &str) -> Result<Archive> {
        if wanted == "newest" {
            let mut all = index.archives(self.series(index)?.id)?;
            all.retain(|a| a.state == ArchiveState::Ready);
            return all.into_iter().next().ok_or(Error::NoIndex);
        }
        let mut found = Vec::new();
        for series in index.series()? {
            for a in index.archives(series.id)? {
                if a.name == wanted {
                    return Ok(a);
                }
                if wanted.len() >= 4 && a.id.to_string().starts_with(wanted) {
                    found.push(a);
                }
            }
        }
        match (found.pop(), found.pop()) {
            (Some(one), None) => Ok(one),
            (Some(_), Some(_)) => {
                Err(std::io::Error::other(format!("several backups start with `{wanted}`")).into())
            }
            _ => Err(std::io::Error::other(format!("there is no backup `{wanted}`")).into()),
        }
    }

    fn index(&self) -> Result<()> {
        let session = self.session()?;
        let start = Instant::now();
        let mut waiting = false;
        // Log lines: no names of files or backups.
        let done = session.update(self.args.limit, &Cancel::new(), &mut |p| match p {
            Progress::WaitingForLock { .. } if waiting => {}
            Progress::WaitingForLock { .. } => {
                waiting = true;
                say!("{} another program is using the backups; waiting", clock());
            }
            Progress::Listed { archives, waiting } => {
                say!("{} {archives} backups, {waiting} to read", clock());
            }
            Progress::Ready { waiting: left, .. } => {
                waiting = false;
                say!(
                    "{} read one, {left} left, {:.1} s",
                    clock(),
                    start.elapsed().as_secs_f64()
                );
            }
            Progress::Failed { code, .. } => say!("{} one could not be read: {code}", clock()),
            Progress::Reading { .. } => {}
        })?;
        say!(
            "{} read {}, removed {}, failed {}, left {}, longest lock {} ms",
            clock(),
            done.indexed,
            done.removed,
            done.failed,
            done.waiting,
            session.longest_hold().as_millis()
        );
        Ok(())
    }

    fn archives(&self, out: &mut dyn Write) -> Result<()> {
        let index = self.open()?;
        for series in index.series()? {
            if self
                .args
                .series
                .as_ref()
                .is_some_and(|s| *s != series.label)
            {
                continue;
            }
            writeln!(
                out,
                "{} on {}, {} backups",
                series.label, series.host, series.archives
            )?;
            for a in index.archives(series.id)? {
                let state = match a.state {
                    ArchiveState::Ready => "",
                    ArchiveState::Waiting => "  (not read yet)",
                    ArchiveState::Failed => "  (cannot be read)",
                };
                writeln!(
                    out,
                    "  {}  {}  {}{state}",
                    &a.id.to_string()[..12],
                    time(a.time),
                    a.name
                )?;
            }
        }
        Ok(())
    }

    fn ls(&self, out: &mut dyn Write, backup: &str, folder: &BackupPath) -> Result<()> {
        let index = self.open()?;
        let archive = self.backup(&index, backup)?;
        for e in index.list(archive.id, folder)? {
            writeln!(out, "{}", show::entry(&e, &name(e.name())))?;
        }
        Ok(())
    }

    fn versions(&self, out: &mut dyn Write, path: &BackupPath) -> Result<()> {
        let index = self.open()?;
        let series = self.series(&index)?;
        let all = index.versions(series.id, path)?;
        if all.versions.is_empty() {
            return Err(Error::NoSuchPath);
        }
        for v in &all.versions {
            let same = if v.same_contents == Some(true) {
                "  same contents"
            } else {
                ""
            };
            writeln!(
                out,
                "{}  in {} backups, {} to {}{same}",
                show::entry(&v.entry, ""),
                v.archives,
                time(v.first_time),
                time(v.last_time)
            )?;
        }
        let life = index.life(series.id, path)?;
        for e in life.events.iter().rev() {
            let what = match e.what {
                LifeChange::AlreadyThere => "there in the oldest backup",
                LifeChange::Added => "added",
                LifeChange::Changed => "changed",
                LifeChange::Touched => "new time, same contents",
                LifeChange::Permissions => "new permissions or owner",
                LifeChange::Replaced => "replaced by another kind of file",
                LifeChange::Deleted => "deleted",
            };
            writeln!(out, "{}  {what}", time(e.time))?;
        }
        if !life.complete {
            writeln!(out, "Older backups are not read yet.")?;
        }
        Ok(())
    }

    fn find(&self, out: &mut dyn Write, text: &str) -> Result<()> {
        let index = self.open()?;
        let results = index.search(&Search {
            text: text.to_string(),
            series: self.series(&index)?.id,
            folder: self.args.folder.clone(),
            limit: self.args.limit.unwrap_or(100),
        })?;
        for f in &results.found {
            let gone = if f.deleted {
                format!("  (deleted, last in {})", time(f.last_time))
            } else {
                String::new()
            };
            writeln!(
                out,
                "{}{gone}",
                show::entry(&f.entry, &name(f.entry.path.as_bytes()))
            )?;
        }
        if results.more {
            writeln!(out, "There are more.")?;
        }
        Ok(())
    }

    fn changes(&self, out: &mut dyn Write, folder: &BackupPath) -> Result<()> {
        let index = self.open()?;
        for m in index.marks(self.series(&index)?.id, folder)? {
            let what = match m.changes {
                Changes::Oldest => "the oldest backup".to_string(),
                Changes::Unknown => "not known yet".to_string(),
                c if !c.any() => "nothing".to_string(),
                Changes::Counted {
                    added,
                    changed,
                    deleted,
                    folders,
                } => {
                    format!(
                        "{added} added, {changed} changed, {deleted} deleted, {folders} folders"
                    )
                }
            };
            writeln!(
                out,
                "{}  {}  {what}",
                &m.archive.to_string()[..12],
                time(m.time)
            )?;
        }
        Ok(())
    }

    fn cat(&self, out: &mut dyn Write, backup: &str, file: &BackupPath) -> Result<()> {
        let index = self.open()?;
        let archive = self.backup(&index, backup)?;
        self.session()?
            .read_file(archive.id, file, None, out, &Cancel::new())?;
        Ok(())
    }

    fn info(&self, out: &mut dyn Write) -> Result<()> {
        writeln!(out, "Place: {}", self.location.url)?;
        match self.open() {
            Ok(index) => {
                let (names, size) = index.size()?;
                let series = index.series()?;
                let archives: usize = series.iter().map(|s| s.archives).sum();
                writeln!(
                    out,
                    "Index: {archives} backups in {} series, {names} names, {}",
                    series.len(),
                    bytes(size)
                )?;
            }
            Err(Error::NoIndex) => writeln!(out, "Index: none")?,
            Err(e) => return Err(e),
        }
        match self.session()?.check(&Cancel::new())? {
            Reader::Modules { borg } => writeln!(out, "Reader: borg {borg}, through its modules")?,
            Reader::Command { borg, why } => {
                writeln!(out, "Reader: borg {borg}, through its command ({why})")?
            }
        }
        Ok(())
    }
}
