#!/usr/bin/env bash
# Dev install: builds both binaries and installs everything user-local.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

cargo build --release

BINDIR="${XDG_BIN_HOME:-$HOME/.local/bin}"
DATA_HOME="${XDG_DATA_HOME:-$HOME/.local/share}"

install -Dm755 target/release/yfiton "$BINDIR/yfiton"
install -Dm755 target/release/yfiton-client "$BINDIR/yfiton-client"

# D-Bus activation service for the control API
DBUS_DIR="$DATA_HOME/dbus-1/services"
mkdir -p "$DBUS_DIR"
sed "s|@bindir@|$BINDIR|g" \
  data/io.github.pajecawav.yfiton.cc.service.in \
  > "$DBUS_DIR/io.github.pajecawav.yfiton.cc.service"

# systemd user unit
UNIT_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
mkdir -p "$UNIT_DIR"
sed "s|@bindir@|$BINDIR|g" data/yfiton.service.in > "$UNIT_DIR/yfiton.service"

echo "installed:"
echo "  $BINDIR/yfiton"
echo "  $BINDIR/yfiton-client"
echo "  $DATA_HOME/dbus-1/services/io.github.pajecawav.yfiton.cc.service"
echo "  $UNIT_DIR/yfiton.service"
echo
echo "remember: only one daemon may own org.freedesktop.Notifications;"
echo "stop your current notification daemon (swaync) before starting yfiton."
echo "config: ~/.config/yfiton/config.json, theme: ~/.config/yfiton/theme.css"
