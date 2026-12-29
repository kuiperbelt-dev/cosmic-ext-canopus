#!/usr/bin/env python3
"""The 3D history in a virtual desktop on made-up backups: pictures, and how smoothly it moves.

    tools/depth.py shots  PAST SHOTS_DIR [dark|light]
    tools/depth.py motion PAST              frame times, from the app's own log

PAST is a folder made by tools/past.py. Its index is kept in PAST/app, so only the first run reads the backups.
env:  BIN      the program (target/release/cosmic-ext-canopus)
      SIZE     of the window, 1100x720
      SCALE    of the desktop, 1
      NESTED=1 runs in cosmic-comp (COMP, /usr/bin/cosmic-comp) nested in vdesk
      SOFT=1   the compositor draws without a graphics card

Needs vdesk. The app gets a home and a runtime folder of its own; nothing touches the live desktop or real data.
"""
import json, os, re, shutil, subprocess, sys, tempfile, time

HERE = os.path.dirname(os.path.abspath(__file__))
BIN = os.environ.get("BIN", os.path.join(os.path.dirname(HERE), "target/release/cosmic-ext-canopus"))
W, H = (int(n) for n in os.environ.get("SIZE", "1100x720").split("x"))
SCALE = float(os.environ.get("SCALE", 1))
NESTED, SOFT = bool(os.environ.get("NESTED")), bool(os.environ.get("SOFT"))
# March 10, 2027, 15:00 UTC, an hour after the newest backup.
NOW = "1804690800"
os.environ.setdefault("VDESK_NAME", "backups-3d")
for v in ("WAYLAND_DISPLAY", "DISPLAY", "DBUS_SESSION_BUS_ADDRESS"):
    os.environ.pop(v, None)


def say(text):
    print(time.strftime("%H:%M:%S"), text, flush=True)


def vdesk(*a, env=None):
    return subprocess.run(["vdesk", *a], capture_output=True, text=True, env=env)


