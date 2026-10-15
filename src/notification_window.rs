//! The floating (popup) notification window and cards.
//! Card behavior ports swaync's notification.vala: urgency timeouts,
//! actions, inline reply, progress value and dismissal semantics.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;

use gtk4 as gtk;
use gtk4::glib;
use gtk4::pango;
use gtk4::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::config::{self, Config};
use crate::dbus_server::{CLOSED_DISMISSED, CLOSED_EXPIRED, DbusCommand, UiEvent};
use crate::icons;
use crate::params::{NotifyParams, Urgency};
use crate::scripts;
use crate::xdg_activation::XdgActivation;

struct Card {
    root: gtk::Widget,
    timer: Option<glib::SourceId>,
    /// The card carries an inline-reply entry (drives keyboard mode).
    inline_reply: bool,
    /// Transient semantics: never lives in the CC store, so it must not be
    /// evicted from the popup stack by the visibility cap.
    ignore_cc: bool,
}

/// Maximum simultaneously visible popup cards; the oldest non-transient
/// card is hidden (it stays in the control center) beyond this.
const MAX_SHOWN: usize = 5;

pub struct NotiArea {
    win: gtk::Window,
    list: gtk::Box,
    cards: RefCell<HashMap<u32, Card>>,
    /// Show order, newest first (for the MAX_SHOWN eviction policy).
    order: RefCell<VecDeque<u32>>,
    /// Live cards with an inline-reply entry (drives keyboard mode).
    inline_reply_count: RefCell<usize>,
    dbus: mpsc::Sender<DbusCommand>,
    cfg: Config,
    activation: Option<Rc<XdgActivation>>,
}

impl NotiArea {
    pub fn new(
        dbus: mpsc::Sender<DbusCommand>,
        cfg: &Config,
        app: &gtk::Application,
        activation: Option<Rc<XdgActivation>>,
    ) -> Rc<Self> {
        let win = gtk::Window::new();
        win.add_css_class("notification-window");
        win.set_application(Some(app));
        // Hard width cap: layer-shell windows otherwise grow to content.
        // Min height 1px guards the compositor against zero-sized commits
        // (protocol error / crash) while the card is still collapsing.
        win.set_size_request(cfg.notification_window_width, 1);
        win.set_default_size(cfg.notification_window_width, 1);

        win.init_layer_shell();
        win.set_layer(match cfg.notification_window_layer.as_str() {
            "overlay" => Layer::Overlay,
            "top" => Layer::Top,
            "bottom" => Layer::Bottom,
            "background" => Layer::Background,
            _ => Layer::Overlay,
        });
        win.set_anchor(Edge::Top, true);
        win.set_anchor(Edge::Right, true);
        win.set_margin(Edge::Top, 10);
        win.set_margin(Edge::Right, 10);
        win.set_keyboard_mode(KeyboardMode::None);

        let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
        list.set_valign(gtk::Align::Start);
        list.set_halign(gtk::Align::Fill);
        win.set_child(Some(&list));

        Rc::new(Self {
            win,
            list,
            cards: RefCell::new(HashMap::new()),
            order: RefCell::new(VecDeque::new()),
            inline_reply_count: RefCell::new(0),
            dbus,
            cfg: cfg.clone(),
            activation,
        })
    }

    pub fn handle_event(self: &Rc<Self>, ev: &UiEvent) {
        match ev {
            UiEvent::Notify {
                param,
                floating,
                replace,
                ..
            } => {
                if let Some(old) = replace {
                    self.remove_card(*old);
                }
                if *floating {
                    self.show(param.clone(), None);
                }
            }
            UiEvent::RemoveFloating { id } => self.remove_card(*id),
            UiEvent::Close { id } => self.remove_card(*id),
            UiEvent::CcVisibility { visible } => {
                // Control center open -> hide all popups (swaync parity).
                if *visible {
                    let ids: Vec<u32> = self.cards.borrow().keys().copied().collect();
                    for id in ids {
                        self.remove_card(id);
                    }
                }
            }
            UiEvent::ToggleCc
            | UiEvent::ReloadConfig
            | UiEvent::CloseLatest
            | UiEvent::DndChanged { .. } => {}
            UiEvent::CloseAll => {
                let ids: Vec<u32> = self.cards.borrow().keys().copied().collect();
                for id in ids {
                    self.remove_card(id);
                }
            }
        }
    }

