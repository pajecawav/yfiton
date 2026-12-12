//! Notification history and the Wayland drawer containing it.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::{Arc, atomic::Ordering};
use std::time::Duration;

use gtk::{glib, pango, prelude::*};
use gtk4 as gtk;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::config::{ButtonDef, Config, WidgetConfig};
use crate::dbus_server::{CLOSED_DISMISSED, DbusCommand, SharedState, UiEvent};
use crate::mpris::PlayerInfo;
use crate::notification_window::{
    CardActions, HistoryMeta, NotiArea, build_card, icon_button, layer, output_geometry,
};
use crate::params::NotifyParams;
use crate::slide_bin::SlideBin;
use crate::volume::{PulseHandle, VolumeState};

#[derive(Default)]
struct Store {
    // Newest first. Pointer identity distinguishes replacements with the same ID.
    entries: Vec<Arc<NotifyParams>>,
}

impl Store {
    fn remove(&mut self, id: u32) -> bool {
        let Some(index) = self.entries.iter().position(|p| p.applied_id == id) else {
            return false;
        };
        self.entries.remove(index);
        true
    }

    fn groups(&self) -> Vec<Vec<Arc<NotifyParams>>> {
        let mut positions = HashMap::new();
        let mut groups: Vec<Vec<_>> = Vec::new();
        for param in &self.entries {
            let index = *positions.entry(&param.name_id).or_insert_with(|| {
                groups.push(Vec::new());
                groups.len() - 1
            });
            groups[index].push(param.clone());
        }
        groups
    }
}

struct Group {
    root: gtk::Box,
    cards: Vec<HistoryCard>,
}

struct HistoryCard {
    param: Arc<NotifyParams>,
    widget: SlideBin,
    time: gtk::Label,
    mute: gtk::Button,
}

struct History {
    stack: gtk::Stack,
    list: gtk::Box,
    rows: HashMap<String, Group>,
}

impl History {
    fn new(empty_text: &str) -> Self {
        let list = gtk::Box::new(gtk::Orientation::Vertical, 9);
        list.add_css_class("cc-list");
        list.set_valign(gtk::Align::Start);
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroll.set_child(Some(&list));

        let empty = gtk::Box::new(gtk::Orientation::Vertical, 8);
        empty.set_valign(gtk::Align::Center);
        empty.add_css_class("cc-empty");
        let icon = gtk::Image::from_icon_name("preferences-system-notifications-symbolic");
        icon.set_pixel_size(36);
        empty.append(&icon);
        let title = gtk::Label::new(Some(empty_text));
        title.add_css_class("cc-empty-title");
        title.set_wrap(true);
        empty.append(&title);
        let help = gtk::Label::new(Some("New notifications will appear here."));
        help.set_wrap(true);
        empty.append(&help);

        let stack = gtk::Stack::new();
        stack.set_vexpand(true);
        stack.set_transition_type(gtk::StackTransitionType::Crossfade);
        stack.set_transition_duration(130);
        stack.add_named(&empty, Some("empty"));
        stack.add_named(&scroll, Some("list"));
        Self {
            stack,
            list,
            rows: HashMap::new(),
        }
    }
}

pub struct ControlCenter {
    win: gtk::Window,
    backdrop: gtk::Window,
    slide: SlideBin,
    root: gtk::Box,
    store: RefCell<Store>,
    actions: CardActions,
    popups: Rc<NotiArea>,
    shared: Arc<SharedState>,
    cfg: RefCell<Config>,
    history: RefCell<Option<History>>,
    expanded: RefCell<HashSet<String>>,
    count: RefCell<Option<gtk::Label>>,
    clear_buttons: RefCell<Vec<gtk::Button>>,
    dnd_switches: RefCell<Vec<gtk::Switch>>,
    mpris_box: RefCell<Option<gtk::Box>>,
    players: RefCell<Vec<PlayerInfo>>,
    pulse: Option<PulseHandle>,
    volume: RefCell<Option<VolumeWidget>>,
    volume_state: RefCell<Option<VolumeState>>,
    syncing_volume: Cell<bool>,
}

