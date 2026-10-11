use gtk4 as gtk;
use gtk4::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::config::Config;

pub struct ControlCenter {
    // Skeleton-only suppression: the window handle becomes read by the
    // milestone-4 control center logic (toggle, widget layout).
    #[allow(dead_code)]
    pub win: gtk::Window,
}

impl ControlCenter {
    pub fn new(config: &Config, app: &gtk::Application) -> Self {
        let win = gtk::Window::new();
        win.add_css_class("control-center");
        win.set_default_size(config.control_center_width, 600);
        win.set_application(Some(app));

        win.init_layer_shell();
        win.set_layer(Layer::Overlay);
        win.set_anchor(Edge::Right, true);
        win.set_anchor(Edge::Top, false);
        win.set_anchor(Edge::Bottom, false);
        win.set_margin(Edge::Right, 10);
        win.set_keyboard_mode(KeyboardMode::OnDemand);

        let root = gtk::Box::new(gtk::Orientation::Vertical, 12);
        root.set_margin_top(12);
        root.set_margin_bottom(12);
        root.set_margin_start(12);
        root.set_margin_end(12);

        let header = gtk::Label::new(Some("yfiton"));
        header.add_css_class("cc-title");
        header.set_halign(gtk::Align::Start);
        root.append(&header);

        // Skeleton placeholders; real widgets arrive in milestones 4-5.
        let dnd = gtk::Switch::new();
        let dnd_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let dnd_label = gtk::Label::new(Some("Do Not Disturb"));
        dnd_label.set_hexpand(true);
        dnd_label.set_halign(gtk::Align::Start);
        dnd_row.append(&dnd_label);
        dnd_row.append(&dnd);
        root.append(&dnd_row);

        let clear = gtk::Button::with_label("Clear All");
        root.append(&clear);

        win.set_child(Some(&root));

        // Dev shortcut: show the control center on startup for screenshots.
        if std::env::var_os("YFITON_SHOW_CC").is_some_and(|v| v == "1") {
            win.present();
        }

        Self { win }
    }
}
