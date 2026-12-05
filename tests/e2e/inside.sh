# Runs inside a private D-Bus session started by run.sh. Never touches your desktop.
set -u
BIN=$1; HERE=$2; T=$3
nap() { python3 -c "import time; time.sleep($1)"; }
fails=0
check() { # description, command...
    local what=$1; shift
    if "$@" >/dev/null 2>&1; then echo "ok    $what"; else echo "FAIL  $what"; fails=$((fails+1)); fi
}
has() { grep -qF -- "$2" "$1"; }
hasnt() { ! grep -qF -- "$2" "$1"; }

python3 "$HERE/fake_portal.py" "$T/portal.log" allow & PORTAL=$!
nap 1
gnome-shell --headless --wayland-display rj-test --virtual-monitor 1280x800 >"$T/shell.log" 2>&1 & SHELL_PID=$!
for i in $(seq 60); do grep -q 'Wayland display name' "$T/shell.log" && break; nap 0.5; done
nap 4
export DISPLAY=$(grep -o 'public X11 display :[0-9]*' "$T/shell.log" | grep -o ':[0-9]*')
export XAUTHORITY=$(ls "$XDG_RUNTIME_DIR"/.mutter-Xwaylandauth.*)
export GDK_BACKEND=x11 XDG_SESSION_TYPE=wayland
app() { timeout 20 "$BIN" "$@"; }
client() { timeout 15 python3 "$HERE/client.py" "$@"; }
export_now() { app export "$T/out.json" >/dev/null && python3 - "$T/out.json" >"$T/clips.txt" <<'PY'
import base64, json, sys
for c in json.load(open(sys.argv[1]))["clips"]:
    f = {k: base64.b64decode(v) for k, v in c["formats"].items()}
    text = f.get("UTF8_STRING", b"")
    shown = f"len={len(text)}" if len(text) > 100 else text.decode()
    print(shown, "targets=" + ",".join(sorted(f)))
PY
}

"$BIN" daemon >"$T/daemon.log" 2>&1 & DAEMON=$!
nap 2
check "daemon answers" app pause
check "pause off again" app pause
check "second daemon exits quietly" app daemon

echo "-- capture"
client text "halo dunia"
client html
client image
client big 3000000
client secret
nap 1
export_now
check "text recorded" has "$T/clips.txt" "halo dunia"
check "html format recorded" has "$T/clips.txt" "text/html"
check "image recorded as png only" has "$T/clips.txt" "image/png"
check "image conversions dropped" hasnt "$T/clips.txt" "image/bmp"
check "3 MB clip recorded (INCR)" has "$T/clips.txt" "len=3000000"
check "password-manager secret skipped" hasnt "$T/clips.txt" "hunter2"

echo "-- hostile client"
timeout 15 python3 "$HERE/hostile.py"
export_now
check "survives invalid atoms" kill -0 $DAEMON
check "still records the valid target" has "$T/clips.txt" "dari-klien-rusak"

echo "-- pause"
app pause
client text "saat-dijeda"
nap 1
app pause
export_now
check "nothing recorded while paused" hasnt "$T/clips.txt" "saat-dijeda"

echo "-- paste"
# newest first: hostile, big, image, html, halo
app paste-pos 5; nap 2
client read >"$T/read.txt"
check "older text back on clipboard" has "$T/read.txt" "READ 'halo dunia'"
check "portal asked for keyboard with persistence" has "$T/portal.log" "select types=1 persist=2 restore=-"
check "ctrl pressed then v" bash -c "grep '^key' '$T/portal.log' | head -4 | tr '\n' ' ' | grep -q 'key 0xffe3 1 key 0x76 1 key 0x76 0 key 0xffe3 0'"
# a pasted clip moves to the top: halo, hostile, big, image, html
app paste-pos 3; nap 2
client read >"$T/read.txt"
check "3 MB clip served back (INCR)" has "$T/read.txt" "READ len=3000000 only_B=True"
app paste-pos 5; nap 2
client read >"$T/read.txt"
check "html served back with text" has "$T/read.txt" "HTML b'<b>tebal</b>'"
check "permission requested only once" test "$(grep -c '^start' "$T/portal.log")" = 1
check "restore token saved privately" test "$(stat -c %a "$XDG_DATA_HOME/rj-clipboard/portal-token")" = 600
check "bad position reports error" bash -c "! '$BIN' paste-pos 999"

echo "-- restart keeps permission"
app quit; wait $DAEMON 2>/dev/null
"$BIN" daemon >>"$T/daemon.log" 2>&1 & DAEMON=$!
nap 2
app paste-pos 1; nap 2
check "saved token reused after restart" has "$T/portal.log" "restore=token-1"

echo "-- refusal"
app quit; wait $DAEMON 2>/dev/null
kill $PORTAL; wait $PORTAL 2>/dev/null
: >"$T/portal.log"
python3 "$HERE/fake_portal.py" "$T/portal.log" deny & PORTAL=$!
nap 1
"$BIN" daemon >"$T/deny.log" 2>&1 & DAEMON=$!
nap 2
app paste-pos 1; nap 2
app paste-pos 1; nap 2
check "refused permission is not asked again" test "$(grep -c '^start' "$T/portal.log")" = 1
check "no keys pressed when refused" hasnt "$T/portal.log" "key "

