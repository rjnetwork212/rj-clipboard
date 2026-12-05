"""A stand-in RemoteDesktop portal that logs what it is asked to type."""
import sys

from gi.repository import Gio, GLib

LOG, ANSWER = sys.argv[1], sys.argv[2]  # ANSWER: allow | deny
XML = """<node><interface name="org.freedesktop.portal.RemoteDesktop">
<method name="CreateSession"><arg type="a{sv}" direction="in"/><arg type="o" direction="out"/></method>
<method name="SelectDevices"><arg type="o" direction="in"/><arg type="a{sv}" direction="in"/>
<arg type="o" direction="out"/></method>
<method name="Start"><arg type="o" direction="in"/><arg type="s" direction="in"/>
<arg type="a{sv}" direction="in"/><arg type="o" direction="out"/></method>
<method name="NotifyKeyboardKeysym"><arg type="o" direction="in"/><arg type="a{sv}" direction="in"/>
<arg type="i" direction="in"/><arg type="u" direction="in"/></method>
</interface></node>"""
tokens = [0]


def log(line):
    with open(LOG, "a") as handle:
        handle.write(line + "\n")


def called(bus, sender, _path, _iface, method, params, invocation):
    args = params.unpack()
    if method == "NotifyKeyboardKeysym":
        log(f"key {args[2]:#x} {args[3]}")
        invocation.return_value(None)
        return
    options = args[-1]
    request = (f"/org/freedesktop/portal/desktop/request/"
               f"{sender[1:].replace('.', '_')}/{options['handle_token']}")
    results, code = {}, 0
    if method == "CreateSession":
        results["session_handle"] = GLib.Variant("s", "/org/freedesktop/portal/desktop/session/x/y")
    elif method == "SelectDevices":
        log(f"select types={options['types']} persist={options['persist_mode']} "
            f"restore={options.get('restore_token', '-')}")
    else:
        log("start")
        code = 1 if ANSWER == "deny" else 0
        tokens[0] += 1
        results = {"devices": GLib.Variant("u", 1),
                   "restore_token": GLib.Variant("s", f"token-{tokens[0]}")}
    invocation.return_value(GLib.Variant("(o)", (request,)))
    bus.emit_signal(sender, request, "org.freedesktop.portal.Request", "Response",
                    GLib.Variant("(ua{sv})", (code, results)))


def acquired(bus, _name):
    info = Gio.DBusNodeInfo.new_for_xml(XML).interfaces[0]
    bus.register_object("/org/freedesktop/portal/desktop", info, called, None, None)
    log("ready")


Gio.bus_own_name(Gio.BusType.SESSION, "org.freedesktop.portal.Desktop",
                 Gio.BusNameOwnerFlags.NONE, acquired, None, None)
GLib.MainLoop().run()
