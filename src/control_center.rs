//! Control center: notification history store (swaync's notiModel
//! equivalent), config-driven widget stack, grouped notification list,
//! DnD toggle, Clear All, calendar, backlight, buttons and scripting hooks.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::Duration;

use gtk4 as gtk;
use gtk4::glib;
use gtk4::pango;
use gtk4::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::config::{ButtonDef, Config, WidgetConfig};
use crate::dbus_server::{CLOSED_DISMISSED, DbusCommand, SharedState, UiEvent};
use crate::mpris::PlayerInfo;
use crate::notification_window::{attach_close_reveal, close_button, invoke_action};
use crate::params::NotifyParams;
use crate::scripts;
use crate::slide_bin::SlideBin;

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

    #[allow(dead_code)] // kept for parity with swaync notifications_widget.n_notifications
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
    /// Fullscreen transparent catcher: mapped while the panel is open, a
    /// click anywhere outside the panel closes it (swaync's blankWindow).
    pub blank: crate::blank_window::BlankWindow,
    root: gtk::Box,
    store: RefCell<Store>,
    dbus: mpsc::Sender<DbusCommand>,
    ui: async_channel::Sender<UiEvent>,
    shared: Arc<SharedState>,
    cfg: RefCell<Config>,
    mpris_box: RefCell<Option<gtk::Box>>,
    pulse: RefCell<Option<crate::volume::PulseHandle>>,
    volume_slider: RefCell<Option<gtk::Scale>>,
    volume_mute: RefCell<Option<gtk::ToggleButton>>,
    volume_label: RefCell<Option<gtk::Label>>,
    volume_state: RefCell<Option<crate::volume::VolumeState>>,
    expanded_groups: RefCell<HashSet<String>>,
    /// Every live DND switch (title widget + dnd widget); kept as weak
    /// references so rebuilds drop stale ones.
    dnd_switches: RefCell<Vec<glib::WeakRef<gtk::Switch>>>,
    /// (notification time, label) pairs for live "Now" -> HH:MM updates.
    time_labels: RefCell<Vec<(i64, gtk::Label)>>,
}

impl ControlCenter {
    pub fn new(
        cfg: &Config,
        app: &gtk::Application,
        dbus: mpsc::Sender<DbusCommand>,
        ui: async_channel::Sender<UiEvent>,
        shared: Arc<SharedState>,
    ) -> Rc<Self> {
        let win = gtk::Window::new();
        win.add_css_class("control-center");
        win.set_default_size(cfg.control_center_width, 600);
        win.set_application(Some(app));

        win.init_layer_shell();
        // swaync defaults the CC to the "top" layer so fullscreen apps
        // (flameshot selections, screenshot tools on "overlay") stay above.
        win.set_layer(match cfg.control_center_layer.as_str() {
            "overlay" => Layer::Overlay,
            "bottom" => Layer::Bottom,
            "background" => Layer::Background,
            _ => Layer::Top,
        });
        win.set_anchor(Edge::Right, true);
        win.set_anchor(Edge::Top, true);
        win.set_anchor(Edge::Bottom, true);
        win.set_margin(Edge::Top, 8);
        win.set_margin(Edge::Bottom, 8);
        win.set_margin(Edge::Right, 8);
        win.set_keyboard_mode(KeyboardMode::OnDemand);

        // Click-outside catcher: same layer as the panel, mapped first so
        // it always sits below it. Fully transparent, keyboard-less.
        let blank = crate::blank_window::BlankWindow::new(app);
        blank.add_css_class("blankwindow");
        blank.init_layer_shell();
        blank.set_layer(match cfg.control_center_layer.as_str() {
            "overlay" => Layer::Overlay,
            "bottom" => Layer::Bottom,
            "background" => Layer::Background,
            _ => Layer::Top,
        });
        for edge in [Edge::Top, Edge::Right, Edge::Bottom, Edge::Left] {
            blank.set_anchor(edge, true);
        }
        blank.set_keyboard_mode(KeyboardMode::None);
        // Ignore other surfaces' exclusive zones: cover the whole output.
        blank.set_exclusive_zone(-1);
        // HACK (swaync parity): a fully transparent window with nothing to
        // render never gets mapped by GTK; painting a zero-size fully
        // transparent node forces the surface to attach.
        let blank_canvas = gtk::DrawingArea::new();
        blank_canvas.set_draw_func(|_, cr, _, _| {
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
            let _ = cr.paint();
        });
        blank.set_child(Some(&blank_canvas));

        let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
        root.set_margin_top(12);
        root.set_margin_bottom(12);
        root.set_margin_start(12);
        root.set_margin_end(12);
        win.set_child(Some(&root));

        // Notification list pieces (populated by rebuild_widgets).
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_vexpand(true);
        // vertical only: swiped rows translate inside a clipped SlideBin,
        // nothing may summon a horizontal scrollbar
        scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);