impl ControlCenter {
    pub fn new(
        cfg: &Config,
        app: &gtk::Application,
        actions: CardActions,
        popups: Rc<NotiArea>,
        shared: Arc<SharedState>,
        pulse: Option<PulseHandle>,
    ) -> Rc<Self> {
        let win = gtk::Window::new();
        win.add_css_class("control-center-window");
        win.set_application(Some(app));
        win.init_layer_shell();
        for edge in [Edge::Top, Edge::Bottom, Edge::Right] {
            win.set_anchor(edge, true);
            win.set_margin(edge, 8);
        }
        if let Some(activation) = &actions.activation {
            activation.track_events(&win);
        }

        let backdrop = gtk::Window::new();
        backdrop.set_application(Some(app));
        backdrop.add_css_class("control-center-backdrop");
        backdrop.init_layer_shell();
        for edge in [Edge::Top, Edge::Bottom, Edge::Right, Edge::Left] {
            backdrop.set_anchor(edge, true);
        }
        backdrop.set_keyboard_mode(KeyboardMode::None);
        backdrop.set_exclusive_zone(-1);

        let root = gtk::Box::new(gtk::Orientation::Vertical, 10);
        root.add_css_class("control-center");
        let slide = SlideBin::default();
        slide.set_child(&root);
        win.set_child(Some(&slide));

        let center = Rc::new(Self {
            win,
            backdrop,
            slide,
            root,
            actions,
            popups,
            shared,
            pulse,
            store: RefCell::default(),
            cfg: RefCell::new(cfg.clone()),
            history: RefCell::default(),
            expanded: RefCell::default(),
            count: RefCell::default(),
            clear_buttons: RefCell::default(),
            dnd_switches: RefCell::default(),
            mpris_box: RefCell::default(),
            players: RefCell::default(),
            volume: RefCell::default(),
            volume_state: RefCell::default(),
            syncing_volume: Cell::new(false),
        });

        let click = gtk::GestureClick::new();
        click.connect_released({
            let center = Rc::downgrade(&center);
            move |_, _, _, _| {
                if let Some(center) = center.upgrade() {
                    center.set_visibility(false);
                }
            }
        });
        center.backdrop.add_controller(click);

        let key = gtk::EventControllerKey::new();
        key.set_propagation_phase(gtk::PropagationPhase::Capture);
        key.connect_key_pressed({
            let center = Rc::downgrade(&center);
            move |_, key, _, _| {
                if key == gtk::gdk::Key::Escape
                    && let Some(center) = center.upgrade()
                {
                    center.set_visibility(false);
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            }
        });
        center.win.add_controller(key);
        glib::timeout_add_local(Duration::from_secs(15), {
            let center = Rc::downgrade(&center);
            move || {
                let Some(center) = center.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                if center.is_open() {
                    center.refresh_times();
                }
                glib::ControlFlow::Continue
            }
        });

        center.reload_config(cfg);
        if std::env::var_os("YFITON_SHOW_CC").is_some_and(|v| v == "1") {
            center.set_visibility(true);
        }
        center
    }

    pub fn is_open(&self) -> bool {
        self.shared.control_center_visible.load(Ordering::Relaxed)
    }

    fn resize(&self) {
        let width = self.cfg.borrow().control_center_width.max(240);
        let width =
            output_geometry(&self.win).map_or(width, |g| width.min((g.width() - 16).max(1)));
        // Keep the shell surface full width while the child moves inside it.
        self.win.set_size_request(width, 1);
        self.win.set_default_size(width, 1);
        self.slide.set_width_request(width);
    }

    pub fn set_visibility(self: &Rc<Self>, open: bool) {
        if self
            .shared
            .control_center_visible
            .swap(open, Ordering::Relaxed)
            == open
        {
            return;
        }
        self.root.set_sensitive(open);
        if open {
            self.popups.hide_for_drawer();
            self.resize();
            self.sync_history();
            self.refresh_times();
            self.win.set_keyboard_mode(KeyboardMode::Exclusive);
            self.backdrop.set_visible(true);
            if !self.win.is_visible() {
                self.slide.set_offset(f64::from(self.win.width_request()));
            }
            self.win.present();
            self.slide.animate_to(0.0, 235, || {});
        } else {
            // Release keyboard focus immediately so a window activated by a
            // history click can receive it while the drawer slides away.
            self.win.set_keyboard_mode(KeyboardMode::None);
            self.backdrop.set_visible(false);
            self.slide
                .animate_to(f64::from(self.win.width_request()), 165, {
                    let win = self.win.downgrade();
                    move || {
                        if let Some(win) = win.upgrade() {
                            win.set_visible(false);
                        }
                    }
                });
        }
    }

    pub fn handle_event(self: &Rc<Self>, event: &UiEvent) {
        let dirty = match event {
            UiEvent::Notify {
                param,
                cc_add,
                replace,
                ..
            } => {
                let mut store = self.store.borrow_mut();
                let removed = replace.is_some_and(|id| store.remove(id));
                if *cc_add {
                    store.entries.insert(0, param.clone());
                }
                removed || *cc_add
            }
            UiEvent::Close { id } => self.store.borrow_mut().remove(*id),
            UiEvent::CloseAll => {
                self.store.borrow_mut().entries.clear();
                true
            }
            UiEvent::CcVisibility { visible } => {
                self.set_visibility(*visible);
                false
            }
            UiEvent::ToggleCc => {
                self.set_visibility(!self.is_open());
                false
            }
            UiEvent::DndChanged => {
                self.sync_dnd(self.shared.dnd.load(Ordering::Relaxed));
                false
            }
            UiEvent::CloseLatest => {
                if let Some(param) = self.store.borrow().entries.first() {
                    let _ = self.actions.dbus.send(DbusCommand::Dismiss {
                        id: param.applied_id,
                        reason: CLOSED_DISMISSED,
                    });
                }
                false
            }
            _ => false,
        };
        if dirty && self.is_open() {
            self.sync_history();
        }
    }

    pub fn reload_config(self: &Rc<Self>, cfg: &Config) {
        *self.cfg.borrow_mut() = cfg.clone();
        let layer = layer(&cfg.control_center_layer, Layer::Top);
        self.win.set_layer(layer);
        self.backdrop.set_layer(layer);
        self.resize();

        *self.history.borrow_mut() = None;
        *self.count.borrow_mut() = None;
        *self.volume.borrow_mut() = None;
        *self.mpris_box.borrow_mut() = None;
        self.clear_buttons.borrow_mut().clear();
        self.dnd_switches.borrow_mut().clear();
        while let Some(child) = self.root.first_child() {
            self.root.remove(&child);
        }

        for name in &cfg.widgets {
            let config = cfg.widget_config.get(name);
            let widget = match name.as_str() {
                "title" => self.build_title(config),
                "dnd" => self.build_dnd(config),
                "notifications" => {
                    let history = History::new(&cfg.text_empty);
                    let widget = history.stack.clone().upcast();
                    *self.history.borrow_mut() = Some(history);
                    widget
                }
                "label" => self.build_label(config),
                "buttons-grid" | "menubar" => match config {
                    Some(
                        WidgetConfig::ButtonsGrid { buttons } | WidgetConfig::Menubar { buttons },
                    ) => buttons_grid(buttons).upcast(),
                    _ => continue,
                },
                "calendar" => {
                    let calendar = gtk::Calendar::new();
                    calendar.add_css_class("widget-calendar");
                    calendar.upcast()
                }
                "backlight" => {
                    let Some(widget) = backlight_widget() else {
                        continue;
                    };
                    widget.upcast()
                }
                "inhibitors" => {
                    let text = match config {
                        Some(WidgetConfig::Inhibitors { text }) => {
                            text.as_deref().unwrap_or("Inhibitors")
                        }
                        _ => "Inhibitors",
                    };
                    let label = gtk::Label::new(Some(text));
                    label.set_xalign(0.0);
                    label.add_css_class("widget-inhibitors");
                    label.upcast()
                }
                "volume" => self.build_volume(),
                "mpris" => {
                    let players = gtk::Box::new(gtk::Orientation::Vertical, 7);
                    *self.mpris_box.borrow_mut() = Some(players.clone());
                    self.render_players();
                    players.upcast()
                }
                unknown => {
                    eprintln!("yfiton: unknown widget '{unknown}' skipped");
                    continue;
                }
            };
            self.root.append(&widget);
        }
        self.sync_history();
    }

    fn build_title(self: &Rc<Self>, config: Option<&WidgetConfig>) -> gtk::Widget {
        let text = match config {
            Some(WidgetConfig::Title { format }) => format,
            _ => "Notifications",
        };
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        header.add_css_class("widget-title");
        let title = gtk::Label::new(Some(text));
        title.add_css_class("cc-title");
        title.set_ellipsize(pango::EllipsizeMode::End);
        title.set_xalign(0.0);
        let identity = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        identity.set_hexpand(true);
        identity.append(&title);
        let count = gtk::Label::new(None);
        count.add_css_class("cc-count");
        count.set_valign(gtk::Align::Center);
        identity.append(&count);
        header.append(&identity);
        *self.count.borrow_mut() = Some(count);
        header.append(&self.clear_button(self.win.width_request() < 315));
        let close = icon_button("window-close-symbolic", "Close notification center");
        close.connect_clicked({
            let center = Rc::downgrade(self);
            move |_| {
                if let Some(center) = center.upgrade() {
                    center.set_visibility(false);
                }
            }
        });
        header.append(&close);
        header.upcast()
    }

    fn clear_button(&self, compact: bool) -> gtk::Button {
        let clear = if compact {
            icon_button("user-trash-symbolic", "Clear all notifications")
        } else {
            gtk::Button::with_label("Clear all")
        };
        clear.add_css_class("cc-clear");
        clear.set_tooltip_text(Some("Dismiss all notifications"));
        clear.connect_clicked({
            let dbus = self.actions.dbus.clone();
            move |_| {
                let _ = dbus.send(DbusCommand::DismissAll {
                    reason: CLOSED_DISMISSED,
                });
            }
        });
        self.clear_buttons.borrow_mut().push(clear.clone());
        clear
    }

    fn build_dnd(self: &Rc<Self>, config: Option<&WidgetConfig>) -> gtk::Widget {
        let text = match config {
            Some(WidgetConfig::Dnd { text: Some(text) }) => text,
            _ => "Do not disturb",
        };
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 9);
        row.add_css_class("widget-dnd");
        let icon = gtk::Image::from_icon_name("notifications-disabled-symbolic");
        icon.set_pixel_size(16);
        row.append(&icon);
        let label = gtk::Label::new(Some(text));
        label.set_hexpand(true);
        label.set_xalign(0.0);
        label.set_ellipsize(pango::EllipsizeMode::End);
        row.append(&label);
        let switch = gtk::Switch::new();
        switch.set_valign(gtk::Align::Center);
        switch.set_active(self.shared.dnd.load(Ordering::Relaxed));
        switch.update_property(&[gtk::accessible::Property::Label(text)]);
        switch.connect_active_notify({
            let center = Rc::downgrade(self);
            move |switch| {
                if let Some(center) = center.upgrade() {
                    let state = switch.is_active();
                    if center.shared.dnd.swap(state, Ordering::Relaxed) != state {
                        crate::config::save_dnd(state);
                        center.sync_dnd(state);
                    }
                }
            }
        });
        row.append(&switch);
        self.dnd_switches.borrow_mut().push(switch);
        row.upcast()
    }

