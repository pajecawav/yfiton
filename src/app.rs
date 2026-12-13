use std::sync::{Arc, OnceLock};

use gtk4 as gtk;
use gtk4::glib;
use gtk4::prelude::*;

use crate::config;
use crate::control_center::ControlCenter;
use crate::dbus_server::{self, SharedState, UiEvent};
use crate::notification_window::{CardActions, NotiArea};

pub fn run() {
    let app = libadwaita::Application::new(
        Some("io.github.pajecawav.yfiton"),
        gtk4::gio::ApplicationFlags::default(),
    );

    app.connect_activate(|app| {
        // Guard: activate fires once per primary instance, but be explicit.
        static STARTED: OnceLock<()> = OnceLock::new();
        if STARTED.set(()).is_err() {
            return;
        }

        let cfg = config::load();
        config::set_current(&cfg);
        let display = gtk::gdk::Display::default().expect("a GTK display is required");
        crate::icons::add_notification_icon_fallbacks(&gtk::IconTheme::for_display(&display));
        let base_css = gtk::CssProvider::new();
        base_css.load_from_string(include_str!("style.css"));
        gtk::style_context_add_provider_for_display(
            &display,
            &base_css,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        let theme = gtk::CssProvider::new();
        gtk::style_context_add_provider_for_display(
            &display,
            &theme,
            gtk::STYLE_PROVIDER_PRIORITY_USER,
        );
        load_theme(&theme);
        let shared = Arc::new(SharedState::new());
        let (ui_tx, ui_rx) = async_channel::unbounded::<UiEvent>();
        let cmd_tx = dbus_server::spawn(ui_tx.clone(), shared.clone());

        // Windows keep the GtkApplication alive (linked via set_application).
        let gtk_app = app.upcast_ref::<gtk::Application>();
        let activation = crate::xdg_activation::XdgActivation::attach(&display);
        if activation.is_none() {
            eprintln!("yfiton: xdg-activation-v1 unavailable, tokens disabled");
        }
        let actions = CardActions {
            dbus: cmd_tx,
            activation,
            before_invoke: None,
        };
        let noti = NotiArea::new(&cfg, gtk_app, actions.clone());
        let (vol_tx, vol_rx) = async_channel::unbounded::<crate::volume::VolumeEvent>();
        let pulse = crate::volume::init(vol_tx);
        let cc = ControlCenter::new(&cfg, gtk_app, actions, noti.clone(), shared, pulse);

        let cc_vol = std::rc::Rc::clone(&cc);
        glib::MainContext::default().spawn_local(async move {
            while let Ok(event) = vol_rx.recv().await {
                match event {
                    crate::volume::VolumeEvent::Update(state) => cc_vol.handle_volume(state),
                    crate::volume::VolumeEvent::Applications(apps) => {
                        cc_vol.handle_app_volumes(apps)
                    }
                }
            }
        });

        // MPRIS player watcher -> CC widget
        let (mpris_tx, mpris_rx) = async_channel::unbounded::<crate::mpris::MprisEvent>();
        crate::mpris::spawn(mpris_tx);
        let cc_mpris = std::rc::Rc::clone(&cc);
        glib::MainContext::default().spawn_local(async move {
            while let Ok(crate::mpris::MprisEvent::Update(players)) = mpris_rx.recv().await {
                cc_mpris.handle_mpris(players);
            }
        });

        glib::MainContext::default().spawn_local(async move {
            while let Ok(ev) = ui_rx.recv().await {
                if matches!(ev, UiEvent::ReloadConfig) {
                    let cfg = config::load();
                    config::set_current(&cfg);
                    load_theme(&theme);
                    noti.reload_config(&cfg);
                    cc.reload_config(&cfg);
                    continue;
                }
                if let UiEvent::Notify { param, .. } = &ev {
                    // RECEIVE scripts (swaync parity); the thread spawns
                    // itself, no UI blocking.
                    crate::scripts::run_scripts(
                        &config::current().scripts,
                        param,
                        crate::config::ScriptRunOn::Receive,
                    );
                }
                noti.handle_event(&ev, cc.is_open());
                cc.handle_event(&ev);
            }
        });
    });

    let exit = app.run_with_args::<&str>(&[]);
    std::process::exit(exit.into());
}

fn load_theme(provider: &gtk::CssProvider) {
    let path = config::css_path();
    let css = match std::fs::read_to_string(&path) {
        Ok(css) => css,
        Err(error) => {
            if error.kind() != std::io::ErrorKind::NotFound {
                eprintln!("yfiton: {}: {error}", path.display());
            }
            String::new()
        }
    };
    provider.load_from_string(&css);
}
