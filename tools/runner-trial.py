#!/usr/bin/env python3
"""Runs the real runner against a made-up computer and stops at the first thing that is not as it should be.

Everything is below a temporary folder: the home with made-up files, the settings and state, borg's folders, a private
D-Bus with its own gnome-keyring in place of both the session and the system bus, and the repository. No unit is
started, and nothing of the user's is read.

    cargo build --workspace --all-targets
    tools/runner-trial.py [--work DIR] [--keep] [CASE...]

The whole run takes about four minutes.

DIR must be on a disk that has a file system id (not /tmp): the disk cases find the repository by it.
Needs borg 1.4, dbus-daemon, gnome-keyring-daemon, python3-gi and unshare.
"""

import argparse
import datetime
import hashlib
import json
import os
import random
import re
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time

TOP = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SET_ID = "trialset"
OTHER_SET = "otherset"
PASSPHRASE = "made-up-passphrase"
ALL = 4294967295
STANDARD = dict(everything=False, hourly=24, daily=30, weekly=52, monthly=ALL, yearly=0)
SHORT = dict(everything=False, hourly=24, daily=7, weekly=4, monthly=2, yearly=0)
EVERYTHING = dict(STANDARD, everything=True)


def say(text):
    print(f"{datetime.datetime.now():%H:%M:%S.%f}"[:-3], text, flush=True)


def check(true, what):
    if not true:
        raise SystemExit(f"{datetime.datetime.now():%H:%M:%S} FAILED: {what}")


def same(got, wanted, what):
    check(got == wanted, f"{what}: got {got!r}, wanted {wanted!r}")


def maker(runner):
    """The version of the borg the runner uses: the one its package brings, or the one on PATH."""
    own = "/usr/lib/cosmic-ext-canopus/borg/bin/borg"
    installed = runner.startswith("/usr/") and os.path.exists(os.path.join(os.path.dirname(own), "python3"))
    said = subprocess.run([own if installed else "borg", "--version"], capture_output=True, text=True, check=True).stdout
    return tuple(int(n) for n in re.findall(r"\d+", said)[:3])


