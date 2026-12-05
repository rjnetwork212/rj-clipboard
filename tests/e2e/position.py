"""Print where the window is and where it should be for the current pointer."""
import sys

from Xlib import display


def find(window, title):
    for child in window.query_tree().children:
        if child.get_wm_name() == title and child.get_geometry().width > 100:
            return child
        found = find(child, title)
        if found:
            return found
    return None


disp = display.Display()
root = disp.screen().root
window = find(root, sys.argv[1])
if window is None:
    sys.exit("window not found")
size = window.get_geometry()
origin = root.translate_coords(window, 0, 0)  # window origin in root coordinates
pointer = root.query_pointer()
screen = disp.screen()
want_x = max(0, min(pointer.root_x, screen.width_in_pixels - size.width))
want_y = max(0, min(pointer.root_y, screen.height_in_pixels - size.height))
got_x, got_y = origin.x, origin.y
print(f"pointer=({pointer.root_x},{pointer.root_y}) window=({got_x},{got_y}) "
      f"size={size.width}x{size.height} screen={screen.width_in_pixels}x{screen.height_in_pixels} "
      f"expected=({want_x},{want_y})")
# the title bar may push the content down
sys.exit(0 if abs(got_x - want_x) <= 40 and abs(got_y - want_y) <= 80 else 1)
