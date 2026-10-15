// yfiton — a Rust clone of SwayNotificationCenter
// License: GPL-3.0-only
mod app;
mod blank_window;
mod config;
mod control_center;
mod dbus_server;
mod desktop;
mod icons;
mod mpris;
mod notification_window;
mod params;
mod scripts;
mod slide_bin;
mod volume;
mod xdg_activation;

fn main() {
    app::run();
}