class Computer:
    """One made-up computer with one set."""

    def __init__(self, top, runner, fixture):
        self.top = top
        self.runner = runner
        os.makedirs(top)
        self.host = socket.gethostname()
        self.version = maker(runner)
        made = subprocess.run([fixture, os.path.join(top, "fx")], capture_output=True, text=True)
        check(made.returncode == 0, f"make-fixture: {made.stderr}")
        self.home = os.path.join(top, "fx/live/home/ada")
        for name in ["app", "run", "observer", "keyring/home", "keyring/data", "keyring/run"]:
            os.makedirs(os.path.join(top, name), mode=0o700, exist_ok=True)
        self.repo = os.path.join(top, "repo")
        self.processes = []
        self.foreign = {}
        self.keep = STANDARD
        self.keep_confirmed = None
        self.schedule = "Hourly"
        self.disk = None
        self.url = None
        self.roots = None
        self.compression = "zstd,3"
        self.start_keyring()
        self.make_home()
        self.save_settings()

    # The private bus and keyring.

    def start_keyring(self):
        config = os.path.join(self.top, "keyring/bus.conf")
        with open(config, "w") as out:
            out.write(
                f"<busconfig><type>session</type><listen>unix:dir={self.top}/keyring/run</listen><auth>EXTERNAL</auth>"
                '<policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/>'
                '<allow own="*"/></policy></busconfig>'
            )
        bus = subprocess.Popen(
            ["dbus-daemon", "--nofork", "--print-address", f"--config-file={config}"],
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            text=True,
        )
        self.processes.append(bus)
        self.bus = bus.stdout.readline().strip()
        check(self.bus.startswith("unix:"), "the private bus did not start")
        daemon = subprocess.Popen(
            ["gnome-keyring-daemon", "--foreground", "--components=secrets", "--unlock"],
            env={
                "PATH": os.environ["PATH"],
                "HOME": f"{self.top}/keyring/home",
                "XDG_DATA_HOME": f"{self.top}/keyring/data",
                "XDG_RUNTIME_DIR": f"{self.top}/keyring/run",
                "DBUS_SESSION_BUS_ADDRESS": self.bus,
            },
            stdin=subprocess.PIPE,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        self.processes.append(daemon)
        daemon.stdin.write(b"keyring-password")
        daemon.stdin.close()
        self.save_passphrase(PASSPHRASE)

    def save_passphrase(self, passphrase):
        import gi

        gi.require_version("Gio", "2.0")
        from gi.repository import Gio, GLib

        flags = Gio.DBusConnectionFlags.AUTHENTICATION_CLIENT | Gio.DBusConnectionFlags.MESSAGE_BUS_CONNECTION
        bus = Gio.DBusConnection.new_for_address_sync(self.bus, flags, None, None)

        def call(path, interface, method, parameters):
            name = "org.freedesktop.secrets"
            return bus.call_sync(name, path, interface, method, parameters, None, 0, 5000, None).unpack()

        for attempt in range(100):
            try:
                service = "org.freedesktop.Secret.Service"
                opened = GLib.Variant("(sv)", ("plain", GLib.Variant("s", "")))
                session = call("/org/freedesktop/secrets", service, "OpenSession", opened)[1]
                break
            except GLib.Error:
                check(attempt < 99, "the keyring did not start")
                time.sleep(0.05)
        properties = {
            "org.freedesktop.Secret.Item.Label": GLib.Variant("s", "Backups: trial"),
            "org.freedesktop.Secret.Item.Attributes": GLib.Variant(
                "a{ss}", {"application": "cosmic-ext-canopus", "set": SET_ID}
            ),
        }
        secret = (session, [], list(passphrase.encode()), "text/plain")
        item = GLib.Variant("(a{sv}(oayays)b)", (properties, secret, True))
        call("/org/freedesktop/secrets/aliases/default", "org.freedesktop.Secret.Collection", "CreateItem", item)
        bus.close_sync(None)

    def stop(self):
        for process in reversed(self.processes):
            process.kill()
            process.wait()

    # The made-up home, and what of it a backup has.

    def write(self, name, contents):
        path = os.path.join(self.home, name)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "wb") as out:
            out.write(contents)

    def make_home(self):
        self.repos = [".cache/tools/repo", "Projects/tagged/repo"]
        for repo in self.repos:
            self.write(f"{repo}/.git/HEAD", b"ref: refs/heads/main\n")
            self.write(f"{repo}/.git/config", b"[core]\n")
            self.write(f"{repo}/code.rs", f"fn main() {{}} // {repo}\n".encode())
        self.write("Projects/tagged/CACHEDIR.TAG", b"Signature: 8a477f597d28d172789f06886806bc55\n")
        self.write("Projects/tagged/built.o", b"left out")
        self.write(".cache/other/blob", b"left out")
        self.write(".local/share/Trash/files/old", b"left out")
        self.write("Projects/web/node_modules/x/index.js", b"left out")
        self.write("Projects/web/index.js", b"kept")
        self.write("Projects/venv/pyvenv.cfg", b"home = /usr")
        self.write("Projects/venv/lib.py", b"left out")

    def left_out(self, name):
        parts = name.split("/")
        if any(name.startswith(repo + "/") for repo in self.repos):
            return False
        below = [".cache/", ".local/share/Trash/", "Projects/tagged/", "Projects/venv/"]
        return any(name.startswith(b) for b in below) or "node_modules" in parts

    def expected(self):
        return {n: c for n, c in tree(self.home).items() if not self.left_out(n)}

    # Settings, state and the runner.

    def machine(self):
        with open("/etc/machine-id") as f:
            digest = hashlib.sha256(f"cosmic-ext-canopus\n{f.read().strip()}".encode())
        return digest.hexdigest()[:32]

    def save_settings(self):
        location = dict(url=self.url or self.repo, ssh_key=None, remote_borg=None, ssh_command=None, name=None)
        chosen = dict(
            id=SET_ID,
            machine=self.machine(),
            hosts=[self.host],
            prefix="Backups",
            place=dict(location=location, disk=self.disk),
            roots=self.roots or [self.home],
            skip=dict(groups={}, rules=[], kept=[], if_present=[]),
            schedule=self.schedule,
            keep=self.keep,
            keep_confirmed=self.keep_confirmed,
            keep_changed=None,
            fewer_ok=None,
            maker="Us",
            compression=self.compression,
            metered=False,
            unencrypted=False,
            continues=None,
            key_saved=False,
        )
        os.makedirs(f"{self.top}/app/config/cosmic-ext-canopus", exist_ok=True)
        with open(f"{self.top}/app/config/cosmic-ext-canopus/backups.json", "w") as out:
            json.dump(dict(version=1, sets=[chosen]), out)

    def environment(self):
        top = self.top
        return {
            "PATH": os.environ["PATH"],
            "LANG": "C.UTF-8",
            "TZ": "UTC",
            "KUIPERBELT_LOG": "stderr",
            "HOME": self.home,
            "XDG_CONFIG_HOME": f"{top}/app/config",
            "XDG_STATE_HOME": f"{top}/app/state",
            "XDG_DATA_HOME": f"{top}/app/data",
            "XDG_CACHE_HOME": f"{top}/app/cache",
            "XDG_RUNTIME_DIR": f"{top}/run",
            "BORG_BASE_DIR": f"{top}/app/borg",
            "DBUS_SESSION_BUS_ADDRESS": self.bus,
            # No logind and no NetworkManager: the run takes no inhibitor on this computer.
            "DBUS_SYSTEM_BUS_ADDRESS": self.bus,
        }

    def start(self):
        log = open(f"{self.top}/runner.log", "ab")
        # Archive names have whole seconds.
        time.sleep(1.05)
        return subprocess.Popen([self.runner], env=self.environment(), stdout=log, stderr=log)

    def run(self):
        process = self.start()
        same(process.wait(timeout=600), 0, "the runner's exit code")

    def state_file(self, name):
        return f"{self.top}/app/state/cosmic-ext-canopus/{name}"

    def status(self):
        with open(self.state_file("status.json")) as f:
            return json.load(f)

    def history(self):
        try:
            with open(self.state_file("history.jsonl")) as f:
                return [json.loads(line) for line in f]
        except FileNotFoundError:
            return []

    def memory_file(self):
        return f"{self.top}/app/data/cosmic-ext-canopus/state.json"

    def memory(self):
        with open(self.memory_file()) as f:
            return json.load(f)["sets"][SET_ID]

    def age(self, seconds):
        """Time passes, as far as the runner remembers it."""
        with open(self.memory_file()) as f:
            all_of_it = json.load(f)
        memory = all_of_it["sets"][SET_ID]
        back = seconds * 1_000_000_000
        for holder, name in [(memory["history"], "good"), (memory["history"], "tried"), (memory["good"], "time")] + [
            (memory, n)
            for n in "first running ticked removed compacted test_tried checked_part checked measured looked disk_seen".split()
        ]:
            if holder and holder.get(name) is not None:
                holder[name] -= back
        with open(self.memory_file(), "w") as out:
            json.dump(all_of_it, out)

    # Looking at the repository with borg itself.

    def borg(self, *words, cwd=None, base="observer", ok=(0,), passphrase=PASSPHRASE):
        environment = {
            "PATH": os.environ["PATH"],
            "LANG": "C.UTF-8",
            "TZ": "UTC",
            "HOME": f"{self.top}/{base}",
            "BORG_BASE_DIR": f"{self.top}/{base}",
            "BORG_PASSPHRASE": passphrase,
            "BORG_RELOCATED_REPO_ACCESS_IS_OK": "yes",
            "BORG_EXIT_CODES": "modern",
        }
        done = subprocess.run(["borg", *words], env=environment, cwd=cwd, capture_output=True, stdin=subprocess.DEVNULL)
        check(ok is None or done.returncode in ok, f"borg {words[0]}: {done.returncode} {done.stderr[-2000:]!r}")
        return done

    def archives(self):
        out = self.borg("list", "--json", "--consider-checkpoints", self.repo).stdout
        return {a["name"]: a for a in json.loads(out)["archives"]}

    def ours(self):
        start = f"Backups-{self.host}-{SET_ID}-"
        return sorted(n for n in self.archives() if n.startswith(start) and ".checkpoint" not in n)

    def add_foreign(self):
        """Archives that are not this set's: Vorta's, and another set's of this computer and of another."""
        for name, when in [
            (f"{self.host}-2026-03-01T10:00:00", "2026-03-01T10:00:00"),
            (f"{self.host}-2026-03-02T10:00:00", "2026-03-02T10:00:00"),
            (f"Backups-{self.host}-{OTHER_SET}-2026-03-03T10:00:00", "2026-03-03T10:00:00"),
            (f"Backups-laptop-{SET_ID}x-2026-03-04T10:00:00", "2026-03-04T10:00:00"),
        ]:
            self.borg("create", "--timestamp", when, f"{self.repo}::{name}", "Projects/web/index.js", cwd=self.home)
        self.foreign = {n: a["id"] for n, a in self.archives().items() if n not in self.ours()}
        same(len(self.foreign), 4, "foreign archives")

    def check_repository(self):
        self.borg("check", self.repo)
        listed = self.archives()
        for name, was in self.foreign.items():
            same(listed.get(name, {}).get("id"), was, f"another's archive {name}")

    def compare(self, archive, expected):
        into = tempfile.mkdtemp(dir=self.top)
        self.borg("extract", f"{self.repo}::{archive}", cwd=into)
        got = tree(os.path.join(into, self.home.lstrip("/")))
        same(sorted(set(expected) - set(got))[:10], [], f"missing from {archive}")
        same(sorted(set(got) - set(expected))[:10], [], f"in {archive} but not expected")
        same(sorted(n for n in got if got[n] != expected[n])[:10], [], f"different in {archive}")
        shutil.rmtree(into)

    def verify_good(self, before=None):
        """After a run that made a backup: one more archive, and it is what the disk holds."""
        self.check_repository()
        ours = self.ours()
        newest = ours[-1]
        if before is not None:
            check(newest not in before, "no new backup was made")
        expected = self.expected()
        self.compare(newest, expected)
        status = self.status()
        same(status["state"], "Idle", "state")
        same(status["trouble"], None, "trouble")
        listed = self.archives()[newest]
        same(status["last_good"]["archive"], listed["id"], "status: the last good backup")
        # borg counts a file with several names once.
        inodes = {os.lstat(os.path.join(self.home, n)).st_ino: c for n, c in expected.items() if c[0] == "file"}
        files = list(inodes.values())
        # Every backup also holds the list of installed apps, which the app keeps outside the home.
        apps = f"{self.top}/app/data/cosmic-ext-canopus/installed-apps.json"
        files.append(("file", None, os.path.getsize(apps)))
        same(status["last_good"]["files"], len(files), "status: files")
        read, wanted = self.memory()["read"], sum(c[2] for c in files)
        # Before 1.4.2, borg counts what it stores about the files as well.
        more = 0 if self.version >= (1, 4, 2) else 100_000
        check(wanted <= read <= wanted + more, f"bytes read, which the time left is told by: got {read}, wanted {wanted}")
        last = self.history()[-1]
        same((last["code"], last["files"]), ("good", len(files)), "history")