    fn sync_dnd(&self, active: bool) {
        for switch in self.dnd_switches.borrow().iter() {
            switch.set_active(active);
        }
    }

    fn build_label(&self, config: Option<&WidgetConfig>) -> gtk::Widget {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.add_css_class("widget-label");
        if let Some(WidgetConfig::Label {
            text,
            clear_all_button,
        }) = config
        {
            if let Some(text) = text {
                let label = gtk::Label::new(Some(text));
                label.set_wrap(true);
                label.set_xalign(0.0);
                label.set_hexpand(true);
                row.append(&label);
            }
            if clear_all_button.unwrap_or(false) {
                row.append(&self.clear_button(false));
            }
        }
        row.upcast()
    }

    fn sync_history(self: &Rc<Self>) {
        let store = self.store.borrow();
        let count = store.entries.len();
        if let Some(label) = self.count.borrow().as_ref() {
            label.set_text(&count.to_string());
        }
        for clear in self.clear_buttons.borrow().iter() {
            clear.set_sensitive(count != 0);
        }
        let mut history_ref = self.history.borrow_mut();
        let Some(history) = history_ref.as_mut() else {
            return;
        };
        let groups = store.groups();
        let keys: HashSet<_> = groups.iter().map(|g| g[0].name_id.as_str()).collect();
        self.expanded
            .borrow_mut()
            .retain(|key| keys.contains(key.as_str()));
        history.rows.retain(|key, group| {
            let keep = keys.contains(key.as_str());
            if !keep {
                history.list.remove(&group.root);
            }
            keep
        });
        let mut previous = None;
        for items in groups {
            let key = items[0].name_id.clone();
            let existing = history.rows.get(&key);
            let unchanged = existing.is_some_and(|row| {
                row.cards.len() == items.len()
                    && row
                        .cards
                        .iter()
                        .zip(&items)
                        .all(|(card, item)| Arc::ptr_eq(&card.param, item))
            });
            if !unchanged {
                let old = history.rows.remove(&key);
                let focus = old.as_ref().and_then(|row| {
                    gtk::prelude::GtkWindowExt::focus(&self.win)
                        .filter(|focus| focus.is_ancestor(&row.root))
                });
                if let Some(old) = &old {
                    history.list.remove(&old.root);
                }
                let row = self.build_group(
                    items,
                    old.map_or_else(Vec::new, |group| group.cards),
                    focus.as_ref(),
                );
                history.list.append(&row.root);
                if let Some(focus) = focus.filter(|focus| focus.is_ancestor(&row.root)) {
                    focus.grab_focus();
                }
                history.rows.insert(key.clone(), row);
            }
            // Keep unrelated live widgets parented so scroll, keyboard
            // focus and in-progress replies survive incoming notifications.
            let current = history.rows[&key].root.clone();
            if current.prev_sibling().as_ref() != previous.as_ref().map(gtk::Box::upcast_ref) {
                history
                    .list
                    .reorder_child_after(&current, previous.as_ref());
            }
            previous = Some(current);
        }
        history
            .stack
            .set_visible_child_name(if count == 0 { "empty" } else { "list" });
    }

