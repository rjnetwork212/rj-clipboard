"""A clipboard application used by the end-to-end test: copy and read data."""
import sys

import gi

gi.require_version("Gtk", "3.0")
gi.require_version("Gdk", "3.0")
from gi.repository import Gdk, GdkPixbuf, GLib, Gtk  # noqa: E402

BOARD = Gtk.Clipboard.get(Gdk.SELECTION_CLIPBOARD)
CLIPBOARD = Gdk.SELECTION_CLIPBOARD


def offer(formats):
    owner = Gtk.Invisible()
    owner.realize()

    def provide(_widget, selection, _info, _time):
        data = formats.get(selection.get_target().name())
        if data is not None:
            selection.set(selection.get_target(), 8, data)

    owner.connect("selection-get", provide)
    for info, target in enumerate(formats):
        Gtk.selection_add_target(owner, CLIPBOARD, Gdk.Atom.intern(target, False), info)
    Gtk.selection_owner_set(owner, CLIPBOARD, Gdk.CURRENT_TIME)
    return owner


def main():
    mode, args = sys.argv[1], sys.argv[2:]
    window = Gtk.Window()
    window.show()
    keep = []

    def go():
        if mode == "text":
            BOARD.set_text(args[0], -1)
        elif mode == "big":
            BOARD.set_text("B" * int(args[0]), -1)
        elif mode == "image":
            pixbuf = GdkPixbuf.Pixbuf.new(GdkPixbuf.Colorspace.RGB, False, 8, 80, 40)
            pixbuf.fill(0x3366CCFF)
            BOARD.set_image(pixbuf)
        elif mode == "html":
            keep.append(offer({"UTF8_STRING": b"tebal", "text/html": b"<b>tebal</b>"}))
        elif mode == "secret":
            keep.append(offer({"UTF8_STRING": b"hunter2-rahasia",
                               "x-kde-passwordManagerHint": b"secret"}))
        elif mode == "read":
            text = BOARD.wait_for_text()
            if text and len(text) > 100:
                print(f"READ len={len(text)} only_B={set(text) == {'B'}}", flush=True)
            else:
                print(f"READ {text!r}", flush=True)
            html = BOARD.wait_for_contents(Gdk.Atom.intern("text/html", False))
            if html:
                print(f"HTML {html.get_data()!r}", flush=True)
            Gtk.main_quit()
        elif mode == "entry":
            pass
        return False

    if mode == "entry":
        # waits for synthetic ctrl+v and reports what arrived
        entry = Gtk.Entry()
        window.add(entry)
        window.show_all()
        window.present()
        entry.grab_focus()
        GLib.timeout_add(int(args[0]), lambda: (print(f"ENTRY {entry.get_text()!r}"),
                                               Gtk.main_quit()))
    else:
        GLib.timeout_add(500, go)
        if mode != "read":
            GLib.timeout_add(2000, Gtk.main_quit)
    Gtk.main()


main()
