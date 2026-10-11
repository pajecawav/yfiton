//! The floating (popup) notification window and cards.
//! Card behavior ports swaync's notification.vala: urgency timeouts,
//! actions, inline reply, progress value and dismissal semantics.

use std::cell::RefCell;
use std::collections::HashMap;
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
}

pub struct NotiArea {
    win: gtk::Window,
    list: gtk::Box,
    cards: RefCell<HashMap<u32, Card>>,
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

        win.init_layer_shell();
        win.set_layer(Layer::Top);
        win.set_anchor(Edge::Top, true);
        win.set_anchor(Edge::Right, true);
        win.set_margin(Edge::Top, 10);
        win.set_margin(Edge::Right, 10);
        win.set_keyboard_mode(KeyboardMode::None);

        let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
        list.set_valign(gtk::Align::Start);
        list.set_halign(gtk::Align::End);
        list.set_size_request(cfg.notification_window_width, -1);
        win.set_child(Some(&list));

        Rc::new(Self {
            win,
            list,
            cards: RefCell::new(HashMap::new()),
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
            UiEvent::CcVisibility { .. }
            | UiEvent::ToggleCc
            | UiEvent::ReloadConfig
            | UiEvent::CloseLatest => {}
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
        let card = build_card(&param, &self.dbus, &self.cfg, self.activation.as_ref());

        // Slide-down reveal on appearance (animatedList-lite).
        let revealer = gtk::Revealer::new();
        revealer.set_transition_type(gtk::RevealerTransitionType::SlideDown);
        revealer.set_transition_duration(200);
        revealer.set_child(Some(&card));
        revealer.set_reveal_child(false);
        self.list.append(&revealer);
        self.win.set_visible(true);
        revealer.set_reveal_child(true);
        let root = revealer.upcast::<gtk::Widget>();

        // swaync timeout semantics (notification.vala::add_notification_timeout)
        let ms = effective_timeout_ms(&param, &self.cfg).unwrap_or(0);

        let timer = (ms > 0).then(|| {
            let area = Rc::downgrade(self);
            let dbus = self.dbus.clone();
            let ignore_cc = param.ignore_cc();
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

        self.cards.borrow_mut().insert(id, Card { root, timer });
    }

    /// Remove a card and cancel its timer (no signal emitted).
    fn remove_card(self: &Rc<Self>, id: u32) {
        // Take the card out in its own statement: an if-let scrutinee would
        // keep the RefCell mutably borrowed through the whole block.
        let removed = self.cards.borrow_mut().remove(&id);
        if let Some(card) = removed {
            if let Some(timer) = card.timer {
                timer.remove();
            }
            self.list.remove(&card.root);
            if self.cards.borrow().is_empty() {
                self.win.set_visible(false);
            }
        }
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

/// Use Pango markup when it parses; fall back to the raw string.
pub(crate) fn markup_or_plain(s: &str) -> glib::GString {
    if pango::parse_markup(s, '\0').is_ok() {
        glib::GString::from(s)
    } else {
        glib::markup_escape_text(s)
    }
}

/// Emit the spec signal sequence for an invoked action:
/// ActivationToken (if the compositor provides xdg-activation) followed by
/// ActionInvoked, then dismissal unless the notification is resident.
fn invoke_action(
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
    let card = gtk::Box::new(gtk::Orientation::Vertical, 6);
    card.add_css_class("notification-card");
    card.add_css_class(param.urgency.css_class());
    card.set_size_request(cfg.notification_window_width - 20, -1);

    // Header row: icon + titles
    let header = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    let icon = gtk::Image::new();
    icon.add_css_class("noti-icon");
    icon.set_pixel_size(cfg.notification_icon_size);
    icons::set_notification_image(&icon, param, cfg.image_visibility);
    if icon.storage_type() != gtk::ImageType::Empty {
        icon.set_pixel_size(cfg.notification_icon_size);
        header.append(&icon);
    }

    let titles = gtk::Box::new(gtk::Orientation::Vertical, 2);
    titles.set_valign(gtk::Align::Center);
    titles.set_hexpand(true);
    let app = gtk::Label::new(Some(&param.display_name));
    app.add_css_class("noti-app-name");
    app.set_xalign(0.0);
    app.set_ellipsize(pango::EllipsizeMode::End);
    titles.append(&app);

    let summary = gtk::Label::new(None);
    summary.add_css_class("noti-summary");
    summary.set_xalign(0.0);
    summary.set_wrap(true);
    summary.set_markup(&markup_or_plain(&param.summary));
    titles.append(&summary);

    if !param.body.is_empty() {
        let body = gtk::Label::new(None);
        body.add_css_class("noti-body");
        body.set_xalign(0.0);
        body.set_wrap(true);
        body.set_markup(&markup_or_plain(&param.body));
        titles.append(&body);
    }
    header.append(&titles);

    // Close button
    {
        let close = gtk::Button::with_label("✕");
        close.add_css_class("noti-close");
        close.set_valign(gtk::Align::Start);
        close.set_halign(gtk::Align::End);
        close.set_hexpand(true);
        let id = param.applied_id;
        let dbus_tx = dbus.clone();
        close.connect_clicked(move |_| {
            let _ = dbus_tx.send(DbusCommand::Dismiss {
                id,
                reason: CLOSED_DISMISSED,
            });
        });
        header.append(&close);
    }
    card.append(&header);

    // Progress value (synchronous notifications like volume)
    if let Some(value) = param.value {
        let progress = gtk::ProgressBar::new();
        progress.set_fraction(f64::from(value) / 100.0);
        progress.add_css_class("noti-progress");
        card.append(&progress);
    }

    // Inline reply entry
    if let Some(reply) = param.inline_reply.as_ref() {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let entry = gtk::Entry::new();
        entry.set_placeholder_text(param.inline_reply_placeholder.as_deref());
        entry.set_hexpand(true);
        let send = gtk::Button::with_label(&reply.text);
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
        card.append(&row);
    }

    // Action buttons
    if !param.actions.is_empty() {
        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        actions.set_homogeneous(true);
        for action in &param.actions {
            let btn = gtk::Button::with_label(&action.text);
            btn.add_css_class("noti-action");
            let key = action.identifier.clone();
            let dbus_tx = dbus.clone();
            let act = activation.cloned();
            let param_clone = param.clone();
            btn.connect_clicked(move |_| {
                invoke_action(&dbus_tx, act.as_ref(), &param_clone, key.clone());
            });
            actions.append(&btn);
        }
        card.append(&actions);
    }

    // Default action on card click
    if param.default_action.is_some() {
        let click = gtk::GestureClick::new();
        let dbus_tx = dbus.clone();
        let act = activation.cloned();
        let param_clone = param.clone();
        click.connect_released(move |_, _, _, _| {
            invoke_action(&dbus_tx, act.as_ref(), &param_clone, "default".to_string());
        });
        card.add_controller(click);
    }

    // Swipe-to-dismiss (horizontal drag past a threshold).
    {
        let swipe = gtk::GestureDrag::new();
        let id = param.applied_id;
        let dbus_tx = dbus.clone();
        swipe.connect_drag_end(move |_, offset_x, _y| {
            if offset_x.abs() > 80.0 {
                let _ = dbus_tx.send(DbusCommand::Dismiss {
                    id,
                    reason: CLOSED_DISMISSED,
                });
            }
        });
        card.add_controller(swipe);
    }

    card.upcast()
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
