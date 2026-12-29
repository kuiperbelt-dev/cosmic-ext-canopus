"""Stands in for COSMIC's notification service on a virtual desktop's bus: every Notify is written to stdout, and a
click is told by signals with no destination, as COSMIC does.

usage: fake-notifications.py FIFO
  DBUS_SESSION_BUS_ADDRESS must point at the virtual desktop's bus. FIFO takes the lines `click ID` and
  `forged ID`, the latter from another sender than the service.
"""
import os
import sys

from gi.repository import Gio, GLib

fifo = sys.argv[1]
NAME = "org.freedesktop.Notifications"
PATH = "/org/freedesktop/Notifications"
XML = """<node><interface name="org.freedesktop.Notifications">
<method name="Notify"><arg type="s" direction="in"/><arg type="u" direction="in"/><arg type="s" direction="in"/>
<arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="as" direction="in"/>
<arg type="a{sv}" direction="in"/><arg type="i" direction="in"/><arg type="u" direction="out"/></method>
</interface></node>"""
last = 0


def call(_bus, _sender, _path, _interface, _method, args, invocation):
    global last
    last += 1
    values = args.unpack()
    print("notify", last, "title=%r text=%r actions=%r" % (values[3], values[4], values[5]), flush=True)
    invocation.return_value(GLib.Variant("(u)", (last,)))


def connect():
    address = Gio.dbus_address_get_for_bus_sync(Gio.BusType.SESSION, None)
    flags = Gio.DBusConnectionFlags.AUTHENTICATION_CLIENT | Gio.DBusConnectionFlags.MESSAGE_BUS_CONNECTION
    return Gio.DBusConnection.new_for_address_sync(address, flags, None, None)


def click(bus, number):
    for name, args in (
        ("ActivationToken", GLib.Variant("(us)", (number, "made-up-token"))),
        ("ActionInvoked", GLib.Variant("(us)", (number, "default"))),
        ("NotificationClosed", GLib.Variant("(uu)", (number, 2))),
    ):
        bus.emit_signal(None, PATH, NAME, name, args)
    bus.flush_sync(None)


def command(channel, _condition):
    line = channel.readline().split()
    if line:
        click(service if line[0] == "click" else other, int(line[1]))
        print("sent", *line, flush=True)
    return True


service, other = connect(), connect()
service.register_object(PATH, Gio.DBusNodeInfo.new_for_xml(XML).interfaces[0], call, None, None)
Gio.bus_own_name_on_connection(service, NAME, Gio.BusNameOwnerFlags.NONE, lambda *_: print("ready", flush=True), None)
os.mkfifo(fifo)
# Open for writing too, so that the end of one writer is not the end of the lines.
pipe = os.fdopen(os.open(fifo, os.O_RDWR), "r")
GLib.io_add_watch(pipe, GLib.IO_IN, command)
GLib.MainLoop().run()
