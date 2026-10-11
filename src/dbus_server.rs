use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;

use zbus::blocking::connection::Builder;
use zbus::interface;
use zbus::zvariant::Value;
/// Events the D-Bus server pushes to the GTK main loop.
pub enum UiEvent {
    Notify {
        id: u32,
        app_name: String,
        summary: String,
        body: String,
        /// Raw expire_timeout from the spec: -1 = never, 0 = server default, >0 = ms
        expire_timeout: i32,
    },
    /// Remove a notification card without emitting any signal:
    /// the NotificationClosed signal is always emitted by the D-Bus layer,
    /// which knows the correct reason code.
    Close { id: u32 },
}

/// Commands the GTK main loop pushes to the D-Bus thread.
pub enum DbusCommand {
    EmitClosed { id: u32, reason: u32 },
}

/// Reason codes from the freedesktop notification spec.
pub const CLOSED_EXPIRED: u32 = 1;
/// Reserved for milestone 3 (dismiss gestures).
#[allow(dead_code)]
pub const CLOSED_DISMISSED: u32 = 2;
pub const CLOSED_API: u32 = 3;

struct Notifications {
    ui: async_channel::Sender<UiEvent>,
    cmd: mpsc::Sender<DbusCommand>,
    next_id: AtomicU32,
}

#[interface(name = "org.freedesktop.Notifications")]
impl Notifications {
    fn get_capabilities(&self) -> Vec<String> {
        vec![
            "actions".into(),
            "body".into(),
            "body-markup".into(),
            "icon-static".into(),
        ]
    }

    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app_name: &str,
        replaces_id: u32,
        _app_icon: &str,
        summary: &str,
        body: &str,
        _actions: Vec<String>,
        _hints: HashMap<String, Value<'_>>,
        expire_timeout: i32,
    ) -> u32 {
        let id = if replaces_id != 0 {
            // Replace: drop the old card silently, keep the same id.
            let _ = self
                .ui
                .send_blocking(UiEvent::Close { id: replaces_id })
                .ok();
            replaces_id
        } else {
            self.next_id.fetch_add(1, Ordering::Relaxed)
        };
        let _ = self.ui.send_blocking(UiEvent::Notify {
            id,
            app_name: app_name.to_owned(),
            summary: summary.to_owned(),
            body: body.to_owned(),
            expire_timeout,
        });
        id
    }

    fn close_notification(&self, id: u32) {
        let _ = self.ui.send_blocking(UiEvent::Close { id }).ok();
        let _ = self.cmd.send(DbusCommand::EmitClosed {
            id,
            reason: CLOSED_API,
        });
    }

    fn get_server_information(&self) -> (String, String, String, String) {
        (
            "yfiton".into(),
            "pajecawav".into(),
            env!("CARGO_PKG_VERSION").into(),
            "1.2".into(),
        )
    }
}

/// Spawn the D-Bus thread. Returns the channel used to request signal
/// emission from the UI side. Terminates the process if the well-known
/// name can't be acquired (another notification daemon is running).
pub fn spawn(ui: async_channel::Sender<UiEvent>) -> mpsc::Sender<DbusCommand> {
    let (cmd_tx, cmd_rx) = mpsc::channel::<DbusCommand>();
    let cmd = cmd_tx.clone();
    std::thread::Builder::new()
        .name("yfiton-dbus".into())
        .spawn(move || {
            let result = (|| -> zbus::Result<()> {
                let iface = Notifications {
                    ui,
                    cmd,
                    next_id: AtomicU32::new(1),
                };
                let conn = Builder::session()?
                    .name("org.freedesktop.Notifications")?
                    .serve_at("/org/freedesktop/Notifications", iface)?
                    .build()?;

                for cmd in cmd_rx {
                    let DbusCommand::EmitClosed { id, reason } = cmd;
                    conn.emit_signal(
                        None::<&str>,
                        "/org/freedesktop/Notifications",
                        "org.freedesktop.Notifications",
                        "NotificationClosed",
                        &(id, reason),
                    )?;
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