    fn show(self: &Rc<Self>, param: NotifyParams, _position: Option<u32>) {
        let id = param.applied_id;
        let has_reply = param.inline_reply.is_some();
        let ignore_cc = param.ignore_cc();
        let card = build_card(&param, &self.dbus, &self.cfg, self.activation.as_ref());

        // Slide-down reveal on appearance (animatedList-lite).
        let revealer = gtk::Revealer::new();
        revealer.set_transition_type(gtk::RevealerTransitionType::SlideDown);
        revealer.set_transition_duration(200);
        revealer.set_child(Some(&card));
        revealer.set_reveal_child(false);
        // swaync: newest popup on top
        self.list.prepend(&revealer);
        self.win.set_visible(true);

        // swaync: keyboard mode ON_DEMAND while an inline-reply card is
        // shown, so the reply entry can actually take input.
        if has_reply {
            *self.inline_reply_count.borrow_mut() += 1;
        }
        self.update_keyboard_mode();
        revealer.set_reveal_child(true);
        let root = revealer.upcast::<gtk::Widget>();

        // swaync timeout semantics (notification.vala::add_notification_timeout)
        let ms = effective_timeout_ms(&param, &self.cfg).unwrap_or(0);

        let timer = (ms > 0).then(|| {
            let area = Rc::downgrade(self);
            let dbus = self.dbus.clone();
            glib::timeout_add_local_once(Duration::from_millis(ms.into()), move || {
                let Some(area) = area.upgrade() else { return };
                // The once-source has fired and is destroyed; forget its id
                // before any removal path can call SourceId::remove on it.
                if let Some(card) = area.cards.borrow_mut().get_mut(&id) {
                    card.timer = None;
                }
                if ignore_cc {
                    // transient: fully closed, EXPIRED signal. The UI removal
                    // happens when the Close event comes back from D-Bus.
                    let _ = dbus.send(DbusCommand::Dismiss {
                        id,
                        reason: CLOSED_EXPIRED,
                    });
                } else {
                    // stays alive in the CC store; only hide the popup
                    area.remove_card(id);
                }
            })
        });

        self.cards.borrow_mut().insert(
            id,
            Card {
                root,
                timer,
                inline_reply: has_reply,
                ignore_cc,
            },
        );
        self.order.borrow_mut().push_front(id);
        self.evict_over_capacity();
    }

    /// Hide the oldest non-transient popups beyond MAX_SHOWN. They stay in
    /// the control center; transients are skipped (they own their own
    /// expiry and would leak their live id if hidden early).
    fn evict_over_capacity(self: &Rc<Self>) {
        while self.order.borrow().len() > MAX_SHOWN {
            let victim = self
                .order
                .borrow()
                .iter()
                .rev()
                .find(|&&oid| {
                    self.cards
                        .borrow()
                        .get(&oid)
                        .map(|c| !c.ignore_cc)
                        .unwrap_or(false)
                })
                .copied();
            match victim {
                Some(v) => self.remove_card(v),
                None => break,
            }
        }
    }

    /// swaync parity: keyboard mode ON_DEMAND only while an inline-reply
    /// card is on screen, NONE otherwise.
    fn update_keyboard_mode(&self) {
        let on = *self.inline_reply_count.borrow() > 0 && self.win.get_visible();
        self.win.set_keyboard_mode(if on {
            KeyboardMode::OnDemand
        } else {
            KeyboardMode::None
        });
    }