def tree(top):
    """Files and links below a folder: what they are, their contents and length."""
    found = {}
    for folder, folders, files in os.walk(os.fsencode(top)):
        for name in files + folders:
            path = os.path.join(folder, name)
            relative = os.fsdecode(os.path.relpath(path, os.fsencode(top)))
            if os.path.islink(path):
                found[relative] = ("link", os.readlink(path), 0)
            elif os.path.isfile(path):
                with open(path, "rb") as f:
                    contents = f.read()
                found[relative] = ("file", hashlib.sha256(contents).digest(), len(contents))
    return found


def files_of(folder):
    found = {}
    for where, _, files in os.walk(folder):
        for name in files:
            if not name.startswith("lock."):
                path = os.path.join(where, name)
                with open(path, "rb") as f:
                    found[path] = hashlib.sha256(f.read()).digest()
    return found


def size_of(folder):
    total = 0
    for where, _, files in os.walk(folder):
        for name in files:
            try:
                total += os.path.getsize(os.path.join(where, name))
            except FileNotFoundError:
                pass
    return total


def borgs(repository, command):
    """The borg processes that run `command` on the repository."""
    found = []
    for pid in filter(str.isdigit, os.listdir("/proc")):
        try:
            with open(f"/proc/{pid}/cmdline", "rb") as f:
                words = f.read().split(b"\0")
        except OSError:
            continue
        if command.encode() in words and any(w.startswith(os.fsencode(repository)) for w in words):
            found.append(int(pid))
    return found