    fn build_group(
        self: &Rc<Self>,
        items: Vec<Arc<NotifyParams>>,
        mut previous: Vec<HistoryCard>,
        focus: Option<&gtk::Widget>,
    ) -> Group {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let actions = CardActions {
            before_invoke: Some(Rc::new({
                let center = Rc::downgrade(self);
                move || {
                    if let Some(center) = center.upgrade() {
                        center.set_visibility(false);
                    }
                }
            })),
            ..self.actions.clone()
        };
        let cfg = self.cfg.borrow();
        let cards: Vec<_> = items
            .iter()
            .map(|param| {
                if let Some(index) = previous
                    .iter()
                    .position(|card| Arc::ptr_eq(&card.param, param))
                {
                    let card = previous.swap_remove(index);
                    if let Some(parent) = card.widget.parent().and_downcast::<gtk::Box>() {
                        parent.remove(&card.widget);
                    }
                    card
                } else {
                    let time = gtk::Label::new(Some(&time_text(param.time, now())));
                    let mute = self.build_app_mute(param);
                    let widget = build_card(
                        param,
                        &cfg,
                        &actions,
                        Some(HistoryMeta {
                            time: &time,
                            mute: &mute,
                        }),
                    );
                    HistoryCard {
                        param: param.clone(),
                        widget,
                        time,
                        mute,
                    }
                }
            })
            .collect();

        let top = &items[0];
        if items.len() == 1 {
            root.append(&cards[0].widget);
            return Group { root, cards };
        }

        root.add_css_class("notification-group");
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 5);
        header.add_css_class("notification-group-header");
        let toggle = gtk::ToggleButton::new();
        toggle.add_css_class("group-toggle");
        toggle.set_hexpand(true);
        let toggle_content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let arrow = gtk::Image::new();
        toggle_content.append(&arrow);
        let name = gtk::Label::new(Some(&top.display_name));
        name.set_ellipsize(pango::EllipsizeMode::End);
        name.set_xalign(0.0);
        toggle_content.append(&name);
        let count = gtk::Label::new(Some(&items.len().to_string()));
        count.add_css_class("cc-count");
        count.set_valign(gtk::Align::Center);
        toggle_content.append(&count);
        toggle.set_child(Some(&toggle_content));
        toggle.update_property(&[gtk::accessible::Property::Label(&format!(
            "{}: {} notifications",
            top.display_name,
            items.len()
        ))]);
        header.append(&toggle);

