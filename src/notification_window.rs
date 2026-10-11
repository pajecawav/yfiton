use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;

use gtk4 as gtk;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::config::Config;
use crate::dbus_server::{CLOSED_EXPIRED, DbusCommand};

struct Card {
    root: gtk::Widget,
    timer: Option<glib::SourceId>,
    /// Guards against a double NotificationClosed when a timeout races a close.
    closed: bool,
}

pub struct NotiArea {
    win: gtk::Window,
    list: gtk::Box,
    cards: RefCell<HashMap<u32, Card>>,
    dbus: mpsc::Sender<DbusCommand>,
    default_timeout: u32,
}

impl NotiArea {
    pub fn new(
        dbus: mpsc::Sender<DbusCommand>,
        config: &Config,
        app: &gtk::Application,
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
        win.set_child(Some(&list));

        Rc::new(Self {
            win,
            list,
            cards: RefCell::new(HashMap::new()),
            dbus,
            default_timeout: config.timeout,
        })
    }
    pub fn show_notification(
        self: &Rc<Self>,
        id: u32,
        app_name: &str,
        summary: &str,
        body: &str,
        expire_timeout: i32,
    ) {
        let card = gtk::Box::new(gtk::Orientation::Vertical, 6);
        card.add_css_class("notification-card");
        card.set_size_request(360, -1);

        if !app_name.is_empty() {
            let app = gtk::Label::new(Some(app_name));
            app.add_css_class("noti-app-name");
            app.set_xalign(0.0);
            card.append(&app);
        }
        let summary_lbl = gtk::Label::new(Some(summary));
        summary_lbl.add_css_class("noti-summary");
        summary_lbl.set_xalign(0.0);
        summary_lbl.set_wrap(true);
        card.append(&summary_lbl);
        if !body.is_empty() {
            let body_lbl = gtk::Label::new(Some(body));
            body_lbl.add_css_class("noti-body");
            body_lbl.set_xalign(0.0);
            body_lbl.set_wrap(true);
            card.append(&body_lbl);
        }

        self.list.append(&card);
        self.win.set_visible(true);

        let timeout_ms: Option<u32> = match expire_timeout {
            t if t < 0 => None,
            0 => Some(self.default_timeout),
            t => Some(t as u32),
        };

        let timer = timeout_ms.map(|ms| {
            let this = Rc::downgrade(self);
            glib::timeout_add_local_once(Duration::from_millis(ms.into()), move || {
                if let Some(this) = this.upgrade() {
                    this.expire(id);
                }
            })
        });

        self.cards.borrow_mut().insert(
            id,
            Card {
                root: card.upcast(),
                timer,
                closed: false,
            },
        );
    }

    /// Remove a card. Timers are cancelled here, which also makes this safe
    /// for the replacement path (Close racing a pending timeout).
    pub fn close(self: &Rc<Self>, id: u32) {
        if let Some(mut card) = self.cards.borrow_mut().remove(&id) {
            if let Some(timer) = card.timer.take() {
                timer.remove();
            }
            self.list.remove(&card.root);
            if self.cards.borrow().is_empty() {
                self.win.set_visible(false);
            }
            card.closed = true;
        }
    }

    /// Timer fired: remove the card and report the "expired" reason.
    fn expire(self: &Rc<Self>, id: u32) {
        if let Some(card) = self.cards.borrow_mut().remove(&id) {
            debug_assert!(card.timer.is_some());
            self.list.remove(&card.root);
            if self.cards.borrow().is_empty() {
                self.win.set_visible(false);
            }
            let _ = self.dbus.send(DbusCommand::EmitClosed {
                id,
                reason: CLOSED_EXPIRED,
            });
        }
    }
}
