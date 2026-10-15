//! org.freedesktop.Notifications server, a faithful port of swaync's
//! NotiDaemon: id management, synchronous replacement, DnD policy and
//! signal emission all mirror upstream behavior.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use zbus::blocking::connection::Builder;
use zbus::interface;
use zbus::zvariant::Value;

use crate::params::NotifyParams;

/// Reason codes from the freedesktop notification spec.
pub const CLOSED_EXPIRED: u32 = 1;
pub const CLOSED_DISMISSED: u32 = 2;
pub const CLOSED_API: u32 = 3;
/// Reserved: spec reason for undefined/reserved close sources.
#[allow(dead_code)]
pub const CLOSED_UNDEFINED: u32 = 4;

/// Shared daemon state, read by the D-Bus thread, written by the UI.
#[derive(Default)]
pub struct SharedState {
    pub dnd: AtomicBool,
    pub control_center_visible: AtomicBool,
    /// Named inhibitors (swaync inhibitors parity); DnD policy treats a
    /// non-empty set as inhibited.
    pub inhibitors: Mutex<HashSet<String>>,
    /// Live notification ids (swaync: notification_ids).
    pub notification_ids: Mutex<HashSet<u32>>,
}

impl SharedState {
    pub fn is_inhibited(&self) -> bool {
        !self.inhibitors.lock().unwrap().is_empty()
    }
}

/// Events the D-Bus server pushes to the GTK main loop.
#[allow(clippy::large_enum_variant)]
pub enum UiEvent {
    /// New/replaced notification. `floating` shows a popup, `cc_add`
    /// inserts into the control-center store. `replace` is the old id
    /// being replaced (semantics of swaync's new_notification).
    Notify {
        param: NotifyParams,
        floating: bool,
        cc_add: bool,
        replace: Option<u32>,
    },
    /// Silently hide a floating popup (notification stays alive in the CC).
    RemoveFloating { id: u32 },
    /// Fully dismiss: hide popup, drop from the CC store, forget the id.
    Close { id: u32 },
    /// Fully dismiss everything (control center "Clear All" / client).
    CloseAll,
    /// Toggle control center visibility (control API).
    ToggleCc,
    /// Show/hide control center (control API).
    CcVisibility { visible: bool },
    /// Reload config + CSS (control API).
    ReloadConfig,
    /// Close the most recent notification (control API).
    CloseLatest,
    /// DND toggled through the control API while the UI is open; lets the
    /// CC switches follow the state they didn't originate.
    DndChanged { state: bool },
}

/// Commands the GTK main loop pushes to the D-Bus thread.
pub enum DbusCommand {
    EmitClosed {
        id: u32,
        reason: u32,
    },
    EmitActionInvoked {
        id: u32,
        action_key: String,
    },
    /// Emitted before ActionInvoked when the compositor provides an
    /// xdg-activation token (click-to-focus).
    EmitActivationToken {
        id: u32,
        token: String,
    },
    EmitNotificationReplied {
        id: u32,
        text: String,
    },
    /// Full dismissal driven by the UI (user click, expiry of a transient
    /// notification): emits NotificationClosed(reason), removes the popup
    /// and forgets the id. Mirrors swaync's request_dismiss_notification.
    Dismiss {
        id: u32,
        reason: u32,
    },
    /// UI-driven "Clear All": NotificationClosed(reason) for every live id.
    DismissAll {
        reason: u32,
    },
}

struct Notifications {
    ui: async_channel::Sender<UiEvent>,
    cmd: std::sync::mpsc::Sender<DbusCommand>,
    shared: Arc<SharedState>,
    /// Monotonic notification id counter (swaync: noti_id).
    noti_id: AtomicU32,
    /// synchronous hint -> latest id (swaync: synchronous_ids).
    synchronous_ids: Mutex<HashMap<String, u32>>,
}

impl Notifications {
    fn send_ui(&self, ev: UiEvent) {
        let _ = self.ui.send_blocking(ev);
    }
}

