"""Stands in for the user's systemd on a virtual desktop's bus, and for the runner: every call is written to stdout,
starting the service writes a running status.json and stopping it an idle one. With a RUNNER command, starting the
service runs that instead, and stopping it sends it SIGINT.

usage: fake-systemd.py STATE_FOLDER NOW [RUNNER...]
  DBUS_SESSION_BUS_ADDRESS must point at the virtual desktop's bus. NOW is seconds since 1970.
"""
import fcntl, json, os, signal, subprocess, sys, time

from gi.repository import Gio, GLib

state, now, runner = sys.argv[1], int(sys.argv[2]), sys.argv[3:]
runs = []
XML = """<node><interface name="org.freedesktop.systemd1.Manager">
<method name="StartUnit"><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="o" direction="out"/></method>
<method name="StopUnit"><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="o" direction="out"/></method>
<method name="EnableUnitFiles"><arg type="as" direction="in"/><arg type="b" direction="in"/><arg type="b" direction="in"/>
<arg type="b" direction="out"/><arg type="a(sss)" direction="out"/></method>
<method name="DisableUnitFiles"><arg type="as" direction="in"/><arg type="b" direction="in"/>
<arg type="a(sss)" direction="out"/></method>
<method name="Reload"/>
</interface></node>"""


held = []


def lock(running):
    """The runner's lock, without which a running status counts as idle."""
    while held:
        os.close(held.pop())
    if running:
        fd = os.open(os.path.join(state, "run.lock"), os.O_WRONLY | os.O_CREAT, 0o600)
        fcntl.flock(fd, fcntl.LOCK_EX)
        held.append(fd)


def write(running):
    os.makedirs(state, mode=0o700, exist_ok=True)
    lock(running)
    path = os.path.join(state, "status.json")
    try:
        with open(path) as f:
            status = json.load(f)
    except OSError:
        status = {}
    status["tick"] = now * 10**9
    status["state"] = (
        {"Running": {"step": "BackingUp", "files": 1204, "new_bytes": 1400000000, "read": 120000000000,
                     "total": 372000000000, "left": {"secs": 1500, "nanos": 0}}} if running else "Idle"
    )
    with open(path + ".new", "w") as f:
        json.dump(status, f)
    os.replace(path + ".new", path)


def call(_bus, _sender, _path, _interface, method, args, invocation):
    values = args.unpack()
    print(time.strftime("%H:%M:%S"), method, values, flush=True)
    if method in ("StartUnit", "StopUnit"):
        if values[0].endswith(".service"):
            if not runner:
                write(method == "StartUnit")
            elif method == "StartUnit":
                runs.append(subprocess.Popen(runner, stdout=sys.stdout, stderr=sys.stdout))
            else:
                for run in runs:
                    if run.poll() is None:
                        run.send_signal(signal.SIGINT)
        invocation.return_value(GLib.Variant("(o)", ("/org/freedesktop/systemd1/job/1",)))
    elif method == "EnableUnitFiles":
        invocation.return_value(GLib.Variant("(ba(sss))", (True, [])))
    elif method == "DisableUnitFiles":
        invocation.return_value(GLib.Variant("(a(sss))", ([],)))
    else:
        invocation.return_value(None)


bus = Gio.bus_get_sync(Gio.BusType.SESSION)
bus.register_object("/org/freedesktop/systemd1", Gio.DBusNodeInfo.new_for_xml(XML).interfaces[0], call)
Gio.bus_own_name_on_connection(bus, "org.freedesktop.systemd1", Gio.BusNameOwnerFlags.DO_NOT_QUEUE, None,
                               lambda *_: sys.exit("the name is taken"))
print("ready", flush=True)
GLib.MainLoop().run()