def signal_all(pids, sent):
    for pid in pids:
        try:
            os.kill(pid, sent)
        except ProcessLookupError:
            pass


def wait_for(what, true, seconds=120):
    until = time.monotonic() + seconds
    while not true():
        check(time.monotonic() < until, f"waited too long for {what}")
        time.sleep(0.005)


def case_first_and_second(c):
    say("case: first backup")
    c.run()
    check(c.borg("list", c.repo, ok=None, passphrase="").returncode != 0, "the repository opens without its passphrase")
    check(os.path.exists(f"{c.top}/app/data/cosmic-ext-canopus/key-{SET_ID}.txt"), "no exported key")
    c.verify_good()
    first = c.ours()[0]
    old = c.expected()
    c.add_foreign()

    say("case: second backup, with changes")
    c.write("Documents/new.txt", b"new")
    c.write("Projects/web/index.js", b"changed")
    os.remove(os.path.join(c.home, "Projects/web/node_modules/x/index.js"))
    c.age(8 * 86400)
    before = c.ours()
    c.run()
    c.verify_good(before=before)
    c.compare(first, old)
    status = c.status()
    same(status["tested"]["differ"], 0, "restore test")
    check(status["tested"]["files"] > 0, "the restore test compared nothing")
    check(status["checked"] is not None, "the repository was not checked")

    say("case: nearly everything unchanged")
    c.write("Documents/new.txt", b"newer")
    c.age(2 * 3600)
    before = c.ours()
    c.run()
    c.verify_good(before=before)


def case_due(c):
    say("case: daily, not due and due")
    later = datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(hours=1)
    c.schedule = {"Daily": {"hour": later.hour, "minute": later.minute}}
    c.save_settings()
    before = c.ours()
    runs = len(c.history())
    c.run()
    same(c.ours(), before, "a backup was made before its time")
    same(len(c.history()), runs, "history of a tick with nothing due")
    check(c.status()["next"] is not None, "no next time")
    c.age(25 * 3600)
    c.run()
    c.verify_good(before=before)
    c.schedule = "Hourly"
    c.save_settings()


