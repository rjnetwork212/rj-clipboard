"""Save a PNG of the window with the given title."""
import sys

import gi

gi.require_version("Gdk", "3.0")
gi.require_version("GdkX11", "3.0")
from gi.repository import Gdk, GdkX11  # noqa: E402
from Xlib import display  # noqa: E402


def find(window, title):
    for child in window.query_tree().children:
        name = child.get_wm_name()
        if name == title and child.get_geometry().width > 100:
            return child
        found = find(child, title)
        if found:
            return found
    return None


title, path = sys.argv[1], sys.argv[2]
window = find(display.Display().screen().root, title)
if window is None:
    sys.exit("window not found")
Gdk.init([])
foreign = GdkX11.X11Window.foreign_new_for_display(Gdk.Display.get_default(), window.id)
size = window.get_geometry()
Gdk.pixbuf_get_from_window(foreign, 0, 0, size.width, size.height).savev(path, "png", [], [])