        let clear = gtk::Button::with_label("Clear group");
        clear.add_css_class("group-clear");
        let ids: Vec<_> = items.iter().map(|param| param.applied_id).collect();
        clear.connect_clicked({
            let dbus = self.actions.dbus.clone();
            move |_| {
                for id in &ids {
                    let _ = dbus.send(DbusCommand::Dismiss {
                        id: *id,
                        reason: CLOSED_DISMISSED,
                    });
                }
            }
        });
        header.append(&clear);
        root.append(&header);
        root.append(&cards[0].widget);

        let key = top.name_id.clone();
        if focus.is_some_and(|focus| {
            cards[1..]
                .iter()
                .any(|card| focus.is_ancestor(&card.widget))
        }) {
            self.expanded.borrow_mut().insert(key.clone());
        }
        let expanded = self.expanded.borrow().contains(&key);
        let edge = gtk::Box::new(gtk::Orientation::Vertical, 0);
        edge.add_css_class("notification-stack-edge");
        let stack = vertical_revealer(&edge, !expanded);
        root.append(&stack);

        let rest = gtk::Box::new(gtk::Orientation::Vertical, 6);
        rest.add_css_class("notification-group-rest");
        rest.set_sensitive(expanded);
        for card in &cards[1..] {
            rest.append(&card.widget);
        }
        let rows = vertical_revealer(&rest, expanded);
        root.append(&rows);
        toggle.set_active(expanded);
        arrow.set_icon_name(Some(if expanded {
            "pan-down-symbolic"
        } else {
            "pan-end-symbolic"
        }));
        toggle.connect_toggled({
            let center = Rc::downgrade(self);
            move |button| {
                let open = button.is_active();
                if let Some(center) = center.upgrade() {
                    if open {
                        center.expanded.borrow_mut().insert(key.clone());
                    } else {
                        center.expanded.borrow_mut().remove(&key);
                    }
                }
                arrow.set_icon_name(Some(if open {
                    "pan-down-symbolic"
                } else {
                    "pan-end-symbolic"
                }));
                rest.set_sensitive(open);
                rows.set_reveal_child(open);
                stack.set_reveal_child(!open);
            }
        });
        Group { root, cards }
    }

    fn refresh_times(&self) {
        if let Some(history) = self.history.borrow().as_ref() {
            let now = now();
            for group in history.rows.values() {
                for card in &group.cards {
                    card.time.set_text(&time_text(card.param.time, now));
                    self.render_app_mute(&card.mute, &card.param, now);
                }
            }
        }
    }

    fn build_app_mute(self: &Rc<Self>, param: &Arc<NotifyParams>) -> gtk::Button {
        let button = gtk::Button::from_icon_name("preferences-system-notifications-symbolic");
        button.add_css_class("icon-button");
        button.add_css_class("app-mute");
        button.set_sensitive(!param.name_id.is_empty());
        self.render_app_mute(&button, param, now());
        button.connect_clicked({
            let center = Rc::downgrade(self);
            let param = param.clone();
            move |_| {
                if let Some(center) = center.upgrade() {
                    center.shared.toggle_app_mute(&param.name_id, now());
                    center.refresh_times();
                }
            }
        });
        button
    }

    fn render_app_mute(&self, button: &gtk::Button, param: &NotifyParams, now: i64) {
        let muted = self.shared.app_muted_until(&param.name_id, now).is_some();
        let (icon, label) = if muted {
            button.add_css_class("muted");
            (
                "notifications-disabled-symbolic",
                format!("Unmute pop-ups from {}", param.display_name),
            )
        } else {
            button.remove_css_class("muted");
            (
                "preferences-system-notifications-symbolic",
                format!("Mute pop-ups from {} for 1 hour", param.display_name),
            )
        };
        button.set_icon_name(icon);
        button.set_tooltip_text(Some(&label));
        button.update_property(&[gtk::accessible::Property::Label(&label)]);
    }

    fn build_volume(self: &Rc<Self>) -> gtk::Widget {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        root.add_css_class("widget-volume");
        let mute = gtk::ToggleButton::new();
        mute.add_css_class("icon-button");
        mute.set_icon_name("audio-volume-high-symbolic");
        mute.set_tooltip_text(Some("Mute output"));
        mute.update_property(&[gtk::accessible::Property::Label("Mute output")]);
        let slider = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 100.0, 1.0);
        slider.set_hexpand(true);
        slider.update_property(&[gtk::accessible::Property::Label("Output volume")]);
        let label = gtk::Label::new(Some("Unavailable"));
        label.add_css_class("volume-value");
        slider.set_sensitive(false);
        mute.set_sensitive(false);
        slider.connect_value_changed({
            let center = Rc::downgrade(self);
            move |slider| {
                if let Some(center) = center.upgrade()
                    && !center.syncing_volume.get()
                    && let (Some(pulse), Some(state)) =
                        (&center.pulse, center.volume_state.borrow().as_ref())
                {
                    pulse.set_percent(&state.sink_name, slider.value() as u32);
                }
            }
        });
        mute.connect_toggled({
            let center = Rc::downgrade(self);
            move |button| {
                if let Some(center) = center.upgrade()
                    && !center.syncing_volume.get()
                    && let (Some(pulse), Some(state)) =
                        (&center.pulse, center.volume_state.borrow().as_ref())
                {
                    pulse.set_muted(&state.sink_name, button.is_active());
                }
            }
        });
        root.append(&mute);
        root.append(&slider);
        root.append(&label);
        let volume = VolumeWidget {
            mute,
            slider,
            label,
        };
        if let Some(state) = self.volume_state.borrow().as_ref() {
            volume.render(state);
        }
        *self.volume.borrow_mut() = Some(volume);
        root.upcast()
    }

    pub fn handle_volume(&self, state: VolumeState) {
        if let Some(widget) = self.volume.borrow().as_ref() {
            self.syncing_volume.set(true);
            widget.render(&state);
            self.syncing_volume.set(false);
        }
        *self.volume_state.borrow_mut() = Some(state);
    }

    pub fn handle_mpris(&self, players: Vec<PlayerInfo>) {
        *self.players.borrow_mut() = players;
        self.render_players();
    }

    fn render_players(&self) {
        let widget = self.mpris_box.borrow();
        let Some(container) = widget.as_ref() else {
            return;
        };
        while let Some(child) = container.first_child() {
            container.remove(&child);
        }
        let players = self.players.borrow();
        container.set_visible(!players.is_empty());
        for player in players.iter() {
            container.append(&mpris_row(player));
        }
    }
}

