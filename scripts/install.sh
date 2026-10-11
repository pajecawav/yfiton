#!/usr/bin/env bash
# Development install: builds yfiton and copies the binary to ~/.local/bin.
# Full packaging (dbus services, systemd unit, completions, PKGBUILD)
# arrives in milestone 7.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

cargo build --release
install -Dm755 target/release/yfiton "$HOME/.local/bin/yfiton"
echo "installed: $HOME/.local/bin/yfiton"
echo "note: org.freedesktop.Notifications can only be owned by one daemon;"
echo "stop your current notification daemon (e.g. swaync) before running yfiton."
