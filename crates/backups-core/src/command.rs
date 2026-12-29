//! Reading through the plain `borg` command: for a borg version the helper was not tested with. Slower, because every
//! call reads the whole file list of an archive, and it holds borg's lock for as long as each call takes.
//!
//! `borg list` prints a question mark for each byte of a name that is not UTF-8. Such files are listed that way and can
//! only be extracted with the folder they are in.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::Child;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use crate::exec::{self, Exec, Run};
use crate::giving_way::{GivingWay, Waiter};
use crate::link::{ArchiveInfo, Wait};
use crate::pipe::Pipe;
use crate::store::Row;
use crate::{ArchiveId, BackupPath, Cancel, Error, PassphraseSource, Result, Time};

pub(crate) struct Plain {
    pub exec: Exec,
    pub secrets: Arc<dyn PassphraseSource>,
    pub giving: Arc<GivingWay>,
}

/// How much of borg's messages is kept, in bytes.
const KEEP: u64 = 16 * 1024;

/// A running borg, with its messages collected beside it.
struct Running {
    child: Child,
    messages: std::thread::JoinHandle<String>,
}

impl Running {
    fn start(exec: &Exec, run: &Run, secrets: &dyn PassphraseSource) -> Result<Running> {
        let secret = match run {
            Run::Version => None,
            _ => secrets.passphrase(&exec.location)?,
        };
        let mut child = exec.start(exec.command(run, secret.as_ref())?)?;
        let mut stderr = child.stderr.take().expect("asked for in exec");
        let messages = std::thread::spawn(move || {
            let mut text = Vec::new();
            let _ = (&mut stderr).take(KEEP).read_to_end(&mut text);
            let _ = std::io::copy(&mut stderr, &mut std::io::sink());
            String::from_utf8_lossy(&text).into_owned()
        });
        Ok(Running { child, messages })
    }

    /// Ends borg in the way that lets it release its lock.
    fn stop(mut self) {
        let _ = exec::stop(&mut self.child, Duration::from_secs(2));
    }

    /// The exit code and borg's messages.
    fn finish(mut self, cancel: &Cancel) -> Result<(Option<i32>, String)> {
        let status = loop {
            let some = Duration::from_millis(200);
            match exec::ends_within(&mut self.child, some)? {
                Some(status) => break status,
                None if cancel.is_canceled() => {
                    self.stop();
                    return Err(Error::Canceled);
                }
                None => {}
            }
        };
        Ok((status.code(), self.messages.join().unwrap_or_default()))
    }
}

/// An archive of a list, with its host and user.
type Listed = (ArchiveInfo, String, String);

/// What `borg list --json` printed: the repository's id, and its archives.
pub(crate) fn listed(text: &[u8]) -> Result<(String, Vec<Listed>)> {
    let list: serde_json::Value = serde_json::from_slice(text).map_err(|_| garbled())?;
    let id = list["repository"]["id"].as_str().ok_or_else(garbled)?;
    let archives = list["archives"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|a| {
            let info = ArchiveInfo {
                name: a["name"].as_str()?.to_string(),
                id: a["id"].as_str()?.parse().ok()?,
                time: iso_time(a["start"].as_str()?)?,
                end: a["end"].as_str().and_then(iso_time),
            };
            Some((
                info,
                a["hostname"].as_str()?.into(),
                a["username"].as_str()?.into(),
            ))
        })
        .collect::<Option<_>>()
        .ok_or_else(garbled)?;
    Ok((id.to_string(), archives))
}

/// The version of the installed borg, when it is one whose commands this module knows.
pub(crate) fn version(exec: &Exec) -> Result<String> {
    let mut running = Running::start(exec, &Run::Version, &crate::NoPassphrase)?;
    let mut text = String::new();
    let mut out = running.child.stdout.take().expect("asked for in exec");
    out.read_to_string(&mut text)?;
    running.finish(&Cancel::new())?;
    let version = text.trim().trim_start_matches("borg ").to_string();
    if known(&version) {
        Ok(version)
    } else {
        Err(Error::BorgUnsupported { version })
    }
}

/// The version of the installed borg, when it is one that can write.
pub(crate) fn writing_version(exec: &Exec) -> Result<String> {
    let version = version(exec)?;
    match since(&version, 4) {
        true => Ok(version),
        false => Err(Error::BorgUnsupported { version }),
    }
}

/// Borg 1.2 and later, but not 2.
fn known(version: &str) -> bool {
    since(version, 2)
}

