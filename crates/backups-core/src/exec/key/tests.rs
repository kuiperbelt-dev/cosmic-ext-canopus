use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::process::Output;
use std::sync::Arc;

use std::time::Duration;

use super::*;
use crate::{AppDirs, Location, NoPassphrase, Session};

const PASSWORD: &str = r#"pa ss'w"o$rd\n `x` *"#;
const PUBLIC: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMadeUpKey0001 cosmic-ext-canopus";
const KEY: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIMadeUpKey0001";

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

/// The script as the server's `sh` runs it, with `home` as the home folder there.
fn add(home: &Path, line: &str) -> Output {
    add_with_room(home, line, libc::RLIM_INFINITY)
}

/// As `add`, where no file can grow past `room` bytes, as on a full disk.
fn add_with_room(home: &Path, line: &str, room: libc::rlim_t) -> Output {
    let script = install_script(line, PUBLIC, ".").unwrap();
    let mut sh = Command::new("sh");
    sh.arg("-s")
        .env("HOME", home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // SAFETY: only async-signal-safe calls between fork and exec.
    unsafe {
        sh.pre_exec(move || {
            libc::setsid();
            libc::umask(0o022);
            if room != libc::RLIM_INFINITY {
                // A write past the limit then fails instead of ending the program.
                libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
                let limit = libc::rlimit {
                    rlim_cur: room,
                    rlim_max: room,
                };
                libc::setrlimit(libc::RLIMIT_FSIZE, &limit);
            }
            Ok(())
        });
    }
    to_the_end(
        sh.spawn().unwrap(),
        &script,
        Duration::from_secs(60),
        &Cancel::new(),
    )
    .unwrap()
}

fn added(home: &Path, line: &str) -> String {
    let out = add(home, line);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(String::from_utf8_lossy(&out.stdout), format!("{DONE}\n"));
    fs::read_to_string(home.join(".ssh/authorized_keys")).unwrap()
}

#[test]
fn a_first_key_makes_the_folder_and_the_file_for_the_user_alone() {
    let home = tempfile::tempdir().unwrap();
    let line = entry(
        "borg serve --restrict-to-path '/a b/it'\\''s \"q\" $(x)'",
        PUBLIC,
    );
    assert_eq!(added(home.path(), &line), format!("{line}\n"));
    assert_eq!(mode(&home.path().join(".ssh")), 0o700);
    assert_eq!(mode(&home.path().join(".ssh/authorized_keys")), 0o600);
}

#[test]
fn lines_that_are_there_stay_and_the_key_comes_only_once() {
    let home = tempfile::tempdir().unwrap();
    let ssh = home.path().join(".ssh");
    fs::create_dir(&ssh).unwrap();
    set_mode(&ssh, 0o755);
    let file = ssh.join("authorized_keys");
    // No newline at the end, and the key only as a comment.
    let before = format!("ssh-rsa BBBB eve\n # ssh-ed25519 {KEY}\nssh-rsa CCCC bob");
    fs::write(&file, &before).unwrap();
    set_mode(&file, 0o640);
    let line = format!("restrict {PUBLIC}");
    let after = format!("{before}\n{line}\n");
    assert_eq!(added(home.path(), &line), after);
    assert_eq!(added(home.path(), &line), after);
    // The same key with other words before it is there already.
    assert_eq!(added(home.path(), PUBLIC), after);
    assert_eq!((mode(&ssh), mode(&file)), (0o755, 0o640));
}

#[test]
fn a_file_that_cannot_be_read_or_written_is_left_alone() {
    // Root reads and writes everything.
    // SAFETY: a plain call.
    assert_ne!(unsafe { libc::geteuid() }, 0, "not to be run as root");
    for taken in [0o200, 0o400, 0o000] {
        let home = tempfile::tempdir().unwrap();
        let ssh = home.path().join(".ssh");
        fs::create_dir(&ssh).unwrap();
        let file = ssh.join("authorized_keys");
        fs::write(&file, "ssh-rsa BBBB eve\n").unwrap();
        set_mode(&file, taken);
        let out = add(home.path(), PUBLIC);
        assert_eq!(out.status.code(), Some(NOT_WRITABLE), "{taken:o}: {out:?}");
        assert_eq!(mode(&file), taken);
        set_mode(&file, 0o600);
        assert_eq!(fs::read_to_string(&file).unwrap(), "ssh-rsa BBBB eve\n");
    }
}

#[test]
fn the_key_may_serve_borg_for_its_folder_only() {
    for (borg, folder, command) in [
        (None, "/srv/b", "borg serve --restrict-to-path '/srv/b'"),
        (None, "~/b c", "borg serve --restrict-to-path 'b c'"),
        (None, "./b", "borg serve --restrict-to-path 'b'"),
        (None, "~", "borg serve --restrict-to-path '.'"),
        (None, "-x", "borg serve --restrict-to-path './-x'"),
        (
            Some("/opt/borg 1.4"),
            "it's",
            "'/opt/borg 1.4' serve --restrict-to-path 'it'\\''s'",
        ),
        (
            Some("~/bin/borg"),
            "/srv/b",
            "'./bin/borg' serve --restrict-to-path '/srv/b'",
        ),
    ] {
        let folder = server_folder(folder).unwrap();
        assert_eq!(serve_command(borg, &folder).as_deref(), Some(command));
    }
    for folder in ["", "a\nb", "a\\b", "a\\"] {
        assert_eq!(server_folder(folder), None, "{folder:?}");
    }
    assert_eq!(serve_command(Some("x\ny"), "a"), None);
    assert_eq!(serve_command(Some("x\\y"), "a"), None);
    assert_eq!(
        entry("say \"a\"", "ssh-ed25519 AAAA"),
        "restrict,command=\"say \\\"a\\\"\" ssh-ed25519 AAAA"
    );
}

/// A folder with a stand-in for `ssh` on the `PATH`, and the home folder of its server in `there`. The password is
/// the one above; a key is taken when the server has it.
struct Made {
    dir: tempfile::TempDir,
}

impl Made {
    fn new() -> Made {
        let dir = tempfile::tempdir().unwrap();
        let at = dir.path().display().to_string();
        // The server's folder for backups is `srv/backups` in its home folder.
        for folder in [
            "bin",
            "there",
            "there/srv",
            "there/srv/backups",
            "here",
            "runtime",
        ] {
            fs::create_dir(dir.path().join(folder)).unwrap();
        }
        fs::write(dir.path().join("password"), format!("{PASSWORD}\n")).unwrap();
        fs::write(
            dir.path().join("settings"),
            "hostname nas.invalid\nuser ada\n",
        )
        .unwrap();
        let ssh = dir.path().join("bin/ssh");
        fs::write(
            &ssh,
            format!(
                r#"#!/bin/sh
d='{at}'
printf '%s\n' "$*" >> "$d/args"
env >> "$d/env"
ls -ld "$XDG_RUNTIME_DIR"/*/ "$XDG_RUNTIME_DIR"/*/* >> "$d/asking" 2>/dev/null
key=; last=; prev=
for a in "$@"; do [ "$prev" = -i ] && key=$a; prev=$a; last=$a; done
case " $* " in
*" -G "*gate*) cat "$d/gate"; exit 0 ;;
*" -G "*first*) printf 'hostname first.invalid\nuser eve\n'; exit 0 ;;
*" -G "*) cat "$d/settings"; exit 0 ;;
esac
refuse() {{ echo "ada@nas: Permission denied ($(cat "$d/methods" 2>/dev/null || echo publickey,password))." >&2; exit 255; }}
if [ "$last" = "sh -s" ]; then
  [ -e "$d/methods" ] && refuse
  host=$(cat "$d/asks" 2>/dev/null || echo nas.invalid)
  if [ -e "$d/first" ]; then "$SSH_ASKPASS" "$(cat "$d/first")" >/dev/null || refuse; "$SSH_ASKPASS" "$(cat "$d/then")" >/dev/null || refuse; fi
  grep 'core file' /proc/$$/limits > "$d/core"
  given=$("$SSH_ASKPASS" "ada@$host's password: ") || refuse
  "$SSH_ASKPASS" "ada@$host's password: " >> "$d/again"
  [ "$given" = "$(cat "$d/password")" ] || refuse
  HOME="$d/there" exec sh -s
fi
[ -e "$d/in" ] && exit 0
[ -e "$d/agent" ] && case "$*" in *IdentityAgent=none*) refuse ;; *) exit 0 ;; esac
[ -n "$key" ] && [ -e "$d/there/.ssh/authorized_keys" ] || refuse
[ -f "$key" ] && have=$(ssh-keygen -y -P '' -f "$key" | cut -d' ' -f2) && [ -n "$have" ] || refuse
grep -qF -- "$have" "$d/there/.ssh/authorized_keys" || refuse
exit 1
"#
            ),
        )
        .unwrap();
        set_mode(&ssh, 0o755);
        Made { dir }
    }

    fn at(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn session(&self) -> Session {
        self.session_for(None)
    }

    fn env(&self) -> Vec<(OsString, OsString)> {
        let path = format!("{}:/usr/bin:/bin", self.at("bin").display());
        vec![
            ("PATH".into(), path.into()),
            ("HOME".into(), self.at("here").into()),
            ("XDG_RUNTIME_DIR".into(), self.at("runtime").into()),
        ]
    }

    fn session_for(&self, borg: Option<&str>) -> Session {
        let mut location = Location::new("ssh://ada@Nas.invalid:2222/srv/backups/Backups-tern");
        location.remote_borg = borg.map(str::to_string);
        let session = Session::with_env(
            AppDirs::below(&self.at("app")),
            location,
            Arc::new(NoPassphrase),
            self.env(),
        );
        session.allow_ssh();
        session
    }

    fn install(&self, password: &str) -> Result<PathBuf, KeyError> {
        let secret = Secret::new(password.as_bytes().to_vec());
        self.session()
            .install_key(&secret, "srv/backups", &Cancel::new())
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.at(name)).unwrap_or_default()
    }

    fn nothing_left_of_asking(&self) {
        assert_eq!(fs::read_dir(self.at("runtime")).unwrap().count(), 0);
    }
}

