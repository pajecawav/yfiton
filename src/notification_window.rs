//! Floating notification lifecycle and the card shared with history.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use gtk::{glib, pango, prelude::*};
use gtk4 as gtk;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::config::{self, Config};
use crate::dbus_server::{CLOSED_DISMISSED, CLOSED_EXPIRED, DbusCommand, UiEvent};
use crate::icons;
use crate::params::{NotifyParams, Urgency};
use crate::slide_bin::{POPUP_SWIPE_GUTTER, SlideBin};
use crate::xdg_activation::XdgActivation;

struct Popup {
    revealer: gtk::Revealer,
    timer: Option<glib::SourceId>,
    transient: bool,
}

const MAX_SHOWN: usize = 5;

pub struct NotiArea {
    win: gtk::Window,
    list: gtk::Box,
    cards: RefCell<HashMap<u32, Popup>>,
    order: RefCell<VecDeque<u32>>,
    cfg: RefCell<Config>,
    actions: CardActions,
}

impl NotiArea {
    pub fn new(cfg: &Config, app: &gtk::Application, actions: CardActions) -> Rc<Self> {
        let win = gtk::Window::new();
        win.add_css_class("notification-window");
        win.set_application(Some(app));
        win.init_layer_shell();
        win.set_keyboard_mode(KeyboardMode::None);
        win.connect_is_active_notify(|win| {
            win.set_keyboard_mode(if win.is_active() {
                KeyboardMode::OnDemand
            } else {
                KeyboardMode::None
            });
        });
        win.set_anchor(Edge::Top, true);
        win.set_anchor(Edge::Right, true);
        win.set_margin(Edge::Top, 7);
        win.set_margin(Edge::Right, 7);
        win.connect_realize(|win| {
            if let Some(surface) = win.surface() {
                let set_popup_input_region =
                    |surface: &gtk::gdk::Surface, width: i32, height: i32| {
                        let area = gtk::cairo::RectangleInt::new(
                            POPUP_SWIPE_GUTTER,
                            0,
                            (width - POPUP_SWIPE_GUTTER).max(0),
                            height,
                        );
                        surface
                            .set_input_region(Some(&gtk::cairo::Region::create_rectangle(&area)));
                    };
                // The gutter is only for drawing a leftward drag. Clicks in
                // the empty area should reach the window below the pop-up.
                set_popup_input_region(&surface, surface.width(), surface.height());
                surface.connect_layout(set_popup_input_region);
            }
        });
        if let Some(activation) = &actions.activation {
            activation.track_events(&win);
        }

        let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
        win.set_child(Some(&list));

        let area = Rc::new(Self {
            win,
            list,
            cards: RefCell::new(HashMap::new()),
            order: RefCell::new(VecDeque::new()),
            cfg: RefCell::new(cfg.clone()),
            actions,
        });
        area.reload_config(cfg);
        area
    }

    pub fn reload_config(&self, cfg: &Config) {
        *self.cfg.borrow_mut() = cfg.clone();
        self.win
            .set_layer(layer(&cfg.notification_window_layer, Layer::Overlay));
        self.resize();
    }

    fn resize(&self) {
        let monitor = output_geometry(&self.win);
        let width = self
            .cfg
            .borrow()
            .notification_window_width
            .max(240)
            .saturating_add(POPUP_SWIPE_GUTTER);
        let width = monitor.map_or(width, |g| width.min((g.width() - 20).max(1)));
        self.win.set_size_request(width, 1);
        self.win.set_default_size(width, 1);
        for popup in self.cards.borrow().values() {
            if let Some(card) = popup.revealer.child() {
                card.set_width_request(width);
            }
        }
    }

    pub fn handle_event(self: &Rc<Self>, event: &UiEvent, drawer_open: bool) {
        match event {
            UiEvent::Notify {
                param,
                floating,
                replace,
                ..
            } => {
                if *floating && !drawer_open {
                    self.show(param, *replace);
                } else {
                    if let Some(id) = replace {
                        self.remove(*id);
                    }
                    if *floating && param.ignore_cc() {
                        self.actions.dismiss(param.applied_id, CLOSED_EXPIRED);
                    }
                }
            }
            UiEvent::Close { id } => self.remove(*id),
            UiEvent::CloseAll => {
                let ids = self.order.borrow().clone();
                for id in ids {
                    self.remove(id);
                }
            }
            _ => {}
        }
    }