/// Borg 1, from this minor version on.
fn since(version: &str, least: u32) -> bool {
    let mut parts = version.split('.').map(|p| p.parse::<u32>().ok());
    matches!((parts.next().flatten(), parts.next().flatten()), (Some(1), Some(minor)) if minor >= least)
}

/// What went wrong, in borg's words: the last line of its messages. After a crash that is the one before the lines about
/// the computer, which begin with `Platform:`.
pub(crate) fn last_words(messages: &str) -> String {
    messages
        .lines()
        .take_while(|l| !l.starts_with("Platform:"))
        .filter(|l| !l.trim().is_empty())
        .last()
        .unwrap_or_default()
        .to_string()
}

/// Whether a reader has what it wants before borg is at its end.
enum Read1<T> {
    All(T),
    Enough(T),
}

impl Plain {
    /// Runs borg until it gets past the lock. `work` reads its output.
    fn run<T>(
        &self,
        run: &Run,
        wait: &Wait,
        work: impl FnMut(&mut dyn Read) -> Result<Read1<T>>,
    ) -> Result<(T, Option<i32>, String)> {
        let mut waiter = self.giving.waiter(wait.long);
        let done = self.run_past_lock(&mut waiter, run, wait, work)?;
        waiter.got_in();
        Ok(done)
    }