#[test]
fn the_key_goes_to_the_server_with_the_password_which_is_written_nowhere() {
    let made = Made::new();
    let key = made.install(PASSWORD).unwrap();
    assert!(key.starts_with(made.at("app/data/ssh-keys")), "{key:?}");
    assert_eq!(mode(&key), 0o600);
    assert_eq!(mode(&made.at("app/data")), 0o700);
    assert!(!made.at("here/.ssh").exists(), "nothing in the user's own");
    let line = made.read("there/.ssh/authorized_keys");
    let public = fs::read_to_string(key.with_extension("pub")).unwrap();
    assert_eq!(
        line,
        format!(
            "restrict,command=\"borg serve --restrict-to-path 'srv/backups'\" {}\n",
            public.trim()
        )
    );
    let args = made.read("args");
    let password_call = args.lines().find(|l| l.ends_with("sh -s")).unwrap();
    // One try, over a connection of its own, to a server known for certain, with nothing handed on.
    for said in [
        "StrictHostKeyChecking=yes",
        "PubkeyAuthentication=no",
        "NumberOfPasswordPrompts=1",
        "ControlMaster=no",
        "ControlPath=none",
        "ForwardAgent=no",
        "ForwardX11=no",
        "ClearAllForwardings=yes",
        "PermitLocalCommand=no",
        "ConnectTimeout=10",
        "-p 2222 -T -- ada@Nas.invalid sh -s",
    ] {
        assert!(password_call.contains(said), "{password_call}");
    }
    for name in ["args", "env"] {
        assert!(!made.read(name).contains("pa ss"), "{name}");
    }
    assert_eq!(made.read("again"), "", "answered twice");
    // While SSH ran, the password was in a pipe, in a folder for the user alone.
    let asking = made.read("asking");
    assert!(
        asking
            .lines()
            .any(|l| l.starts_with("prw-------") && l.ends_with("password"))
            && asking.lines().any(|l| l.starts_with("drwx------")),
        "{asking}"
    );
    made.nothing_left_of_asking();

    // Once more: the same key, and no second line.
    assert_eq!(made.install(PASSWORD).unwrap(), key);
    assert_eq!(made.read("there/.ssh/authorized_keys"), line);
}