    pub fn hide_for_drawer(&self) {
        let ids = self.order.borrow().clone();
        for id in ids {
            if self.cards.borrow().get(&id).is_some_and(|p| p.transient) {
                self.actions.dismiss(id, CLOSED_EXPIRED);
            }
            self.take_popup(id);
        }
        // The popup layer sits above the drawer. Unmap it before the
        // drawer enters, so no shrinking cards paint across its header.
        self.win.set_visible(false);
        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }
        self.win.set_keyboard_mode(KeyboardMode::None);
    }

    fn show(self: &Rc<Self>, param: &Arc<NotifyParams>, replace: Option<u32>) {
        let id = param.applied_id;
        // Synchronous progress updates stay in the same slot instead of
        // briefly showing both versions or restarting the entrance.
        let previous = replace.and_then(|id| self.take_popup(id));
        let is_new = previous.is_none();
        let revealer = previous.unwrap_or_else(|| {
            let reveal = gtk::Revealer::new();
            reveal.set_transition_type(gtk::RevealerTransitionType::SlideDown);
            reveal.set_transition_duration(210);
            self.list.prepend(&reveal);
            reveal
        });
        let inline_reply = param.inline_reply.is_some();
        let transient = param.ignore_cc();
        self.resize();
        let cfg = self.cfg.borrow();
        let card = build_card(param, &cfg, &self.actions, None);
        card.set_width_request(self.win.width_request());
        let motion = gtk::EventControllerMotion::new();
        card.add_controller(motion.clone());
        revealer.set_child(Some(&card));
        let timer = effective_timeout_ms(param, &cfg).map(|ms| {
            let area = Rc::downgrade(self);
            let card = card.downgrade();
            let motion = motion.downgrade();
            glib::timeout_add_local(Duration::from_millis(ms.into()), move || {
                let Some(area) = area.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                let hovered = motion
                    .upgrade()
                    .is_some_and(|motion| motion.contains_pointer());
                let typing = inline_reply
                    && area.win.is_active()
                    && card.upgrade().is_some_and(|card| {
                        gtk::prelude::GtkWindowExt::focus(&area.win).is_some_and(|focus| {
                            focus.is_ancestor(&card) && focus.is::<gtk::Text>()
                        })
                    });
                if hovered || typing {
                    return glib::ControlFlow::Continue;
                }
                if let Some(popup) = area.cards.borrow_mut().get_mut(&id) {
                    popup.timer = None;
                }
                if transient {
                    area.actions.dismiss(id, CLOSED_EXPIRED);
                }
                area.remove(id);
                glib::ControlFlow::Break
            })
        });
        self.cards.borrow_mut().insert(
            id,
            Popup {
                revealer: revealer.clone(),
                timer,
                transient,
            },
        );
        self.order.borrow_mut().push_front(id);
        self.win.set_visible(true);
        if is_new {
            revealer.set_reveal_child(true);
        }
        self.evict_over_capacity();
    }

    fn evict_over_capacity(&self) {
        let height_limit = output_geometry(&self.win).map_or(650, |g| (g.height() - 24).max(1));
        let over_height = || {
            let width = self.win.width_request();
            self.cards
                .borrow()
                .values()
                .filter_map(|popup| popup.revealer.child())
                .map(|card| card.measure(gtk::Orientation::Vertical, width).1)
                .sum::<i32>()
                > height_limit
        };
        while self.order.borrow().len() > 1
            && (self.order.borrow().len() > MAX_SHOWN || over_height())
        {
            let victim = self.order.borrow().iter().rev().copied().find(|id| {
                self.cards
                    .borrow()
                    .get(id)
                    .is_some_and(|card| !card.transient)
            });
            let victim = victim.unwrap_or_else(|| {
                let id = *self.order.borrow().back().unwrap();
                self.actions.dismiss(id, CLOSED_EXPIRED);
                id
            });
            self.remove(victim);
        }
    }

    fn take_popup(&self, id: u32) -> Option<gtk::Revealer> {
        let card = self.cards.borrow_mut().remove(&id)?;
        if gtk::prelude::GtkWindowExt::focus(&self.win)
            .is_some_and(|focus| focus.is_ancestor(&card.revealer))
        {
            self.win.set_keyboard_mode(KeyboardMode::None);
        }
        self.order.borrow_mut().retain(|other| *other != id);
        if let Some(timer) = card.timer {
            timer.remove();
        }
        Some(card.revealer)
    }

    fn remove(&self, id: u32) {
        let Some(reveal) = self.take_popup(id) else {
            return;
        };
        reveal.set_sensitive(false);
        reveal.set_can_target(false);
        reveal.set_transition_duration(160);
        let finish = {
            let list = self.list.downgrade();
            let win = self.win.downgrade();
            move |reveal: &gtk::Revealer| {
                if !reveal.is_child_revealed()
                    && reveal.parent().is_some()
                    && let Some(list) = list.upgrade()
                {
                    list.remove(reveal);
                    if list.first_child().is_none()
                        && let Some(win) = win.upgrade()
                    {
                        win.set_visible(false);
                    }
                }
            }
        };
        reveal.connect_child_revealed_notify(finish.clone());
        // A revealer interrupted while opening also notifies at the end of
        // its reverse transition. Do not remove it based on the old state.
        reveal.set_reveal_child(false);
        if !reveal.is_mapped()
            || !reveal.settings().is_gtk_enable_animations()
            || reveal.height() <= 1
        {
            finish(&reveal);
        }
    }
}