    /// Remove a card and cancel its timer (no signal emitted). The card
    /// slides out first; the window is only hidden once it is gone.
    fn remove_card(self: &Rc<Self>, id: u32) {
        // Take the card out in its own statement: an if-let scrutinee would
        // keep the RefCell mutably borrowed through the whole block.
        let removed = self.cards.borrow_mut().remove(&id);
        self.order.borrow_mut().retain(|&oid| oid != id);
        if let Some(card) = removed {
            if card.inline_reply {
                let mut count = self.inline_reply_count.borrow_mut();
                *count = count.saturating_sub(1);
            }
            if let Some(timer) = card.timer {
                timer.remove();
            }
            if let Ok(rev) = card.root.clone().downcast::<gtk::Revealer>() {
                rev.set_transition_type(gtk::RevealerTransitionType::SlideUp);
                rev.set_reveal_child(false);
            }
            let list = self.list.clone();
            let win = self.win.clone();
            let area = Rc::downgrade(self);
            let root = card.root;
            gtk4::glib::timeout_add_local_once(std::time::Duration::from_millis(240), move || {
                list.remove(&root);
                // Re-evaluate keyboard mode after the slide-out; the weak
                // reference keeps this ordered with the area's lifetime.
                if let Some(area) = area.upgrade() {
                    area.update_keyboard_mode();
                }
                if list.first_child().is_none() {
                    win.set_visible(false);
                }
            });
        }
        self.update_keyboard_mode();
    }
}

/// swaync notification.vala::add_notification_timeout:
/// LOW -> timeout-low, NORMAL -> timeout, CRITICAL -> timeout-critical
/// (0 = never); a positive expire_timeout from the caller wins.
fn effective_timeout_ms(param: &NotifyParams, cfg: &Config) -> Option<u32> {
    let secs = match param.urgency {
        Urgency::Low => cfg.timeout_low,
        Urgency::Normal => cfg.timeout,
        Urgency::Critical => {
            if cfg.timeout_critical == 0 {
                return None;
            }
            cfg.timeout_critical
        }
    };
    let ms = if param.expire_timeout > 0 {
        param.expire_timeout as u32
    } else {
        secs.max(0) as u32 * 1000
    };
    if ms == 0 { None } else { Some(ms) }
}

/// Body segment: markup text or an inline image (swaync body-images).
#[derive(Debug, Clone, PartialEq)]
pub enum Segment {
    Text(String),
    Image(String),
}

/// Split a notification body into text/image segments on
/// `<img src="..."/>` tags (swaync's Body_Parser behavior).
pub fn parse_body_images(body: &str) -> Vec<Segment> {
    let mut out = Vec::new();
    let mut rest = body;
    while let Some(start) = rest.find("<img") {
        let (text, after) = rest.split_at(start);
        if !text.is_empty() {
            out.push(Segment::Text(text.to_string()));
        }
        let Some(src_rel) = after.find("src=\"") else {
            // Malformed tag: merge the remainder into the text stream.
            match out.last_mut() {
                Some(Segment::Text(t)) => t.push_str(after),
                _ => out.push(Segment::Text(after.to_string())),
            }
            rest = "";
            break;
        };
        let after_src = &after[src_rel + 5..];
        let Some(end) = after_src.find('"') else {
            out.push(Segment::Text(after.to_string()));
            rest = "";
            break;
        };
        out.push(Segment::Image(after_src[..end].to_string()));
        let tail = match after_src[end..].find('>') {
            Some(gt) => &after_src[end + gt + 1..],
            None => "",
        };
        rest = tail.strip_prefix("</img>").unwrap_or(tail);
    }
    if !rest.is_empty() {
        out.push(Segment::Text(rest.to_string()));
    }
    out
}

/// Use Pango markup when it parses; fall back to the raw string.
pub(crate) fn markup_or_plain(s: &str) -> glib::GString {
    if pango::parse_markup(s, '\0').is_ok() {
        glib::GString::from(s)
    } else {
        glib::markup_escape_text(s)
    }
}