#[test]
fn each_way_it_can_fail_is_told_apart() {
    let made = Made::new();
    assert!(matches!(
        made.install("not it"),
        Err(KeyError::WrongPassword)
    ));
    assert!(matches!(
        made.install("two\nlines"),
        Err(KeyError::WrongPassword)
    ));
    assert!(!made.at("there/.ssh").exists());
    made.nothing_left_of_asking();

    // A jump host on the way asks: it gets nothing.
    fs::write(made.at("asks"), "jump.invalid").unwrap();
    assert!(matches!(
        made.install(PASSWORD),
        Err(KeyError::NoPasswordLogin)
    ));
    // The same name, where the user's SSH settings give it to the server.
    fs::write(made.at("settings"), "hostname Jump.invalid\nuser ada\n").unwrap();
    made.install(PASSWORD).unwrap();
    fs::write(made.at("settings"), "hostname nas.invalid\nuser ada\n").unwrap();
    fs::remove_dir_all(made.at("there/.ssh")).unwrap();
    fs::remove_file(made.at("asks")).unwrap();

    fs::write(made.at("methods"), "publickey").unwrap();
    assert!(matches!(
        made.install(PASSWORD),
        Err(KeyError::NoPasswordLogin)
    ));
    fs::remove_file(made.at("methods")).unwrap();

    fs::create_dir_all(made.at("there/.ssh/authorized_keys")).unwrap();
    assert!(matches!(made.install(PASSWORD), Err(KeyError::NotWritable)));
    made.nothing_left_of_asking();
}

