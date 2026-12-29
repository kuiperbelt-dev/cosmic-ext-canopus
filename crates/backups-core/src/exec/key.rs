//! A key of the app's own for one place on a server, for backups that nobody is there to type a password for.
//!
//! The private half is in the app's data, not in `~/.ssh`. The public half goes to the server's `authorized_keys`
//! over SSH, signed in once with the password, and may only run `borg serve` for one folder.
//!
//! The password reaches SSH through a pipe with a name (`SSH_ASKPASS`): it is in no argument, environment variable
//! or file.

use std::ffi::{CString, OsStr, OsString};
use std::fs;
use std::io::{self, Write as _};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

use sha2::{Digest as _, Sha256};

use super::limited::to_the_end;
use super::{Exec, LIMITS, no_core_dump, quote};
use crate::command::connection;
use crate::location::Server;
use crate::{Cancel, Error, Location, Secret};

/// The folder of the app's own keys, below the app's data.
pub(super) const KEYS: &str = "ssh-keys";

/// How this computer gets in at a server without a password.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignIn {
    /// With the keys there are, also when nobody is logged in to unlock them.
    Works,
    /// Only with a key that the SSH agent holds: a backup by itself may not get it.
    NeedsAgent,
}

/// Why the app's key was not put on the server.
#[derive(Debug)]
pub enum KeyError {
    /// The server did not take the password.
    WrongPassword,
    /// The server does not ask for a password, so there is no way to sign in from here.
    NoPasswordLogin,
    /// A computer on the way asks under the same name as the server, so the password could reach it.
    JumpAlike,
    /// The server asks for something besides the password, such as a code.
    AsksForMore,
    /// The server is away, or unknown, or the like.
    Server(Error),
    /// `~/.ssh/authorized_keys` on the server cannot be read or written, or the home folder is not there. Nothing
    /// was changed.
    NotWritable,
    /// The server has no folder of this name, nor the one above it: it shows its folders to file programs under other paths than to its
    /// shell, as some network drives do. Nothing was changed.
    OtherPath,
    /// The folder's name, or the borg program's, cannot be written into the list of keys.
    FolderName,
    /// The server's disk took no more. The list of keys is as it was.
    Full,
    /// The server does not let this account run commands, or has no usual shell. What SSH printed last.
    NoShell(String),
    /// The key is on the server, which still does not take it: it keeps its keys somewhere else, or finds the
    /// permissions of the home folder too open.
    StillRefused,
    /// Something on this computer failed.
    Local(io::Error),
}

impl From<io::Error> for KeyError {
    fn from(error: io::Error) -> Self {
        KeyError::Local(error)
    }
}