class Desk:
    """A virtual desktop with the app in it."""

    def __init__(self, past, theme="dark", settings=None):
        self.past, self.procs = os.path.abspath(past), []
        self.work = tempfile.mkdtemp(prefix="backups-depth.")
        for d in ("config", "cache", "state", "run"):
            os.makedirs(f"{self.work}/{d}")
        os.chmod(f"{self.work}/run", 0o700)
        mode = f"{self.work}/config/cosmic/com.system76.CosmicTheme.Mode/v1"
        os.makedirs(mode)
        for name, on in (("is_dark", theme == "dark"), ("auto_switch", False)):
            with open(f"{mode}/{name}", "w") as f:
                f.write("true" if on else "false")
        data = f"{self.past}/app/cosmic-ext-canopus"
        os.makedirs(data, exist_ok=True)
        with open(f"{data}/window.json", "w") as f:
            json.dump({"location": {"url": f"{self.past}/repo"}, **(settings or {})}, f)

    def __enter__(self):
        outer = tuple(round(n * SCALE) for n in (W, H))
        self.outer = outer
        env = dict(os.environ)
        if SOFT:
            env.update(WLR_RENDERER="pixman")
        up = vdesk("start", "%dx%d" % outer, env=env)
        if up.returncode:
            sys.exit(up.stdout + up.stderr)
        state = f"{os.environ['XDG_RUNTIME_DIR']}/vdesk-{os.environ['VDESK_NAME']}/env"
        desk = dict(line.strip().split("=", 1) for line in open(state))
        self.socket = f"{os.environ['XDG_RUNTIME_DIR']}/{desk['WAYLAND_DISPLAY']}"
        if SCALE != 1:
            vdesk("sh", "swaymsg", "output", "HEADLESS-1", "scale", str(SCALE))
        self.pointer = subprocess.Popen([sys.executable, "-I", f"{HERE}/vinput.py", self.socket, str(outer[0]), str(outer[1])],
                                        stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        self.procs.append(self.pointer)
        self.send("wait 0.2")
        self.env = {
            "PATH": os.environ["PATH"], "HOME": f"{self.past}/live/home/ada", "LANG": "en_US.UTF-8", "TZ": "UTC",
            "XDG_DATA_HOME": f"{self.past}/app", "XDG_CONFIG_HOME": f"{self.work}/config",
            "XDG_CACHE_HOME": f"{self.work}/cache", "XDG_STATE_HOME": f"{self.work}/state",
            "XDG_RUNTIME_DIR": f"{self.work}/run", "BORG_BASE_DIR": f"{self.past}/home/borg",
            "BORG_UNKNOWN_UNENCRYPTED_REPO_ACCESS_IS_OK": "yes", "WAYLAND_DISPLAY": self.socket,
            "DBUS_SESSION_BUS_ADDRESS": desk["DBUS_SESSION_BUS_ADDRESS"],
            "DBUS_SYSTEM_BUS_ADDRESS": f"unix:path={self.work}/none", "COSMIC_DISABLE_DIRECT_SCANOUT": "1",
            "BACKUPS_NOW": NOW, "BACKUPS_LIVE_ROOT": f"{self.past}/live", "BACKUPS_DISKS": "", "BACKUPS_FRAMES": "1",
            "BACKUPS_ROOT": f"{self.work}/root",
            **({"ICED_BACKEND": os.environ["ICED_BACKEND"]} if "ICED_BACKEND" in os.environ else {}),
        }
        if NESTED:
            self.nest()
        return self

    def nest(self):
        env = {**self.env, "COSMIC_BACKEND": "winit", **({"LIBGL_ALWAYS_SOFTWARE": "1"} if SOFT else {})}
        comp = subprocess.Popen([os.environ.get("COMP", "/usr/bin/cosmic-comp")], env=env, stderr=subprocess.STDOUT,
                                stdout=open(f"{self.work}/comp.log", "w"))
        self.procs.append(comp)
        for _ in range(100):
            names = [f for f in os.listdir(f"{self.work}/run") if re.fullmatch(r"wayland-\d+", f)]
            if names:
                time.sleep(2)
                self.env.update(WAYLAND_DISPLAY=names[0], XDG_CURRENT_DESKTOP="COSMIC")
                return
            time.sleep(0.1)
        sys.exit("cosmic-comp did not start: " + open(f"{self.work}/comp.log").read()[-500:])

    def __exit__(self, *_):
        for p in reversed(self.procs):
            p.terminate()
            try:
                p.wait(5)
            except subprocess.TimeoutExpired:
                p.kill()
        vdesk("stop")
        shutil.rmtree(self.work, ignore_errors=True)

    def start(self, *args):
        self.log = f"{self.work}/app.log"
        self.app = subprocess.Popen([BIN, *(args or ("--path", f"{self.past}/live/home/ada/Garden"))], env=self.env,
                                    stdout=open(self.log, "w"), stderr=subprocess.STDOUT)
        self.procs.append(self.app)
        self.wait("read .* backups|reading stopped", 1200)
        time.sleep(2)
        if NESTED:
            # cosmic-comp opens it two thirds as wide. This is its button to fill the screen.
            self.click(W * 5 // 6 - 65, round(H * 0.122) + 26)
            time.sleep(2)

    def said(self):
        return open(self.log, errors="replace").read()

    def wait(self, pattern, seconds=30, after=0):
        """Until the log holds the pattern, beyond the first `after` characters. Returns the last line with it."""
        end = time.time() + seconds
        while time.time() < end:
            found = [line for line in self.said()[after:].splitlines() if re.search(pattern, line)]
            if found:
                return found[-1]
            if self.app.poll() is not None:
                break
            time.sleep(0.05)
        sys.exit(f"no '{pattern}' in the log:\n" + self.said()[-3000:])

    def send(self, *commands):
        for c in commands:
            if c.startswith("move "):
                c = "move %d %d" % tuple(float(v) * SCALE for v in c.split()[1:])
            self.pointer.stdin.write(c + "\n")
            self.pointer.stdin.flush()
            if self.pointer.stdout.readline().strip() != "done":
                sys.exit("the virtual pointer stopped")

    def click(self, x, y):
        self.send(f"move {x - 1} {y}", "wait 0.1", f"move {x} {y}", "wait 0.1", "down", "wait 0.05", "up", "wait 0.1")

    def shot(self, path):
        os.makedirs(os.path.dirname(os.path.abspath(path)), exist_ok=True)
        done = vdesk("shot", path)
        if done.returncode:
            sys.exit(done.stderr)

    def flight(self, *commands):
        """Sends the commands and returns the app's numbers of the flight they start."""
        before = len(self.said())
        self.send(*commands)
        return re.sub(r"^.*flight: ", "", self.wait("flight: ", 60, before))


def shots(past, where, theme="dark"):
    with Desk(past, theme, {"history_3d": False}) as d:
        d.start()
        d.shot(f"{where}/{theme}-list.png")
    with Desk(past, theme, {"history_3d": True}) as d:
        d.start()
        d.shot(f"{where}/{theme}-rest.png")
        d.flight("key right")
        time.sleep(1)
        d.shot(f"{where}/{theme}-one-back.png")
        d.send("key right", "wait 0.13")
        d.shot(f"{where}/{theme}-moving.png")
        d.wait("flight: ")
        for _ in range(6):
            d.send("key right", "wait 0.15")
        time.sleep(2)
        d.send("key enter", "key down", "key down", "wait 0.5")
        d.shot(f"{where}/{theme}-in-the-list.png")
        d.send("key esc", "key end")
        time.sleep(5)
        d.shot(f"{where}/{theme}-oldest.png")
        print(d.said())


def motion(past):
    with Desk(past, settings={"history_3d": True}) as d:
        d.start()
        for name, commands in (
            ("one step", ["key right"]),
            ("ten steps, held", ["key right", "wait 0.05"] * 10),
            ("wheel, ten notches", [f"move {W // 2 + 380} 200", *["scroll -1", "wait 0.08"] * 10]),
            ("to the oldest", ["key end"]),
            ("back to the newest", ["key home"]),
        ):
            say(f"{name}: {d.flight(*commands)}")
            time.sleep(1)


if __name__ == "__main__":
    kinds = {"shots": shots, "motion": motion}
    if len(sys.argv) < 3 or sys.argv[1] not in kinds:
        sys.exit(__doc__)
    kinds[sys.argv[1]](*sys.argv[2:])