#[test]
fn only_the_server_s_own_question_for_a_password_is_answered() {
    let temp = tempfile::tempdir().unwrap();
    let answer = |question: &str| {
        let ask = AskPass::new(
            Some(temp.path().into()),
            temp.path(),
            "ada",
            &["Nas"],
            b"hunter2",
        )
        .unwrap();
        let out = Command::new(&ask.program).arg(question).output().unwrap();
        let given = String::from_utf8(out.stdout).unwrap();
        (given, ask.asked_for_more())
    };
    for question in [
        "ada@nas's password: ",
        "(ada@nas) Password: ",
        "(ada@nas) Enter PASSWORD: ",
    ] {
        assert_eq!(answer(question), ("hunter2\n".into(), false), "{question}");
    }
    // A jump host chooses what follows its own name, and may name the server in it.
    for question in [
        "(eve@jump.invalid) Password: ",
        "(eve@jump.invalid) x@nas's password: ",
        "(eve@jump.invalid) (ada@nas) password",
        "(eve@jump.invalid) ada@nas's password: ",
        "eve@nas's password: ",
        "ada@nas's password: more",
    ] {
        assert_eq!(answer(question), (String::new(), false), "{question}");
    }
    assert_eq!(
        answer("(ada@nas) Verification code: "),
        (String::new(), true)
    );
}

#[test]
fn a_computer_on_the_way_that_ssh_names_like_the_server_gets_no_password() {
    let made = Made::new();
    let through = |gate: &str| {
        fs::write(
            made.at("settings"),
            "hostname nas.invalid\nuser ada\nproxyjump eve@first.invalid,ada@gate:2200\n",
        )
        .unwrap();
        fs::write(made.at("gate"), gate).unwrap();
        made.install(PASSWORD)
    };
    for alike in [
        "hostname NAS.invalid\nuser ada\n",
        "hostname 10.0.0.1\nuser ada\nhostkeyalias nas.invalid\n",
    ] {
        let got = through(alike);
        assert!(matches!(got, Err(KeyError::JumpAlike)), "{alike}: {got:?}");
        assert!(!made.read("args").contains("sh -s"), "SSH was started");
    }
    through("hostname nas.invalid\nuser eve\n").unwrap();
    through("hostname gate.invalid\nuser ada\n").unwrap();
}

#[test]
fn a_full_disk_leaves_no_half_line_and_is_said() {
    let line = format!("restrict {PUBLIC}");
    // A short file where not even the trial line fits, and a long one where the trial fits and the file cannot
    // grow by the whole line.
    for (there, room) in [(100, 130), (20_000, 20_050)] {
        let home = tempfile::tempdir().unwrap();
        let ssh = home.path().join(".ssh");
        fs::create_dir(&ssh).unwrap();
        let file = ssh.join("authorized_keys");
        let before = format!("# {}\n", "x".repeat(there - 3));
        fs::write(&file, &before).unwrap();
        let out = add_with_room(home.path(), &line, room);
        assert_eq!(out.status.code(), Some(FULL), "{there}: {out:?}");
        assert_eq!(fs::read_to_string(&file).unwrap(), before, "{there}");
        assert_eq!(fs::read_dir(&ssh).unwrap().count(), 1, "{there}");
    }
}

#[test]
fn the_ssh_that_holds_the_password_leaves_no_core_dump() {
    let made = Made::new();
    made.install(PASSWORD).unwrap();
    // The soft and the hard limit, in bytes.
    let limits = made.read("core");
    let limits: Vec<&str> = limits.split_whitespace().skip(4).take(2).collect();
    assert_eq!(limits, ["1", "1"]);
}

#[test]
fn a_server_without_a_shell_is_not_taken_for_done() {
    // Said on the error output, or on the usual one.
    for (said, to) in [
        ("This account is restricted.", ">&2"),
        ("This service allows sftp connections only.", ""),
    ] {
        let made = Made::new();
        let ssh = made.read("bin/ssh").replace(
            r#"HOME="$d/there" exec sh -s"#,
            &format!("echo '{said}' {to}; exit 1"),
        );
        fs::write(made.at("bin/ssh"), ssh).unwrap();
        let got = made.install(PASSWORD);
        assert!(
            matches!(&got, Err(KeyError::NoShell(s)) if s == said),
            "{got:?}"
        );
    }
}