    fn run_past_lock<T>(
        &self,
        waiter: &mut Waiter,
        run: &Run,
        wait: &Wait,
        mut work: impl FnMut(&mut dyn Read) -> Result<Read1<T>>,
    ) -> Result<(T, Option<i32>, String)> {
        let start = SystemTime::now();
        loop {
            if wait.cancel.is_canceled() {
                return Err(Error::Canceled);
            }
            if self.giving.asleep() {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
            let mut running = Running::start(&self.exec, run, &*self.secrets)?;
            let out = running.child.stdout.take().expect("asked for in exec");
            let mut out = Pipe::new(out, Duration::ZERO)?;
            out.heed(Some(wait.cancel));
            let done = match work(&mut out) {
                Ok(Read1::All(done)) => done,
                Ok(Read1::Enough(done)) => {
                    running.stop();
                    return Ok((done, Some(0), String::new()));
                }
                Err(e) => {
                    let canceled = wait.cancel.is_canceled();
                    if canceled {
                        self.exec.end_line(); // It may be what borg is waiting for.
                    }
                    running.stop();
                    return Err(if canceled { Error::Canceled } else { e });
                }
            };
            let (code, messages) = running.finish(wait.cancel)?;
            // Codes from 100 on are warnings about single files.
            if code.is_some_and(|c| c <= 1 || (100..128).contains(&c)) {
                return Ok((done, code, messages));
            }
            if code != Some(73) {
                return Err(cause(
                    code,
                    messages,
                    self.exec.location.remote_borg.as_deref(),
                ));
            }
            (wait.notice)(start);
            let pause = waiter.locked_out();
            if wait
                .at_most
                .is_some_and(|m| start.elapsed().unwrap_or_default() >= m)
            {
                return Err(Error::Busy);
            }
            let end = Instant::now() + pause;
            while Instant::now() < end && !wait.cancel.is_canceled() {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }

    /// The archives, each with its host and user.
    pub fn archives(&self, wait: &Wait) -> Result<Vec<Listed>> {
        let (text, _, _) = self.run(&Run::ListArchives, wait, |out| {
            let mut text = Vec::new();
            out.read_to_end(&mut text)?;
            Ok(Read1::All(text))
        })?;
        listed(&text).map(|(_, archives)| archives)
    }

    /// Calls `each` for every entry of an archive.
    pub fn files(
        &self,
        archive: &str,
        wait: &Wait,
        each: &mut dyn FnMut(Row) -> Result<()>,
    ) -> Result<()> {
        let run = Run::ListFiles {
            archive: archive.to_string(),
        };
        self.run(&run, wait, |out| {
            let mut out = BufReader::with_capacity(1 << 18, out);
            let mut fields: [Vec<u8>; 10] = Default::default();
            let mut n = 0u64;
            loop {
                n += 1;
                if n.is_multiple_of(1024) && wait.cancel.is_canceled() {
                    return Err(Error::Canceled);
                }
                for (i, field) in fields.iter_mut().enumerate() {
                    field.clear();
                    out.read_until(0, field)?;
                    match field.pop() {
                        Some(0) => {}
                        None if i == 0 => return Ok(Read1::All(())),
                        _ => return Err(garbled()),
                    }
                }
                each(row(&fields).ok_or_else(garbled)?)?;
            }
        })?;
        Ok(())
    }

    /// The contents of one file, up to `limit` bytes.
    pub fn read_file(
        &self,
        archive: &str,
        path: &BackupPath,
        limit: u64,
        into: &mut dyn Write,
        wait: &Wait,
    ) -> Result<u64> {
        let run = Run::ReadFile {
            archive: archive.to_string(),
            path: path.clone(),
        };
        let (done, _, _) = self.run(&run, wait, |out| {
            let mut piece = vec![0; 1 << 16];
            let mut done = 0;
            loop {
                if wait.cancel.is_canceled() {
                    return Err(Error::Canceled);
                }
                let want = piece
                    .len()
                    .min(usize::try_from(limit - done).unwrap_or(usize::MAX));
                if want == 0 {
                    return Ok(Read1::Enough(done));
                }
                let n = out.read(&mut piece[..want])?;
                if n == 0 {
                    return Ok(Read1::All(done));
                }
                into.write_all(&piece[..n])?;
                done += n as u64;
            }
        })?;
        Ok(done)
    }

    /// Extracts below `into`. Returns borg's warnings about single files.
    pub fn extract(
        &self,
        archive: &str,
        paths: &[BackupPath],
        into: &Path,
        wait: &Wait,
    ) -> Result<Vec<String>> {
        let mut warnings = Vec::new();
        for paths in paths.chunks(200) {
            let run = Run::Extract {
                archive: archive.to_string(),
                paths: paths.to_vec(),
                into: into.to_path_buf(),
            };
            let (_, code, messages) = self.run(&run, wait, |out| {
                std::io::copy(out, &mut std::io::sink())?;
                Ok(Read1::All(()))
            })?;
            if code != Some(0) {
                warnings.extend(messages.lines().map(String::from));
            }
        }
        Ok(warnings)
    }
}

fn garbled() -> Error {
    Error::Borg {
        code: None,
        message: "borg's list made no sense".into(),
    }
}

/// One entry from the fields of `LIST_FORMAT`.
fn row(f: &[Vec<u8>; 10]) -> Option<Row<'_>> {
    let text = |i: usize| std::str::from_utf8(&f[i]).ok();
    let (mode, hard_link) = mode_bits(&f[0])?;
    let symlink = mode & libc::S_IFMT == libc::S_IFLNK;
    Some(Row {
        path: &f[9],
        mode,
        uid: text(1)?.parse::<i64>().ok()? as u32,
        gid: text(2)?.parse::<i64>().ok()? as u32,
        user: &f[3],
        group: &f[4],
        size: text(5)?.parse().ok()?,
        mtime: iso_time(text(6)?)?.0,
        data: symlink.then_some(&f[7][..]),
        first_name: hard_link.then_some(&f[7][..]),
        hard_link,
        damaged: f[8] == b"broken",
        extra: b"",
        whole: false,
    })
}

/// `drwxr-xr-x` as numbers; `h` in front stands for a further name of a file.
fn mode_bits(text: &[u8]) -> Option<(u32, bool)> {
    let t: &[u8; 10] = text.try_into().ok()?;
    let kind = match t[0] {
        b'-' | b'h' => libc::S_IFREG,
        b'd' => libc::S_IFDIR,
        b'l' => libc::S_IFLNK,
        b'p' => libc::S_IFIFO,
        b'c' => libc::S_IFCHR,
        b'b' => libc::S_IFBLK,
        b's' => libc::S_IFSOCK,
        _ => return None,
    };
    let mut bits = 0;
    for (i, c) in t[1..].iter().enumerate() {
        let bit = 0o400 >> i;
        let special = [0o4000, 0o2000, 0o1000][i / 3];
        bits |= match c {
            b'-' => 0,
            b's' | b't' => bit | special,
            b'S' | b'T' => special,
            _ => bit,
        };
    }
    Some((kind | bits, t[0] == b'h'))
}

/// `2027-01-24T11:00:00.123456`, UTC. The fraction may be missing.
pub(crate) fn iso_time(text: &str) -> Option<Time> {
    let (date, time) = text.trim_end_matches("+00:00").split_once('T')?;
    let mut d = date.split('-').map(|p| p.parse::<i64>().ok());
    let (y, m, day) = (d.next()??, d.next()??, d.next()??);
    let (time, fraction) = time.split_once('.').unwrap_or((time, ""));
    let mut t = time.split(':').map(|p| p.parse::<i64>().ok());
    let secs = t.next()?? * 3600 + t.next()?? * 60 + t.next()??;
    let nanos: i64 = format!("{fraction:0<9}").get(..9)?.parse().ok()?;
    let whole = (days(y, m, day) * 86_400 + secs).saturating_mul(1_000_000_000);
    Some(Time(whole.saturating_add(nanos)))
}

/// Days from 1970-01-01 to a date of the Gregorian calendar.
fn days(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let (era, year) = (y.div_euclid(400), y.rem_euclid(400));
    let day = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    era * 146_097 + year * 365 + year / 4 - year / 100 + day - 719_468
}

/// The cause behind an exit code of borg (`BORG_EXIT_CODES=modern`).
/// `borg` is the borg program on a server, where one is set for the place.
pub(crate) fn cause(code: Option<i32>, messages: String, borg: Option<&str>) -> Error {
    let last = last_words(&messages);
    match code {
        Some(13 | 18) => Error::NotThere,
        Some(14) => Error::Full,
        Some(11 | 15 | 16) => Error::NotARepository { detail: last },
        Some(21 | 72) => Error::NoPermission { detail: last },
        Some(83) => not_allowed(last),
        Some(84) => Error::ServerBorgTooOld { detail: last },
        Some(31) => Error::NoSuchArchive(ArchiveId([0; 32])),
        Some(40..=42 | 44) => Error::KeyMissing,
        Some(50 | 51) => Error::PassphraseNeeded,
        Some(52 | 53) => Error::PassphraseWrong,
        Some(60..=64 | 96..=98) => Error::NotTrusted { detail: last },
        Some(73) => Error::Busy,
        Some(80 | 81 | 87) => connection(&messages, last, borg),
        Some(17 | 90..=95) => Error::Damaged { detail: last },
        _ => Error::Borg {
            code,
            message: last,
        },
    }
}

/// From borg's "Repository path not allowed: FOLDER".
pub(crate) fn not_allowed(detail: String) -> Error {
    let folder = detail
        .split_once("path not allowed: ")
        .map(|(_, folder)| folder.trim().to_string())
        .filter(|folder| folder != "(unknown)")
        .unwrap_or_default();
    Error::ServerFolderNotAllowed { folder, detail }
}

/// Why SSH ended, by what it printed.
pub(crate) fn connection(printed: &str, detail: String, borg: Option<&str>) -> Error {
    let said = |words: &[&str]| {
        let line = printed
            .lines()
            .find(|l| words.iter().any(|w| l.contains(w)))?;
        Some(line.trim().trim_start_matches("Remote: ").to_string())
    };
    // A changed key is also told as a failed check, and may name other troubles after it.
    let identity = ["REMOTE HOST IDENTIFICATION", "Host key verification failed"];
    if let Some(detail) = said(&identity) {
        return Error::ServerUnknown { detail };
    }
    // As SSH writes it. Borg says "Permission denied" of single files that it may not read, too.
    let refused = [
        "Permission denied (",
        "Permission denied, please try again",
        "Too many authentication failures",
    ];
    if let Some(detail) = said(&refused) {
        return Error::ServerRefused { detail };
    }
    // As bash, dash, BusyBox, zsh, fish and csh say it, and as SSH says it of a borg named by its path.
    const NO_BORG: [&str; 5] = [
        "{}: command not found",
        "{}: not found",
        "command not found: {}",
        "unknown command: {}",
        "{}: no such file or directory",
    ];
    // The program as a shell names it: in full, or by its file alone.
    let file = borg.and_then(|b| b.rsplit('/').next());
    let ends: Vec<String> = [Some("borg"), borg, file]
        .into_iter()
        .flatten()
        .filter(|name| !name.is_empty())
        .flat_map(|name| NO_BORG.map(|said| said.replace("{}", &name.to_lowercase())))
        .collect();
    // csh puts a period at the end, and writes "Command".
    let without = printed.lines().map(str::trim).find(|l| {
        let l = l.trim_end_matches('.').to_lowercase();
        ends.iter().any(|end| l.ends_with(end))
    });
    match without {
        Some(line) => Error::ServerWithoutBorg {
            detail: line.trim_start_matches("Remote: ").to_string(),
        },
        None => Error::ServerAway { detail },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_not_about_signing_in_is_not_called_refused() {
        let said = "Repository path not allowed: /backup/new";
        match cause(Some(83), format!("{said}\n"), None) {
            Error::ServerFolderNotAllowed { folder, detail } => {
                assert_eq!((folder.as_str(), detail.as_str()), ("/backup/new", said));
            }
            other => panic!("{other:?}"),
        }
        let unnamed = not_allowed("Repository path not allowed: (unknown)".into());
        assert!(
            matches!(unnamed, Error::ServerFolderNotAllowed { folder, .. } if folder.is_empty())
        );
        for (code, error) in [
            (21, "no-permission"),
            (52, "passphrase-wrong"),
            (53, "passphrase-wrong"),
            (72, "no-permission"),
            (84, "server-borg-too-old"),
        ] {
            assert_eq!(cause(Some(code), "x".into(), None).code(), error, "{code}");
        }
    }

    #[test]
    fn times_as_borg_prints_them() {
        assert_eq!(iso_time("1970-01-01T00:00:01"), Some(Time(1_000_000_000)));
        assert_eq!(
            iso_time("2027-03-09T14:00:00.123456"),
            Some(Time(1_804_600_800_123_456_000))
        );
        assert_eq!(
            iso_time("1969-12-31T23:59:59.000000"),
            Some(Time(-1_000_000_000))
        );
        assert_eq!(
            iso_time("2024-02-29T00:00:00"),
            Some(Time(1_709_164_800_000_000_000))
        );
        assert_eq!(iso_time("yesterday"), None);
    }

    #[test]
    fn permissions_as_borg_prints_them() {
        assert_eq!(mode_bits(b"-rw-r--r--"), Some((0o100644, false)));
        assert_eq!(mode_bits(b"hrwxr-x---"), Some((0o100750, true)));
        assert_eq!(mode_bits(b"drwxrwxrwt"), Some((0o041777, false)));
        assert_eq!(mode_bits(b"-rwsr-Sr-T"), Some((0o107744, false)));
        assert_eq!(mode_bits(b"lrwxrwxrwx"), Some((0o120777, false)));
        assert_eq!(mode_bits(b"short"), None);
    }

    #[test]
    fn why_a_connection_ended() {
        let e = connection(
            "Remote: ada@nas: Permission denied (publickey).\n",
            String::new(),
            None,
        );
        assert!(
            matches!(e, Error::ServerRefused { detail } if detail == "ada@nas: Permission denied (publickey).")
        );
        let e = connection(
            "Remote: Host key verification failed.\n",
            String::new(),
            None,
        );
        assert!(
            matches!(e, Error::ServerUnknown { detail } if detail == "Host key verification failed.")
        );
        let e = connection("ssh: Could not resolve hostname nas", "x".into(), None);
        assert!(matches!(e, Error::ServerAway { .. }));
        for said in [
            "Remote: bash: line 1: borg: command not found",
            "Remote: bash: borg: command not found",
            "Remote: sh: 1: borg: not found",
            "ash: borg: not found",
            "zsh:1: command not found: borg",
            "Remote: fish: Unknown command: borg",
            "bash: line 1: /opt/bin/borg: No such file or directory",
            "borg: Command not found.",
        ] {
            let printed = format!("Remote: hello\n{said}\nConnection closed by remote host\n");
            let e = connection(&printed, "x".into(), None);
            assert!(
                matches!(e, Error::ServerWithoutBorg { .. }),
                "{said}: {e:?}"
            );
        }
        for (said, set) in [
            ("sh: /opt/borg-1.4: not found", "/opt/borg-1.4"),
            ("sh: 1: borg1: not found", "borg1"),
            ("bk: Command not found.", "/usr/local/bin/bk"),
        ] {
            let e = connection(said, "x".into(), Some(set));
            assert!(
                matches!(e, Error::ServerWithoutBorg { .. }),
                "{said}: {e:?}"
            );
            let e = connection(said, "x".into(), None);
            assert!(matches!(e, Error::ServerAway { .. }), "{said}: {e:?}");
        }
        for said in [
            "Warning: Identity file /home/ada/.ssh/borg not accessible: No such file or directory.",
            "bash: notborg.sh: command not found",
            "ssh: connect to host borg port 22: Connection refused",
            // Borg, of a single file that it may not read.
            "/home/ada/db: open: [Errno 13] Permission denied: 'db'",
        ] {
            let e = connection(said, "x".into(), None);
            assert!(matches!(e, Error::ServerAway { .. }), "{said}: {e:?}");
        }
        let e = connection(
            "borg: command not found\nPermission denied (publickey).",
            "x".into(),
            None,
        );
        assert!(matches!(e, Error::ServerRefused { .. }));
    }
}