def seed(c, count, hours):
    """Backups of this set made with borg itself, `hours` apart, the newest three hours ago."""
    now = datetime.datetime.now(datetime.timezone.utc).replace(microsecond=0)
    for n in range(count):
        when = now - datetime.timedelta(days=1, hours=3 + n * hours)
        stamp = when.strftime("%Y-%m-%dT%H:%M:%S")
        name = f"Backups-{c.host}-{SET_ID}-{stamp}"
        c.borg("create", "--timestamp", stamp, f"{c.repo}::{name}", "Projects/web/index.js", cwd=c.home)


def pruned_by_borg(c, copy, newest):
    """What `borg prune` keeps of a copy of the repository, to which the backup the runner made is added."""
    name, start = newest, newest[-19:]
    c.borg("create", "--timestamp", start, f"{copy}::{name}", "Projects/web/index.js", cwd=c.home, base="copy")
    rules = ["--keep-hourly", "24", "--keep-daily", "7", "--keep-weekly", "4", "--keep-monthly", "2"]
    glob = f"Backups-{c.host}-{SET_ID}-*"
    out = c.borg("prune", "--dry-run", "--list", "--glob-archives", glob, *rules, copy, base="copy")
    kept = [line for line in out.stderr.decode().splitlines() if line.startswith("Keeping archive")]
    return sorted(next(w for w in line.split() if w.startswith("Backups-")) for line in kept)


def case_keeping(c):
    say("case: keeping, after a simulated month and more")
    seed(c, 130, 7)
    c.keep, c.keep_confirmed = SHORT, SHORT
    c.save_settings()
    c.age(2 * 86400)
    copy = f"{c.top}/repo.copy"
    shutil.copytree(c.repo, copy)
    before = c.ours()
    c.run()
    after = c.ours()
    # The newest three always stay, which borg has no rule for.
    wanted = sorted(set(pruned_by_borg(c, copy, after[-1])) | set((before + after[-1:])[-3:]))
    say(f"{len(before) + 1} backups of ours, {len(after)} kept")
    check(len(after) < len(before) / 2, "little was removed")
    same(after, wanted, "what is kept, against borg prune")
    c.verify_good()


def big(c, seed_number):
    c.write("Videos/big", random.Random(seed_number).randbytes(150 << 20))


def interrupted_create(c, number):
    """Starts a run over a large new file and returns it once borg has sent a part."""
    c.compression = "zlib,6"
    c.save_settings()
    big(c, number)
    c.age(2 * 3600)
    size = size_of(c.repo)
    process = c.start()
    wait_for("borg to send data", lambda: size_of(c.repo) > size + (10 << 20))
    check(process.poll() is None, "the run ended before it could be interrupted")
    return process


def finish_after_interruption(c, before):
    c.compression = "zstd,1"
    c.save_settings()
    c.age(2 * 3600)
    c.run()
    c.verify_good(before=before)


def case_stop(c):
    say("case: stop during create")
    before = c.ours()
    process = interrupted_create(c, 1)
    open(c.state_file("stop"), "w").close()
    process.send_signal(signal.SIGINT)
    same(process.wait(timeout=90), 0, "exit after a stop")
    c.check_repository()
    same(c.ours(), before, "a stopped run made a backup")
    check(any(".checkpoint" in n for n in c.archives()), "no checkpoint was kept")
    same(c.history()[-1]["code"], "stopped", "history")
    same(c.status()["trouble"]["what"], "Stopped", "status")
    finish_after_interruption(c, before)


def case_kill_create(c):
    say("case: kill -9 of the runner during create")
    before = c.ours()
    runs = len(c.history())
    process = interrupted_create(c, 2)
    process.kill()
    process.wait()
    wait_for("borg to end by itself", lambda: not borgs(c.repo, "create"), 90)
    c.check_repository()
    same(c.ours(), before, "a killed run made a backup")
    same(len(c.history()), runs, "history")
    finish_after_interruption(c, before)


