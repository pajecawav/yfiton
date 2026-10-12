# yfiton

A Rust clone of [SwayNotificationCenter](https://github.com/ErikReider/SwayNotificationCenter)
for Wayland: notification daemon + control center, functional parity with
upstream `b8017a4` plus the xdg-activation input-serial patch (clicking a
notification focuses its window).

## Stack

- GTK4 / libadwaita via [gtk4-rs](https://gtk-rs.org/)
- Wayland layer shell via `gtk4-layer-shell`
- D-Bus: `org.freedesktop.Notifications` (full spec) via `zbus`,
  control API on `io.github.pajecawav.yfiton.cc`
- xdg-activation-v1 with pointer-serial blessed tokens (click-to-focus)
- Config: JSON (`~/.config/yfiton/config.json`), typed redesigned schema
- Theming: GTK CSS (`~/.config/yfiton/style.css`)
- Scripting: notification scripts with SWAYNC_* env compatibility

## Binaries

- `yfiton` — the daemon
- `yfiton-client` — control CLI (`toggle-cc`, `dnd-on/off`, `count`,
  `close-all`, `reload`, inhibitors, shell completions, ...)

## Development

```sh
cargo build
scripts/headless-test.sh   # isolated dbus + headless sway + screenshots + API checks
python3 scripts/verify-shots.py /tmp/opencode/yfiton-test/shot1-popups.png popups
python3 scripts/verify-shots.py /tmp/opencode/yfiton-test/shot3-spec.png spec
python3 scripts/verify-shots.py /tmp/opencode/yfiton-test/shot2-control-center.png cc
cargo test
```

The headless rig runs in its own D-Bus session and headless sway — it never
touches your running desktop or notification daemon.

## Install

```sh
scripts/install.sh    # user-local: binaries, dbus service, systemd unit
# or build a package:
makepkg -fi           # PKGBUILD included (Manjaro/Arch)
```

Remember: only one daemon may own `org.freedesktop.Notifications` — stop
swaync/dunst before starting yfiton.

## Status

Implemented: full notification spec (hints, urgency timeouts, synchronous
replacement, transient semantics, actions, inline-reply, icon priority
chain, progress values), popups with animations/gestures/close buttons,
xdg-activation tokens, control center with grouped notification history,
DnD + inhibitors policy, config-driven widgets (title, dnd, label,
buttons-grid, menubar, calendar, backlight, MPRIS, PulseAudio volume),
inline body images, scripting, control API and client, packaging, DnD
persistence.

Remaining vs swaync: swipe-follow animation during gestures, per-app
(PulseAudio sink-input) volume rows, event-driven MPRIS updates (currently
1s snapshots), notification grouping config toggle.

## License

GPL-3.0-only (this project is a port of GPL-3.0 licensed code).