pub fn layer(name: &str, fallback: Layer) -> Layer {
    match name {
        "overlay" => Layer::Overlay,
        "top" => Layer::Top,
        "bottom" => Layer::Bottom,
        "background" => Layer::Background,
        _ => fallback,
    }
}

pub fn output_geometry(win: &gtk::Window) -> Option<gtk::gdk::Rectangle> {
    let display = gtk::prelude::WidgetExt::display(win);
    let monitor = win
        .surface()
        .and_then(|surface| display.monitor_at_surface(&surface))
        .or_else(|| {
            // Before the compositor assigns an output, the smallest output
            // is a safe upper bound even when the target monitor differs.
            let monitors = display.monitors();
            (0..monitors.n_items())
                .filter_map(|i| monitors.item(i)?.downcast::<gtk::gdk::Monitor>().ok())
                .min_by_key(|monitor| {
                    let g = monitor.geometry();
                    i64::from(g.width()) * i64::from(g.height())
                })
        })?;
    Some(monitor.geometry())
}

fn effective_timeout_ms(param: &NotifyParams, cfg: &Config) -> Option<u32> {
    let secs = match param.urgency {
        Urgency::Low => cfg.timeout_low,
        Urgency::Normal => cfg.timeout,
        Urgency::Critical if cfg.timeout_critical == 0 => return None,
        Urgency::Critical => cfg.timeout_critical,
    };
    let ms = if param.expire_timeout > 0 {
        param.expire_timeout as u32
    } else {
        (secs.max(0) as u32).saturating_mul(1000)
    };
    (ms > 0).then_some(ms)
}

#[derive(Debug, PartialEq)]
enum Segment<'a> {
    Text(&'a str),
    Image(&'a str),
}

fn parse_body_images(mut body: &str) -> Vec<Segment<'_>> {
    let mut segments = Vec::new();
    while let Some(start) = body.find("<img ") {
        let (text, image) = body.split_at(start);
        let Some(end) = image.find('>') else { break };
        let Some(src) = image[..end]
            .split_once("src=")
            .and_then(|(_, value)| {
                let quote = value.chars().next()?;
                matches!(quote, '\'' | '"')
                    .then_some(value)?
                    .get(1..)?
                    .split_once(quote)
            })
            .map(|(src, _)| src)
        else {
            break;
        };
        if !text.is_empty() {
            segments.push(Segment::Text(text));
        }
        segments.push(Segment::Image(src));
        let tail = &image[end + 1..];
        body = tail.strip_prefix("</img>").unwrap_or(tail);
    }
    if !body.is_empty() {
        segments.push(Segment::Text(body));
    }
    segments
}

