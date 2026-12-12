// yfiton — a Rust clone of SwayNotificationCenter
// License: GPL-3.0-only
mod app;
mod app_mixer;
mod config;
mod control_center;
mod dbus_server;
mod delivery;
mod desktop;
mod icons;
mod media_widget;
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
