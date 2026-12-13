#!/usr/bin/env bash
# Real mouse and keyboard events in Sway nested inside a private Xvfb.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
if [[ ${1:-} != --session ]]; then
    BASE="${1:-/tmp/opencode/yfiton-e2e}"
    mkdir -p "$BASE"
    T="$(mktemp -d "$(cd "$BASE" && pwd)/run.XXXXXX")"
    echo "Artifacts: $T"
    cat > "$T/bus.conf" <<'EOF'
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:tmpdir=/tmp</listen>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
EOF
    exec xvfb-run -a -s '-screen 0 1280x720x24' dbus-run-session \
        --config-file="$T/bus.conf" -- "$0" --session "$T"
fi

T="$2"
BIN="${YFITON_BIN:-$ROOT/target/debug/yfiton}"
CLIENT="${YFITON_CLIENT:-$ROOT/target/debug/yfiton-client}"
export XDG_RUNTIME_DIR="$T/runtime" XDG_CONFIG_HOME="$T/config" PULSE_SERVER="unix:$T/runtime/pulse"
export XDG_STATE_HOME="$T/state"
export GTK_A11Y=none GSK_RENDERER=cairo WLR_BACKENDS=x11 WLR_X11_OUTPUTS=1 WLR_RENDERER=pixman
unset WAYLAND_DISPLAY SWAYSOCK
mkdir -m 700 "$XDG_RUNTIME_DIR" "$XDG_CONFIG_HOME"
if [[ ${YFITON_REDUCED_MOTION:-0} == 1 ]]; then
    mkdir -p "$XDG_CONFIG_HOME/gtk-4.0"
    printf '[Settings]\ngtk-enable-animations=false\n' > "$XDG_CONFIG_HOME/gtk-4.0/settings.ini"
fi
cat > "$T/sway.conf" <<'EOF'
output * bg #1e1e2e solid_color
xwayland disable
focus_on_window_activation smart
focus_follows_mouse no
EOF

PIDS=()
trap 'kill "${PIDS[@]}" 2>/dev/null || true' EXIT
trap 'echo "Failed at line $LINENO, artifacts in $T" >&2' ERR
if [[ ${YFITON_TEST_AUDIO:-0} == 1 ]]; then
    export PIPEWIRE_RUNTIME_DIR="$XDG_RUNTIME_DIR" PULSE_RUNTIME_PATH="$XDG_RUNTIME_DIR/pulse"
    export PIPEWIRE_REMOTE=pipewire-0 PULSE_SERVER="unix:$PULSE_RUNTIME_PATH/native"
    mkdir -p "$PULSE_RUNTIME_PATH"
    pipewire > "$T/pipewire.log" 2>&1 &
    PIDS+=("$!")
    wireplumber --profile=policy > "$T/wireplumber.log" 2>&1 &
    PIDS+=("$!")
    pipewire-pulse > "$T/pipewire-pulse.log" 2>&1 &
    PIDS+=("$!")
    for _ in {1..100}; do
        if pactl info >/dev/null 2>&1; then break; fi
        sleep .05
    done
    pactl load-module module-null-sink sink_name=yfiton_test >/dev/null
fi
sway -d -c "$T/sway.conf" > "$T/sway.log" 2>&1 &
PIDS+=("$!")
for _ in {1..100}; do
    SWAYSOCK="$(find "$XDG_RUNTIME_DIR" -name 'sway-ipc.*' -print -quit)"
    [[ -n "$SWAYSOCK" ]] && break
    sleep .05
done
export SWAYSOCK WAYLAND_DISPLAY
WAYLAND_DISPLAY="$(find "$XDG_RUNTIME_DIR" -type s -name 'wayland-*' -printf '%f\n' -quit)"
swaymsg output '*' resolution 1280x720 >/dev/null
export GDK_BACKEND=wayland

WAYLAND_DEBUG=client "$BIN" > "$T/yfiton.log" 2>&1 &
PIDS+=("$!")
daemon_pid="$!"
for _ in {1..100}; do
    if "$CLIENT" count > /dev/null 2>&1; then break; fi
    sleep .05
done
stdbuf -oL gdbus monitor --session --dest org.freedesktop.Notifications > "$T/monitor.log" 2>&1 &
PIDS+=("$!")