impl std::fmt::Display for KeyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            KeyError::WrongPassword => f.write_str("the server did not take the password"),
            KeyError::NoPasswordLogin => f.write_str("the server does not take a password"),
            KeyError::JumpAlike => {
                f.write_str("a computer on the way asks under the server's name")
            }
            KeyError::AsksForMore => f.write_str("the server asks for more than a password"),
            KeyError::Server(e) => e.fmt(f),
            KeyError::NotWritable => f.write_str("authorized_keys cannot be changed"),
            KeyError::OtherPath => f.write_str("the server has no folder of this name"),
            KeyError::FolderName => f.write_str("a folder name that cannot be written down"),
            KeyError::Full => f.write_str("the server's disk may be full"),
            KeyError::NoShell(said) => write!(f, "the server ran no command: {said}"),
            KeyError::StillRefused => f.write_str("the server does not take the new key"),
            KeyError::Local(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for KeyError {}

impl Exec {
    /// Where the key for this place is that may run `serve` there, whether it was made yet or not. A server goes
    /// by the line of a key, so another folder or borg program takes another key.
    fn own_key(&self, serve: &str) -> PathBuf {
        let name = Sha256::digest(format!("{}\0{serve}", self.location.key()));
        let name: String = name[..12].iter().map(|b| format!("{b:02x}")).collect();
        self.dirs.data.join(KEYS).join(name)
    }

    pub(crate) fn sign_in(&self) -> Result<SignIn, Error> {
        if !self.ssh_allowed.load(Ordering::Relaxed) {
            return Err(Error::SshNotAllowed);
        }
        let ask = |options: &[&OsStr]| {
            let ended = self
                .run_ssh(options, Some("true"))
                .ok_or_else(|| io::Error::other("ssh could not be started for this address"))?;
            // 255 is SSH's own. Anything else came from the server, which therefore let this computer in.
            match ended.status.code() {
                Some(255) | None => {
                    let said = String::from_utf8_lossy(&ended.stderr).into_owned();
                    let last = last_line(&said);
                    Err(connection(&said, last, None))
                }
                Some(_) => Ok(()),
            }
        };
        ask(&[])?;
        match ask(&[OsStr::new("-o"), OsStr::new("IdentityAgent=none")]) {
            Ok(()) => Ok(SignIn::Works),
            Err(Error::ServerRefused { .. }) => Ok(SignIn::NeedsAgent),
            Err(e) => Err(e),
        }
    }

    /// Makes the key for this place if there is none, puts its public half on the server and signs in with it.
    /// Answers with the private key, for `Location::ssh_key`. `folder` is what the key may reach, as the server
    /// names it. `cancel` ends the signing in; a line that the server has taken by then stays.
    pub(crate) fn install_key(
        &self,
        password: &Secret,
        folder: &str,
        cancel: &Cancel,
    ) -> Result<PathBuf, KeyError> {
        if !self.ssh_allowed.load(Ordering::Relaxed) {
            return Err(KeyError::Server(Error::SshNotAllowed));
        }
        let server = Server::parse(&self.location.url)
            .filter(|_| self.location.is_remote() && self.location.ssh_command.is_none())
            .ok_or_else(|| io::Error::other("not an address of a server"))?;
        let folder = server_folder(folder).ok_or(KeyError::FolderName)?;
        let serve = serve_command(self.location.remote_borg.as_deref(), &folder)
            .ok_or(KeyError::FolderName)?;
        let private = self.own_key(&serve);
        let public = self.whole_key(&private)?;
        let script = install_script(&entry(&serve, &public), &public, &folder)
            .ok_or_else(|| io::Error::other("a key that makes no sense"))?;
        self.run_with_password(&server, password, &script, cancel)?;
        self.try_key(&private)?;
        Ok(private)
    }

    /// The public half of the user's own key at `private`, which is made first if there is none. Never over a key.
    pub(super) fn make_key(&self, private: &Path) -> io::Result<String> {
        let public = public_half(private);
        if !private.exists() && !public.exists() {
            if let Some(folder) = private.parent() {
                super::private_dir(folder)?;
            }
            // The user's general key: named after them, as ssh-keygen does by itself.
            self.keygen(&["-t", "ed25519", "-N", ""], private)?;
        }
        fs::read_to_string(public).map(|k| k.trim().to_string())
    }

    /// The public half of a key of the app's own, which is made first, or made whole where a half is missing.
    fn whole_key(&self, private: &Path) -> io::Result<String> {
        let public = public_half(private);
        if !(private.exists() && public.exists()) {
            let folder = private
                .parent()
                .ok_or_else(|| io::Error::other("no folder"))?;
            super::private_dir(folder)?;
            let again = private
                .exists()
                .then(|| self.keygen(&["-y", "-P", ""], private));
            match again {
                Some(Ok(said)) => write_new(&public, &said)?,
                // No private half, or one that no public half comes out of: nothing gets in with it.
                _ => self.new_pair(private)?,
            }
        }
        fs::read_to_string(public).map(|k| k.trim().to_string())
    }

    /// A pair in place of whatever half is at `private`. Made under another name, so that there is never a part of
    /// a key under this one. The private half comes last: with it, both are there.
    fn new_pair(&self, private: &Path) -> io::Result<()> {
        let mut name = OsString::from(".new-");
        name.push(private.file_name().unwrap_or_default());
        let new = private.with_file_name(name);
        let new_public = public_half(&new);
        // ssh-keygen asks before it writes over a file.
        let _ = fs::remove_file(&new);
        let _ = fs::remove_file(&new_public);
        self.keygen(
            &["-t", "ed25519", "-N", "", "-C", "cosmic-ext-canopus"],
            &new,
        )?;
        for half in [&new, &new_public] {
            fs::File::open(half)?.sync_all()?;
        }
        match fs::remove_file(private) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        fs::rename(new_public, public_half(private))?;
        fs::rename(new, private)
    }

    /// Runs `ssh-keygen` on the key at `file`, and answers with what it printed.
    fn keygen(&self, options: &[&str], file: &Path) -> io::Result<Vec<u8>> {
        let mut make = Command::new("ssh-keygen");
        make.arg("-q").args(options).arg("-f").arg(file);
        self.run_quietly(make)
            .filter(|out| out.status.success())
            .map(|out| out.stdout)
            .ok_or_else(|| io::Error::other("no key could be made"))
    }

    /// Signs in with nothing but the app's own key.
    fn try_key(&self, private: &Path) -> Result<(), KeyError> {
        let mut location = self.location.clone();
        location.ssh_key = Some(private.to_path_buf());
        let mut exec = Exec::new(location, self.dirs.clone(), self.env.clone());
        exec.patience = self.patience;
        exec.allow_ssh();
        let ended = exec
            .run_ssh(&[], Some("true"))
            .ok_or_else(|| io::Error::other("no ssh"))?;
        // Without a code SSH was ended for taking too long.
        if ended.status.code().is_some_and(|code| code != 255) {
            return Ok(());
        }
        let said = String::from_utf8_lossy(&ended.stderr).into_owned();
        match connection(&said, last_line(&said), None) {
            Error::ServerRefused { .. } => Err(KeyError::StillRefused),
            e => Err(KeyError::Server(e)),
        }
    }

    /// Runs `script` in the server's `sh`, signed in with the password.
    fn run_with_password(
        &self,
        server: &Server,
        password: &Secret,
        script: &[u8],
        cancel: &Cancel,
    ) -> Result<(), KeyError> {
        let secret = password.expose();
        // One line, and no more than a pipe takes at once.
        if secret.len() >= libc::PIPE_BUF || secret.iter().any(|b| matches!(b, b'\n' | b'\0')) {
            return Err(KeyError::WrongPassword);
        }
        let host = server.host.trim_start_matches('[').trim_end_matches(']');
        let target = match server.user {
            Some(user) => format!("{user}@{host}"),
            None => host.to_string(),
        };
        // SSH asks with the name that its settings give the server: `HostName`, or `HostKeyAlias` where set.
        let client = self
            .client()
            .ok_or_else(|| io::Error::other("ssh does not say how it would connect"))?;
        let names: Vec<&str> = [Some(host), Some(&client.hostname), client.alias.as_deref()]
            .into_iter()
            .flatten()
            .collect();
        if let Some(jump) = &client.jump
            && self.jumps_through_alike(jump, &client.user, &names)?
        {
            return Err(KeyError::JumpAlike);
        }
        let runtime = self.var("XDG_RUNTIME_DIR");
        let ask = AskPass::new(runtime, &self.dirs.data, &client.user, &names, secret)?;
        let mut ssh = Command::new("ssh");
        // Never a password to a server that is not known for certain, nor through a connection that is shared.
        for option in [
            "BatchMode=no",
            "StrictHostKeyChecking=yes",
            "PubkeyAuthentication=no",
            "PreferredAuthentications=password,keyboard-interactive",
            "NumberOfPasswordPrompts=1",
            "ControlMaster=no",
            "ControlPath=none",
            "ForwardAgent=no",
            "ForwardX11=no",
            "ClearAllForwardings=yes",
            "PermitLocalCommand=no",
        ] {
            ssh.args(["-o", option]);
        }
        ssh.args(LIMITS.split_whitespace());
        if let Some(port) = server.port {
            ssh.args(["-p", port]);
        }
        ssh.args(["-T", "--", &target, "sh -s"]);
        ssh.envs(self.env.iter().map(|(name, value)| (name, value)));
        ssh.env("LC_ALL", "C.UTF-8")
            .env("SSH_ASKPASS", &ask.program)
            .env("SSH_ASKPASS_REQUIRE", "force");
        ssh.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // SAFETY: only async-signal-safe calls between fork and exec. Without a terminal SSH asks the program.
        unsafe {
            ssh.pre_exec(|| {
                libc::setsid();
                no_core_dump();
                Ok(())
            });
        }
        if cancel.is_canceled() {
            return Err(io::Error::other("canceled").into());
        }
        let ended = to_the_end(self.start(ssh)?, script, self.patience, cancel)?;
        let asked = ask.was_asked();
        let more = ask.asked_for_more();
        let out = String::from_utf8_lossy(&ended.stdout);
        let said = String::from_utf8_lossy(&ended.stderr).into_owned();
        match ended.status.code() {
            Some(0) if out.lines().any(|l| l == DONE) => Ok(()),
            Some(NOT_WRITABLE) => Err(KeyError::NotWritable),
            Some(FULL) => Err(KeyError::Full),
            Some(OTHER_PATH) => Err(KeyError::OtherPath),
            Some(255) | None if more => Err(KeyError::AsksForMore),
            Some(255) | None => Err(match connection(&said, last_line(&said), None) {
                Error::ServerRefused { .. } if asked => KeyError::WrongPassword,
                Error::ServerRefused { .. } => KeyError::NoPasswordLogin,
                e => KeyError::Server(e),
            }),
            // Some accounts say why on the usual output.
            _ => Err(KeyError::NoShell(match last_line(&said) {
                said if said.is_empty() => last_line(&out),
                said => said,
            })),
        }
    }
}

impl Exec {
    /// Whether SSH would ask for a password of one of the computers in `jump` with `user` and one of `names`, as
    /// it does for the server. Each is taken as this computer's SSH settings take it, its own way there included.
    fn jumps_through_alike(&self, jump: &str, user: &str, names: &[&str]) -> io::Result<bool> {
        let hops = |list: &str| -> Vec<String> { list.split(',').map(str::to_string).collect() };
        let mut left = hops(jump);
        let mut looked = 0;
        while let Some(hop) = left.pop() {
            looked += 1;
            if looked > 16 {
                return Err(io::Error::other("too many computers on the way"));
            }
            let hop = hop.strip_prefix("ssh://").unwrap_or(&hop);
            let url = format!("ssh://{}/.", hop.trim_end_matches('/'));
            let mut exec = Exec::new(Location::new(url), self.dirs.clone(), self.env.clone());
            exec.patience = self.patience;
            exec.allow_ssh();
            let client = exec
                .client()
                .ok_or_else(|| io::Error::other("ssh does not say how it would connect"))?;
            let alike = [Some(&client.hostname), client.alias.as_ref()]
                .into_iter()
                .flatten()
                .any(|own| names.iter().any(|n| n.eq_ignore_ascii_case(own)));
            if alike && client.user == user {
                return Ok(true);
            }
            if let Some(more) = &client.jump {
                left.extend(hops(more));
            }
        }
        Ok(false)
    }
}

fn public_half(private: &Path) -> PathBuf {
    let mut name = private.as_os_str().to_owned();
    name.push(".pub");
    PathBuf::from(name)
}

/// The whole of `text` under `path`, or nothing there.
fn write_new(path: &Path, text: &[u8]) -> io::Result<()> {
    let mut new = path.as_os_str().to_owned();
    new.push(".new");
    let new = PathBuf::from(new);
    let mut file = fs::File::create(&new)?;
    file.write_all(text)?;
    file.sync_all()?;
    fs::rename(new, path)
}

fn last_line(said: &str) -> String {
    let last = said.lines().map(str::trim).rfind(|l| !l.is_empty());
    last.unwrap_or_default().to_string()
}

/// A folder that only the user can open, with a program that answers SSH's question for the password of `user` at
/// one of `hosts`, the names of one server, once. The password waits in a named pipe, which is memory; everything goes when this does.
struct AskPass {
    folder: PathBuf,
    program: PathBuf,
    /// Keeps what was written in the pipe.
    _pipe: fs::File,
}

impl AskPass {
    fn new(
        runtime: Option<OsString>,
        data: &Path,
        user: &str,
        hosts: &[&str],
        password: &[u8],
    ) -> io::Result<AskPass> {
        static MADE: AtomicU32 = AtomicU32::new(0);
        let base = runtime.map(PathBuf::from).filter(|p| p.is_dir());
        let base = match base {
            Some(base) => base,
            None => {
                super::private_dir(data)?;
                data.to_path_buf()
            }
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        let folder = base.join(format!(
            "backups-ask-{}-{}-{}",
            std::process::id(),
            MADE.fetch_add(1, Ordering::Relaxed),
            now.subsec_nanos()
        ));
        // Fails when something is there already.
        fs::DirBuilder::new().mode(0o700).create(&folder)?;
        let pipe = folder.join("password");
        let program = folder.join("ask");
        let ready = (|| {
            let name = CString::new(pipe.as_os_str().as_bytes())?;
            // SAFETY: the name ends in NUL.
            if unsafe { libc::mkfifo(name.as_ptr(), 0o600) } != 0 {
                return Err(io::Error::last_os_error());
            }
            // Open both ways, a pipe takes what is written without a reader.
            let mut open = fs::OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(&pipe)?;
            open.write_all(password)?;
            open.write_all(b"\n")?;
            fs::write(&program, ask_script(&folder, user, hosts))?;
            fs::set_permissions(&program, fs::Permissions::from_mode(0o700))?;
            Ok(open)
        })();
        match ready {
            Ok(open) => Ok(AskPass {
                folder,
                program,
                _pipe: open,
            }),
            Err(e) => {
                let _ = fs::remove_dir_all(&folder);
                Err(e)
            }
        }
    }

    fn was_asked(&self) -> bool {
        self.folder.join("asked").is_dir()
    }

    /// Whether the server asked something that is not for a password.
    fn asked_for_more(&self) -> bool {
        self.folder.join("more").is_dir()
    }
}

impl Drop for AskPass {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.folder);
    }
}