/// Tooltip + accessible label for an icon-only close button.
/// A themed close button that cannot be resized by themes: a DrawingArea
/// with hard 28x28 natural size. GtkOverlay sizes its children by NATURAL
/// size and themes resetting padding (`all: unset` + margins) deflated
/// GtkButton-based pills; here the area IS the button: the theme paints its
/// background/color through the .close-button class, we draw the glyph.
#[allow(deprecated)] // style_context().lookup_color: no 4.10 replacement for themed colors
pub(crate) fn close_button(on_click: impl Fn() + 'static) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::new();
    area.add_css_class("close-button");
    area.set_can_focus(true);
    // swaync-small: a compact square (roughly half the card corner)
    area.set_content_width(16);
    area.set_content_height(16);
    area.set_tooltip_text(Some("Close notification"));
    area.update_property(&[gtk4::accessible::Property::Label("Close notification")]);
    // resolve the themed foreground BEFORE moving the area into the closure
    let fg = area
        .style_context()
        .lookup_color("theme_fg_color")
        .unwrap_or_else(|| gtk::gdk::RGBA::new(0.12, 0.12, 0.18, 1.0));
    area.set_draw_func(move |_, cr, w, h| {
        cr.set_source_rgba(
            f64::from(fg.red()),
            f64::from(fg.green()),
            f64::from(fg.blue()),
            f64::from(fg.alpha()),
        );
        cr.set_line_width(1.3);
        cr.set_line_cap(gtk::cairo::LineCap::Round);
        let pad = (w.min(h) as f64) * 0.26;
        cr.move_to(pad, pad);
        cr.line_to(w as f64 - pad, h as f64 - pad);
        cr.move_to(w as f64 - pad, pad);
        cr.line_to(pad, h as f64 - pad);
        let _ = cr.stroke();
    });
    let click = gtk::GestureClick::new();
    click.connect_released(move |_, _, _, _| on_click());
    area.add_controller(click);
    area
}

/// Reveal a card's close button while the pointer hovers the card OR the
/// button itself holds keyboard focus; clicks are only enabled while it is
/// visible, so the hidden state can't swallow pointer events.
pub(crate) fn attach_close_reveal(background: &gtk::Box, close: &gtk::Widget) {
    // (pointer_over, keyboard_focus)
    let state = Rc::new(Cell::new((false, false)));
    let apply = {
        let state = state.clone();
        let btn = close.clone();
        move || {
            let (pointer, focus) = state.get();
            let on = pointer || focus;
            btn.set_opacity(if on { 1.0 } else { 0.0 });
            btn.set_can_target(on);
        }
    };
    let motion = gtk::EventControllerMotion::new();
    {
        let state = state.clone();
        let apply = apply.clone();
        motion.connect_enter(move |_, _, _| {
            state.set((true, state.get().1));
            apply();
        });
    }
    {
        let state = state.clone();
        let apply = apply.clone();
        motion.connect_leave(move |_| {
            state.set((false, state.get().1));
            apply();
        });
    }
    background.add_controller(motion);

    // Keyboard users can Tab to the (mapped, focusable) button even while
    // it is visually hidden; focusing it reveals it.
    let focus = gtk::EventControllerFocus::new();
    {
        let state = state.clone();
        let apply = apply.clone();
        focus.connect_enter(move |_| {
            state.set((state.get().0, true));
            apply();
        });
    }
    {
        let state = state.clone();
        let apply = apply.clone();
        focus.connect_leave(move |_| {
            state.set((state.get().0, false));
            apply();
        });
    }
    close.add_controller(focus);
}

/// Emit the spec signal sequence for an invoked action:
/// ActivationToken (if the compositor provides xdg-activation) followed by
/// ActionInvoked, then dismissal unless the notification is resident.
/// Shared with the control center's history rows.
pub(crate) fn invoke_action(
    dbus: &mpsc::Sender<DbusCommand>,
    activation: Option<&Rc<XdgActivation>>,
    param: &NotifyParams,
    action_key: String,
) {
    // Matching ACTION scripts first (swaync parity).
    scripts::run_scripts(
        &config::current().scripts,
        param,
        crate::config::ScriptRunOn::Action,
    );
    let id = param.applied_id;
    let resident = param.resident;
    if let Some(activation) = activation
        && let Some(token) = activation.request_token()
    {
        let _ = dbus.send(DbusCommand::EmitActivationToken { id, token });
    }
    let _ = dbus.send(DbusCommand::EmitActionInvoked { id, action_key });
    if !resident {
        let _ = dbus.send(DbusCommand::Dismiss {
            id,
            reason: CLOSED_DISMISSED,
        });
    }
}