api() {
    busctl --user call org.freedesktop.Notifications /org/freedesktop/Notifications \
        org.freedesktop.Notifications "$@"
}
notify() {
    local app="$1" replace="$2" timeout="$3" summary="$4" body="$5"
    shift 5
    api Notify 'susssasa{sv}i' "$app" "$replace" "" "$summary" "$body" "$#" "$@" 0 "$timeout" | awk '{print $2}'
}
pass() { printf 'PASS: %s\n' "$*"; }
count() {
    local expected="$1"
    for _ in {1..40}; do
        if [[ "$("$CLIENT" count)" == "$expected" ]]; then return 0; fi
        sleep .05
    done
    echo "Expected $expected notifications, got $("$CLIENT" count)" >&2
    return 1
}
signal() {
    grep -Eq "\\.$1 \\(uint32 $2, (uint32 )?$3\\)" "$T/monitor.log"
}
await_signal() {
    for _ in {1..20}; do
        if signal "$@"; then return 0; fi
        sleep .05
    done
    echo "Missing signal: $*" >&2
    return 1
}
move() { xdotool mousemove "$1" "$2"; }
click() { move "$1" "$2"; sleep .06; xdotool click 1; }
settle() { sleep .32; }
shot() { grim "$T/$1.png"; }
clear() { "$CLIENT" close-all; count 0; move 25 25; settle; }