/// Answers only what SSH asks for `user` at this server, so that a jump host on the way does not get the password,
/// and only once, since a second question would wait for good. SSH puts the name first, and in the questions that
/// the far side words itself, what follows the name is its own: so a question is matched from its start.
fn ask_script(folder: &Path, user: &str, hosts: &[&str]) -> Vec<u8> {
    let word = |text: &[u8]| quote(OsStr::from_bytes(text)).into_vec();
    let mut password = Vec::new();
    let mut other = Vec::new();
    for host in hosts {
        // SSH writes the name in small letters.
        let name = format!("{user}@{}", host.to_lowercase());
        password.push(word(format!("{name}'s password: ").as_bytes()));
        let asked = word(format!("({name}) ").as_bytes());
        password.push([asked.as_slice(), b"*[Pp][Aa][Ss][Ss][Ww][Oo][Rr][Dd]*"].concat());
        other.push([asked.as_slice(), b"*"].concat());
    }
    let mut script = b"#!/bin/sh\ncase \"$1\" in\n".to_vec();
    script.extend(password.join(&b'|'));
    script.extend_from_slice(b") ;;\n");
    script.extend(other.join(&b'|'));
    script.extend_from_slice(b") mkdir ");
    script.extend(word(folder.join("more").as_os_str().as_bytes()));
    script.extend_from_slice(b" 2>/dev/null; exit 1 ;;\n*) exit 1 ;;\nesac\nmkdir ");
    script.extend(word(folder.join("asked").as_os_str().as_bytes()));
    script.extend_from_slice(b" 2>/dev/null || exit 1\nIFS= read -r line < ");
    script.extend(word(folder.join("password").as_os_str().as_bytes()));
    script.extend_from_slice(b" && printf '%s\\n' \"$line\"\n");
    script
}