def case_kill_delete(c):
    say("case: kill -9 of the runner during delete")
    c.keep, c.keep_confirmed = EVERYTHING, None
    c.save_settings()
    seed(c, 90, 11)
    c.keep, c.keep_confirmed = SHORT, SHORT
    c.save_settings()
    c.age(2 * 86400)
    before = c.ours()
    process = c.start()
    # It is held while it has the repository locked, so that the runner surely dies in the middle of it.
    wait_for("borg delete", lambda: borgs(c.repo, "delete") and os.path.exists(f"{c.repo}/lock.exclusive"))
    held = borgs(c.repo, "delete")
    check(held, "the removal ended before it could be interrupted")
    signal_all(held, signal.SIGSTOP)
    process.kill()
    process.wait()
    signal_all(held, signal.SIGCONT)
    wait_for("borg to end by itself", lambda: not borgs(c.repo, "delete"), 90)
    c.check_repository()
    left = c.ours()
    say(f"{len(before) + 1} backups of ours before, {len(left)} after the kill")
    check(set(left) - set(before), "the backup made before the removal is gone")
    c.age(2 * 86400)
    c.run()
    done = c.ours()
    check(len(done) < len(before) / 2, f"the next run did not finish the removal: {len(done)}")
    c.verify_good()


def case_wrong_passphrase(c):
    say("case: wrong passphrase")
    c.save_passphrase("not the passphrase")
    c.age(2 * 3600)
    before = files_of(c.repo)
    c.run()
    same(c.status()["trouble"]["what"], "WrongPassphrase", "status")
    same(c.history()[-1]["code"], "passphrase-wrong", "history")
    check(files_of(c.repo) == before, "the repository was written to")
    runs = len(c.history())
    c.age(20 * 60)
    c.run()
    same(len(c.history()), runs, "it was tried again before its time")
    c.save_passphrase(PASSPHRASE)
    c.age(2 * 3600)
    ours = c.ours()
    c.run()
    c.verify_good(before=ours)


def case_stranger(c):
    say("case: another repository, with another passphrase, at the place for one run")
    os.rename(c.repo, f"{c.repo}.ours")
    c.borg("init", "--encryption", "repokey-blake2", c.repo, passphrase="another")
    before = files_of(c.repo)
    c.age(2 * 3600)
    c.run()
    same(c.status()["trouble"]["what"], "NotYours", "status")
    check(files_of(c.repo) == before, "it was written to")
    shutil.rmtree(c.repo)
    os.rename(f"{c.repo}.ours", c.repo)
    ours = c.ours()
    c.age(2 * 3600)
    c.run()
    c.verify_good(before=ours)


def lock_of(c):
    try:
        return os.listdir(f"{c.repo}/lock.exclusive")
    except FileNotFoundError:
        return []


def case_locks(c):
    say("case: a program in a container has the repository; Stop")
    held = f"{c.top}/held"
    number = next(n for n in range(700, 9999) if not os.path.exists(f"/proc/{n}"))
    inside = (f"echo {number - 1} > /proc/sys/kernel/ns_last_pid; "
              f"borg with-lock {c.repo} sh -c 'touch {held}; sleep 600'; true")
    environment = dict(PATH=os.environ["PATH"], HOME=f"{c.top}/observer", BORG_BASE_DIR=f"{c.top}/observer",
                       BORG_PASSPHRASE=PASSPHRASE)
    other = subprocess.Popen(["unshare", "-Urpf", "--kill-child", "--mount-proc", "sh", "-c", inside],
                             env=environment, stderr=subprocess.DEVNULL)
    try:
        wait_for("the lock", lambda: os.path.exists(held))
        lock = lock_of(c)
        same([name.rsplit(".", 1)[1] for name in lock], [f"{number}-0"], "the number in the lock")
        c.age(2 * 3600)
        process = c.start()
        time.sleep(15)
        check(process.poll() is None, "the run did not wait")
        same(borgs(c.repo, "list") + borgs(c.repo, "create"), [], "borg was started")
        same(lock_of(c), lock, "the other's lock")
        open(c.state_file("stop"), "w").close()
        stopped = time.monotonic()
        process.send_signal(signal.SIGINT)
        same(process.wait(timeout=60), 0, "exit after a stop")
        check(time.monotonic() - stopped < 5, "a waiting run does not stop at once")
        same(lock_of(c), lock, "the other's lock after the stop")
    finally:
        other.kill()
        other.wait()
    # It was killed, so its lock is left, until the computer is started again.
    shutil.rmtree(f"{c.repo}/lock.exclusive")
    c.age(2 * 3600)
    c.run()
    c.verify_good()

    say("case: everything killed at once, which leaves a lock of our own")
    ours = c.ours()
    process = interrupted_create(c, 4)
    left = lock_of(c)
    signal_all([process.pid] + borgs(c.repo, "create"), signal.SIGKILL)
    process.wait()
    same(lock_of(c), left, "the lock that is left")
    same(len(left), 1, "locks")
    finish_after_interruption(c, ours)
    check("cut-off" in [run["code"] for run in c.history()], "the run that was cut off is not in the history")


