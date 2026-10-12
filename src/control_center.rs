//! Control center: notification history store (swaync's notiModel
//! equivalent), config-driven widget stack, grouped notification list,
//! DnD toggle, Clear All, calendar, backlight, buttons and scripting hooks.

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

use crate::config::{ButtonDef, Config, WidgetConfig};
use crate::dbus_server::{CLOSED_DISMISSED, DbusCommand, SharedState, UiEvent};
use crate::mpris::PlayerInfo;
use crate::params::NotifyParams;
use crate::scripts;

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

    #[allow(dead_code)] // clippy's is_empty heuristic pairs with len()
    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    pub fn latest(&self) -> Option<&NotifyParams> {
        self.order.first().and_then(|id| self.map.get(id))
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
    root: gtk::Box,
    list_box: gtk::ListBox,
    placeholder: gtk::Label,
    count_label: gtk::Label,
    store: RefCell<Store>,
    dbus: mpsc::Sender<DbusCommand>,
    shared: Arc<SharedState>,
    cfg: RefCell<Config>,
    mpris_box: RefCell<Option<gtk::Box>>,
    pulse: RefCell<Option<crate::volume::PulseHandle>>,
    volume_slider: RefCell<Option<gtk::Scale>>,
    volume_mute: RefCell<Option<gtk::ToggleButton>>,
    volume_label: RefCell<Option<gtk::Label>>,
    volume_state: RefCell<Option<crate::volume::VolumeState>>,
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
        win.set_child(Some(&root));

        // Notification list pieces (populated by rebuild_widgets).
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_vexpand(true);
        scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
        scroll.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
        let list_box = gtk::ListBox::new();
        list_box.set_selection_mode(gtk::SelectionMode::None);
        list_box.add_css_class("cc-list");
        scroll.set_child(Some(&list_box));

        let placeholder = gtk::Label::new(None);
        placeholder.set_vexpand(true);
        placeholder.set_valign(gtk::Align::Center);
        placeholder.add_css_class("cc-empty");

        let count_label = gtk::Label::new(None);
        count_label.add_css_class("cc-count");

        let this = Rc::new(Self {
            win,
            root,
            list_box,
            placeholder,
            count_label,
            store: RefCell::new(Store::default()),
            dbus,
            shared,
            cfg: RefCell::new(cfg.clone()),
            mpris_box: RefCell::new(None),
            pulse: RefCell::new(None),
            volume_slider: RefCell::new(None),
            volume_mute: RefCell::new(None),
            volume_label: RefCell::new(None),
            volume_state: RefCell::new(None),
        });

        let shared_hide = this.shared.clone();
        this.win.connect_hide(move |_| {
            shared_hide
                .control_center_visible
                .store(false, Ordering::Relaxed);
        });

        // Dev shortcut: show the control center on startup for screenshots.
        if std::env::var_os("YFITON_SHOW_CC").is_some_and(|v| v == "1") {
            this.shared
                .control_center_visible
                .store(true, Ordering::Relaxed);
            this.win.present();
        }

        this.reload_config(cfg);
        this
    }

    pub fn reload_config(self: &Rc<Self>, cfg: &Config) {
        *self.cfg.borrow_mut() = cfg.clone();
        self.placeholder.set_text(&cfg.text_empty);
        self.rebuild_widgets();
        self.rebuild_list();
    }

    /// Toggle CC visibility (wired to the control API).
    pub fn toggle(self: &Rc<Self>) {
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
                self.rebuild_list();
            }
            UiEvent::Close { id } => {
                self.store.borrow_mut().remove(*id);
                self.rebuild_list();
            }
            UiEvent::CloseAll => {
                self.store.borrow_mut().clear();
                self.rebuild_list();
            }
            UiEvent::RemoveFloating { .. } => {}
            UiEvent::CcVisibility { visible } => {
                if *visible && !self.win.get_visible() {
                    self.shared
                        .control_center_visible
                        .store(true, Ordering::Relaxed);
                    self.win.present();
                } else if !*visible && self.win.get_visible() {
                    self.win.set_visible(false);
                }
            }
            UiEvent::ToggleCc => self.toggle(),
            UiEvent::ReloadConfig => {
                let cfg = crate::config::load();
                self.reload_config(&cfg);
            }
            UiEvent::CloseLatest => {
                if let Some(p) = self.store.borrow().latest().map(|p| p.applied_id) {
                    let _ = self.dbus.send(DbusCommand::Dismiss {
                        id: p,
                        reason: CLOSED_DISMISSED,
                    });
                }
            }
        }
    }

    /// Rebuild the widget stack according to config.widgets.
    fn rebuild_widgets(self: &Rc<Self>) {
        let mut child = self.root.first_child();
        while let Some(c) = child {
            child = c.next_sibling();
            self.root.remove(&c);
        }
        let cfg = self.cfg.borrow();
        for name in &cfg.widgets {
            let widget = match name.as_str() {
                "title" => Some(self.build_title(cfg.widget_config.get("title"))),
                "dnd" => self.build_dnd(cfg.widget_config.get("dnd")),
                "notifications" => Some(self.build_notifications()),
                "label" => self.build_label(cfg.widget_config.get("label")),
                "buttons-grid" => self.build_buttons(cfg.widget_config.get("buttons-grid")),
                "menubar" => self.build_menubar(cfg.widget_config.get("menubar")),
                "calendar" => Some(self.build_calendar()),
                "backlight" => self.build_backlight(),
                "inhibitors" => self.build_inhibitors(cfg.widget_config.get("inhibitors")),
                "mpris" => Some(self.build_mpris()),
                "volume" => self.build_volume(),
                other => {
                    eprintln!("yfiton: unknown widget '{other}' skipped");
                    None
                }
            };
            if let Some(w) = widget {
                self.root.append(&w);
            }
        }
    }

    fn build_title(self: &Rc<Self>, cfg: Option<&WidgetConfig>) -> gtk::Widget {
        let format = match cfg {
            Some(WidgetConfig::Title { format }) => format.clone(),
            _ => "Notifications".to_string(),
        };
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let title = gtk::Label::new(Some(&format));
        title.add_css_class("cc-title");
        title.set_hexpand(true);
        title.set_halign(gtk::Align::Start);
        header.append(&title);
        header.append(&self.count_label.clone());
        header.append(&self.build_dnd_switch());
        header.append(&self.build_clear_button());
        header.upcast()
    }

    fn build_dnd(self: &Rc<Self>, cfg: Option<&WidgetConfig>) -> Option<gtk::Widget> {
        let text = match cfg {
            Some(WidgetConfig::Dnd { text }) => text.clone(),
            _ => None,
        };
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        if let Some(text) = text {
            let label = gtk::Label::new(Some(&text));
            label.set_hexpand(true);
            label.set_halign(gtk::Align::Start);
            row.append(&label);
        }
        row.append(&self.build_dnd_switch());
        Some(row.upcast())
    }

    fn build_dnd_switch(self: &Rc<Self>) -> gtk::Widget {
        let shared = self.shared.clone();
        let dnd = gtk::Switch::new();
        dnd.set_active(self.shared.dnd.load(Ordering::Relaxed));
        dnd.connect_active_notify(move |sw| {
            shared.dnd.store(sw.is_active(), Ordering::Relaxed);
            crate::config::save_dnd(sw.is_active());
        });
        dnd.upcast()
    }

    fn build_clear_button(self: &Rc<Self>) -> gtk::Widget {
        let dbus = self.dbus.clone();
        let clear = gtk::Button::with_label("Clear All");
        clear.add_css_class("cc-clear");
        clear.connect_clicked(move |_| {
            let _ = dbus.send(DbusCommand::DismissAll {
                reason: CLOSED_DISMISSED,
            });
        });
        clear.upcast()
    }

    fn build_notifications(self: &Rc<Self>) -> gtk::Widget {
        let wrap = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let scroll = self.list_box.parent().and_downcast::<gtk::ScrolledWindow>();
        match scroll {
            Some(s) => wrap.append(&s),
            None => {
                let scroll = gtk::ScrolledWindow::new();
                scroll.set_vexpand(true);
                scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
                scroll.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
                scroll.set_child(Some(&self.list_box));
                wrap.append(&scroll);
            }
        }
        wrap.append(&self.placeholder.clone());
        wrap.upcast()
    }

    fn build_label(self: &Rc<Self>, cfg: Option<&WidgetConfig>) -> Option<gtk::Widget> {
        let WidgetConfig::Label {
            text,
            clear_all_button,
        } = cfg?
        else {
            return None;
        };
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        if let Some(text) = text {
            let label = gtk::Label::new(Some(text));
            label.set_hexpand(true);
            label.set_halign(gtk::Align::Start);
            row.append(&label);
        }
        if clear_all_button.unwrap_or(false) {
            row.append(&self.build_clear_button());
        }
        Some(row.upcast())
    }

    fn build_buttons(self: &Rc<Self>, cfg: Option<&WidgetConfig>) -> Option<gtk::Widget> {
        let WidgetConfig::ButtonsGrid { buttons } = cfg? else {
            return None;
        };
        Some(buttons_grid(buttons).upcast())
    }

    fn build_menubar(self: &Rc<Self>, cfg: Option<&WidgetConfig>) -> Option<gtk::Widget> {
        let WidgetConfig::Menubar { buttons } = cfg? else {
            return None;
        };
        Some(buttons_grid(buttons).upcast())
    }

    fn build_calendar(self: &Rc<Self>) -> gtk::Widget {
        let cal = gtk::Calendar::new();
        cal.add_css_class("cc-calendar");
        cal.upcast()
    }

    fn build_backlight(self: &Rc<Self>) -> Option<gtk::Widget> {
        let (device, max, cur) = backlight_status()?;
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let icon = gtk::Label::new(Some("☀"));
        row.append(&icon);
        let slider = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, max as f64, 1.0);
        slider.set_value(cur as f64);
        slider.set_hexpand(true);
        slider.add_css_class("cc-backlight");
        let dev = device.clone();
        slider.connect_value_changed(move |s| {
            let v = s.value() as u32;
            let path = format!("/sys/class/backlight/{dev}/brightness");
            let _ = std::fs::write(&path, v.to_string());
        });
        row.append(&slider);
        Some(row.upcast())
    }

    fn build_inhibitors(self: &Rc<Self>, cfg: Option<&WidgetConfig>) -> Option<gtk::Widget> {
        let WidgetConfig::Inhibitors { text } = cfg? else {
            return None;
        };
        let label = gtk::Label::new(Some(text.as_deref().unwrap_or("Inhibitors")));
        label.set_halign(gtk::Align::Start);
        label.add_css_class("cc-inhibitors");
        Some(label.upcast())
    }

    /// Connect the PulseAudio handle after construction (app layer).
    pub fn set_pulse(self: &Rc<Self>, handle: Option<crate::volume::PulseHandle>) {
        *self.pulse.borrow_mut() = handle;
    }

    fn build_volume(self: &Rc<Self>) -> Option<gtk::Widget> {
        if self.pulse.borrow().is_none() {
            let label = gtk::Label::new(Some("Volume unavailable"));
            label.add_css_class("cc-empty");
            return Some(label.upcast());
        }
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let mute = gtk::ToggleButton::with_label("🔇");
        let slider = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 100.0, 1.0);
        slider.set_hexpand(true);
        slider.add_css_class("cc-volume");
        let label = gtk::Label::new(None);
        label.add_css_class("cc-volume-label");

        let this = Rc::downgrade(self);
        slider.connect_value_changed(move |s| {
            if let Some(this) = this.upgrade() {
                let pulse = this.pulse.borrow().clone();
                let state = this.volume_state.borrow().clone();
                if let (Some(pulse), Some(state)) = (pulse, state) {
                    pulse.set_percent(&state.sink_name, s.value() as u32);
                }
            }
        });
        let this = Rc::downgrade(self);
        mute.connect_toggled(move |m| {
            if let Some(this) = this.upgrade() {
                let pulse = this.pulse.borrow().clone();
                let state = this.volume_state.borrow().clone();
                if let (Some(pulse), Some(state)) = (pulse, state) {
                    pulse.set_muted(&state.sink_name, m.is_active());
                }
            }
        });

        row.append(&mute);
        row.append(&slider);
        row.append(&label);
        *self.volume_slider.borrow_mut() = Some(slider);
        *self.volume_mute.borrow_mut() = Some(mute);
        *self.volume_label.borrow_mut() = Some(label);
        Some(row.upcast())
    }

    /// Push a fresh default-sink snapshot into the volume widget.
    pub fn handle_volume(self: &Rc<Self>, state: crate::volume::VolumeState) {
        *self.volume_state.borrow_mut() = Some(state.clone());
        if let Some(slider) = self.volume_slider.borrow().as_ref()
            && slider.value() as u32 != state.percent
        {
            slider.set_value(f64::from(state.percent));
        }
        if let Some(mute) = self.volume_mute.borrow().as_ref() {
            mute.set_active(state.muted);
        }
        if let Some(label) = self.volume_label.borrow().as_ref() {
            label.set_text(&format!("{}%", state.percent));
        }
    }

    fn build_mpris(self: &Rc<Self>) -> gtk::Widget {
        let box_ = gtk::Box::new(gtk::Orientation::Vertical, 6);
        box_.add_css_class("cc-mpris");
        *self.mpris_box.borrow_mut() = Some(box_.clone());
        box_.upcast()
    }

    /// Replace the MPRIS widget content with a fresh player snapshot.
    pub fn handle_mpris(self: &Rc<Self>, players: &[PlayerInfo]) {
        let Some(container) = self.mpris_box.borrow().clone() else {
            return;
        };
        let mut child = container.first_child();
        while let Some(c) = child {
            child = c.next_sibling();
            container.remove(&c);
        }
        if players.is_empty() {
            return;
        }
        for p in players {
            container.append(&mpris_row(p));
        }
    }

    /// Rebuild of the grouped notification list; simple and always consistent.
    fn rebuild_list(self: &Rc<Self>) {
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

        for (_name_id, items) in &groups {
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

/// Grid of exec buttons (buttons-grid / menubar parity).
fn buttons_grid(buttons: &[ButtonDef]) -> gtk::Widget {
    let grid = gtk::Grid::new();
    grid.set_row_spacing(6);
    grid.set_column_spacing(6);
    grid.add_css_class("cc-buttons");
    for (i, b) in buttons.iter().enumerate() {
        let btn = gtk::Button::with_label(&b.label);
        btn.add_css_class("cc-button");
        let cmd = b.command.clone();
        btn.connect_clicked(move |_| spawn_sh(&cmd));
        let cmd_alt = b.command_alt.clone();
        let gesture = gtk::GestureClick::new();
        gesture.set_button(3); // right click
        gesture.connect_released(move |_, _, _, _| {
            if let Some(cmd) = &cmd_alt {
                spawn_sh(cmd);
            }
        });
        btn.add_controller(gesture);
        grid.attach(&btn, (i % 4) as i32, (i / 4) as i32, 1, 1);
    }
    grid.upcast()
}

fn spawn_sh(command: &str) {
    let cmd = command.to_string();
    std::thread::spawn(move || {
        let _ = std::process::Command::new("sh")
            .arg("-c")
            .arg(&cmd)
            .status();
    });
}

/// Read the first available backlight device: (name, max, current).
fn backlight_status() -> Option<(String, u32, u32)> {
    let dir = std::fs::read_dir("/sys/class/backlight").ok()?;
    let entry = dir.flatten().next()?;
    let name = entry.file_name().to_string_lossy().to_string();
    let max: u32 = std::fs::read_to_string(format!("/sys/class/backlight/{name}/max_brightness"))
        .ok()?
        .trim()
        .parse()
        .ok()?;
    let cur: u32 = std::fs::read_to_string(format!("/sys/class/backlight/{name}/brightness"))
        .ok()?
        .trim()
        .parse()
        .ok()?;
    Some((name, max, cur))
}

/// One MPRIS player card: art, identity/title/artist, transport buttons.
fn mpris_row(p: &PlayerInfo) -> gtk::Widget {
    let row = gtk::Box::new(gtk::Orientation::Vertical, 4);
    row.add_css_class("cc-mpris-player");

    let top = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    if let Some(art) = &p.art_path
        && let Ok(texture) = gtk4::gdk::Texture::from_file(&gtk::gio::File::for_path(art))
    {
        let img = gtk::Image::from_paintable(Some(&texture));
        img.set_pixel_size(48);
        img.add_css_class("cc-mpris-art");
        top.append(&img);
    }
    let titles = gtk::Box::new(gtk::Orientation::Vertical, 2);
    let identity = gtk::Label::new(Some(&p.identity));
    identity.add_css_class("noti-app-name");
    identity.set_xalign(0.0);
    let mut markup = String::new();
    if !p.title.is_empty() {
        markup.push_str(&glib::markup_escape_text(&p.title));
    }
    if !p.artist.is_empty() {
        if !markup.is_empty() {
            markup.push('\n');
        }
        markup.push_str(&format!(
            "<span size='smaller' opacity='0.8'>{}</span>",
            glib::markup_escape_text(&p.artist)
        ));
    }
    if markup.is_empty() {
        markup = glib::markup_escape_text(&p.identity).to_string();
    }
    let track = gtk::Label::new(None);
    track.set_markup(&markup);
    track.set_xalign(0.0);
    track.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    titles.append(&identity);
    titles.append(&track);
    top.append(&titles);
    row.append(&top);

    let controls = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    controls.set_halign(gtk::Align::Center);
    let mk = |label: &str, method: &'static str, enabled: bool, bus: &str| {
        let btn = gtk::Button::with_label(label);
        btn.set_sensitive(enabled);
        let bus = bus.to_string();
        btn.connect_clicked(move |_| {
            crate::mpris::player_command(&bus, method);
        });
        btn
    };
    controls.append(&mk("⏮", "Previous", p.can_prev, &p.bus));
    controls.append(&mk(
        if p.playing { "⏸" } else { "▶" },
        "PlayPause",
        p.can_play_pause,
        &p.bus,
    ));
    controls.append(&mk("⏭", "Next", p.can_next, &p.bus));
    row.append(&controls);

    row.upcast()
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

/// Re-export for the scripting module's notify hook (unused yet by it,
/// kept to avoid an import cycle).
#[allow(unused_imports)]
use scripts as _scripts_mod;
