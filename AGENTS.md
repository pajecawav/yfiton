# yfiton

yfiton is a Rust Wayland notification daemon and control center built with
GTK4, libadwaita, and layer shell. It owns `org.freedesktop.Notifications`.
`yfiton-client` controls the daemon and provides the Waybar stream.

Use the [README](README.md) for user-facing behavior and
[NOTICE](NOTICE) for the exact fork and upstream revisions of
[SwayNotificationCenter](https://github.com/ErikReider/SwayNotificationCenter).
Consult SwayNC for protocol or behavior parity. Preserve yfiton's documented
differences and the upstream attribution.

## Where to start

- **D-Bus, delivery, and hints:** Start in `src/dbus_server.rs`,
  `src/delivery.rs`, and `src/params.rs`. Trace events into `src/app.rs`;
  D-Bus handlers and GTK communicate through typed events and commands.
- **Pop-ups, history, and focus:** Read `src/notification_window.rs`,
  `src/control_center.rs`, and `src/xdg_activation.rs`. `src/style.css` is
  the built-in theme.
- **Configuration and CLI:** Start in `src/config.rs` or
  `src/yfiton_client.rs`. Update the relevant `data/*.scd` manual page when a
  config key, command, or public behavior changes.
- **Packaging:** Start in `PKGBUILD` and `.github/workflows/ci.yml`. The
  Manjaro artifact is built for `v*` tags from the same commit as the
  bundled source archive. For a version bump, keep `Cargo.toml`,
  `Cargo.lock`, and `PKGBUILD` in sync.

## Conventions and contracts

- Follow the surrounding Rust style and use `cargo fmt`. Keep policy in
  the typed delivery/config code. Keep GTK updates on the main context,
  and keep blocking D-Bus calls and subprocess waits off it.
- When changing notification actions, preserve user-initiated activation:
  send `ActivationToken` before `ActionInvoked` when a token is available.
  The group header expands or collapses the stack; clicking the top card
  still invokes its default action when present.
- When changing keyboard focus, keep initial focus on the drawer itself
  and keep Escape working. Opening the drawer must not arm a destructive
  action.
- Reuse the `yf_*` palette in the built-in stylesheet. User overrides
  live in `theme.css`; keep the default layout usable without an override.
  Use the built-in theme and synthetic data for public screenshots.

## Verify changes

Use [the CI workflow](.github/workflows/ci.yml) for native build dependencies
and the exact build, Clippy, format, and Xvfb test commands.

- For protocol checks or screenshots, build with `cargo build --locked`,
  then run `scripts/headless-test.sh` with a fresh working directory.
- For interaction, focus, history, or animation changes, run
  `scripts/e2e-test.sh`. Set `YFITON_REDUCED_MOTION=1` for the
  reduced-motion path or `YFITON_TEST_AUDIO=1` for the virtual audio
  scenarios. See the [README's development section](README.md#development)
  for the rig's dependencies.
- For packaging or manual-page changes, build with `makepkg -s` as an
  unprivileged user on Manjaro or Arch. Test the resulting package in an
  isolated environment.

Use the test rigs' private D-Bus and Wayland sessions. Leave the desktop's
running notification daemon and personal theme in place.
