//! Control center: notification history store (swaync's notiModel
//! equivalent), grouped notification list, DnD toggle and Clear All.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc;

use gtk4 as gtk;
use gtk4::glib;
use gtk4::pango;
use gtk4::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::config::Config;
use crate::dbus_server::{CLOSED_DISMISSED, DbusCommand, SharedState, UiEvent};
use crate::params::NotifyParams;

/// Ordered notification store backing the CC list.
#[derive(Default)]
pub struct Store {
    order: Vec<u32>,
    map: HashMap<u32, NotifyParams>,
}

impl Store {
    pub fn insert(&mut self, param: NotifyParams) {
        let id = param.applied_id;
        if self.map.insert(id, param).is_none() {
            self.order.insert(0, id); // newest first
        }
    }

    pub fn remove(&mut self, id: u32) -> Option<NotifyParams> {
        self.order.retain(|i| *i != id);
        self.map.remove(&id)
    }

    pub fn clear(&mut self) {
        self.order.clear();
        self.map.clear();
    }

    pub fn len(&self) -> usize {
        self.order.len()
    }

    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    /// Grouped view preserving overall recency order of groups.
    pub fn groups(&self) -> Vec<(String, Vec<&NotifyParams>)> {
        let mut order: HashMap<String, usize> = HashMap::new();
        let mut groups: Vec<(String, Vec<&NotifyParams>)> = Vec::new();
        for id in &self.order {
            let Some(p) = self.map.get(id) else { continue };
            let key = p.name_id.clone();
            match order.get(&key) {
                Some(idx) => groups[*idx].1.push(p),
                None => {
                    order.insert(key.clone(), groups.len());
                    groups.push((key, vec![p]));
                }
            }
        }
        groups
    }
}

pub struct ControlCenter {
    pub win: gtk::Window,
    list_box: gtk::ListBox,
    placeholder: gtk::Label,
    count_label: gtk::Label,
    store: RefCell<Store>,
    dbus: mpsc::Sender<DbusCommand>,
    shared: Arc<SharedState>,
}

impl ControlCenter {
    pub fn new(
        cfg: &Config,
        app: &gtk::Application,
        dbus: mpsc::Sender<DbusCommand>,
        shared: Arc<SharedState>,
    ) -> Rc<Self> {
        let win = gtk::Window::new();
        win.add_css_class("control-center");
        win.set_default_size(cfg.control_center_width, 600);
        win.set_application(Some(app));

        win.init_layer_shell();
        win.set_layer(Layer::Overlay);
        win.set_anchor(Edge::Right, true);
        win.set_margin(Edge::Right, 10);
        win.set_keyboard_mode(KeyboardMode::OnDemand);

        let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
        root.set_margin_top(12);
        root.set_margin_bottom(12);
        root.set_margin_start(12);
        root.set_margin_end(12);

        // Header: title + count + DnD + Clear All
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let title = gtk::Label::new(Some("Notifications"));
        title.add_css_class("cc-title");
        title.set_hexpand(true);
        title.set_halign(gtk::Align::Start);
        header.append(&title);
        let count_label = gtk::Label::new(None);
        count_label.add_css_class("cc-count");
        header.append(&count_label);

        let shared_dnd = shared.clone();
        let dnd = gtk::Switch::new();
        dnd.set_active(shared.dnd.load(Ordering::Relaxed));
        dnd.connect_active_notify(move |sw| {
            shared_dnd.dnd.store(sw.is_active(), Ordering::Relaxed);
        });
        header.append(&dnd);

        let dbus_clear = dbus.clone();
        let clear = gtk::Button::with_label("Clear All");
        clear.add_css_class("cc-clear");
        clear.connect_clicked(move |_| {
            let _ = dbus_clear.send(DbusCommand::DismissAll {
                reason: CLOSED_DISMISSED,
            });
        });
        header.append(&clear);
        root.append(&header);

        // Notification list
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_vexpand(true);
        scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
        scroll.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
        let list_box = gtk::ListBox::new();
        list_box.set_selection_mode(gtk::SelectionMode::None);
        list_box.add_css_class("cc-list");
        scroll.set_child(Some(&list_box));
        root.append(&scroll);

        let placeholder = gtk::Label::new(Some("No Notifications"));
        placeholder.add_css_class("cc-empty");
        placeholder.set_vexpand(true);
        placeholder.set_valign(gtk::Align::Center);
        root.append(&placeholder);

        win.set_child(Some(&root));

        // Dev shortcut: show the control center on startup for screenshots.
        if std::env::var_os("YFITON_SHOW_CC").is_some_and(|v| v == "1") {
            shared.control_center_visible.store(true, Ordering::Relaxed);
            win.present();
        }

        let this = Rc::new(Self {
            win,
            list_box,
            placeholder,
            count_label,
            store: RefCell::new(Store::default()),
            dbus,
            shared,
        });

        // Window closed (Escape / focus loss policy later) -> update shared.
        let shared_hide = this.shared.clone();
        this.win.connect_hide(move |_| {
            shared_hide
                .control_center_visible
                .store(false, Ordering::Relaxed);
        });

        this.rebuild();
        this
    }