#[interface(name = "org.freedesktop.Notifications")]
impl Notifications {
    fn get_capabilities(&self) -> Vec<String> {
        vec![
            "actions".into(),
            "body".into(),
            "body-markup".into(),
            "body-images".into(),
            "icon-static".into(),
            "persistence".into(),
            "synchronous".into(),
            "private-synchronous".into(),
            "x-canonical-private-synchronous".into(),
            "inline-reply".into(),
        ]
    }

    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app_name: &str,
        replaces_id: u32,
        app_icon: &str,
        summary: &str,
        body: &str,
        actions: Vec<String>,
        hints: HashMap<String, Value<'_>>,
        expire_timeout: i32,
    ) -> u32 {
        // swaync id semantics: only generate a fresh id when there is
        // nothing to replace; never return 0.
        let mut id = replaces_id;
        let mut current = self.noti_id.load(Ordering::Relaxed);
        if replaces_id == 0 || replaces_id > current {
            current += 1;
            self.noti_id.store(current, Ordering::Relaxed);
            id = current;
        }
        let id = id.max(1);

        let param = NotifyParams::parse(
            id,
            app_name,
            replaces_id,
            app_icon,
            summary,
            body,
            &actions,
            &hints,
            expire_timeout,
        );

        // Which notification (if any) does this one replace?
        let mut replace = 0;
        if id == replaces_id {
            replace = replaces_id;
        } else if let Some(syn) = param.synchronous.as_ref().filter(|s| !s.is_empty()) {
            let mut syn_ids = self.synchronous_ids.lock().unwrap();
            if let Some(r_id) = syn_ids.get(syn) {
                replace = *r_id;
            }
            syn_ids.insert(syn.clone(), id);
        }

        // Floating popup policy.
        let mut show_floating = true;
        if self.shared.control_center_visible.load(Ordering::Relaxed) {
            show_floating = false;
        }
        let bypass_dnd = param.bypass_dnd();
        if !bypass_dnd && (self.shared.dnd.load(Ordering::Relaxed) || self.shared.is_inhibited()) {
            show_floating = false;
        }

        let ignore_cc = param.ignore_cc();

        if show_floating || !ignore_cc {
            let ev = UiEvent::Notify {
                param,
                floating: show_floating,
                cc_add: !ignore_cc,
                replace: (replace > 0).then_some(replace),
            };
            self.send_ui(ev);
        } else if replace > 0 {
            // Neither shown nor stored: drop whatever the old id was.
            self.send_ui(UiEvent::RemoveFloating { id: replace });
        }

        let added = show_floating || !ignore_cc;
        if added || replace > 0 {
            let mut ids = self.shared.notification_ids.lock().unwrap();
            if replace > 0 {
                ids.remove(&replace);
            }
            if added {
                ids.insert(id);
            }
        }

        id
    }

    /// swaync control-center / client behavior: dismiss every live
    /// notification with the given reason.
    fn dismiss_all(&self, reason: u32) {
        let ids: Vec<u32> = self
            .shared
            .notification_ids
            .lock()
            .unwrap()
            .drain()
            .collect();
        if ids.is_empty() {
            return;
        }
        self.send_ui(UiEvent::CloseAll);
        for id in ids {
            let _ = self.cmd.send(DbusCommand::EmitClosed { id, reason });
        }
    }

    fn close_notification(&self, id: u32) {
        // swaync: full dismiss through the API, reason CLOSED_BY_CLOSENOTIFICATION.
        self.send_ui(UiEvent::Close { id });
        let _ = self.cmd.send(DbusCommand::EmitClosed {
            id,
            reason: CLOSED_API,
        });
        self.shared.notification_ids.lock().unwrap().remove(&id);
    }

    fn get_server_information(&self) -> (String, String, String, String) {
        (
            "yfiton".into(),
            "pajecawav".into(),
            env!("CARGO_PKG_VERSION").into(),
            "1.3".into(),
        )
    }
}

struct Control {
    ui: async_channel::Sender<UiEvent>,
    cmd: std::sync::mpsc::Sender<DbusCommand>,
    shared: Arc<SharedState>,
}

#[interface(name = "io.github.pajecawav.yfiton.cc")]
impl Control {
    /// Toggle the control center's visibility.
    fn toggle_control_center(&self) {
        let _ = self.ui.send_blocking(UiEvent::ToggleCc);
    }

    /// Set the control center's visibility; returns the new value.
    fn control_center_visibility(&self, visible: bool) -> bool {
        let _ = self.ui.send_blocking(UiEvent::CcVisibility { visible });
        visible
    }

    /// Toggle Do Not Disturb; returns the new state.
    fn toggle_dnd(&self) -> bool {
        let next = !self.shared.dnd.load(Ordering::Relaxed);
        self.shared.dnd.store(next, Ordering::Relaxed);
        crate::config::save_dnd(next);
        let _ = self.ui.send_blocking(UiEvent::DndChanged { state: next });
        next
    }

    /// Set Do Not Disturb; returns the new state.
    fn set_dnd(&self, state: bool) -> bool {
        self.shared.dnd.store(state, Ordering::Relaxed);
        crate::config::save_dnd(state);
        let _ = self.ui.send_blocking(UiEvent::DndChanged { state });
        state
    }

    fn is_dnd(&self) -> bool {
        self.shared.dnd.load(Ordering::Relaxed)
    }

    fn reload_config(&self) {
        let _ = self.ui.send_blocking(UiEvent::ReloadConfig);
    }

    /// CSS is reloaded together with the config.
    fn reload_css(&self) {
        let _ = self.ui.send_blocking(UiEvent::ReloadConfig);
    }