def case_core(c):
    say("case: no core dump")
    process = interrupted_create(c, 5)
    for pid in borgs(c.repo, "create"):
        with open(f"/proc/{pid}/limits") as f:
            core = next(line for line in f if line.startswith("Max core file size"))
        same(core.split()[4:6], ["1", "1"], "borg's limit")
    # What may not be dumped belongs to root in /proc.
    same(os.stat(f"/proc/{process.pid}/mem").st_uid, 0, "the runner's memory can be dumped")
    process.send_signal(signal.SIGINT)
    process.wait(timeout=90)
    ours = c.ours()
    finish_after_interruption(c, ours)


def in_archive(c, name):
    listed = c.borg("list", "--short", f"{c.repo}::{name}").stdout
    return sorted("/" + os.fsdecode(line) for line in listed.splitlines())


def case_folders(c):
    say("case: chosen folders: a link, inside a skipped one, emptied, all empty")
    photos, link = f"{c.top}/disk/Photos", f"{c.top}/Photos"
    os.makedirs(photos)
    for n in range(20):
        with open(f"{photos}/{n}", "w") as out:
            out.write("x" * n)
    os.symlink(photos, link)
    mine = f"{c.home}/Projects/web/node_modules/mine"
    c.write("Projects/web/node_modules/mine/file", b"mine")
    c.write("Projects/web/node_modules/mine/__pycache__/x", b"left out")
    c.roots = [f"{c.home}/Documents", link, mine]
    c.save_settings()
    c.run()
    same(c.status()["trouble"], None, "trouble")
    first = c.ours()[-1]
    got = in_archive(c, first)
    same([n for n in got if n.startswith(photos + "/")], sorted(f"{photos}/{n}" for n in range(20)), "of the link")
    same([n for n in got if n.startswith(mine)], [mine, f"{mine}/file"], "of the folder in a skipped one")

    for n in range(20):
        os.remove(f"{photos}/{n}")
    c.keep = dict(everything=False, hourly=1, daily=0, weekly=0, monthly=0, yearly=0)
    c.keep_confirmed = c.keep
    c.save_settings()
    for _ in range(6):
        c.age(2 * 86400)
        c.run()
        missing = c.status()["missing"]
        same([(m["folder"], m["gone"]) for m in missing], [(link, False)], "missing")
        same(c.status()["trouble"]["what"]["FolderEmpty"]["folder"], link, "status")
    ours = c.ours()
    check(first in ours, "the last backup with the files is gone")
    same(len(ours), 4, "backups that stay: the last with the files and the newest three")

    shutil.rmtree(f"{c.home}/Documents")
    os.remove(f"{mine}/file")
    c.age(2 * 3600)
    c.run()
    same(c.ours(), ours, "a backup of nothing")
    same(c.status()["last_good"]["archive"], c.archives()[ours[-1]]["id"], "the last good backup")
    c.check_repository()


def case_places(c):
    say("case: a folder with braces in its name, and an address with file://")
    c.repo = f"{c.top}/{{user}} {{now}}/repo"
    os.makedirs(os.path.dirname(c.repo))
    c.url = f"file://{c.repo}"
    c.save_settings()
    for _ in range(2):
        c.run()
        same(c.status()["trouble"], None, "trouble")
        c.age(2 * 3600)
    # borg fills in what is in braces, so it is asked about it under another name.
    there = c.repo
    c.repo = f"{c.top}/plain"
    os.symlink(there, c.repo)
    same(len(c.ours()), 2, "backups")

    say("case: its file system is away and the state is lost")
    os.rename(there, f"{c.top}/away")
    os.remove(c.memory_file())
    c.run()
    same(c.status()["trouble"]["what"] if c.status()["trouble"] else c.status()["state"],
         {"Waiting": {"Disk": f"file://{there}"}}, "status")
    check(not os.path.exists(there), "a second repository was made")
    os.rename(f"{c.top}/away", there)
    c.run()
    same(len(c.ours()), 3, "backups once it is back")


def file_system_id(path):
    """The id and the mount of the file system that `path` is on."""
    best = None
    with open("/proc/self/mountinfo") as f:
        for line in f:
            left, right = line.split(" - ")
            root, point = left.split()[3:5]
            source = right.split()[1]
            if os.path.commonpath([path, point]) == point and (best is None or len(point) >= len(best[0])):
                best = (point, root, source)
    point, root, source = best
    for name in os.listdir("/dev/disk/by-uuid"):
        if os.path.realpath(f"/dev/disk/by-uuid/{name}") == os.path.realpath(source):
            return name, point, root
    raise SystemExit(f"FAILED: {path} is on a file system without an id; pass --work on a disk")


