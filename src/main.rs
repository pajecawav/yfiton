// yfiton — a Rust clone of SwayNotificationCenter
// License: GPL-3.0-only
mod app;
mod config;
mod control_center;
mod dbus_server;
mod desktop;
mod icons;
mod notification_window;
mod params;

fn main() {
    app::run();
}