        let this = Rc::new(Self {
            win,
            blank,
            root,
            store: RefCell::new(Store::default()),
            dbus,
            ui,
            shared,
            cfg: RefCell::new(cfg.clone()),
            mpris_box: RefCell::new(None),
            pulse: RefCell::new(None),
            volume_slider: RefCell::new(None),
            volume_mute: RefCell::new(None),
            volume_label: RefCell::new(None),
            volume_state: RefCell::new(None),
            expanded_groups: RefCell::new(HashSet::new()),
            dnd_switches: RefCell::new(Vec::new()),
            time_labels: RefCell::new(Vec::new()),
        });

        let shared_hide = this.shared.clone();
        let blank_hide = this.blank.clone();
        this.win.connect_hide(move |_| {
            shared_hide
                .control_center_visible
                .store(false, Ordering::Relaxed);
            blank_hide.set_visible(false);
        });

        // A click on the catcher (anywhere outside the panel) closes it.
        let blank_click = gtk::GestureClick::new();
        let this_for_blank = this.clone();
        blank_click.connect_released(move |_, _, _, _| {
            this_for_blank.set_visibility(false);
        });
        this.blank.add_controller(blank_click);

        // Dev shortcut: show the control center on startup for screenshots.
        let key = gtk::EventControllerKey::new();
        let this_for_key = this.clone();
        key.connect_key_pressed(move |_, keyval, _, _| {
            if keyval == gtk::gdk::Key::Escape {
                this_for_key.set_visibility(false);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        this.win.add_controller(key);

        if std::env::var_os("YFITON_SHOW_CC").is_some_and(|v| v == "1") {
            // Pre-loop startup shortcut: no events can be processed yet, so
            // set state directly (no popups exist to hide either).
            this.shared
                .control_center_visible
                .store(true, Ordering::Relaxed);
            this.blank.set_visible(true);
            this.win.present();
        }

        // "Now" timestamps age into HH:MM while the panel is open.
        let this_for_times = this.clone();
        glib::timeout_add_local(Duration::from_secs(30), move || {
            if this_for_times.win.get_visible() {
                this_for_times.refresh_times();
            }
            glib::ControlFlow::Continue
        });

        this.reload_config(cfg);
        this
    }

    pub fn reload_config(self: &Rc<Self>, cfg: &Config) {
        *self.cfg.borrow_mut() = cfg.clone();
        self.rebuild_widgets();
    }

    /// Toggle CC visibility (wired to the control API).
    pub fn toggle(self: &Rc<Self>) {
        let visible = !self.win.get_visible();
        self.set_visibility(visible);
    }

    /// Set CC visibility; notifies the daemon layer so popups hide while
    /// the control center is open (swaync parity).
    pub fn set_visibility(self: &Rc<Self>, visible: bool) {
        let _ = self.ui.send_blocking(UiEvent::CcVisibility { visible });
        if visible {
            self.shared
                .control_center_visible
                .store(true, Ordering::Relaxed);
            // Grab the keyboard so Escape always reaches us even when the
            // panel was opened remotely (swaync does the same).
            self.win.set_keyboard_mode(KeyboardMode::Exclusive);
            // Map the catcher first so the panel stacks above it.
            self.blank.set_visible(true);
            self.win.present();
        } else {
            self.blank.set_visible(false);
            self.win.set_visible(false);
            self.win.set_keyboard_mode(KeyboardMode::OnDemand);
        }
    }

    pub fn handle_event(self: &Rc<Self>, ev: &UiEvent) {
        let mut needs_rebuild = false;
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
                    needs_rebuild = true;
                }
            }
            UiEvent::Close { id } => {
                self.store.borrow_mut().remove(*id);
                needs_rebuild = true;
            }
            UiEvent::CloseAll => {
                self.store.borrow_mut().clear();
                needs_rebuild = true;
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
            UiEvent::DndChanged { state } => self.sync_dnd(*state),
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
        if needs_rebuild {
            self.rebuild_widgets();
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
        header.add_css_class("widget-title");
        let title = gtk::Label::new(Some(&format));
        title.set_hexpand(true);
        title.set_halign(gtk::Align::Start);
        header.append(&title);
        header.append(&self.build_dnd_switch());
        header.append(&self.build_clear_button());
        header.upcast()
    }

    fn build_dnd(self: &Rc<Self>, cfg: Option<&WidgetConfig>) -> Option<gtk::Widget> {
        let text = match cfg {
            Some(WidgetConfig::Dnd { text }) => {
                text.clone().unwrap_or_else(|| "Do Not Disturb".to_string())
            }
            _ => "Do Not Disturb".to_string(),
        };
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.add_css_class("widget-dnd");
        {
            let label = gtk::Label::new(Some(&text));
            label.set_hexpand(true);
            label.set_halign(gtk::Align::Start);
            row.append(&label);
        }
        row.append(&self.build_dnd_switch());
        Some(row.upcast())
    }

    /// Keep every live DND switch in step with `state` (CLI/API toggles and
    /// sibling switches all converge here).
    fn sync_dnd(&self, state: bool) {
        self.dnd_switches
            .borrow_mut()
            .retain(|w| w.upgrade().is_some());
        for w in self.dnd_switches.borrow().iter() {
            if let Some(sw) = w.upgrade()
                && sw.is_active() != state
            {
                sw.set_active(state);
            }
        }
    }

    /// Refresh the history rows' time labels ("Now" -> HH:MM).
    fn refresh_times(&self) {
        let now = glib::DateTime::now_local()
            .map(|t| t.to_unix())
            .unwrap_or(0);
        for (time, label) in self.time_labels.borrow().iter() {
            label.set_text(&time_label_text(*time, now));
        }
    }

    fn build_dnd_switch(self: &Rc<Self>) -> gtk::Widget {
        let shared = self.shared.clone();
        let switches = self.dnd_switches.clone();
        let dnd = gtk::Switch::new();
        dnd.set_active(self.shared.dnd.load(Ordering::Relaxed));
        dnd.set_tooltip_text(Some("Do Not Disturb"));
        dnd.update_property(&[gtk4::accessible::Property::Label("Do Not Disturb")]);
        let weak = glib::WeakRef::new();
        weak.set(Some(&dnd));
        self.dnd_switches.borrow_mut().push(weak);
        dnd.connect_active_notify(move |sw| {
            let state = sw.is_active();
            shared.dnd.store(state, Ordering::Relaxed);
            crate::config::save_dnd(state);
            // Propagate to sibling switches (title header + dnd widget).
            // Equal values don't re-emit, so this converges.
            switches.borrow_mut().retain(|w| w.upgrade().is_some());
            for w in switches.borrow().iter() {
                if let Some(s) = w.upgrade()
                    && s.is_active() != state
                {
                    s.set_active(state);
                }
            }
        });
        dnd.upcast()
    }

    fn build_clear_button(self: &Rc<Self>) -> gtk::Widget {
        let dbus = self.dbus.clone();
        let clear = gtk::Button::with_label("Clear All");
        clear.add_css_class("cc-clear");
        clear.set_tooltip_text(Some("Dismiss every notification"));
        clear.update_property(&[gtk4::accessible::Property::Label("Clear all notifications")]);
        clear.connect_clicked(move |_| {
            let _ = dbus.send(DbusCommand::DismissAll {
                reason: CLOSED_DISMISSED,
            });
        });
        clear.upcast()
    }

    fn build_notifications(self: &Rc<Self>) -> gtk::Widget {
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_vexpand(true);
        // vertical only: swiped rows translate inside a clipped SlideBin,
        // nothing may summon a horizontal scrollbar
        scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        let list_box = gtk::ListBox::new();
        list_box.set_selection_mode(gtk::SelectionMode::None);
        list_box.add_css_class("cc-list");
        let (rows, _count, empty) = self.build_list_rows();
        for w in rows {
            list_box.append(&w);
        }
        scroll.set_child(Some(&list_box));

        let wrap = gtk::Box::new(gtk::Orientation::Vertical, 0);
        if empty {
            // Centered placeholder instead of an empty scroller (swaync
            // centers its "No Notifications" label).
            let placeholder = gtk::Label::new(Some(&self.cfg.borrow().text_empty));
            placeholder.set_vexpand(true);
            placeholder.set_valign(gtk::Align::Center);
            placeholder.set_halign(gtk::Align::Center);
            placeholder.add_css_class("widget-label");
            wrap.append(&placeholder);
        } else {
            wrap.append(&scroll);
        }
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
        row.add_css_class("widget-label");
        if let Some(text) = text {
            let label = gtk::Label::new(Some(text));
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
        cal.upcast()
    }

    fn build_backlight(self: &Rc<Self>) -> Option<gtk::Widget> {
        let (device, max, cur) = backlight_status()?;
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let has_icon = gtk4::gdk::Display::default()
            .map(|d| gtk::IconTheme::for_display(&d).has_icon("display-brightness-symbolic"))
            .unwrap_or(false);
        let icon: gtk::Widget = if has_icon {
            let img = gtk::Image::from_icon_name("display-brightness-symbolic");
            img.set_pixel_size(16);
            img.upcast()
        } else {
            gtk::Label::new(Some("☀")).upcast()
        };
        row.append(&icon);
        let slider = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, max as f64, 1.0);
        slider.set_value(cur as f64);
        slider.set_hexpand(true);
        slider.add_css_class("cc-backlight");
        slider.set_tooltip_text(Some("Screen brightness"));
        slider.update_property(&[gtk4::accessible::Property::Label("Screen brightness")]);
        let dev = device.clone();
        // Coalesce sysfs writes: the slider emits per-pixel; flush at most
        // every 150 ms with the latest value.
        let pending: Rc<RefCell<Option<u32>>> = Rc::new(RefCell::new(None));
        let flush_source: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
        slider.connect_value_changed(move |s| {
            *pending.borrow_mut() = Some(s.value() as u32);
            if flush_source.borrow().is_some() {
                return;
            }
            let pending = pending.clone();
            let src_for_cb = flush_source.clone();
            let dev = dev.clone();
            *flush_source.borrow_mut() = Some(glib::timeout_add_local_once(
                Duration::from_millis(150),
                move || {
                    *src_for_cb.borrow_mut() = None;
                    if let Some(v) = pending.borrow_mut().take() {
                        let path = format!("/sys/class/backlight/{dev}/brightness");
                        let _ = std::fs::write(&path, v.to_string());
                    }
                },
            ));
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
        label.add_css_class("widget-inhibitors");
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
        let mute = gtk::ToggleButton::new();
        crate::icons::button_icon(&mute, "audio-volume-muted-symbolic", "🔇");
        mute.set_tooltip_text(Some("Mute output"));
        mute.update_property(&[gtk4::accessible::Property::Label("Mute output")]);
        let slider = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 100.0, 1.0);
        slider.set_hexpand(true);
        slider.add_css_class("cc-volume");
        slider.set_tooltip_text(Some("Output volume"));
        slider.update_property(&[gtk4::accessible::Property::Label("Output volume")]);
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
            // The glyph must speak the state, not stay fixed.
            crate::icons::button_icon(
                mute,
                if state.muted {
                    "audio-volume-muted-symbolic"
                } else {
                    "audio-volume-high-symbolic"
                },
                if state.muted { "🔇" } else { "🔊" },
            );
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
        // An idle widget must not reserve layout space.
        container.set_visible(!players.is_empty());
        for p in players {
            container.append(&mpris_row(p));
        }
    }

    /// Build the grouped notification rows from the store.
    fn build_list_rows(self: &Rc<Self>) -> (Vec<gtk::Widget>, usize, bool) {
        // Build all row widgets while the store borrow is alive.
        let (rows, count, empty): (Vec<gtk::Widget>, usize, bool) = {
            let cfg = self.cfg.borrow().clone();
            let mut registry: Vec<(i64, gtk::Label)> = Vec::new();
            let store = self.store.borrow();
            let groups = store.groups();
            let mut rows = Vec::new();
            for (_name_id, items) in &groups {
                if items.len() == 1 {
                    let p = items[0];
                    let dbus = self.dbus.clone();
                    rows.push(history_row(p, &dbus, p.applied_id, &cfg, &mut registry));
                } else {
                    // Grouped notifications as an animated stacked deck
                    // (swaync's ExpandableGroup): the newest card with thin
                    // layers peeking below; expanding slides out a header
                    // (app title, collapse, dismiss-all) above the rest.
                    let key = _name_id.clone();
                    let expanded = self.expanded_groups.borrow().contains(&key);

                    let group = gtk::Box::new(gtk::Orientation::Vertical, 5);
                    group.add_css_class("notification-group");
                    // The whole group toggles on click; say so with the
                    // cursor since there is no visible chevron when folded.
                    if let Some(cursor) = gtk4::gdk::Cursor::from_name("pointer", None) {
                        group.set_cursor(Some(&cursor));
                    }

                    // header (expanded only): app title + collapse + clear
                    let header = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                    header.add_css_class("notification-group-header");
                    let title = gtk::Label::new(Some(&items[0].display_name));
                    title.set_hexpand(true);
                    title.set_halign(gtk::Align::Start);
                    title.set_ellipsize(pango::EllipsizeMode::End);
                    header.append(&title);
                    let collapse = gtk::Button::new();
                    crate::icons::button_icon(&collapse, "go-up-symbolic", "▲");
                    collapse.add_css_class("close-button");
                    collapse.set_size_request(28, 28);
                    collapse.set_tooltip_text(Some("Collapse group"));
                    collapse
                        .update_property(&[gtk4::accessible::Property::Label("Collapse group")]);
                    header.append(&collapse);
                    let dismiss_all = gtk::Button::with_label("Clear");
                    dismiss_all.add_css_class("cc-group-clear");
                    dismiss_all.set_size_request(-1, 28);
                    let ids: Vec<u32> = items.iter().map(|p| p.applied_id).collect();
                    let group_tip = format!("Dismiss all {} notifications", ids.len());
                    dismiss_all.set_tooltip_text(Some(&group_tip));
                    dismiss_all.update_property(&[gtk4::accessible::Property::Label(&group_tip)]);
                    header.append(&dismiss_all);

                    // top card is always visible; a ×N count badge marks
                    // the stack while collapsed
                    let top = items[0];
                    let dbus = self.dbus.clone();
                    let top_card = history_row(top, &dbus, top.applied_id, &cfg, &mut registry);
                    let top_overlay = gtk::Overlay::new();
                    top_overlay.set_child(Some(&top_card));
                    let count_badge = gtk::Label::new(Some(&format!("×{}", items.len())));
                    count_badge.add_css_class("notification-group-count");
                    count_badge.set_halign(gtk::Align::End);
                    count_badge.set_valign(gtk::Align::End);
                    count_badge.set_margin_top(6);
                    count_badge.set_margin_end(12);
                    count_badge.set_margin_bottom(8);
                    top_overlay.add_overlay(&count_badge);
                    count_badge.set_visible(!expanded);

                    // remaining cards slide out of a revealer when expanded
                    let rest = gtk::Box::new(gtk::Orientation::Vertical, 5);
                    for p in items.iter().skip(1) {
                        let dbus = self.dbus.clone();
                        rest.append(&history_row(p, &dbus, p.applied_id, &cfg, &mut registry));
                    }
                    let revealer = gtk::Revealer::new();
                    revealer.set_transition_type(gtk::RevealerTransitionType::SlideDown);
                    revealer.set_transition_duration(250);
                    revealer.set_child(Some(&rest));

                    // peeking layers (collapsed only); geometry in code so it
                    // survives any user theme, the class paints the background
                    let strips = gtk::Box::new(gtk::Orientation::Vertical, 5);
                    for i in 0..(items.len() - 1).min(2) {
                        let strip = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                        strip.add_css_class("notification-background");
                        strip.add_css_class("notification-stack-card");
                        strip.set_height_request(9);
                        let inset = if i == 0 { 28 } else { 52 };
                        strip.set_margin_start(inset);
                        strip.set_margin_end(inset);
                        strips.append(&strip);
                    }

                    header.set_visible(expanded);
                    header.set_opacity(if expanded { 1.0 } else { 0.0 });
                    revealer.set_reveal_child(expanded);
                    strips.set_visible(!expanded);

                    group.append(&header);
                    group.append(&top_overlay);
                    group.append(&revealer);
                    group.append(&strips);

                    // Expansion/collapse: the stack layers are the click
                    // target for the collapsed state (no competing gesture
                    // controllers there), the group click covers the rest.
                    // Both run the same animated transition.
                    let apply = {
                        let header_t = header.clone();
                        let revealer_t = revealer.clone();
                        let strips_t = strips.clone();
                        let badge_t = count_badge.clone();
                        move |now: bool| {
                            if now {
                                header_t.set_visible(true);
                                fade_widget(header_t.upcast_ref(), 0.0, 1.0, 180, Box::new(|| {}));
                                revealer_t.set_reveal_child(true);
                                let strips_hide = strips_t.clone();
                                fade_widget(
                                    strips_t.upcast_ref(),
                                    1.0,
                                    0.0,
                                    200,
                                    Box::new(move || strips_hide.set_visible(false)),
                                );
                                let badge_hide = badge_t.clone();
                                fade_widget(
                                    badge_t.upcast_ref(),
                                    1.0,
                                    0.0,
                                    160,
                                    Box::new(move || badge_hide.set_visible(false)),
                                );
                            } else {
                                let header_hide = header_t.clone();
                                fade_widget(
                                    header_t.upcast_ref(),
                                    1.0,
                                    0.0,
                                    160,
                                    Box::new(move || header_hide.set_visible(false)),
                                );
                                revealer_t.set_reveal_child(false);
                                strips_t.set_visible(true);
                                fade_widget(strips_t.upcast_ref(), 0.0, 1.0, 220, Box::new(|| {}));
                                badge_t.set_visible(true);
                                fade_widget(badge_t.upcast_ref(), 0.0, 1.0, 180, Box::new(|| {}));
                            }
                        }
                    };
                    let apply = std::rc::Rc::new(apply);

                    let toggle =
                        |click_key: &str,
                         set_flag: &std::cell::RefCell<std::collections::HashSet<String>>|
                         -> bool {
                            if set_flag.borrow().contains(click_key) {
                                set_flag.borrow_mut().remove(click_key);
                                false
                            } else {
                                set_flag.borrow_mut().insert(click_key.to_string());
                                true
                            }
                        };

                    // stack layers: click to expand while collapsed
                    let key_strips = key.clone();
                    let set_flag_strips = self.expanded_groups.clone();
                    let apply_strips = apply.clone();
                    let strips_click_handler = gtk::GestureClick::new();
                    strips_click_handler.connect_released(move |_, _, _, _| {
                        let now = toggle(&key_strips, &set_flag_strips);
                        apply_strips(now);
                    });
                    strips.add_controller(strips_click_handler);

                    // toggle in place: the revealer slides the cards out,
                    // header/stack layers crossfade (swaync unfold parity)
                    let key_click = key;
                    let set_flag = self.expanded_groups.clone();
                    let apply_click = apply;
                    let click = gtk::GestureClick::new();
                    click.connect_released(move |_, _, _, _| {
                        let now = toggle(&key_click, &set_flag);
                        apply_click(now);
                    });
                    group.add_controller(click);

                    // dismiss every notification of the group
                    let dbus_all = self.dbus.clone();
                    dismiss_all.connect_clicked(move |_| {
                        for id in &ids {
                            let _ = dbus_all.send(DbusCommand::Dismiss {
                                id: *id,
                                reason: CLOSED_DISMISSED,
                            });
                        }
                    });

                    rows.push(group.upcast());
                }
            }
            let count = groups.len();
            let empty = groups.is_empty();
            drop(store);
            *self.time_labels.borrow_mut() = registry;
            (rows, count, empty)
        };
        (rows, count, empty)
    }
}

/// Timestamp for a history row: "Now" within a minute, HH:MM after.
fn time_label_text(time: i64, now: i64) -> String {
    let dt = now.saturating_sub(time);
    if dt < 60 {
        "Now".to_string()
    } else {
        glib::DateTime::from_unix_local(time)
            .and_then(|t| t.format("%H:%M").map(|s| s.to_string()))
            .unwrap_or_default()
    }
}

/// Tick-based widget opacity fade; GTK has no built-in widget-opacity
/// animation and CSS transitions do not apply to widget opacity.
fn fade_widget(widget: &gtk::Widget, from: f64, to: f64, ms: u64, on_done: Box<dyn FnOnce()>) {
    const STEPS: u64 = 12;
    let step_ms = (ms / STEPS).max(10);
    let w = widget.clone();
    let mut i = 0u64;
    let mut on_done = Some(on_done);
    gtk::glib::timeout_add_local(std::time::Duration::from_millis(step_ms), move || {
        i += 1;
        let t = (i as f64 / STEPS as f64).min(1.0);
        w.set_opacity(from + (to - from) * t);
        if i >= STEPS {
            if let Some(done) = on_done.take() {
                done();
            }
            glib::ControlFlow::Break
        } else {
            glib::ControlFlow::Continue
        }
    });
}

/// Grid of exec buttons (buttons-grid / menubar parity).
fn buttons_grid(buttons: &[ButtonDef]) -> gtk::Widget {
    let wrap = gtk::Box::new(gtk::Orientation::Vertical, 0);
    wrap.add_css_class("widget-buttons-grid");
    let flow = gtk::FlowBox::new();
    flow.set_max_children_per_line(4);
    flow.set_min_children_per_line(3);
    flow.set_selection_mode(gtk::SelectionMode::None);
    flow.set_homogeneous(true);
    for b in buttons {
        let btn = gtk::Button::with_label(&b.label);
        let cmd = b.command.clone();
        btn.connect_clicked(move |_| spawn_sh(&cmd));
        let cmd_alt = b.command_alt.clone();
        if let Some(alt) = &cmd_alt {
            // The alternate command is otherwise undiscoverable.
            btn.set_tooltip_text(Some(&format!("Right-click: {alt}")));
        }
        let gesture = gtk::GestureClick::new();
        gesture.set_button(3); // right click
        gesture.connect_released(move |_, _, _, _| {
            if let Some(cmd) = &cmd_alt {
                spawn_sh(cmd);
            }
        });
        btn.add_controller(gesture);
        flow.append(&btn);
    }
    wrap.append(&flow);
    wrap.upcast()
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
    row.add_css_class("widget-mpris-player");
    row.add_css_class("widget-mpris");

    let top = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    if let Some(art) = &p.art_path
        && let Ok(texture) = gtk4::gdk::Texture::from_file(&gtk::gio::File::for_path(art))
    {
        let img = gtk::Image::from_paintable(Some(&texture));
        img.set_pixel_size(48);
        img.add_css_class("widget-mpris-album-art");
        top.append(&img);
    }
    let titles = gtk::Box::new(gtk::Orientation::Vertical, 2);
    let identity = gtk::Label::new(Some(&p.identity));
    identity.add_css_class("widget-mpris-subtitle");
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
    let mk = |icon: &str,
              fallback: &str,
              tooltip: &str,
              method: &'static str,
              enabled: bool,
              bus: &str| {
        let btn = gtk::Button::new();
        crate::icons::button_icon(&btn, icon, fallback);
        btn.set_tooltip_text(Some(tooltip));
        btn.update_property(&[gtk4::accessible::Property::Label(tooltip)]);
        btn.set_sensitive(enabled);
        let bus = bus.to_string();
        btn.connect_clicked(move |_| {
            crate::mpris::player_command(&bus, method);
        });
        btn
    };
    controls.append(&mk(
        "media-skip-backward-symbolic",
        "⏮",
        "Previous track",
        "Previous",
        p.can_prev,
        &p.bus,
    ));
    let (play_icon, play_glyph) = if p.playing {
        ("media-playback-pause-symbolic", "⏸")
    } else {
        ("media-playback-start-symbolic", "▶")
    };
    controls.append(&mk(
        play_icon,
        play_glyph,
        if p.playing { "Pause" } else { "Play" },
        "PlayPause",
        p.can_play_pause,
        &p.bus,
    ));
    controls.append(&mk(
        "media-skip-forward-symbolic",
        "⏭",
        "Next track",
        "Next",
        p.can_next,
        &p.bus,
    ));
    row.append(&controls);

    row.upcast()
}

/// One history row, structurally mirroring the popup card so themes style
/// both the same way: .notification-background > .notification >
/// .notification-default-action > .notification-content >
/// (.image/.text-box/.summary/.body/.time) + .notification-actions.
fn history_row(
    p: &NotifyParams,
    dbus: &mpsc::Sender<DbusCommand>,
    id: u32,
    cfg: &Config,
    registry: &mut Vec<(i64, gtk::Label)>,
) -> gtk::Widget {
    // Two-level DOM (swaync parity): .notification-row wraps the
    // .notification-background surface so theme selectors chain.
    let list_row = gtk::Box::new(gtk::Orientation::Vertical, 0);
    list_row.add_css_class("notification-row");
    let background = gtk::Box::new(gtk::Orientation::Vertical, 0);
    background.add_css_class("notification-background");
    let row = gtk::Box::new(gtk::Orientation::Vertical, 2);
    row.add_css_class("notification");
    row.add_css_class(p.urgency.css_class());
    let content = gtk::Box::new(gtk::Orientation::Vertical, 2);
    content.add_css_class("notification-content");
    // The themed surface slides inside a clipped SlideBin: translation
    // happens via a child transform, so swiping never grows the row's
    // minimum width (which used to stretch the row and summon a
    // horizontal scrollbar) and nothing gets reflowed. The bin wraps the
    // background box itself - that is where themes paint the card.
    let slide = SlideBin::default();
    slide.set_child(Some(background.upcast_ref()));
    slide.set_hexpand(true);
    background.append(&row);
    list_row.append(&slide);

    // The clickable text surface (swaync's notification-default-action).
    let default_action = gtk::Box::new(gtk::Orientation::Vertical, 0);
    default_action.add_css_class("notification-default-action");
    default_action.append(&content);

    let header = gtk::Box::new(gtk::Orientation::Horizontal, 6);

    // App icon: same priority chain as popups (swaync parity).
    let icon = gtk::Image::new();
    icon.add_css_class("image");
    crate::icons::set_notification_image(&icon, p, cfg.image_visibility);
    if icon.storage_type() != gtk::ImageType::Empty {
        icon.set_pixel_size(cfg.notification_icon_size / 2);
        icon.set_valign(gtk::Align::Start);
        header.append(&icon);
    }

    // Theme typography lives under .text-box in swaync themes.
    let text_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
    text_box.add_css_class("text-box");
    let summary = gtk::Label::new(None);
    summary.add_css_class("summary");
    summary.set_xalign(0.0);
    summary.set_wrap(true);
    summary.set_lines(2);
    summary.set_ellipsize(pango::EllipsizeMode::End);
    summary.set_hexpand(true);
    summary.set_markup(&crate::notification_window::markup_or_plain(&p.summary));
    text_box.append(&summary);

    if !p.body.is_empty() {
        let body = gtk::Label::new(None);
        body.add_css_class("body");
        body.set_xalign(0.0);
        body.set_wrap(true);
        body.set_lines(2);
        body.set_ellipsize(pango::EllipsizeMode::End);
        body.set_markup(&crate::notification_window::markup_or_plain(&p.body));
        text_box.append(&body);
    }
    header.append(&text_box);

    // Time label; registered so it ages from "Now" to HH:MM live.
    let now = glib::DateTime::now_local()
        .map(|t| t.to_unix())
        .unwrap_or(0);
    let time_lbl = gtk::Label::new(Some(&time_label_text(p.time, now)));
    time_lbl.add_css_class("time");
    time_lbl.set_valign(gtk::Align::Start);
    registry.push((p.time, time_lbl.clone()));
    header.append(&time_lbl);
    content.append(&header);

    // Close button overlays the card's top-right corner (swaync parity);
    // revealed on hover or keyboard focus.
    let dbus_tx = dbus.clone();
    let close = close_button(move || {
        let _ = dbus_tx.send(DbusCommand::Dismiss {
            id,
            reason: CLOSED_DISMISSED,
        });
    });
    close.set_valign(gtk::Align::Start);
    close.set_halign(gtk::Align::End);
    close.set_margin_top(7);
    close.set_margin_end(7);
    close.set_opacity(0.0);
    close.set_can_target(false);

    // the close button overlays the card's top-right corner, above the
    // time label (swaync parity); hover/focus reveal via the shared helper
    attach_close_reveal(&background, close.upcast_ref());
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&default_action));
    overlay.add_overlay(&close);
    row.append(&overlay);

    // Default action: clicking the text surface activates it (swaync CC
    // parity). xdg-activation is not wired for history clicks.
    if p.default_action.is_some() {
        let click = gtk::GestureClick::new();
        let dbus_click = dbus.clone();
        let param_click = p.clone();
        click.connect_released(move |_, _, _, _| {
            invoke_action(&dbus_click, None, &param_click, "default".to_string());
        });
        default_action.add_controller(click);
    }

    // Action buttons container: ALWAYS the last child of .notification
    // (swaync DOM). Themes target `> *:last-child > *` for action buttons;
    // when a notification has no actions the empty container keeps those
    // rules from inflating the content and the close button (the "pill").
    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    actions.add_css_class("notification-actions");
    actions.set_homogeneous(true);
    for action in &p.actions {
        let btn = gtk::Button::with_label(&action.text);
        btn.add_css_class("notification-action");
        let key = action.identifier.clone();
        let dbus_act = dbus.clone();
        let param_act = p.clone();
        btn.connect_clicked(move |_| {
            invoke_action(&dbus_act, None, &param_act, key.clone());
        });
        actions.append(&btn);
    }
    row.append(&actions);

    // swipe-to-dismiss with the card following the pointer; the SlideBin
    // translates the card without reflowing it or growing the row
    {
        let slide_drag = slide.clone();
        let bg_drag = background.clone();
        let drag = gtk::GestureDrag::new();
        drag.connect_drag_update(move |_, dx, _| {
            slide_drag.set_offset(dx);
            bg_drag.set_opacity((1.0 - dx.abs() / 700.0).max(0.35));
        });
        let slide_end = slide.clone();
        let bg_end = background.clone();
        let dbus_end = dbus.clone();
        drag.connect_drag_end(move |_, dx, _| {
            slide_end.set_offset(0.0);
            bg_end.set_opacity(1.0);
            if dx.abs() > 100.0 {
                let _ = dbus_end.send(DbusCommand::Dismiss {
                    id,
                    reason: CLOSED_DISMISSED,
                });
            }
        });
        background.add_controller(drag);
    }

    list_row.upcast()
}

/// Re-export for the scripting module's notify hook (unused yet by it,
/// kept to avoid an import cycle).
#[allow(unused_imports)]
use scripts as _scripts_mod;