def case_disk(c):
    say("case: repository on a disk that is missing and back")
    uuid, point, root = file_system_id(c.repo)
    folder = os.path.join(root, os.path.relpath(c.repo, point))
    there = dict(uuid=uuid, label="Field Disk", folder=folder)
    away = dict(there, uuid="0000-made-up")
    c.disk = away
    c.save_settings()
    c.run()
    same(c.status()["state"], {"Waiting": {"Disk": "Field Disk"}}, "status")
    check(not os.path.exists(c.repo), "a repository was made while the disk is away")
    c.disk = there
    c.save_settings()
    c.run()
    c.verify_good()
    c.disk = away
    c.save_settings()
    c.age(2 * 3600)
    before = files_of(c.repo)
    c.run()
    same(c.status()["state"], {"Waiting": {"Disk": "Field Disk"}}, "status")
    check(files_of(c.repo) == before, "the repository changed while its disk was away")
    c.disk = there
    c.save_settings()
    ours = c.ours()
    c.run()
    c.verify_good(before=ours)


def resize(disk, kib):
    # With -i the mount program adds no options of its own, which a namespace's user may not change.
    subprocess.run(["mount", "-i", "-o", f"remount,size={kib}k", "tmpfs", disk], check=True)


def case_full(c):
    say("case: full disk")
    disk = f"{c.top}/small"
    os.mkdir(disk)
    # borg wants more than its 2 GB reserve free. The disk takes only the memory that is written to it.
    subprocess.run(["mount", "-t", "tmpfs", "-o", "size=3000000k", "tmpfs", disk], check=True)
    c.repo = f"{disk}/repo"
    c.save_settings()
    c.run()
    c.verify_good()
    first = c.ours()
    old = c.expected()
    c.add_foreign()
    big(c, 3)
    c.age(2 * 3600)
    used = os.statvfs(disk)
    used = (used.f_blocks - used.f_bfree) * used.f_frsize // 1024
    # About 100 MB of room is left for the 150 MB file.
    resize(disk, used + 100_000)
    c.run()
    same(c.status()["trouble"]["what"], "DiskFull", "status")
    same(c.history()[-1]["code"], "full", "history")
    # `borg check` itself writes the repository's config, and there may be no byte left.
    resize(disk, used + 110_000)
    c.check_repository()
    same(c.ours(), first, "backups after the disk was full")
    c.compare(first[-1], old)
    with open(f"{c.repo}/config") as f:
        check("additional_free_space = 2G" in f.read(), "the reserve was not taken again")
    resize(disk, 3000000)
    os.remove(os.path.join(c.home, "Videos/big"))
    c.age(2 * 3600)
    c.run()
    c.verify_good(before=first)


# Each group runs on a computer of its own, in this order.
GROUPS = {
    "main": [case_first_and_second, case_due, case_keeping, case_stop, case_kill_create, case_kill_delete,
             case_wrong_passphrase, case_stranger, case_locks, case_core],
    "folders": [case_folders],
    "places": [case_places],
    "disk": [case_disk],
    "full": [case_full],
}


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("groups", nargs="*", default=list(GROUPS), help=f"which of {', '.join(GROUPS)}")
    parser.add_argument("--work", default="/var/tmp", help="a folder to work below")
    parser.add_argument("--keep", action="store_true", help="leave the work folder")
    parser.add_argument("--runner", default=f"{TOP}/target/debug/cosmic-ext-canopus-run")
    parser.add_argument("--fixture", default=f"{TOP}/target/debug/make-fixture")
    parser.add_argument("--in-mount-namespace", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    for program in [args.runner, args.fixture]:
        check(os.path.isfile(program), f"{program} is not built")
    for name in args.groups:
        check(name in GROUPS, f"no such group: {name}")
    # A bus socket's path is short, so the second start of this script for the full disk works in the same folder.
    inner = args.in_mount_namespace
    work = args.work if inner else tempfile.mkdtemp(prefix="trial-", dir=os.path.abspath(args.work))
    started = time.monotonic()
    try:
        for name in args.groups:
            if name == "full" and not args.in_mount_namespace:
                again = ["unshare", "-rm", sys.executable, os.path.abspath(__file__), "full", "--in-mount-namespace",
                         "--work", work, "--runner", args.runner, "--fixture", args.fixture]
                check(subprocess.run(again + (["--keep"] if args.keep else [])).returncode == 0, "full disk")
                continue
            computer = None
            try:
                computer = Computer(os.path.join(work, name), args.runner, args.fixture)
                for case in GROUPS[name]:
                    case(computer)
            finally:
                if computer:
                    computer.stop()
    finally:
        if args.keep and not inner:
            say(f"left in {work}")
        elif not inner:
            shutil.rmtree(work, ignore_errors=True)
    if not inner:
        say(f"all as it should be: {', '.join(args.groups)} in {time.monotonic() - started:.0f} s")


if __name__ == "__main__":
    main()
