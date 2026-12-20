# yfiton

A Wayland notification daemon and control center in Rust, based on
[SwayNotificationCenter](https://github.com/ErikReider/SwayNotificationCenter).
Clicking a notification action supplies the app with a user-initiated
xdg-activation token it can use to focus its window.

<p align="center">
  <img src="assets/yfiton-demo.png" width="100%" alt="yfiton’s default theme: notification pop-ups with actions next to the notification center with grouped history and a Do Not Disturb toggle">
</p>

## Stack

- GTK4 / libadwaita via [gtk4-rs](https://gtk-rs.org/)
- Wayland layer shell via `gtk4-layer-shell`
- D-Bus: `org.freedesktop.Notifications` (full spec) via `zbus`,
  control API on `io.github.pajecawav.yfiton.cc`
- xdg-activation-v1 with pointer-serial blessed tokens (click-to-focus)
- Config: JSON (`~/.config/yfiton/config.json`), typed redesigned schema
- Theming: GTK CSS (`~/.config/yfiton/theme.css`)
- Scripting: notification scripts with SWAYNC_* env compatibility

## Binaries

- `yfiton` — the daemon
- `yfiton-client` — control CLI (`toggle-cc`, `dnd-on/off`, `count`,
  `close-all`, `reload`, inhibitors, shell completions, ...)

## Development

```sh
cargo build
xvfb-run -a env GDK_BACKEND=x11 cargo test
scripts/e2e-test.sh
YFITON_REDUCED_MOTION=1 scripts/e2e-test.sh
YFITON_TEST_AUDIO=1 scripts/e2e-test.sh
```

The end-to-end rig starts Sway inside a private Xvfb display and D-Bus
session. It feeds test notifications, drives actual mouse and keyboard
input, and checks that a client window takes focus after a popup or history
click. It prints a run directory with screenshots and logs. It requires Sway,
Xvfb with `xvfb-run` and `xauth`, `xdotool`, `grim`, `notify-send`, `busctl`,
`gdbus`, and Python with Pillow and GTK 4 PyGObject bindings.
The optional audio test uses private PipeWire, WirePlumber, and
PulseAudio client processes (`pactl`, `pacat`) with a virtual sink.

## Install

### Manjaro x86_64: download a package

For a manual install without compiling, open the latest successful
[CI run](https://github.com/pajecawav/yfiton/actions/workflows/ci.yml)
for a version tag (such as `v0.2.0`) and download `yfiton-manjaro-x86_64`
under **Artifacts**. Unzip it and run these commands from the extracted
directory:

```sh
sudo pacman -Syu
sudo pacman -U ./yfiton-*-x86_64.pkg.tar.zst
```

The package is built on Manjaro Stable and comes with its source archive.
To update, download the package from a newer tag and repeat `pacman -U`.
Pushes to `main` and pull requests run the usual checks; pushing a `v*`
tag also builds the package.

### Install or update from a checkout

From a checkout on Manjaro or Arch, run `makepkg -si` as your normal user
with `base-devel` installed. For a user-local development install with the
build dependencies already available, run:

```sh
bash scripts/install.sh
```

For later updates from the same checkout, run `git pull --ff-only` and
repeat the install command you used. After updating, restart the running
daemon using your usual session setup, or log out and back in.

Maintainers can opt into [manual GitHub Release and AUR publishing](docs/publishing.md)
later; neither is needed for the install paths above.

### Start yfiton

Only one daemon may own `org.freedesktop.Notifications`. In Sway, replace
the old daemon's autostart command with `exec /usr/bin/yfiton` (or
`exec ~/.local/bin/yfiton` for a user-local build), then log out and back in.

The built-in theme works without a CSS file. If you have an older
`~/.config/yfiton/style.css` or a SwayNC theme, leave it under its original
name. Renaming it to `theme.css` can override the new layout, especially
if it contains a global reset such as `* { all: unset; }`.

Use `~/.config/yfiton/theme.css` for overrides written for the current
layout. Run `yfiton-client reload` after adding, editing, or removing it.

### Notification groups

In SwayNC, clicking a collapsed notification stack expands it. In yfiton,
click the group header (the arrow, app name, and count) to expand or
collapse the group. Clicking the body of the top card runs that
notification's default action if it has one, even when the group is
collapsed. This keeps click-to-focus available from the collapsed view.

Set `"hide_on_action": false` in your `config.json` to keep the center open
while acting on several notifications, for example when marking emails as
read. Run `yfiton-client reload` to apply the change. Individual notifications
still follow their usual dismissal rules.

### Notification delivery

Use the bell on a history card to mute pop-ups from that application for
an hour. The mute survives a daemon restart; click the bell again to end
it early. Notifications still go to history, and critical pop-ups can
still appear. Explicit `ignore` and `history-only` rules always apply.

For permanent rules, add `notification_rules` to your `config.json`:

```json
{
  "notification_rules": [
    {"app": "org.telegram.desktop", "delivery": "history-only"},
    {"app": "Battery Monitor", "delivery": "popup-only"}
  ]
}
```

Rules match an exact desktop entry or app name. The first match wins;
`ignore` drops the notification entirely. Run `yfiton-client reload`
to apply rules to incoming notifications.

### Media controls

Include `"mpris"` in the `widgets` list to show one media card. It follows
the playing source by default; the player menu can pin another source.
The position slider appears when the player supplies track length and
supports seeking.

### Waybar indicator

Add `"custom/yfiton"` to one of your Waybar module lists and add this
module to `config.jsonc` (the bell icons use a Nerd Font):

```jsonc
"custom/yfiton": {
  "exec": "yfiton-client waybar",
  "return-type": "json",
  "format": "{icon}{text}",
  "format-icons": { "bell": "󰂚", "dnd": "󰂛", "offline": "󰂜" },
  "on-click": "yfiton-client toggle-cc",
  "on-click-right": "yfiton-client toggle-dnd",
  "exec-on-event": false,
  "restart-interval": 2
}
```

The count includes unread history entries. Opening the center clears the
badge while keeping those entries in history. The bell reflects Do Not
Disturb, and the stream follows the daemon when it restarts. Use
`#custom-yfiton.unread`, `.dnd`, `.open`, and `.offline` to style its states.

### App volumes

Include `"volume"` in the `widgets` list for the default output controls.
When apps have playback streams, expand **App volumes** to adjust or mute
them independently. Streams from the same app share one row.

## Status

Implemented: notification hints, urgency timeouts, synchronous
replacement, transient semantics, actions, inline-reply, icon priority
chain, progress values, popups with swipe gestures and close buttons,
xdg-activation, control center with grouped notification history,
DnD + inhibitors policy, config-driven widgets (title, dnd, label,
buttons-grid, menubar, calendar, backlight, MPRIS, PulseAudio volume),
inline body images, scripting, control API and client, packaging, DnD
persistence.

Remaining vs swaync: MPRIS shuffle/repeat controls and a notification
grouping toggle.

## License

[GPL-3.0-only](LICENSE). yfiton is a Rust port of
[SwayNotificationCenter](https://github.com/ErikReider/SwayNotificationCenter)
by Erik Reider and its contributors. See [NOTICE](NOTICE) for the source
revisions and a summary of the changes.