fn markup_or_plain(s: &str) -> glib::GString {
    if pango::parse_markup(s, '\0').is_ok() {
        glib::GString::from(s)
    } else {
        glib::markup_escape_text(s)
    }
}

pub fn icon_button(icon: &str, label: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    button.add_css_class("icon-button");
    button.set_tooltip_text(Some(label));
    button.update_property(&[gtk::accessible::Property::Label(label)]);
    button
}

#[derive(Clone)]
pub struct CardActions {
    pub dbus: mpsc::Sender<DbusCommand>,
    pub activation: Option<Rc<XdgActivation>>,
    pub before_invoke: Option<Rc<dyn Fn()>>,
}

impl CardActions {
    fn dismiss(&self, id: u32, reason: u32) {
        let _ = self.dbus.send(DbusCommand::Dismiss { id, reason });
    }

    fn connect_action(&self, button: &gtk::Button, param: &Arc<NotifyParams>, key: String) {
        let actions = self.clone();
        let param = param.clone();
        button.connect_clicked(move |button| {
            let token = actions
                .activation
                .as_ref()
                .and_then(|activation| activation.request_token(button.upcast_ref()));
            if let Some(before) = &actions.before_invoke {
                before();
            }
            crate::scripts::run_scripts(
                &config::current().scripts,
                &param,
                config::ScriptRunOn::Action,
            );
            let id = param.applied_id;
            if let Some(token) = token {
                let _ = actions
                    .dbus
                    .send(DbusCommand::EmitActivationToken { id, token });
            }
            let _ = actions.dbus.send(DbusCommand::EmitActionInvoked {
                id,
                action_key: key.clone(),
            });
            if !param.resident {
                actions.dismiss(id, CLOSED_DISMISSED);
            }
        });
    }
}

pub struct HistoryMeta<'a> {
    pub time: &'a gtk::Label,
    pub mute: &'a gtk::Button,
}