fn vertical_revealer(child: &impl IsA<gtk::Widget>, open: bool) -> gtk::Revealer {
    let revealer = gtk::Revealer::new();
    revealer.set_transition_type(gtk::RevealerTransitionType::SlideDown);
    revealer.set_transition_duration(220);
    revealer.set_child(Some(child));
    revealer.set_reveal_child(open);
    revealer
}

fn now() -> i64 {
    glib::DateTime::now_local()
        .map(|t| t.to_unix())
        .unwrap_or_default()
}

fn time_text(timestamp: i64, now: i64) -> String {
    if now.saturating_sub(timestamp) < 60 {
        return "Now".to_string();
    }
    glib::DateTime::from_unix_local(timestamp)
        .and_then(|time| {
            let today = glib::DateTime::from_unix_local(now)?;
            let format = if time.year() == today.year() && time.day_of_year() == today.day_of_year()
            {
                "%H:%M"
            } else {
                "%b %e"
            };
            time.format(format)
        })
        .map(|s| s.to_string())
        .unwrap_or_default()
}

fn buttons_grid(buttons: &[ButtonDef]) -> gtk::FlowBox {
    let flow = gtk::FlowBox::new();
    flow.add_css_class("widget-buttons-grid");
    flow.set_max_children_per_line(4);
    flow.set_selection_mode(gtk::SelectionMode::None);
    flow.set_homogeneous(true);
    for spec in buttons {
        let button = gtk::Button::with_label(&spec.label);
        button.set_can_shrink(true);
        button.connect_clicked({
            let command = spec.command.clone();
            move |_| spawn_sh(&command)
        });
        if let Some(command) = &spec.command_alt {
            button.set_tooltip_text(Some(&format!("Right-click: {command}")));
            let right_click = gtk::GestureClick::new();
            right_click.set_button(3);
            let command = command.clone();
            right_click.connect_released(move |_, _, _, _| spawn_sh(&command));
            button.add_controller(right_click);
        }
        flow.append(&button);
    }
    flow
}

