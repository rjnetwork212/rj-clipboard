"""A broken clipboard owner: offers atoms that do not exist, then asks for one."""
import time

from Xlib import X, Xatom, display
from Xlib.protocol import event

disp = display.Display()
window = disp.screen().root.create_window(0, 0, 1, 1, 0, X.CopyFromParent)
clipboard = disp.intern_atom("CLIPBOARD")
targets = disp.intern_atom("TARGETS")
utf8 = disp.intern_atom("UTF8_STRING")
window.set_selection_owner(clipboard, X.CurrentTime)
disp.flush()
end = time.time() + 4
while time.time() < end:
    if not disp.pending_events():
        time.sleep(0.01)
        continue
    request = disp.next_event()
    if request.type != X.SelectionRequest:
        continue
    prop = request.property
    if request.target == targets:
        request.requestor.change_property(prop, Xatom.ATOM, 32, [0, 0x1FFFFFF, utf8])
    elif request.target == utf8:
        request.requestor.change_property(prop, utf8, 8, b"dari-klien-rusak")
    else:
        prop = X.NONE
    request.requestor.send_event(event.SelectionNotify(
        time=request.time, requestor=request.requestor, selection=request.selection,
        target=request.target, property=prop))
    disp.flush()