    /// Toggle CC visibility (wired to the control API in milestone 6).
    #[allow(dead_code)]
    pub fn toggle(&self) {
        if self.win.get_visible() {
            self.win.set_visible(false);
            // connect_hide updates the shared flag.
        } else {
            self.shared
                .control_center_visible
                .store(true, Ordering::Relaxed);
            self.win.present();
        }
    }

    pub fn handle_event(self: &Rc<Self>, ev: &UiEvent) {
        match ev {
            UiEvent::Notify {
                param,
                cc_add,
                replace,
                ..
            } => {
                let mut store = self.store.borrow_mut();
                if let Some(old) = replace {
                    store.remove(*old);
                }
                if *cc_add {
                    store.insert(param.clone());
                }
                drop(store);
                self.rebuild();
            }
            UiEvent::Close { id } => {
                self.store.borrow_mut().remove(*id);
                self.rebuild();
            }
            UiEvent::CloseAll => {
                self.store.borrow_mut().clear();
                self.rebuild();
            }
            UiEvent::RemoveFloating { .. } => {}
        }
    }

    /// Full rebuild of the grouped list; simple and always consistent.
    fn rebuild(self: &Rc<Self>) {
        let mut row = self.list_box.first_child();
        while let Some(r) = row {
            row = r.next_sibling();
            self.list_box.remove(&r);
        }

        let store = self.store.borrow();
        let groups = store.groups();
        let count = store.len();
        self.count_label.set_text(&if count == 0 {
            String::new()
        } else {
            count.to_string()
        });
        self.placeholder.set_visible(groups.is_empty());

        for (name_id, items) in &groups {
            if items.len() == 1 {
                let p = items[0];
                let dbus = self.dbus.clone();
                self.list_box.append(&history_row(p, &dbus, p.applied_id));
            } else {
                // Grouped expander (swaync's ExpandableGroup)
                let expander = gtk::Expander::new(Some(&format!(
                    "{}  ({})",
                    items[0].display_name,
                    items.len()
                )));
                expander.set_expanded(false);
                let _ = name_id;
                expander.add_css_class("cc-group");
                let inner = gtk::ListBox::new();
                inner.set_selection_mode(gtk::SelectionMode::None);
                for p in items {
                    let dbus = self.dbus.clone();
                    inner.append(&history_row(p, &dbus, p.applied_id));
                }
                expander.set_child(Some(&inner));
                self.list_box.append(&expander);
            }
        }
    }
}

/// One compact history row: title, summary, time, close button.
fn history_row(p: &NotifyParams, dbus: &mpsc::Sender<DbusCommand>, id: u32) -> gtk::Widget {
    let row = gtk::Box::new(gtk::Orientation::Vertical, 2);
    row.add_css_class("cc-notification");
    row.set_margin_top(4);
    row.set_margin_bottom(4);

    let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let app = gtk::Label::new(Some(&p.display_name));
    app.add_css_class("noti-app-name");
    app.set_hexpand(true);
    app.set_halign(gtk::Align::Start);
    app.set_ellipsize(pango::EllipsizeMode::End);
    top.append(&app);

    let time = glib::DateTime::from_unix_local(p.time)
        .and_then(|t| t.format("%H:%M").map(|s| s.to_string()))
        .unwrap_or_default();
    let time_lbl = gtk::Label::new(Some(&time));
    time_lbl.add_css_class("cc-time");
    top.append(&time_lbl);

    let close = gtk::Button::with_label("✕");
    close.add_css_class("noti-close");
    let dbus_tx = dbus.clone();
    close.connect_clicked(move |_| {
        let _ = dbus_tx.send(DbusCommand::Dismiss {
            id,
            reason: CLOSED_DISMISSED,
        });
    });
    top.append(&close);
    row.append(&top);

    let summary = gtk::Label::new(None);
    summary.add_css_class("noti-summary");
    summary.set_xalign(0.0);
    summary.set_wrap(true);
    summary.set_markup(&crate::notification_window::markup_or_plain(&p.summary));
    row.append(&summary);

    if !p.body.is_empty() {
        let body = gtk::Label::new(None);
        body.add_css_class("noti-body");
        body.set_xalign(0.0);
        body.set_wrap(true);
        body.set_lines(2);
        body.set_ellipsize(pango::EllipsizeMode::End);
        body.set_markup(&crate::notification_window::markup_or_plain(&p.body));
        row.append(&body);
    }

    row.upcast()
}
