#!/usr/bin/env bash
# Hover-state close-button capture: moves the headless cursor over the
# newest popup so the close button reveals, screenshots yfiton AND the
# reference swaync build with the same theme, then crops zoomed views.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
T="${1:-/tmp/opencode/hover-shot}"
YFITON="${YFITON_BIN:-$ROOT/target/debug/yfiton}"
SWAYNC="${SWAYNC_BIN:-/home/pjcwv/TMP/SwayNotificationCenter-fork/build/src/swaync}"
export YFITON_CLIENT="${YFITON_CLIENT:-$ROOT/target/debug/yfiton-client}"
USER_CSS="$HOME/.config/swaync/style.css"

mkdir -p "$T/config/yfiton" "$T/config/swaync"
rm -rf "$T/xdg"; mkdir -p "$T/xdg"; chmod 700 "$T/xdg"
rm -f "$T"/*.png "$T"/*.log 2>/dev/null || true

cp "$USER_CSS" "$T/config/yfiton/style.css"
cp "$USER_CSS" "$T/config/swaync/style.css"
cat > "$T/config/yfiton/config.json" <<'EOF'
{ "widgets": ["title", "dnd", "notifications"] }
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
export XDG_CONFIG_HOME="\$T/config"
export XDG_DATA_HOME="\$HOME/.local/share"
export XDG_DATA_DIRS="/usr/local/share:/usr/share"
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
export SWAYSOCK="\$(ls "\$XDG_RUNTIME_DIR"/sway-ipc.* 2>/dev/null | head -1 || true)"
hover_shot() {  # \$1 = output png
  {
    echo "SWAYSOCK=\$SWAYSOCK sockets: \$(ls "\$XDG_RUNTIME_DIR" | grep sway)"
    swaymsg -s "\$SWAYSOCK" seat seat0 cursor set 1120 70
    swaymsg -s "\$SWAYSOCK" seat seat0 cursor move 3 3
  } >> "\$T/hover.log" 2>&1
  sleep 0.6
  grim "\$1" >> "\$T/hover.log" 2>&1
}
wait_name() {  # \$1 = grep pattern, \$2 = daemon pid
  for _i in \$(seq 80); do
    busctl --user status org.freedesktop.Notifications 2>/dev/null | grep -qi "\$1" && return 0
    kill -0 "\$2" 2>/dev/null || return 1
    sleep 0.1
  done
  return 1
}

########## yfiton ##########
YFITON_EXPAND_FIRST=1 "$YFITON" > "\$T/yfiton.log" 2>&1 &
YF_PID=\$!
wait_name yfiton "\$YF_PID" || { echo "FAIL: yfiton name" >&2; kill \$YF_PID \$SWAY_PID 2>/dev/null; exit 1; }
notify-send -t 60000 -a 'Firefox' 'Third download' 'third-firefox-card.png downloaded'
notify-send -t 60000 -a 'Firefox' 'Another download' 'second-firefox-card.png downloaded'
sleep 1
hover_shot "\$T/yfiton-popups-hover.png"
"$YFITON_CLIENT" toggle-cc >/dev/null 2>&1 || true
sleep 0.8
hover_shot "\$T/yfiton-cc-hover.png"
# click the collapsed stack to expand it; capture mid-animation and settled
swaymsg -s "\$SWAYSOCK" seat seat0 cursor set 1100 220 >/dev/null 2>&1 || true
sleep 0.2
swaymsg -s "\$SWAYSOCK" seat seat0 cursor press button1 >/dev/null 2>&1 || true
swaymsg -s "\$SWAYSOCK" seat seat0 cursor release button1 >/dev/null 2>&1 || true
sleep 0.1
grim "\$T/yfiton-cc-expand-mid.png" >/dev/null 2>&1 || true
sleep 0.5
grim "\$T/yfiton-cc-expand.png" >/dev/null 2>&1 || true
kill \$YF_PID 2>/dev/null || true
sleep 0.5
sleep 0.5

########## swaync (reference) ##########
"$SWAYNC" > "\$T/swaync.log" 2>&1 &
SW_PID=\$!
wait_name swaync "\$SW_PID" || { echo "FAIL: swaync name" >&2; kill \$SW_PID \$SWAY_PID 2>/dev/null; exit 1; }
notify-send -t 60000 -a 'Firefox' 'Third download' 'third-firefox-card.png downloaded'
notify-send -t 60000 -a 'Firefox' 'Another download' 'second-firefox-card.png downloaded'
sleep 1
hover_shot "\$T/swaync-popups-hover.png"
kill \$SW_PID 2>/dev/null || true
sleep 0.5
kill \$SWAY_PID 2>/dev/null || true
grep -q panicked "\$T/yfiton.log" && { echo "FAIL: yfiton panicked"; exit 1; }
exit 0
EOF

dbus-run-session -- bash "$T/session.sh"

python3 - <<PYEOF
from PIL import Image
for name in ("yfiton-popups", "yfiton-cc", "yfiton-cc-expand-mid", "yfiton-cc-expand", "swaync-popups"):
    src = "$T/%s.png" % name
    try:
        img = Image.open(src).convert("RGB")
    except FileNotFoundError:
        print("missing", src); continue
    crop = img.crop((1000, 10, 1270, 200)).resize((540, 380), Image.NEAREST)
    crop.save("$T/%s-zoom.png" % name)
    print("ok", name)
PYEOF
echo "done"
