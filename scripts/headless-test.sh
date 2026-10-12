#!/usr/bin/env bash
# yfiton headless test rig.
#
# Runs the daemon inside an ISOLATED environment:
#   - its own D-Bus session (the user's real session bus and running
#     notification daemon are never touched),
#   - its own XDG_RUNTIME_DIR and headless sway compositor,
# then feeds notifications over the real spec API and captures screenshots.
#
# Usage: scripts/headless-test.sh [workdir]
# Workdir defaults to /tmp/opencode/yfiton-test (screenshots and logs land there).

set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
T="${1:-/tmp/opencode/yfiton-test}"
BIN="${YFITON_BIN:-$ROOT/target/debug/yfiton}"

if [[ ! -x "$BIN" ]]; then
  echo "yfiton binary not found at $BIN; run cargo build first" >&2
  exit 1
fi

mkdir -p "$T"
rm -rf "$T/xdg"
mkdir -p "$T/xdg"
chmod 700 "$T/xdg"
rm -f "$T"/*.png "$T"/*.log 2>/dev/null || true

cat > "$T/sway-config" <<'EOF'
font monospace 10
output * bg #1e1e2e solid_color
bar { mode invisible }
EOF

cat > "$T/session.sh" <<EOF
set -u
T="$T"
BIN="$BIN"
export XDG_RUNTIME_DIR="\$T/xdg"
# No D-Bus service activation inside the rig: empty data dirs mean the
# session bus sees no .service files, so stray daemons (xfce4-notifyd,
# portals, ...) can never be auto-started to steal org.freedesktop.Notifications.
mkdir -p "\$T/empty-data"
export XDG_DATA_HOME="$HOME/.local/share"
export XDG_DATA_DIRS="/usr/local/share:/usr/share"
# isolated config: theme the rig with the user's real swaync CSS
export XDG_CONFIG_HOME="\$T/config"
mkdir -p "\$T/config/yfiton"
cp "$HOME/.config/swaync/style.css" "\$T/config/yfiton/style.css"
export WLR_BACKENDS=headless
export WLR_LIBINPUT_NO_DEVICES=1
export NO_AT_BRIDGE=1
export GDK_BACKEND=wayland
unset WAYLAND_DISPLAY DISPLAY SWAYSOCK 2>/dev/null || true

sway -c "\$T/sway-config" > "\$T/sway.log" 2>&1 &
SWAY_PID=\$!

WL_SOCK=""
for _i in \$(seq 100); do
  WL_SOCK="\$(ls "\$XDG_RUNTIME_DIR" 2>/dev/null | grep -o 'wayland-[0-9]*' | head -1 || true)"
  [ -n "\$WL_SOCK" ] && break
  sleep 0.1
done
if [ -z "\$WL_SOCK" ]; then
  echo "FAIL: no wayland socket appeared; see sway.log" >&2
  kill \$SWAY_PID 2>/dev/null || true
  exit 1
fi
export WAYLAND_DISPLAY="\$WL_SOCK"
echo "WAYLAND_DISPLAY=\$WAYLAND_DISPLAY" > "\$T/env"

"\$BIN" > "\$T/yfiton.log" 2>&1 &
YF_PID=\$!

# Wait until yfiton really owns the notification name. GetNameOwner never
# triggers activation, so this can't spawn anything on its own.
OWNED=0
for _i in \$(seq 80); do
  if busctl --user status org.freedesktop.Notifications 2>/dev/null | grep -q yfiton; then
    OWNED=1
    break
  fi
  if ! kill -0 \$YF_PID 2>/dev/null; then
    echo "FAIL: yfiton exited early; see yfiton.log" >&2
    kill \$SWAY_PID 2>/dev/null || true
    exit 1
  fi
  sleep 0.1
done
if [ "\$OWNED" != "1" ]; then
  echo "FAIL: yfiton does not own org.freedesktop.Notifications" >&2
  kill \$YF_PID \$SWAY_PID 2>/dev/null || true
  exit 1
fi
echo "name owned by yfiton"

echo "--- server info ---" > "\$T/dbus.log"
busctl --user call org.freedesktop.Notifications /org/freedesktop/Notifications \
  org.freedesktop.Notifications GetServerInformation >> "\$T/dbus.log" 2>&1 || echo "FAIL: GetServerInformation" >> "\$T/dbus.log"
busctl --user call org.freedesktop.Notifications /org/freedesktop/Notifications \
  org.freedesktop.Notifications GetCapabilities >> "\$T/dbus.log" 2>&1 || echo "FAIL: GetCapabilities" >> "\$T/dbus.log"

# Record all notification signals for later verification.
busctl --user monitor org.freedesktop.Notifications > "\$T/monitor.log" 2>&1 &
MON_PID=\$!

# Three notifications; ids are deterministic (first Notify -> 1, then 2, 3).
notify-send -t 60000 -a 'Slack' 'New message' 'Hey, when is the review?'
notify-send -t 60000 -a 'Firefox' 'Download complete' 'report.pdf saved to ~/Downloads'
notify-send -t 60000 -a 'yfiton' 'Milestone 1' 'Skeleton works in the headless rig'
sleep 1.5

# Close id 2 through the spec API: screenshot 1 must show the remaining two.
busctl --user call org.freedesktop.Notifications /org/freedesktop/Notifications \
  org.freedesktop.Notifications CloseNotification u 2 >> "\$T/dbus.log" 2>&1 || echo "FAIL: CloseNotification" >> "\$T/dbus.log"
sleep 0.7
grim "\$T/shot1-popups.png" || echo "FAIL: grim shot1" >> "\$T/dbus.log"

# --- Milestone 2: spec scenarios ---
# Close the leftovers (ids 1 and 3).
busctl --user call org.freedesktop.Notifications /org/freedesktop/Notifications \
  org.freedesktop.Notifications CloseNotification u 1 >> "\$T/dbus.log" 2>&1 || true
busctl --user call org.freedesktop.Notifications /org/freedesktop/Notifications \
  org.freedesktop.Notifications CloseNotification u 3 >> "\$T/dbus.log" 2>&1 || true
sleep 0.5

notify-send -t 60000 -u critical -a 'Kernel' 'CRITICAL' 'Low disk space'
notify-send -t 60000 -u low -a 'Cron' 'Backup' 'Backup finished successfully'
# synchronous pair: second replaces the first (same id, no replaces_id used)
notify-send -t 60000 -a 'Player' 'Volume' '42%' \
  -h string:x-canonical-private-synchronous:vol -h int:value:42
sleep 0.4
notify-send -t 60000 -a 'Player' 'Volume' '85%' \
  -h string:x-canonical-private-synchronous:vol -h int:value:85
# actions card (buttons rendered; no synthetic clicks in the rig yet)
notify-send -t 60000 -a 'Mail' 'New mail' 'From Bob: send the report' \
  -A 'reply=Reply' -A 'archive=Archive' &
NS_PID=\$!
# transient with a short expire: must auto-close and emit NotificationClosed(id, 1)
notify-send -t 800 -e -a 'Tmp' 'Transient' 'Will vanish on its own'
sleep 2.0
grim "\$T/shot3-spec.png" || echo "FAIL: grim shot3" >> "\$T/dbus.log"
kill \$NS_PID 2>/dev/null || true

# --- Milestone 6: control API through yfiton-client ---
CLIENT="\${YFITON_CLIENT:-\$(dirname "\$BIN")/yfiton-client}"
{
  echo "count: \$("\$CLIENT" count 2>&1)"
  echo "is-dnd: \$("\$CLIENT" is-dnd 2>&1)"
  echo "toggle-dnd: \$("\$CLIENT" toggle-dnd 2>&1)"
  echo "is-dnd-after: \$("\$CLIENT" is-dnd 2>&1)"
  echo "dnd-off: \$("\$CLIENT" dnd-off 2>&1)"
  echo "add-inhibitor: \$("\$CLIENT" add-inhibitor rig-inhibitor 2>&1)"
  echo "inhibitors: \$("\$CLIENT" inhibitors 2>&1)"
  echo "remove-inhibitor: \$("\$CLIENT" remove-inhibitor rig-inhibitor 2>&1)"
  echo "inhibitors-after: \$("\$CLIENT" inhibitors 2>&1)"
  echo "close-all: \$("\$CLIENT" close-all 2>&1)"
  echo "count-after-close: \$("\$CLIENT" count 2>&1)"
} > "\$T/control.log" 2>&1

kill \$YF_PID 2>/dev/null || true
sleep 0.5

# Second run: control center visible for the screenshot.
YFITON_SHOW_CC=1 "\$BIN" >> "\$T/yfiton.log" 2>&1 &
YF_PID=\$!
sleep 1.5
notify-send -t 60000 -a 'Telegram' 'Milestone 1' 'Control center screenshot'
sleep 1
grim "\$T/shot2-control-center.png" || echo "FAIL: grim shot2" >> "\$T/dbus.log"

kill \$YF_PID \$SWAY_PID \$MON_PID 2>/dev/null || true
sleep 0.3

# Any panic in the daemon is an automatic rig failure.
if grep -q "panicked" "\$T/yfiton.log"; then
  echo "FAIL: yfiton panicked:"
  grep -A4 "panicked" "\$T/yfiton.log"
  exit 1
fi
exit 0
EOF

dbus-run-session -- bash "$T/session.sh"

echo
echo "== results in $T =="
ls -la "$T"/*.png 2>/dev/null || echo "NO SCREENSHOTS PRODUCED"
echo "== dbus.log =="
cat "$T/dbus.log"
echo "== control.log =="
cat "$T/control.log" 2>/dev/null || echo "NO CONTROL LOG"
echo "== NotificationClosed signals =="
if grep -q "NotificationClosed" "$T/monitor.log" 2>/dev/null; then
  grep -A3 "NotificationClosed" "$T/monitor.log" | head -20
else
  echo "NO NotificationClosed SIGNALS SEEN"
fi