fn spawn_sh(command: &str) {
    let command = command.to_string();
    std::thread::spawn(move || {
        let _ = std::process::Command::new("sh")
            .arg("-c")
            .arg(command)
            .status();
    });
}

fn backlight_widget() -> Option<gtk::Box> {
    let device = std::fs::read_dir("/sys/class/backlight")
        .ok()?
        .flatten()
        .next()?
        .path();
    let max: u32 = std::fs::read_to_string(device.join("max_brightness"))
        .ok()?
        .trim()
        .parse()
        .ok()?;
    let current: u32 = std::fs::read_to_string(device.join("brightness"))
        .ok()?
        .trim()
        .parse()
        .ok()?;
    if max == 0 {
        return None;
    }
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.add_css_class("widget-backlight");
    row.append(&gtk::Image::from_icon_name("display-brightness-symbolic"));
    let slider = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, f64::from(max), 1.0);
    slider.set_value(f64::from(current));
    slider.set_hexpand(true);
    slider.set_tooltip_text(Some("Screen brightness"));
    slider.update_property(&[gtk::accessible::Property::Label("Screen brightness")]);
    let pending = Rc::new(RefCell::new(None::<glib::SourceId>));
    slider.connect_value_changed(move |slider| {
        if let Some(old) = pending.borrow_mut().take() {
            old.remove();
        }
        let value = slider.value() as u32;
        let path = device.join("brightness");
        let pending_copy = pending.clone();
        *pending.borrow_mut() = Some(glib::timeout_add_local_once(
            Duration::from_millis(115),
            move || {
                pending_copy.borrow_mut().take();
                let _ = std::fs::write(path, value.to_string());
            },
        ));
    });
    row.append(&slider);
    Some(row)
}

