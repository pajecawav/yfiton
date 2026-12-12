use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gtk::{glib, pango, prelude::*};
use gtk4 as gtk;

use crate::volume::{AppVolume, PulseHandle};

pub struct AppMixer {
    pub root: gtk::Expander,
    list: gtk::Box,
    rows: HashMap<String, Rc<AppRow>>,
    pulse: PulseHandle,
}

impl AppMixer {
    pub fn new(pulse: PulseHandle) -> Self {
        let list = gtk::Box::new(gtk::Orientation::Vertical, 6);
        list.set_margin_top(8);
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroll.set_propagate_natural_height(true);
        scroll.set_max_content_height(190);
        scroll.set_child(Some(&list));

        let root = gtk::Expander::new(Some("App volumes"));
        root.add_css_class("app-mixer");
        root.set_child(Some(&scroll));
        root.set_visible(false);
        Self {
            root,
            list,
            rows: HashMap::new(),
            pulse,
        }
    }

    pub fn update(&mut self, apps: &[AppVolume]) {
        self.root.set_visible(!apps.is_empty());
        self.rows.retain(|key, row| {
            let present = apps.iter().any(|app| &app.key == key);
            if !present {
                self.list.remove(&row.root);
            }
            present
        });

        let mut previous = None;
        for app in apps {
            let row = self.rows.entry(app.key.clone()).or_insert_with(|| {
                let row = AppRow::new(app.clone(), &self.pulse);
                self.list.append(&row.root);
                row
            });
            row.render(app);
            self.list.reorder_child_after(&row.root, previous.as_ref());
            previous = Some(row.root.clone());
        }
    }
}

struct AppRow {
    root: gtk::Box,
    name: gtk::Label,
    mute: gtk::ToggleButton,
    slider: gtk::Scale,
    value: gtk::Label,
    app: RefCell<AppVolume>,
    syncing: Cell<bool>,
}

impl AppRow {
    fn new(app: AppVolume, pulse: &PulseHandle) -> Rc<Self> {
        let name = gtk::Label::new(None);
        name.add_css_class("app-mixer-name");
        name.set_xalign(0.0);
        name.set_ellipsize(pango::EllipsizeMode::End);
        let mute = gtk::ToggleButton::new();
        mute.add_css_class("icon-button");
        let slider = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 100.0, 1.0);
        slider.set_hexpand(true);
        let value = gtk::Label::new(None);
        value.add_css_class("volume-value");
        value.set_width_chars(4);
        value.set_xalign(1.0);
        let controls = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        controls.append(&mute);
        controls.append(&slider);
        controls.append(&value);
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.append(&name);
        root.append(&controls);

        let row = Rc::new(Self {
            root,
            name,
            mute,
            slider,
            value,
            app: RefCell::new(app),
            syncing: Cell::new(false),
        });
        row.mute.connect_toggled({
            let row = Rc::downgrade(&row);
            let pulse = pulse.clone();
            move |button| {
                if let Some(row) = row.upgrade()
                    && !row.syncing.get()
                {
                    pulse.set_app_muted(&row.app.borrow(), button.is_active());
                }
            }
        });
        row.slider.connect_change_value({
            let row = Rc::downgrade(&row);
            let pulse = pulse.clone();
            move |_, _, value| {
                if let Some(row) = row.upgrade() {
                    let percent = value.round().clamp(0.0, 100.0) as u32;
                    row.value.set_text(&format!("{percent}%"));
                    pulse.set_app_percent(&row.app.borrow(), percent);
                }
                glib::Propagation::Proceed
            }
        });
        row
    }

    fn render(&self, app: &AppVolume) {
        *self.app.borrow_mut() = app.clone();
        self.name.set_text(&app.name);
        self.name.set_tooltip_text(Some(&app.name));
        let muted = app.muted();
        let (icon, action) = if muted {
            ("audio-volume-muted-symbolic", "Unmute")
        } else {
            ("audio-volume-high-symbolic", "Mute")
        };
        let action = format!("{action} {}", app.name);
        self.mute.set_icon_name(icon);
        self.mute.set_tooltip_text(Some(&action));
        self.mute
            .update_property(&[gtk::accessible::Property::Label(&action)]);
        self.syncing.set(true);
        self.mute.set_active(muted);
        self.syncing.set(false);

        let volume_label = format!("{} volume", app.name);
        self.slider
            .update_property(&[gtk::accessible::Property::Label(&volume_label)]);
        self.slider.set_sensitive(app.volume_writable());
        let percent = app.percent();
        self.slider
            .set_value(f64::from(percent.unwrap_or_default()));
        self.value
            .set_text(&percent.map_or_else(|| "—".into(), |value| format!("{value}%")));
    }
}