/// `folder` as the server's shell and borg are given it, from the home folder where it starts. `None` for a name
/// that a line of `authorized_keys` cannot hold for every shell: fish reads a backslash its own way inside quotes.
fn server_folder(folder: &str) -> Option<String> {
    if folder.is_empty() || folder.chars().any(|c| c.is_control() || c == '\\') {
        return None;
    }
    // Quoted, `~` stays as it is; SSH starts in the home folder anyway.
    let folder = match folder
        .strip_prefix("~/")
        .or_else(|| folder.strip_prefix("./"))
    {
        Some(rest) => rest,
        None if folder == "~" => "",
        None => folder,
    };
    Some(match folder {
        "" => ".".to_string(),
        f if f.starts_with('-') => format!("./{f}"),
        f => f.to_string(),
    })
}

/// What the key may do on the server: serve borg, for repositories in `folder` and below, a folder as
/// [`server_folder`] gives it.
fn serve_command(borg: Option<&str>, folder: &str) -> Option<String> {
    let word = |text: &str| quote(OsStr::new(text)).into_string().ok();
    let borg = match borg {
        None => "borg".to_string(),
        Some(borg) if borg.chars().any(|c| c.is_control() || c == '\\') => return None,
        // Quoted, `~` would be a folder of that name; SSH starts in the home folder.
        Some(borg) => match borg.strip_prefix("~/") {
            Some(rest) => word(&format!("./{rest}"))?,
            None => word(borg)?,
        },
    };
    Some(format!("{borg} serve --restrict-to-path {}", word(folder)?))
}

