//! What it takes to use a server for the first time: its host key, shown before it is trusted, and this computer's
//! public key, to be added there.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Write as _};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use super::Exec;
use super::limited::to_the_end;
use crate::location::Server;

/// The key of a server that this computer does not know yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostKey {
    /// As SSH writes it into the known hosts.
    lines: String,
    /// Such as `ED25519 SHA256:…`, to compare with what the server says of itself.
    pub fingerprint: String,
}

/// What `ssh -G` says it would do.
#[derive(Default)]
pub(super) struct Client {
    pub(super) hostname: String,
    port: String,
    pub(super) alias: Option<String>,
    pub(super) user: String,
    /// The computers on the way, `[user@]host[:port]`, with commas between.
    pub(super) jump: Option<String>,
    known: Vec<PathBuf>,
    identities: Vec<PathBuf>,
}

impl Client {
    /// The name the server's key is filed under.
    fn filed_as(&self) -> String {
        match &self.alias {
            Some(alias) => alias.clone(),
            None if self.port == "22" || self.port.is_empty() => self.hostname.clone(),
            None => format!("[{}]:{}", self.hostname, self.port),
        }
    }
}

impl Exec {
    /// Runs the SSH of this location with `options`, and then the server and `command` if there is one.
    pub(super) fn run_ssh(&self, options: &[&OsStr], command: Option<&str>) -> Option<Output> {
        if !self.ssh_allowed.load(std::sync::atomic::Ordering::Relaxed) {
            return None;
        }
        let server = Server::parse(&self.location.url)?;
        // A connection of its own, which leaves nothing behind.
        let ssh = self.ssh(false)?;
        let mut script = OsString::from("exec ");
        script.push(ssh);
        script.push(" \"$@\"");
        let mut run = Command::new("sh");
        run.arg("-c").arg(script).arg("sh");
        // A connection that the user's settings share answers for any key, and would stay open after this.
        run.args(["-o", "ControlMaster=no", "-o", "ControlPath=none"]);
        run.args(options);
        if let Some(port) = server.port {
            run.args(["-p", port]);
        }
        let host = server.host.trim_start_matches('[').trim_end_matches(']');
        let target = match server.user {
            Some(user) => format!("{user}@{host}"),
            None => host.to_string(),
        };
        run.args(["--", &target]).args(command);
        self.run_quietly(run)
    }

    /// To the end, with nothing to read and nothing to ask on.
    pub(super) fn run_quietly(&self, mut command: Command) -> Option<Output> {
        command.envs(self.env.iter().map(|(name, value)| (name, value)));
        command.env("LC_ALL", "C.UTF-8");
        command.stdin(Stdio::null());
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        // SAFETY: only an async-signal-safe call between fork and exec. Without a terminal nothing can ask on one.
        unsafe {
            command.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        let child = self.start(command).ok()?;
        to_the_end(child, &[], self.patience, &crate::Cancel::new()).ok()
    }

    fn expanded(&self, path: &str) -> PathBuf {
        match (path.strip_prefix("~/"), self.var("HOME")) {
            (Some(rest), Some(home)) => Path::new(&home).join(rest),
            _ => path.into(),
        }
    }

    pub(super) fn client(&self) -> Option<Client> {
        let said = self.run_ssh(&[OsStr::new("-G")], None)?;
        let mut client = Client::default();
        for line in String::from_utf8_lossy(&said.stdout).lines() {
            let Some((key, value)) = line.split_once(' ') else {
                continue;
            };
            match key {
                "hostname" => client.hostname = value.into(),
                "port" => client.port = value.into(),
                "hostkeyalias" => client.alias = Some(value.into()),
                "user" => client.user = value.into(),
                "proxyjump" if value != "none" => client.jump = Some(value.into()),
                "userknownhostsfile" => {
                    client.known = value.split(' ').map(|p| self.expanded(p)).collect();
                }
                "identityfile" => client.identities.push(self.expanded(value)),
                _ => {}
            }
        }
        (!client.hostname.is_empty()).then_some(client)
    }

    /// The key that the server offers, for one that no key is known of. `None` when a key is known, which the server
    /// then does not have: that is never offered to be replaced.
    pub(crate) fn offered_key(&self) -> Option<HostKey> {
        let client = self.client()?;
        let name = client.filed_as();
        let known = client.known.iter().any(|file| {
            let mut find = Command::new("ssh-keygen");
            find.args(["-F", &name, "-f"]).arg(file);
            self.run_quietly(find)
                .is_some_and(|out| out.status.success())
        });
        if known {
            return None;
        }
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.dirs.cache)
            .ok()?;
        let taken = self
            .dirs
            .cache
            .join(format!("host-key-{}", std::process::id()));
        let _ = fs::remove_file(&taken);
        let mut into = OsString::from("UserKnownHostsFile=");
        into.push(&taken);
        let options: Vec<&OsStr> = [
            OsStr::new("-o"),
            OsStr::new("StrictHostKeyChecking=accept-new"),
            OsStr::new("-o"),
            &into,
            OsStr::new("-o"),
            OsStr::new("GlobalKnownHostsFile=/dev/null"),
        ]
        .into();
        // Whether signing in then works does not matter here.
        self.run_ssh(&options, Some("true"))?;
        let lines = fs::read_to_string(&taken).ok()?;
        let mut print = Command::new("ssh-keygen");
        print.arg("-l").arg("-f").arg(&taken);
        let printed = self.run_quietly(print);
        let _ = fs::remove_file(&taken);
        let printed = String::from_utf8_lossy(&printed?.stdout).into_owned();
        let mut words = printed.lines().next()?.split(' ');
        let hash = words.nth(1)?;
        let kind = words.next_back()?.trim_matches(['(', ')']);
        Some(HostKey {
            fingerprint: format!("{kind} {hash}"),
            lines,
        })
    }

    /// Adds the key to the known hosts, as SSH itself would after a yes.
    pub(crate) fn trust(&self, key: &HostKey) -> io::Result<()> {
        let client = self.client().ok_or_else(|| io::Error::other("no ssh"))?;
        let file = client
            .known
            .first()
            .ok_or_else(|| io::Error::other("no known hosts file"))?;
        if let Some(folder) = file.parent() {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(folder)?;
        }
        let before = fs::read(file).unwrap_or_default();
        let mut out = fs::OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            .open(file)?;
        if before.last().is_some_and(|b| *b != b'\n') {
            out.write_all(b"\n")?;
        }
        out.write_all(key.lines.as_bytes())
    }

    /// This computer's public key, as a server's `authorized_keys` takes it. One is made if there is none.
    pub(crate) fn public_key(&self) -> io::Result<String> {
        let client = self.client().ok_or_else(|| io::Error::other("no ssh"))?;
        let public = |private: &Path| {
            let mut name = private.as_os_str().to_owned();
            name.push(".pub");
            PathBuf::from(name)
        };
        if let Some(key) = client
            .identities
            .iter()
            .find_map(|i| fs::read_to_string(public(i)).ok())
        {
            return Ok(key.trim().to_string());
        }
        let home = self
            .var("HOME")
            .ok_or_else(|| io::Error::other("no home"))?;
        let private = Path::new(&home).join(".ssh/id_ed25519");
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(Path::new(&home).join(".ssh"))?;
        self.make_key(&private)
    }
}