struct VolumeWidget {
    mute: gtk::ToggleButton,
    slider: gtk::Scale,
    label: gtk::Label,
}

impl VolumeWidget {
    fn render(&self, state: &VolumeState) {
        self.slider.set_sensitive(true);
        self.slider.set_value(f64::from(state.percent));
        self.slider.set_tooltip_text(Some(&state.description));
        self.mute.set_sensitive(true);
        self.mute.set_active(state.muted);
        self.mute.set_icon_name(if state.muted {
            "audio-volume-muted-symbolic"
        } else {
            "audio-volume-high-symbolic"
        });
        self.label.set_text(&format!("{}%", state.percent));
    }
}

fn mpris_row(player: &PlayerInfo) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.add_css_class("widget-mpris-player");
    if let Some(art) = &player.art_path
        && let Ok(texture) = gtk::gdk::Texture::from_file(&gtk::gio::File::for_path(art))
    {
        let image = gtk::Image::from_paintable(Some(&texture));
        image.set_pixel_size(40);
        image.add_css_class("widget-mpris-album-art");
        row.append(&image);
    }
    let titles = gtk::Box::new(gtk::Orientation::Vertical, 2);
    titles.set_valign(gtk::Align::Center);
    titles.set_hexpand(true);
    for (text, class) in [
        (
            if player.title.is_empty() {
                &player.identity
            } else {
                &player.title
            },
            "media-title",
        ),
        (
            if player.artist.is_empty() {
                &player.identity
            } else {
                &player.artist
            },
            "media-subtitle",
        ),
    ] {
        let label = gtk::Label::new(Some(text));
        label.set_ellipsize(pango::EllipsizeMode::End);
        label.set_xalign(0.0);
        label.add_css_class(class);
        titles.append(&label);
    }
    row.append(&titles);
    let (icon, label, method) = if player.playing {
        ("media-playback-pause-symbolic", "Pause", "Pause")
    } else {
        ("media-playback-start-symbolic", "Play", "Play")
    };
    for (icon, label, method, enabled) in [
        (
            "media-skip-backward-symbolic",
            "Previous track",
            "Previous",
            player.can_prev,
        ),
        (icon, label, method, player.can_play_pause),
        (
            "media-skip-forward-symbolic",
            "Next track",
            "Next",
            player.can_next,
        ),
    ] {
        let button = icon_button(icon, label);
        button.set_valign(gtk::Align::Center);
        button.set_sensitive(enabled);
        let bus = player.bus.clone();
        button.connect_clicked(move |_| crate::mpris::player_command(&bus, method));
        row.append(&button);
    }
    row
}