    fn close_all(&self) {
        let _ = self.cmd.send(DbusCommand::DismissAll {
            reason: CLOSED_DISMISSED,
        });
    }

    fn close_latest(&self) {
        let _ = self.ui.send_blocking(UiEvent::CloseLatest);
    }

    fn number_notifications(&self) -> u32 {
        self.shared.notification_ids.lock().unwrap().len() as u32
    }

    fn get_inhibitors(&self) -> Vec<String> {
        self.shared
            .inhibitors
            .lock()
            .unwrap()
            .iter()
            .cloned()
            .collect()
    }

    fn add_inhibitor(&self, name: String) -> bool {
        self.shared.inhibitors.lock().unwrap().insert(name)
    }

    fn remove_inhibitor(&self, name: String) -> bool {
        self.shared.inhibitors.lock().unwrap().remove(&name)
    }
}

/// Spawn the D-Bus thread. Returns the channel used to request signal
/// emission from the UI side. Terminates the process if the well-known
/// name can't be acquired (another notification daemon is running).
pub fn spawn(
    ui: async_channel::Sender<UiEvent>,
    shared: Arc<SharedState>,
) -> std::sync::mpsc::Sender<DbusCommand> {
    let (cmd_tx, cmd_rx) = std::sync::mpsc::channel::<DbusCommand>();
    let cmd = cmd_tx.clone();
    let ui_loop = ui.clone();
    let shared_loop = shared.clone();
    std::thread::Builder::new()
        .name("yfiton-dbus".into())
        .spawn(move || {
            let result = (|| -> zbus::Result<()> {
                let cmd_control = cmd.clone();
                let iface = Notifications {
                    ui,
                    cmd,
                    shared,
                    noti_id: AtomicU32::new(0),
                    synchronous_ids: Mutex::new(HashMap::new()),
                };
                let conn = Builder::session()?
                    .name("org.freedesktop.Notifications")?
                    .name("io.github.pajecawav.yfiton.cc")?
                    .serve_at("/org/freedesktop/Notifications", iface)?
                    .serve_at(
                        "/io/github/pajecawav/yfiton/cc",
                        Control {
                            ui: ui_loop.clone(),
                            cmd: cmd_control,
                            shared: shared_loop.clone(),
                        },
                    )?
                    .build()?;

                for cmd in cmd_rx {
                    let path = "/org/freedesktop/Notifications";
                    let iface_name = "org.freedesktop.Notifications";
                    match cmd {
                        DbusCommand::Dismiss { id, reason } => {
                            // UI-driven full dismissal (swaync
                            // request_dismiss_notification): close the popup,
                            // emit the signal, forget the id.
                            let _ = ui_loop.send_blocking(UiEvent::Close { id });
                            shared_loop.notification_ids.lock().unwrap().remove(&id);
                            conn.emit_signal(
                                None::<&str>,
                                path,
                                iface_name,
                                "NotificationClosed",
                                &(id, reason),
                            )?;
                        }
                        DbusCommand::DismissAll { reason } => {
                            let ids: Vec<u32> = shared_loop
                                .notification_ids
                                .lock()
                                .unwrap()
                                .drain()
                                .collect();
                            if !ids.is_empty() {
                                let _ = ui_loop.send_blocking(UiEvent::CloseAll);
                                for id in ids {
                                    conn.emit_signal(
                                        None::<&str>,
                                        path,
                                        iface_name,
                                        "NotificationClosed",
                                        &(id, reason),
                                    )?;
                                }
                            }
                        }
                        DbusCommand::EmitClosed { id, reason } => {
                            conn.emit_signal(
                                None::<&str>,
                                path,
                                iface_name,
                                "NotificationClosed",
                                &(id, reason),
                            )?;
                        }
                        DbusCommand::EmitActionInvoked { id, action_key } => {
                            conn.emit_signal(
                                None::<&str>,
                                path,
                                iface_name,
                                "ActionInvoked",
                                &(id, action_key),
                            )?;
                        }
                        DbusCommand::EmitActivationToken { id, token } => {
                            conn.emit_signal(
                                None::<&str>,
                                path,
                                iface_name,
                                "ActivationToken",
                                &(id, token),
                            )?;
                        }
                        DbusCommand::EmitNotificationReplied { id, text } => {
                            conn.emit_signal(
                                None::<&str>,
                                path,
                                iface_name,
                                "NotificationReplied",
                                &(id, text),
                            )?;
                        }
                    }
                }
                Ok(())
            })();
            if let Err(e) = result {
                eprintln!("yfiton: D-Bus server failed: {e}");
                std::process::exit(1);
            }
        })
        .expect("failed to spawn D-Bus thread");
    cmd_tx
}