pub fn build_card(
    param: &Arc<NotifyParams>,
    cfg: &Config,
    actions: &CardActions,
    history: Option<HistoryMeta<'_>>,
) -> SlideBin {
    let floating = history.is_none();
    let slide = if floating {
        SlideBin::for_popup()
    } else {
        SlideBin::default()
    };
    let outer = gtk::Box::new(gtk::Orientation::Vertical, 0);
    outer.add_css_class("notification-row");
    slide.set_child(&outer);

    let card = gtk::Box::new(gtk::Orientation::Vertical, 0);
    card.add_css_class("notification");
    card.add_css_class(param.urgency.css_class());
    outer.append(&card);

    let meta = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    meta.add_css_class("notification-meta");
    meta.set_height_request(24);
    // History needs room for both overlaid buttons and a gap after the time.
    meta.set_margin_end(if history.is_some() { 68 } else { 31 });
    let icon = gtk::Image::new();
    icons::set_notification_image(&icon, param, cfg.image_visibility);
    if icon.storage_type() != gtk::ImageType::Empty {
        icon.set_pixel_size(cfg.notification_icon_size.clamp(16, 64));
        meta.append(&icon);
    }
    let source = if param.display_name.trim().is_empty() {
        "Notification"
    } else {
        &param.display_name
    };
    let app = gtk::Label::new(Some(source));
    app.add_css_class("app-name");
    app.set_ellipsize(pango::EllipsizeMode::End);
    app.set_tooltip_text(Some(source));
    app.set_hexpand(true);
    app.set_xalign(0.0);
    meta.append(&app);
    if param.urgency == Urgency::Critical {
        let urgent = gtk::Label::new(Some("Urgent"));
        urgent.add_css_class("urgent-label");
        meta.append(&urgent);
    }
    if let Some(history) = &history {
        history.time.add_css_class("notification-time");
        meta.append(history.time);
    }
    let close = icon_button("window-close-symbolic", "Dismiss notification");
    close.add_css_class("close-button");
    close.set_valign(gtk::Align::Start);
    close.set_halign(gtk::Align::End);
    let id = param.applied_id;
    close.connect_clicked({
        let actions = actions.clone();
        move |_| actions.dismiss(id, CLOSED_DISMISSED)
    });

    let content = gtk::Box::new(gtk::Orientation::Vertical, 4);
    content.add_css_class("notification-content");
    content.append(&meta);
    if !param.summary.is_empty() {
        content.append(&text_label(&param.summary, "summary", 2));
    }
    for (index, segment) in parse_body_images(&param.body)
        .into_iter()
        .take(6)
        .enumerate()
    {
        match segment {
            Segment::Text(text) => {
                let lines = if history.is_some() || index > 0 { 3 } else { 5 };
                content.append(&text_label(text, "body", lines));
            }
            Segment::Image(src) => {
                let src = crate::params::unescape_uri(src.strip_prefix("file://").unwrap_or(src));
                if let Ok(texture) = gtk::gdk::Texture::from_file(&gtk::gio::File::for_path(src)) {
                    let picture = gtk::Picture::for_paintable(&texture);
                    picture.set_content_fit(gtk::ContentFit::Contain);
                    picture
                        .update_property(&[gtk::accessible::Property::Label("Notification image")]);
                    // The image fits a fixed slot; its intrinsic size must
                    // never determine the popup or drawer width.
                    let frame = gtk::Overlay::new();
                    frame.set_height_request(108);
                    frame.add_css_class("body-image");
                    frame.add_overlay(&picture);
                    frame.set_measure_overlay(&picture, false);
                    content.append(&frame);
                }
            }
        }
    }
    if let Some(value) = param.value {
        let progress = gtk::ProgressBar::new();
        progress.set_fraction(f64::from(value).clamp(0.0, 100.0) / 100.0);
        content.append(&progress);
    }

    // Keep interactive controls out of the default button's focus/gesture
    // subtree; pressing Close or writing a reply never opens the app.
    let main = gtk::Overlay::new();
    let controls = gtk::Box::new(gtk::Orientation::Horizontal, 3);
    controls.set_valign(gtk::Align::Start);
    controls.set_halign(gtk::Align::End);
    if let Some(history) = history {
        controls.append(history.mute);
    }
    controls.append(&close);
    main.add_overlay(&controls);
    card.append(&main);
    if param.default_action.is_some() {
        let button = gtk::Button::new();
        button.add_css_class("notification-default-action");
        button.set_child(Some(&content));
        button.set_cursor_from_name(Some("pointer"));
        actions.connect_action(&button, param, "default".to_string());
        main.set_child(Some(&button));
        slide.attach_swipe(&button, {
            let actions = actions.clone();
            move || actions.dismiss(id, CLOSED_DISMISSED)
        });
    } else {
        main.set_child(Some(&content));
        slide.attach_swipe(&content, {
            let actions = actions.clone();
            move || actions.dismiss(id, CLOSED_DISMISSED)
        });
    }

    if let Some(reply) = param.inline_reply.as_ref() {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.add_css_class("inline-reply");
        let entry = gtk::Entry::new();
        entry.add_css_class("inline-reply-entry");
        entry.set_width_chars(1);
        entry.set_hexpand(true);
        entry.set_placeholder_text(Some(
            param
                .inline_reply_placeholder
                .as_deref()
                .unwrap_or("Write a reply…"),
        ));
        entry.update_property(&[gtk::accessible::Property::Label("Reply")]);
        if floating {
            let click = gtk::GestureClick::new();
            click.set_button(1);
            click.set_propagation_phase(gtk::PropagationPhase::Capture);
            click.connect_pressed({
                let entry = entry.downgrade();
                move |_, _, _, _| {
                    if let Some(entry) = entry.upgrade()
                        && let Some(win) = entry.root().and_downcast::<gtk::Window>()
                    {
                        // The compositor has already routed this click. Request
                        // focus now; is-active switches back to on-demand.
                        if !win.is_active() {
                            win.set_keyboard_mode(KeyboardMode::Exclusive);
                        }
                        entry.grab_focus();
                    }
                }
            });
            entry.add_controller(click);
        }
        let label = if reply.text.is_empty() {
            "Send"
        } else {
            &reply.text
        };
        let send = action_button(label);
        send.add_css_class("inline-reply-button");
        send.set_sensitive(false);
        entry.connect_changed({
            let send = send.downgrade();
            move |entry| {
                if let Some(send) = send.upgrade() {
                    send.set_sensitive(!entry.text().trim().is_empty());
                }
            }
        });
        let submit = {
            let dbus = actions.dbus.clone();
            let resident = param.resident;
            move |entry: &gtk::Entry| {
                let text = entry.text().to_string();
                if !text.trim().is_empty() {
                    entry.set_text("");
                    let _ = dbus.send(DbusCommand::EmitNotificationReplied { id, text });
                    if !resident {
                        let _ = dbus.send(DbusCommand::Dismiss {
                            id,
                            reason: CLOSED_DISMISSED,
                        });
                    }
                }
            }
        };
        entry.connect_activate(submit.clone());
        send.connect_clicked({
            let entry = entry.downgrade();
            move |_| {
                if let Some(entry) = entry.upgrade() {
                    submit(&entry);
                }
            }
        });
        row.append(&entry);
        row.append(&send);
        card.append(&row);
    }

    if !param.actions.is_empty() {
        let rows = gtk::Box::new(gtk::Orientation::Vertical, 5);
        rows.add_css_class("notification-actions");
        for pair in param.actions.chunks(2) {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 5);
            row.set_homogeneous(true);
            for action in pair {
                let btn = action_button(&action.text);
                btn.add_css_class("notification-action");
                btn.set_hexpand(true);
                actions.connect_action(&btn, param, action.identifier.clone());
                row.append(&btn);
            }
            rows.append(&row);
        }
        card.append(&rows);
    }
    slide
}

