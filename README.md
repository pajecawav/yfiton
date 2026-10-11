# yfiton

A Rust clone of [SwayNotificationCenter](https://github.com/ErikReider/SwayNotificationCenter)
for Wayland — notification daemon + control center, one-to-one functional and
visual parity with upstream `b8017a4` plus the xdg-activation input-serial
patch (clicking a notification focuses its window).

## Stack

- GTK4 / libadwaita via [gtk4-rs](https://gtk-rs.org/)
- Wayland layer shell via `gtk4-layer-shell`
- D-Bus (`org.freedesktop.Notifications`) via `zbus`
- Config: JSON (`~/.config/yfiton/config.json`, schema is being redesigned vs swaync)
- Theming: GTK CSS (`~/.config/yfiton/style.css`), swaync themes carry over

## Development

```sh
cargo build
scripts/headless-test.sh        # isolated dbus + headless sway + screenshots
python3 scripts/verify-shots.py /tmp/opencode/yfiton-test/shot1-popups.png popups
python3 scripts/verify-shots.py /tmp/opencode/yfiton-test/shot2-control-center.png cc
```

The headless rig runs in its own D-Bus session and headless sway compositor —
it never touches your running desktop or notification daemon.

## License

GPL-3.0-only (this project is a port of GPL-3.0 licensed code).