fn build_card(
    param: &NotifyParams,
    dbus: &mpsc::Sender<DbusCommand>,
    cfg: &Config,
    activation: Option<&Rc<XdgActivation>>,
) -> gtk::Widget {
    // swaync-compatible structure and class names so user themes apply:
    // .notification-background > .notification(.critical/.low/...) >
    //   .notification-default-action > .notification-content >
    //   (.image/.text-box/.summary/.body/.time/.close-button/
    //   .notification-action/progressbar)
    // swaync's DOM is two levels: the outer row carries
    // .notification-row, the surface below it .notification-background.
    // Themes chain `.notification-row .notification-background
    // .notification`, so the two classes must live on separate widgets
    // (a CSS ancestor cannot be the element itself).
    let row = gtk::Box::new(gtk::Orientation::Vertical, 0);
    row.add_css_class("notification-row");
    let background = gtk::Box::new(gtk::Orientation::Vertical, 0);
    background.add_css_class("notification-background");
    background.set_size_request(cfg.notification_window_width - 20, -1);
    row.append(&background);

    let card = gtk::Box::new(gtk::Orientation::Vertical, 6);
    card.add_css_class("notification");
    card.add_css_class(param.urgency.css_class());

    let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
    content.add_css_class("notification-content");

    // Set by the swipe gesture so a click release right after a drag does
    // not trigger the default action.
    let swipe_suppressed = std::rc::Rc::new(std::cell::Cell::new(false));

    // Header row: icon + titles
    let header = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    let icon = gtk::Image::new();
    icon.add_css_class("image");
    icons::set_notification_image(&icon, param, cfg.image_visibility);
    if icon.storage_type() != gtk::ImageType::Empty {
        icon.set_pixel_size(cfg.notification_icon_size);
        icon.set_valign(gtk::Align::Start);
        header.append(&icon);
    }

    // swaync wraps the text labels in a .text-box container; community
    // themes target `.text-box .summary` for typography.
    let titles = gtk::Box::new(gtk::Orientation::Vertical, 2);
    titles.add_css_class("text-box");
    titles.set_valign(gtk::Align::Center);
    titles.set_hexpand(true);
    // Note: swaync does not show the app name in popups (icon + summary only).

    let summary = gtk::Label::new(None);
    summary.add_css_class("summary");
    summary.set_xalign(0.0);
    summary.set_wrap(true);
    summary.set_lines(3);
    summary.set_ellipsize(pango::EllipsizeMode::End);
    summary.set_markup(&markup_or_plain(&param.summary));
    titles.append(&summary);

    if !param.body.is_empty() {
        let segments = crate::notification_window::parse_body_images(&param.body);
        if segments.len() > 1 || matches!(segments.first(), Some(Segment::Image(_))) {
            // Mixed content: stack text labels and inline images.
            for segment in &segments {
                match segment {
                    Segment::Text(text) => {
                        let label = gtk::Label::new(None);
                        label.add_css_class("body");
                        label.set_xalign(0.0);
                        label.set_wrap(true);
                        label.set_lines(6);
                        label.set_ellipsize(pango::EllipsizeMode::End);
                        label.set_markup(&markup_or_plain(text));
                        titles.append(&label);
                    }
                    Segment::Image(src) => {
                        let path = src.strip_prefix("file://").unwrap_or(src);
                        let path = crate::params::unescape_uri(path);
                        if let Ok(texture) =
                            gtk4::gdk::Texture::from_file(&gtk::gio::File::for_path(&path))
                        {
                            let pic = gtk::Picture::new();
                            pic.set_paintable(Some(&texture));
                            pic.set_content_fit(gtk::ContentFit::Contain);
                            pic.set_can_shrink(true);
                            pic.set_size_request(160, -1);
                            pic.set_height_request(90);
                            pic.add_css_class("body-image");
                            titles.append(&pic);
                        }
                    }
                }
            }
        } else {
            let body = gtk::Label::new(None);
            body.add_css_class("body");
            body.set_xalign(0.0);
            body.set_wrap(true);
            body.set_lines(10);
            body.set_ellipsize(pango::EllipsizeMode::End);
            body.set_markup(&markup_or_plain(&param.body));
            titles.append(&body);
        }
    }
    header.append(&titles);

    // The whole text surface is the default-action click target, like
    // swaync's notification-default-action button.
    let default_action = gtk::Box::new(gtk::Orientation::Vertical, 0);
    default_action.add_css_class("notification-default-action");
    default_action.append(&content);

    // Close button: overlays the top-right corner above the time label
    // (swaync parity), crossfade-revealed on hover or keyboard focus; it is
    // square and ignores clicks while hidden.
    let background_for_motion = background.clone();
    {
        let id = param.applied_id;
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
        // Crossfade is done with opacity (themes transition it); a Revealer
        // here kept getting stretched by the overlay no matter the alignment.
        attach_close_reveal(&background_for_motion, close.upcast_ref());
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&default_action));
        overlay.add_overlay(&close);
        card.append(&overlay);
    }
    content.append(&header);

    // Progress value (synchronous notifications like volume)
    if let Some(value) = param.value {
        let progress = gtk::ProgressBar::new();
        progress.set_fraction(f64::from(value) / 100.0);
        content.append(&progress);
    }

    // Inline reply entry
    if let Some(reply) = param.inline_reply.as_ref() {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        row.add_css_class("inline-reply");
        let entry = gtk::Entry::new();
        entry.add_css_class("inline-reply-entry");
        entry.set_placeholder_text(param.inline_reply_placeholder.as_deref());
        entry.set_hexpand(true);
        let send = gtk::Button::with_label(&reply.text);
        send.add_css_class("inline-reply-button");
        send.set_tooltip_text(Some(&format!("Send reply to {}", param.display_name)));
        let id = param.applied_id;
        let dbus_tx = dbus.clone();
        let entry_clone = entry.clone();
        send.connect_clicked(move |_| {
            let text = entry_clone.text().to_string();
            if text.is_empty() {
                return;
            }
            let _ = dbus_tx.send(DbusCommand::EmitNotificationReplied { id, text });
            let _ = dbus_tx.send(DbusCommand::Dismiss {
                id,
                reason: CLOSED_DISMISSED,
            });
        });
        row.append(&entry);
        row.append(&send);
        content.append(&row);
    }

    // Action buttons container: ALWAYS the last child of .notification
    // (swaync DOM). Themes target `> *:last-child > *` for action buttons;
    // keeping an empty container last stops those rules from inflating the
    // content or the close button when there are no actions.
    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    actions.add_css_class("notification-actions");
    actions.set_homogeneous(true);
    if !param.actions.is_empty() {
        for action in &param.actions {
            let btn = gtk::Button::with_label(&action.text);
            btn.add_css_class("notification-action");
            let key = action.identifier.clone();
            let dbus_tx = dbus.clone();
            let act = activation.cloned();
            let param_clone = param.clone();
            btn.connect_clicked(move |_| {
                invoke_action(&dbus_tx, act.as_ref(), &param_clone, key.clone());
            });
            actions.append(&btn);
        }
    }
    card.append(&actions);

    // Default action on text click (the default-action surface, not the
    // whole card: action buttons and the close button live outside it)
    if param.default_action.is_some() {
        let click = gtk::GestureClick::new();
        let suppressed_click = swipe_suppressed.clone();
        let dbus_tx = dbus.clone();
        let act = activation.cloned();
        let param_clone = param.clone();
        click.connect_released(move |_, _, _, _| {
            if !suppressed_click.get() {
                invoke_action(&dbus_tx, act.as_ref(), &param_clone, "default".to_string());
            }
            suppressed_click.set(false);
        });
        default_action.add_controller(click);
    }

    // Swipe-to-dismiss with the card following the pointer (swaync parity):
    // past the threshold the card slides out of its revealer and is
    // dismissed; otherwise it snaps back.
    {
        let drag = gtk::GestureDrag::new();
        let card_drag = card.clone();
        let bg_drag = background.clone();
        let suppressed_upd = swipe_suppressed.clone();
        let suppressed_end = swipe_suppressed.clone();
        // Freeze the card's width for the whole gesture: shifting margins
        // then translates the card instead of squeezing it, so the text
        // never re-wraps (which read as flickering/doubled text).
        let card_begin = card.clone();
        drag.connect_drag_begin(move |_, _, _| {
            card_begin.set_size_request(card_begin.width(), -1);
        });
        drag.connect_drag_update(move |_, dx, _| {
            if dx.abs() > 8.0 {
                suppressed_upd.set(true);
            }
            if dx > 0.0 {
                card_drag.set_margin_start(dx as i32);
                card_drag.set_margin_end(0);
            } else {
                card_drag.set_margin_end((-dx) as i32);
                card_drag.set_margin_start(0);
            }
            bg_drag.set_opacity((1.0 - dx.abs() / 700.0).max(0.35));
        });
        let id = param.applied_id;
        let dbus_tx = dbus.clone();
        let bg_end = background.clone();
        let card_end = card.clone();
        drag.connect_drag_end(move |_, dx, _| {
            card_end.set_size_request(-1, -1);
            card_end.set_margin_start(0);
            card_end.set_margin_end(0);
            bg_end.set_opacity(1.0);
            if dx.abs() > 100.0 {
                if let Some(rev) = bg_end
                    .ancestor(gtk::Revealer::static_type())
                    .and_downcast::<gtk::Revealer>()
                {
                    rev.set_transition_type(if dx > 0.0 {
                        gtk::RevealerTransitionType::SlideRight
                    } else {
                        gtk::RevealerTransitionType::SlideLeft
                    });
                    rev.set_reveal_child(false);
                }
                let dbus_tx = dbus_tx.clone();
                gtk4::glib::timeout_add_local_once(
                    std::time::Duration::from_millis(230),
                    move || {
                        let _ = dbus_tx.send(DbusCommand::Dismiss {
                            id,
                            reason: CLOSED_DISMISSED,
                        });
                    },
                );
            }
            suppressed_end.set(false);
        });
        background.add_controller(drag);
    }

    background.append(&card);
    row.upcast()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::Urgency;

    fn cfg() -> Config {
        Config::default() // timeout=10, low=5, critical=0
    }

    fn param(urgency: Urgency, expire: i32) -> NotifyParams {
        let mut p = NotifyParams::parse(1, "a", 0, "", "s", "b", &[], &Default::default(), expire);
        p.urgency = urgency;
        p
    }

    #[test]
    fn timeouts_by_urgency() {
        assert_eq!(
            effective_timeout_ms(&param(Urgency::Low, 0), &cfg()),
            Some(5_000)
        );
        assert_eq!(
            effective_timeout_ms(&param(Urgency::Normal, 0), &cfg()),
            Some(10_000)
        );
        // critical with timeout_critical=0 never expires
        assert_eq!(
            effective_timeout_ms(&param(Urgency::Critical, 0), &cfg()),
            None
        );
    }

    #[test]
    fn expire_timeout_overrides() {
        assert_eq!(
            effective_timeout_ms(&param(Urgency::Normal, 2500), &cfg()),
            Some(2500)
        );
        // swaync: only positive expire_timeout wins; 0 and -1 fall back to
        // the server-side per-urgency timeout.
        assert_eq!(
            effective_timeout_ms(&param(Urgency::Low, -1), &cfg()),
            Some(5_000)
        );
    }
}

#[cfg(test)]
mod body_tests {
    use super::*;

    #[test]
    fn splits_text_and_images() {
        let segs = parse_body_images("hello <img src=\"file:///a.png\"/> world");
        assert_eq!(
            segs,
            vec![
                Segment::Text("hello ".into()),
                Segment::Image("file:///a.png".into()),
                Segment::Text(" world".into()),
            ]
        );
    }

    #[test]
    fn plain_body_is_single_text() {
        assert_eq!(
            parse_body_images("just <b>text</b>"),
            vec![Segment::Text("just <b>text</b>".into())]
        );
    }

    #[test]
    fn malformed_tag_is_text() {
        let segs = parse_body_images("a <imagen src b");
        assert_eq!(segs, vec![Segment::Text("a <imagen src b".into())]);
    }
}
