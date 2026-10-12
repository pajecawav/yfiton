use std::sync::{Arc, OnceLock};

use gtk4 as gtk;
use gtk4::glib;
use gtk4::prelude::*;

use crate::config;
use crate::control_center::ControlCenter;
use crate::dbus_server::{self, SharedState, UiEvent};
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
        config::set_current(&cfg);
        let shared = Arc::new(SharedState::default());
        shared
            .dnd
            .store(config::load_dnd(), std::sync::atomic::Ordering::Relaxed);
        let (ui_tx, ui_rx) = async_channel::unbounded::<UiEvent>();
        let cmd_tx = dbus_server::spawn(ui_tx.clone(), shared.clone());

        // Windows keep the GtkApplication alive (linked via set_application).
        let gtk_app = app.upcast_ref::<gtk::Application>();
        let activation = gtk4::gdk::Display::default()
            .and_then(|d| crate::xdg_activation::XdgActivation::attach(&d));
        if activation.is_none() {
            eprintln!("yfiton: xdg-activation-v1 unavailable, tokens disabled");
        }
        let noti = NotiArea::new(cmd_tx.clone(), &cfg, gtk_app, activation);
        let cc = ControlCenter::new(&cfg, gtk_app, cmd_tx.clone(), ui_tx.clone(), shared.clone());

        // PulseAudio volume watcher -> CC widget
        let (vol_tx, vol_rx) = async_channel::unbounded::<crate::volume::VolumeEvent>();
        let pulse = crate::volume::init(vol_tx.clone());
        cc.set_pulse(pulse);
        let cc_vol = std::rc::Rc::clone(&cc);
        glib::MainContext::default().spawn_local(async move {
            while let Ok(crate::volume::VolumeEvent::Update(state)) = vol_rx.recv().await {
                cc_vol.handle_volume(state);
            }
        });

        // MPRIS player watcher -> CC widget
        let (mpris_tx, mpris_rx) = async_channel::unbounded::<crate::mpris::MprisEvent>();
        crate::mpris::spawn(mpris_tx);
        let cc_mpris = std::rc::Rc::clone(&cc);
        glib::MainContext::default().spawn_local(async move {
            while let Ok(crate::mpris::MprisEvent::Update(players)) = mpris_rx.recv().await {
                cc_mpris.handle_mpris(&players);
            }
        });

        glib::MainContext::default().spawn_local(async move {
            while let Ok(ev) = ui_rx.recv().await {
                if let UiEvent::Notify { param, .. } = &ev {
                    // RECEIVE scripts (swaync parity); the thread spawns
                    // itself, no UI blocking.
                    crate::scripts::run_scripts(
                        &config::current().scripts,
                        param,
                        crate::config::ScriptRunOn::Receive,
                    );
                }
                noti.handle_event(&ev);
                cc.handle_event(&ev);
            }
        });
    });

    let exit = app.run_with_args::<&str>(&[]);
    std::process::exit(exit.into());
}

fn load_css() {
    use gtk4::gdk;
    if let Some(display) = gdk::Display::default() {
        let add = |css: &str, priority: u32| {
            let provider = gtk::CssProvider::new();
            provider.load_from_string(css);
            gtk::style_context_add_provider_for_display(&display, &provider, priority);
        };
        // Built-in default theme first...
        add(
            include_str!("style.css"),
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        // ...then the user's swaync-compatible override.
        if let Ok(css) = std::fs::read_to_string(config::css_path())
            && !css.trim().is_empty()
        {
            add(&css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        }
    }
}
