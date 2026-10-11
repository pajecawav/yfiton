use std::sync::OnceLock;

use gtk4 as gtk;
use gtk4::glib;
use gtk4::prelude::*;

use crate::config;
use crate::control_center::ControlCenter;
use crate::dbus_server::{self, UiEvent};
use crate::notification_window::NotiArea;

pub fn run() {
    let app = libadwaita::Application::new(
        Some("io.github.pajecawav.yfiton"),
        gtk4::gio::ApplicationFlags::default(),
    );

    app.connect_startup(|_| {
        load_css();
    });

    app.connect_activate(|app| {
        // Guard: activate fires once per primary instance, but be explicit.
        static STARTED: OnceLock<()> = OnceLock::new();
        if STARTED.set(()).is_err() {
            return;
        }

        let cfg = config::load();
        let (ui_tx, ui_rx) = async_channel::unbounded::<UiEvent>();
        let cmd_tx = dbus_server::spawn(ui_tx);

        // Windows keep the GtkApplication alive (linked via set_application).
        let gtk_app = app.upcast_ref::<gtk4::Application>();
        let noti = NotiArea::new(cmd_tx.clone(), &cfg, gtk_app);
        let _cc = ControlCenter::new(&cfg, gtk_app);

        glib::MainContext::default().spawn_local(async move {
            while let Ok(ev) = ui_rx.recv().await {
                match ev {
                    UiEvent::Notify {
                        id,
                        app_name,
                        summary,
                        body,
                        expire_timeout,
                    } => noti.show_notification(id, &app_name, &summary, &body, expire_timeout),
                    UiEvent::Close { id } => noti.close(id),
                }
            }
        });
    });

    let exit = app.run_with_args::<&str>(&[]);
    std::process::exit(exit.into());
}

fn load_css() {
    use gtk4::gdk;
    let provider = gtk::CssProvider::new();
    provider.load_from_string(include_str!("style.css"));
    if let Some(display) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}