/// The line for `authorized_keys`.
fn entry(command: &str, public: &str) -> String {
    let command = command.replace('"', "\\\"");
    format!("restrict,command=\"{command}\" {public}")
}

/// What the script prints when the key is there.
const DONE: &str = "cosmic-ext-canopus: key is there";
/// Its exit code when it changed nothing for want of permissions.
const NOT_WRITABLE: i32 = 3;
/// Its exit code when the folder is not there under this name.
const OTHER_PATH: i32 = 5;
/// Its exit code when the disk took no more.
const FULL: i32 = 4;

/// Where `folder`, or the one it is to be made in, is there, adds `line` to the server's `authorized_keys`, unless a line there has the key already. Lines that are there stay
/// as they are, a file that cannot be read stays untouched, and only what is made here gets permissions.
fn install_script(line: &str, public: &str, folder: &str) -> Option<Vec<u8>> {
    let key = public.split_whitespace().nth(1)?;
    let word = |text: &str| quote(OsStr::new(text)).into_string().ok();
    // A folder that the first backup still makes stands in one that is there.
    let above = match folder.rsplit_once('/') {
        Some(("", _)) => "/",
        Some((above, _)) => above,
        None => ".",
    };
    let (line, key) = (word(line)?, word(key)?);
    let (folder, above) = (word(folder)?, word(above)?);
    Some(
        format!(
            "line={line}\nkey={key}\n\
             umask 077\n\
             cd \"$HOME\" || exit {NOT_WRITABLE}\n\
             [ -d {folder} ] || [ -d {above} ] || exit {OTHER_PATH}\n\
             [ -d .ssh ] || mkdir .ssh || exit {NOT_WRITABLE}\n\
             f=.ssh/authorized_keys\n\
             if [ -e \"$f\" ] || [ -L \"$f\" ]; then\n\
             [ -f \"$f\" ] && [ -r \"$f\" ] || exit {NOT_WRITABLE}\n\
             if grep -v '^[[:space:]]*#' \"$f\" | grep -qF -- \"$key\"; then echo '{DONE}'; exit 0; fi\n\
             [ -w \"$f\" ] || exit {NOT_WRITABLE}\n\
             fi\n\
             if [ -w .ssh ]; then\n\
             t=.ssh/.cosmic-ext-canopus.$$\n\
             {{ printf '%s\\n' \"$line\" && dd if=/dev/zero bs=1024 count=16; }} > \"$t\" 2>/dev/null || {{ rm -f \"$t\"; exit {FULL}; }}\n\
             rm -f \"$t\"\n\
             fi\n\
             if [ -s \"$f\" ] && [ \"$(tail -c 1 \"$f\" | wc -l)\" -eq 0 ]; then printf '\\n' >> \"$f\" || exit {FULL}; fi\n\
             s=0\n\
             [ ! -f \"$f\" ] || s=$(wc -c < \"$f\")\n\
             if ! printf '%s\\n' \"$line\" >> \"$f\"; then\n\
             added=$(tail -c +$((s + 1)) \"$f\")\n\
             case \"$line\" in \"$added\"*) dd if=/dev/null of=\"$f\" bs=1 seek=$((s)) 2>/dev/null ;; esac\n\
             exit {FULL}\n\
             fi\n\
             echo '{DONE}'\n"
        )
        .into_bytes(),
    )
}

#[cfg(test)]
mod real_tests;
#[cfg(test)]
mod tests;