echo "-- window"
app show; nap 3
check "window process runs" pgrep -f "[r]j-clipboard popup"
python3 "$HERE/screenshot.py" "RJ Clipboard" "$T/window.png" >"$T/shot.log" 2>&1
check "window is on screen" test -s "$T/window.png"
python3 "$HERE/position.py" "RJ Clipboard" >"$T/position.txt" 2>&1; placed=$?
echo "      $(cat "$T/position.txt")"
check "window opens at the mouse pointer" test $placed = 0
app toggle; nap 2
check "toggle closes window" bash -c "! pgrep -f '[r]j-clipboard popup'"

echo "-- sync between two instances"
second() { XDG_DATA_HOME="$T/b/data" XDG_CONFIG_HOME="$T/b/config" XDG_RUNTIME_DIR="$T/b/run" "$@"; }
mkdir -p "$T/b/run" "$T/b/config/rj-clipboard" "$XDG_CONFIG_HOME/rj-clipboard"
chmod 700 "$T/b/run"
echo '{"sync_listen": true, "sync_port": 24999, "sync_password": "sandi-e2e-yang-panjang"}' >"$T/b/config/rj-clipboard/config.json"
echo '{"sync_peers": ["127.0.0.1:24999"], "sync_password": "sandi-e2e-yang-panjang", "paste_keys": ""}' >"$XDG_CONFIG_HOME/rj-clipboard/config.json"
app quit; wait $DAEMON 2>/dev/null
"$BIN" daemon >"$T/a.log" 2>&1 & DAEMON=$!
nap 2
client text "dikirim-lewat-jaringan"
nap 1
XAUTHORITY="$XAUTHORITY" second "$BIN" daemon >"$T/b.log" 2>&1 & SECOND=$!
nap 2
python3 - "$XDG_RUNTIME_DIR/rj-clipboard.sock" "$XDG_DATA_HOME/rj-clipboard/clips.db" <<'PY'
import json, socket, sqlite3, sys
db = sqlite3.connect(sys.argv[2])
clip = db.execute("select id from clips where text='dikirim-lewat-jaringan'").fetchone()[0]
s = socket.socket(socket.AF_UNIX); s.connect(sys.argv[1])
s.sendall((json.dumps({"cmd": "send", "ids": [clip]}) + "\n").encode()); print(s.recv(200))
PY
nap 2
second "$BIN" export "$T/b.json" >/dev/null
check "clip arrived on the other instance" bash -c "grep -q \"$(printf dikirim-lewat-jaringan | base64)\" '$T/b.json'"
second "$BIN" quit; wait $SECOND 2>/dev/null

echo "-- import"
app export "$T/all.json" >/dev/null
check "import skips duplicates" bash -c "'$BIN' import '$T/all.json' | grep -q '^0 clip'"
echo 'bukan json' >"$T/bad.json"
check "bad import file rejected" bash -c "! '$BIN' import '$T/bad.json'"

echo "-- broken settings must not delete history"
app quit; wait $DAEMON 2>/dev/null
before=$(app export "$T/before.json")
echo '{ rusak' >"$XDG_CONFIG_HOME/rj-clipboard/config.json"
"$BIN" daemon >"$T/broken.log" 2>&1 & DAEMON=$!
nap 2
client text "saat-config-rusak"
nap 1
check "history untouched, nothing recorded" test "$(app export "$T/after.json")" = "$before"
check "problem is reported" has "$T/broken.log" "rusak"
rm "$XDG_CONFIG_HOME/rj-clipboard/config.json"

echo "-- install and uninstall (temporary HOME)"
check "install" app install
nap 1
KEY=/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/rj-clipboard/
check "binary installed" test -x "$HOME/.local/bin/rj-clipboard"
check "autostart written" has "$XDG_CONFIG_HOME/autostart/rj-clipboard.desktop" " daemon"
check "hotkey registered" bash -c "gsettings get org.gnome.settings-daemon.plugins.media-keys custom-keybindings | grep -q '$KEY'"
check "uninstall" app uninstall
check "binary removed" test ! -e "$HOME/.local/bin/rj-clipboard"
check "hotkey removed" bash -c "! gsettings get org.gnome.settings-daemon.plugins.media-keys custom-keybindings | grep -q rj-clipboard"
check "history kept" test -s "$XDG_DATA_HOME/rj-clipboard/clips.db"

echo "-- privacy"
check "no group/other access to data" bash -c "test -z \"\$(find '$XDG_DATA_HOME/rj-clipboard' -type f -perm /077)\""

app quit
kill $PORTAL $SHELL_PID 2>/dev/null
wait $SHELL_PID 2>/dev/null
echo "--- daemon log"; grep -v -i appindicator "$T/daemon.log" | head -10
echo "failures: $fails"
test "$fails" = 0
