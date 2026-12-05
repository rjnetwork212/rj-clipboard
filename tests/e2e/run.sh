#!/bin/sh
# End-to-end test in an isolated headless GNOME session with a temporary HOME.
# Needs: gnome-shell, dbus-run-session, python3-gi, gir1.2-gtk-3.0, python3-xlib.
set -eu
here=$(dirname "$(readlink -f "$0")")
bin=$(readlink -f "${1:-$here/../../target/release/rj-clipboard}")
T=$(mktemp -d /tmp/rjc-e2e.XXXXXX)
mkdir -m 700 "$T/run" "$T/home"
echo "work dir: $T"
env -i PATH=/usr/bin:/bin LANG=C.UTF-8 HOME="$T/home" \
    XDG_RUNTIME_DIR="$T/run" XDG_DATA_HOME="$T/home/.local/share" \
    XDG_CONFIG_HOME="$T/home/.config" XDG_DATA_DIRS=/usr/share \
    PYTHONPATH="${PYTHONPATH:-}" \
    timeout 240 dbus-run-session -- bash "$here/inside.sh" "$bin" "$here" "$T" 2>"$T/noise.log"
