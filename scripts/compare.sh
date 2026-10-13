#!/usr/bin/env bash
# Side-by-side visual comparison: yfiton vs swaync (the user's fork build),
# both themed with the user's real ~/.config/swaync/style.css (catppuccin),
# in the isolated headless rig. Screenshots land in $T.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
T="${1:-/tmp/opencode/yfiton-compare}"
YFITON="${YFITON_BIN:-$ROOT/target/debug/yfiton}"
YFITON_CLIENT="${YFITON_CLIENT:-$ROOT/target/debug/yfiton-client}"
SWAYNC="${SWAYNC_BIN:-/home/pjcwv/TMP/SwayNotificationCenter-fork/build/src/swaync}"
SWAYNC_CLIENT="${SWAYNC_CLIENT_BIN:-/home/pjcwv/TMP/SwayNotificationCenter-fork/build/src/swaync-client}"
USER_CSS="$HOME/.config/swaync/style.css"

mkdir -p "$T/config/yfiton" "$T/config/swaync"
rm -rf "$T/xdg"; mkdir -p "$T/xdg"; chmod 700 "$T/xdg"
rm -f "$T"/*.png "$T"/*.log 2>/dev/null || true

cp "$USER_CSS" "$T/config/yfiton/style.css"
cp "$USER_CSS" "$T/config/swaync/style.css"

cat > "$T/config/yfiton/config.json" <<'EOF'
{
  "widgets": ["title", "dnd", "notifications"]
}
EOF

cat > "$T/sway-config" <<'EOF'
font monospace 10
output * bg #1e1e2e solid_color
bar { mode invisible }
EOF

cat > "$T/session.sh" <<EOF
set -u
T="$T"
export XDG_RUNTIME_DIR="\$T/xdg"
mkdir -p "\$T/empty-data"
export XDG_DATA_HOME="$HOME/.local/share"
export XDG_DATA_DIRS="/usr/local/share:/usr/share"
export XDG_CONFIG_HOME="\$T/config"
# real data dirs so icon themes and .desktop lookups work; the daemon owns
# org.freedesktop.Notifications before any Notify call, so no stray daemon
# can be D-Bus-activated to steal the name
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
export WAYLAND_DISPLAY="\$WL_SOCK"

send_notifications() {
  notify-send -t 60000 -a 'Firefox' 'Download complete' 'report.pdf saved to ~/Downloads'
  notify-send -t 60000 -u critical -a 'Kernel' 'CRITICAL' 'Low disk space'
  notify-send -t 60000 -u low -a 'Cron' 'Backup' 'Backup finished successfully'
  notify-send -t 60000 -a 'Firefox' 'Another download' 'second-firefox-card.png downloaded'
  notify-send -t 60000 -a 'Firefox' 'Third download' 'third-firefox-card.png downloaded'
  sleep 1.2
}

########## yfiton ##########
"__YFITON__" > "\$T/yfiton.log" 2>&1 &
YF_PID=\$!
OWNED=0
for _i in \$(seq 80); do
  busctl --user status org.freedesktop.Notifications 2>/dev/null | grep -q yfiton && { OWNED=1; break; }
  kill -0 \$YF_PID 2>/dev/null || break
  sleep 0.1
done
[ "\$OWNED" = 1 ] || { echo "FAIL: yfiton name" >&2; kill \$YF_PID \$SWAY_PID 2>/dev/null; exit 1; }

send_notifications
grim "\$T/yfiton-popups.png" || echo "FAIL grim yfiton-popups" >> "\$T/errors.log"
"__YFITON_CLIENT__" toggle-cc 2>/dev/null || true
sleep 1
grim "\$T/yfiton-cc.png" || echo "FAIL grim yfiton-cc" >> "\$T/errors.log"
kill \$YF_PID 2>/dev/null || true
sleep 0.5

########## swaync (user fork) ##########
# swaync needs real GSettings schemas, so restore the real data dirs for
# its phase; no Notify call happens before it owns the bus name, so no
# stray daemon can be D-Bus-activated to steal the name.
export XDG_DATA_HOME="$HOME/.local/share"
export XDG_DATA_DIRS="/usr/local/share:/usr/share"
"__SWAYNC__" > "\$T/swaync.log" 2>&1 &
SW_PID=\$!
OWNED=0
for _i in \$(seq 80); do
  busctl --user status org.freedesktop.Notifications 2>/dev/null | grep -qi swaync && { OWNED=1; break; }
  kill -0 \$SW_PID 2>/dev/null || break
  sleep 0.1
done
[ "\$OWNED" = 1 ] || { echo "FAIL: swaync name" >&2; kill \$SW_PID \$SWAY_PID 2>/dev/null; exit 1; }

send_notifications
grim "\$T/swaync-popups.png" || echo "FAIL grim swaync-popups" >> "\$T/errors.log"
"__SWAYNC_CLIENT__" -t 2>/dev/null || true
sleep 1
grim "\$T/swaync-cc.png" || echo "FAIL grim swaync-cc" >> "\$T/errors.log"
kill \$SW_PID 2>/dev/null || true
sleep 0.5
kill \$SWAY_PID 2>/dev/null || true

grep -q panicked "\$T/yfiton.log" && { echo "FAIL: yfiton panicked"; exit 1; }
exit 0
EOF

# resolve the four placeholder paths with generation-time values
sed -i \
  -e "s|__YFITON__|$YFITON|g" \
  -e "s|__YFITON_CLIENT__|$YFITON_CLIENT|g" \
  -e "s|__SWAYNC__|$SWAYNC|g" \
  -e "s|__SWAYNC_CLIENT__|$SWAYNC_CLIENT|g" \
  "$T/session.sh"

dbus-run-session -- bash "$T/session.sh"

echo "== screenshots =="
ls -la "$T"/*.png 2>/dev/null || echo "NO SCREENSHOTS"
[ -f "$T/errors.log" ] && cat "$T/errors.log" || true
