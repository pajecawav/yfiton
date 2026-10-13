#!/usr/bin/env bash
# Remove yfiton binaries, D-Bus activation service and the systemd unit
# installed by scripts/install.sh. Pass --purge to also remove config.
set -euo pipefail

BINDIR="${XDG_BIN_HOME:-$HOME/.local/bin}"
DATA_HOME="${XDG_DATA_HOME:-$HOME/.local/share}"
UNIT_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"

echo "stopping yfiton if running..."
pkill -x yfiton 2>/dev/null || true
systemctl --user stop yfiton.service 2>/dev/null || true

rm -f "$BINDIR/yfiton" "$BINDIR/yfiton-client"
rm -f "$DATA_HOME/dbus-1/services/io.github.pajecawav.yfiton.cc.service"
rm -f "$UNIT_DIR/yfiton.service"
systemctl --user daemon-reload 2>/dev/null || true

if [[ "${1:-}" == "--purge" ]]; then
  rm -rf "${XDG_CONFIG_HOME:-$HOME/.config}/yfiton"
  echo "config and theme removed (~/.config/yfiton)"
fi

echo "yfiton removed."