geometry() {
    python3 - "$T/$1.png" "$2" <<'PY'
import sys
from PIL import Image

image = Image.open(sys.argv[1]).convert("RGB")
w, h = image.size
pixels = image.load()
if sys.argv[2] == "panel":
    border = (66, 72, 95)
    xs = [x for x in range(w // 2, w) if pixels[x, h - 110] == border]
    if len(xs) >= 2 and xs[-1] - xs[0] > 170:
        print(xs[0], 8, xs[-1], h - 9)
else:
    fills = {(40, 43, 62), (52, 39, 53), (32, 34, 51)}
    for y in range(8, h // 2):
        xs = [x for x in range(w // 2, w) if pixels[x, y] in fills]
        if len(xs) > 160:
            left = min(x for x in range(w // 2, w) if pixels[x, y + 15] in fills)
            right = max(x for x in range(w // 2, w) if pixels[x, y + 15] in fills)
            x = left + 5
            bottom = y + 15
            while bottom + 1 < h and pixels[x, bottom + 1] in fills:
                bottom += 1
            print(left, y, right, bottom)
            break
PY
}
card() {
    local box
    shot "$1"
    box="$(geometry "$1" card)"
    [[ -n "$box" ]]
    read -r L Y R B <<< "$box"
}
panel() {
    local box
    shot "$1"
    box="$(geometry "$1" panel)"
    [[ -n "$box" ]]
    read -r L Y R B <<< "$box"
}

[[ "$(api GetServerInformation)" == *'"yfiton"'* ]]
[[ "$(api GetCapabilities)" == *'"inline-reply"'* ]]
pass "D-Bus name and capabilities"

id="$(notify Test 0 60000 'Dismiss via API' 'This popup is also in history.')"
[[ "$id" == 1 ]]
settle
card popup
api CloseNotification u "$id"
count 0
settle
await_signal NotificationClosed "$id" 3
shot removed
[[ -z "$(geometry removed card)" ]]
pass "Popup appears and disappears after API close"

id="$(notify Test 0 430 'Short-lived' 'It remains in the history.')"
sleep .85
count 1
shot expired
[[ -z "$(geometry expired card)" ]]
if signal NotificationClosed "$id" 1; then
    echo "Unexpected close signal for a notification kept in history" >&2
    exit 1
fi
clear
id="$(notify-send -p -e -t 430 -a Test Transient 'Does not enter history.')"
sleep .85
await_signal NotificationClosed "$id" 1
count 0
pass "Normal and transient expiry"

id="$(notify Test 0 60000 'Old content' 'Will be replaced.')"
[[ "$(notify Test "$id" 60000 'Replacement' 'Same ID.')" == "$id" ]]
count 1
settle
card replacement
click "$((R - 23))" "$((Y + 19))"
count 0
await_signal NotificationClosed "$id" 2
pass "Replaces ID in place and dismisses by mouse"

id="$(notify Mail 0 60000 'Approval needed' 'Choose how to handle this message.' archive Archive later Later)"
settle
card actions
click "$((L + 65))" "$((B - 23))"
count 0
await_signal ActionInvoked "$id" "'archive'"
pass "Action button invokes the specified action"

id="$(notify Chat 0 60000 'New message' 'Can you make tomorrow?' inline-reply Send)"
settle
card reply
click "$((L + 60))" "$((B - 22))"
xdotool type --clearmodifiers 'See you tomorrow'
xdotool key Return
count 0
await_signal NotificationReplied "$id" "'See you tomorrow'"
pass "Inline reply uses real keyboard input"

id="$(notify Test 0 60000 'Swipe me' 'Dragging should not open the app.' default Open)"
settle
card swipe
move "$((L + 160))" "$((Y + 56))"
sleep .16
shot popup-hover
xdotool mousedown 1
move "$((L + 198))" "$((Y + 56))"
sleep .08
shot swipe-dragging
xdotool mouseup 1
settle
count 1
card swipe-restored
left_before=$L
width_before=$((R - L))
move "$((L + 160))" "$((Y + 56))"
xdotool mousedown 1
move "$((L + 30))" "$((Y + 56))"
sleep .08
card swipe-resisted
[[ $((left_before - L)) -ge 5 && $((left_before - L)) -le 24 ]]
# A fractional-pixel translation can change the antialiased edge by a pixel.
[[ $((R - L)) -ge $((width_before - 2)) && $((R - L)) -le $((width_before + 2)) ]]
xdotool mouseup 1
settle
count 1
card swipe-left-restored
[[ "$L" == "$left_before" ]]

move "$((L + 160))" "$((Y + 56))"
xdotool mousedown 1
move "$((L + 300))" "$((Y + 56))"
sleep .08
xdotool mouseup 1
count 0
settle
await_signal NotificationClosed "$id" 2
if signal ActionInvoked "$id" "'default'"; then
    echo "Swiping invoked the default action" >&2
    exit 1
fi
pass "Left swipe resists without clipping; a long right swipe dismisses without invoking the action"

"$CLIENT" dnd-on >/dev/null
notify Chat 0 60000 'Quiet delivery' 'Goes straight into history.' >/dev/null
settle
count 1
shot quiet
[[ -z "$(geometry quiet card)" ]]
notify-send -a Kernel -u critical 'Storage almost full' '1.2 GB available.'
settle
card urgent
clear
"$CLIENT" dnd-off >/dev/null
"$CLIENT" add-inhibitor e2e >/dev/null
notify Test 0 60000 'Inhibited' 'No popup.' >/dev/null
settle
shot inhibited
[[ -z "$(geometry inhibited card)" ]]
"$CLIENT" remove-inhibitor e2e >/dev/null
clear
pass "Do not disturb, critical bypass and inhibitors"

mkdir -p "$XDG_CONFIG_HOME/yfiton"
cat > "$XDG_CONFIG_HOME/yfiton/config.json" <<'JSON'
{
  "notification_rules": [
    {"app": "Quiet", "delivery": "history-only"},
    {"app": "Indicator", "delivery": "popup-only"},
    {"app": "Noise", "delivery": "ignore"}
  ]
}
JSON
"$CLIENT" reload
settle
notify Quiet 0 60000 'Quiet by rule' 'Keeps a history entry.' >/dev/null
notify Noise 0 60000 'Ignored by rule' 'Does not enter history.' >/dev/null
count 1
settle
shot filtered
[[ -z "$(geometry filtered card)" ]]
id="$(notify Indicator 0 700 'Popup only' 'Nothing stays after expiry.')"
count 2
settle
card popup-only
await_signal NotificationClosed "$id" 1
count 1
clear
printf '{}\n' > "$XDG_CONFIG_HOME/yfiton/config.json"
"$CLIENT" reload
pass "Reloadable history-only, popup-only and ignore rules"

notify Calendar 0 60000 'Design review' 'Tomorrow at 10:30 in Studio 2.' >/dev/null
notify Firefox 0 60000 'Download complete' 'Research notes.pdf saved to Downloads.' >/dev/null
notify Chat 0 60000 'Alex' 'I sent the draft.' >/dev/null
notify Chat 0 60000 'Mina' 'Can you review the new notification layout?' >/dev/null
"$CLIENT" show-cc
sleep .09
shot drawer-opening
settle
panel drawer
xdotool key space Return
settle
count 4
click "$((L + 43))" 150
sleep .07
shot drawer-expanding
settle
panel drawer-expanded
python3 - "$T" <<'PY'
import sys
from PIL import Image
from pathlib import Path

def cards(path):
    image = Image.open(path).convert("RGB")
    in_card = False
    runs = 0
    for y in range(168, image.height - 20):
        on_card = image.getpixel((1246, y)) == (40, 43, 62)
        if on_card and not in_card:
            runs += 1
        in_card = on_card
    return runs

directory = Path(sys.argv[1])
assert cards(directory / "drawer-expanded.png") > cards(directory / "drawer.png")
PY
click "$((L + 43))" 150
click "$((L + 43))" 150
settle
panel drawer-reopened-group
click 480 380
settle
shot outside-close
[[ -z "$(geometry outside-close panel)" ]]
"$CLIENT" toggle-cc
settle
xdotool key space Return
settle
count 4
xdotool key Escape
settle
shot escape
[[ -z "$(geometry escape panel)" ]]
"$CLIENT" show-cc
settle
panel drawer-before-clear
click "$((R - 86))" 38
count 0
settle
panel empty
pass "Drawer opens without activating Clear all; groups, Escape and click-to-clear work"
"$CLIENT" hide-cc
settle

"$CLIENT" show-cc
older="$(notify Mail 0 60000 'First email' 'One of two unread messages.' mark-read 'Mark as read')"
newer="$(notify Mail 0 60000 'Second email' 'Another unread message.' mark-read 'Mark as read')"
count 2
printf '{"hide_on_action":false}\n' > "$XDG_CONFIG_HOME/yfiton/config.json"
"$CLIENT" reload
settle
panel before-mark-read
click "$((L + 180))" 273
await_signal ActionInvoked "$newer" "'mark-read'"
count 1
settle
panel after-first-mark-read
click "$((L + 180))" 233
await_signal ActionInvoked "$older" "'mark-read'"
count 0
settle
panel after-second-mark-read
xdotool key Escape
settle
shot after-mail-escape
[[ -z "$(geometry after-mail-escape panel)" ]]
printf '{}\n' > "$XDG_CONFIG_HOME/yfiton/config.json"
"$CLIENT" reload
pass "History action buttons can dismiss two emails without closing the drawer"

"$CLIENT" show-cc
id="$(notify Chat 0 60000 'Question' 'Reply from the history.' inline-reply Send)"
settle
click 946 228
xdotool type --clearmodifiers 'Draft survives'
notify Chat 0 60000 'Another message' 'From the same application.' >/dev/null
settle
xdotool key Return
count 1
await_signal NotificationReplied "$id" "'Draft survives'"
clear
"$CLIENT" hide-cc
settle
pass "A new notification from the same app preserves an in-progress reply"

"$CLIENT" show-cc
notify 'Muted chat' 0 60000 'Mute this conversation app' 'The bell changes popup delivery.' >/dev/null
settle
panel before-app-mute
move "$((R - 68))" 152
settle
shot app-mute-hover
click "$((R - 68))" 152
settle
python3 - "$XDG_CONFIG_HOME/yfiton/app-mutes.json" <<'PY'
import json
import sys
import time

with open(sys.argv[1]) as file:
    expires = json.load(file)["Muted chat"]
assert 3590 <= expires - time.time() <= 3600
PY
"$CLIENT" hide-cc
settle
notify 'Muted chat' 0 60000 'Muted by application' 'Still in the history.' >/dev/null
count 2
settle
shot app-muted
[[ -z "$(geometry app-muted card)" ]]
notify-send -a 'Muted chat' -u critical 'Critical while muted' 'The popup still reaches the user.'
count 3
settle
card app-muted-critical
clear
pass "Mute pop-ups for an hour from a history card; urgent still reaches the screen"

# The client consumes the exact token sent over D-Bus, then asks the
# compositor to focus an existing window. No direct focus command is used
# after clicking the notification.
cat > "$T/focus.py" <<'PY'
import gi
gi.require_version("Gtk", "4.0")
from gi.repository import Gio, Gtk

app = Gtk.Application(application_id="io.github.pajecawav.yfiton.e2e")

def activate(app):
    target = Gtk.ApplicationWindow(application=app, title="Activation target")
    other = Gtk.ApplicationWindow(application=app, title="Other window")
    target.present()
    other.present()
    bus = Gio.bus_get_sync(Gio.BusType.SESSION)
    app.bus = bus
    tokens = {}

    def signal(bus, sender, path, interface, name, args):
        note, value = args.unpack()
        if name == "ActivationToken":
            tokens[note] = value
        elif name == "ActionInvoked" and note in tokens:
            target.get_surface().set_startup_id(tokens.pop(note))

    bus.signal_subscribe("org.freedesktop.Notifications", "org.freedesktop.Notifications",
                         None, "/org/freedesktop/Notifications", None, Gio.DBusSignalFlags.NONE, signal)

app.connect("activate", activate)
app.run()
PY
WAYLAND_DEBUG=client python3 "$T/focus.py" > "$T/focus.log" 2>&1 &
PIDS+=("$!")

focused() {
    swaymsg -t get_tree -r | python3 -c '
import json, sys
def visit(node):
    if node.get("focused"):
        print(node.get("name"))
    for child in node.get("nodes", []) + node.get("floating_nodes", []):
        visit(child)
visit(json.load(sys.stdin))'
}
for _ in {1..40}; do
    swaymsg '[title="Other window"] focus' > "$T/initial-focus.log" 2>&1 || true
    [[ "$(focused)" == 'Other window' ]] && break
    sleep .05
done
[[ "$(focused)" == 'Other window' ]]
move 970 75
id="$(notify Chat 0 60000 'Reply without stealing focus' 'A new message.' inline-reply Send)"
settle
xdotool key space
settle
grep -Eq 'wl_keyboard#[0-9]+\.key\([^)]*, 57, 1\)' "$T/focus.log"
card reply-keeps-focus
click "$((L + 60))" "$((B - 22))"
settle
click 970 330
xdotool key space
settle
[[ "$(grep -Ec 'wl_keyboard#[0-9]+\.key\([^)]*, 57, 1\)' "$T/focus.log")" == 2 ]]
api CloseNotification u "$id"
count 0
settle
pass "A reply-capable popup leaves Space with the focused application"

id="$(notify Focus 0 60000 'Focus this app' 'Open the existing window.' default Open)"
settle
# The reserved strip to the left of the card must pass clicks through
# to the tiled window underneath.
mouse_press='wl_pointer#[0-9]+\.button\([^)]*, 272, 1\)'
presses_before="$(grep -Ec "$mouse_press" "$T/focus.log" || true)"
click 865 72
settle
[[ "$(grep -Ec "$mouse_press" "$T/focus.log")" == "$((presses_before + 1))" ]]
count 1
pass "The popup's invisible swipe gutter passes clicks through"
# Keep the geometry probe predictable over the tiled fixture windows.
click 965 72
count 0
settle
[[ "$(focused)" == 'Activation target' ]]
await_signal ActionInvoked "$id" "'default'"
pass "Popup click transfers compositor focus to the client"

swaymsg '[title="Other window"] focus' >/dev/null
"$CLIENT" show-cc
id="$(notify Focus 0 60000 'Focus from history' 'Open the existing window.' default Open)"
settle
move 980 183
sleep .16
shot history-hover
click 980 183
count 0
settle
[[ "$(focused)" == 'Activation target' ]]
await_signal ActionInvoked "$id" "'default'"
pass "History click closes the drawer and transfers compositor focus"

for i in {1..15}; do
    notify Burst 0 60000 "Event $i" 'A burst should not wedge the UI.' >/dev/null &
done
count 15
"$CLIENT" reload
"$CLIENT" close-latest
count 14
clear
pass "Concurrent Notify, reload, Close latest and clear"

printf '{"widgets":["title","dnd","mpris","notifications"]}\n' > "$XDG_CONFIG_HOME/yfiton/config.json"
"$CLIENT" reload
"$CLIENT" show-cc
settle
shot media-idle
python3 "$ROOT/scripts/mpris-test-player.py" Stream Paused false > "$T/media-stream.log" 2>&1 &
PIDS+=("$!")
stream_pid="$!"
python3 "$ROOT/scripts/mpris-test-player.py" Music Playing true > "$T/media-music.log" 2>&1 &
PIDS+=("$!")
settle
panel media-playing
click 1200 179
sleep .25
click 1200 179
sleep .25
grep -q '^Pause ' "$T/media-music.log"
grep -q '^Play ' "$T/media-music.log"
click 1050 212
settle
grep -q "^SetPosition ('/test/track', " "$T/media-music.log"
click 1236 145
settle
shot media-player-menu
click 1200 257
settle
shot media-stream
click 1200 179
sleep .25
grep -q '^Play ' "$T/media-stream.log"
click 1050 212
settle
if grep -q '^SetPosition ' "$T/media-stream.log"; then
    echo "A non-seekable player received SetPosition" >&2
    exit 1
fi
kill "$stream_pid"
settle
click 1200 179
sleep .25
[[ "$(grep -c '^Pause ' "$T/media-music.log")" == 2 ]]
pass "Media reacts to playback and player changes, supports selection, and seeks only when offered"

"$CLIENT" hide-cc
settle
"$CLIENT" waybar > "$T/waybar.jsonl" 2> "$T/waybar.log" &
PIDS+=("$!")
waybar_state() {
    local alt="$1" text="$2" class="$3" line
    for _ in {1..40}; do
        line="$(tail -n1 "$T/waybar.jsonl")"
        if [[ "$line" == *"\"alt\":\"$alt\""* && "$line" == *"\"text\":\"$text\""* &&
              "$line" == *"\"$class\""* ]]; then
            return 0
        fi
        sleep .05
    done
    echo "Expected Waybar state: alt=$alt, text='$text', class=$class; got: $line" >&2
    return 1
}
waybar_state bell '' 'class'
id="$(notify Mail 0 60000 'Unread' 'Appears in Waybar.')"
waybar_state bell ' 1' unread
notify Mail "$id" 60000 'Updated unread' 'Still one entry.' >/dev/null
notify Mail 0 60000 'Another unread' '' >/dev/null
waybar_state bell ' 2' unread
api CloseNotification u "$id"
waybar_state bell ' 1' unread
"$CLIENT" dnd-on
waybar_state dnd ' 1' dnd
"$CLIENT" toggle-cc
waybar_state dnd '' open
count 1
settle
panel waybar-dnd
click 1223 90
waybar_state bell '' open
"$CLIENT" hide-cc
"$CLIENT" dnd-on
waybar_state dnd '' dnd
pass "Waybar streams the unread badge and DnD state; opening the center marks history read"

if grep -E 'panicked|Gtk-CRITICAL|Gtk-ERROR|GLib-GObject-CRITICAL|Theme parser error|\*\*\* BUG \*\*\*|Failed to initialize layer surface' "$T/yfiton.log"; then
    exit 1
fi

kill "$daemon_pid"
wait "$daemon_pid" || true
waybar_state offline '' offline
"$BIN" > "$T/yfiton-restarted.log" 2>&1 &
PIDS+=("$!")
waybar_state dnd '' dnd
"$CLIENT" dnd-off
waybar_state bell '' 'class'
pass "The Waybar stream reconnects after the isolated daemon restarts"

if [[ ${YFITON_TEST_AUDIO:-0} == 1 ]]; then
    printf '{"widgets":["title","volume","notifications"]}\n' > "$XDG_CONFIG_HOME/yfiton/config.json"
    "$CLIENT" reload
    "$CLIENT" show-cc
    for name in Music Music Other; do
        pacat --playback --raw --device=yfiton_test --property="application.name=$name" \
            --property="application.id=test.$name" < /dev/zero > "$T/play-$name.log" 2>&1 &
        PIDS+=("$!")
    done
    settle
    panel audio-collapsed
    click 913 134
    settle
    shot audio-expanded
    click 1050 94
    click 1090 183
    settle
    click 903 183
    settle
    pactl --format=json list sink-inputs > "$T/audio-streams.json"
    pactl --format=json list sinks > "$T/audio-sinks.json"
    python3 - "$T" <<'PY'
import json
import sys
from pathlib import Path

root = Path(sys.argv[1])
streams = json.loads((root / "audio-streams.json").read_text())
sinks = json.loads((root / "audio-sinks.json").read_text())
music = [stream for stream in streams if stream["properties"]["application.name"] == "Music"]
other = [stream for stream in streams if stream["properties"]["application.name"] == "Other"]

def volume(entry):
    return [int(channel["value_percent"].rstrip("%")) for channel in entry["volume"].values()]

assert len(music) == 2 and len(other) == 1, streams
assert all(stream["mute"] and all(50 < value < 70 for value in volume(stream)) for stream in music), music
assert not other[0]["mute"] and volume(other[0]) == [100, 100], other
assert len(sinks) == 1 and not sinks[0]["mute"], sinks
assert all(35 < value < 55 for value in volume(sinks[0])), sinks
PY
    click 903 183
    settle
    pactl --format=json list sink-inputs | python3 -c 'import json, sys; assert all(not stream["mute"] for stream in json.load(sys.stdin))'
    pass "One volume row controls both streams of an app independently of other apps and the default output"
fi

if grep -E 'panicked|Gtk-CRITICAL|Gtk-ERROR|GLib-GObject-CRITICAL|Theme parser error|Aborting' "$T/yfiton-restarted.log"; then
    exit 1
fi