fn text_label(text: &str, class: &str, lines: i32) -> gtk::Label {
    let label = gtk::Label::new(None);
    label.add_css_class(class);
    label.set_xalign(0.0);
    label.set_wrap(true);
    label.set_wrap_mode(pango::WrapMode::WordChar);
    label.set_lines(lines);
    label.set_ellipsize(pango::EllipsizeMode::End);
    label.set_markup(&markup_or_plain(text));
    label
}

fn action_button(text: &str) -> gtk::Button {
    let button = gtk::Button::with_label(text);
    button.set_can_shrink(true);
    button.set_tooltip_text(Some(text));
    button
}

#[cfg(test)]
mod tests {
    use super::*;

    fn param(urgency: Urgency, expire: i32) -> NotifyParams {
        let mut p = NotifyParams::parse(1, "a", 0, "", "s", "b", &[], &Default::default(), expire);
        p.urgency = urgency;
        p
    }

    #[test]
    fn timeouts_by_urgency() {
        let cfg = Config::default();
        assert_eq!(
            effective_timeout_ms(&param(Urgency::Low, 0), &cfg),
            Some(5_000)
        );
        assert_eq!(
            effective_timeout_ms(&param(Urgency::Normal, 0), &cfg),
            Some(10_000)
        );
        assert_eq!(
            effective_timeout_ms(&param(Urgency::Critical, 0), &cfg),
            None
        );
    }

    #[test]
    fn expire_timeout_overrides() {
        let cfg = Config::default();
        assert_eq!(
            effective_timeout_ms(&param(Urgency::Normal, 2500), &cfg),
            Some(2500)
        );
        assert_eq!(
            effective_timeout_ms(&param(Urgency::Low, -1), &cfg),
            Some(5_000)
        );
    }

    #[test]
    fn splits_text_and_images() {
        assert_eq!(
            parse_body_images("hello <img src=\"file:///a.png\"/> world"),
            vec![
                Segment::Text("hello "),
                Segment::Image("file:///a.png"),
                Segment::Text(" world")
            ],
        );
    }

    #[test]
    fn plain_body_is_single_text() {
        assert_eq!(
            parse_body_images("just <b>text</b>"),
            vec![Segment::Text("just <b>text</b>")]
        );
    }

    #[test]
    fn malformed_tag_is_text() {
        assert_eq!(
            parse_body_images("<imagen src b"),
            vec![Segment::Text("<imagen src b")]
        );
    }
}
