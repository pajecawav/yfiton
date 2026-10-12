//! MPRIS media player backend: discovers org.mpris.MediaPlayer2.* players
//! on the session bus, snapshots their state and forwards updates to the
//! UI. Snapshot polling keeps this robust; event-driven PropertiesChanged
//! subscription is a future refinement.

use std::collections::HashMap;
use std::time::Duration;

use zbus::blocking::Connection;
use zbus::zvariant::{OwnedValue, Value};

#[derive(Debug, Clone, PartialEq)]
pub struct PlayerInfo {
    pub bus: String,
    pub identity: String,
    pub title: String,
    pub artist: String,
    pub art_path: Option<String>,
    pub playing: bool,
    pub can_play_pause: bool,
    pub can_next: bool,
    pub can_prev: bool,
}

pub enum MprisEvent {
    /// Full snapshot of visible players (empty list included).
    Update(Vec<PlayerInfo>),
}

const POLL: Duration = Duration::from_millis(1000);

pub fn spawn(ui: async_channel::Sender<MprisEvent>) {
    std::thread::Builder::new()
        .name("yfiton-mpris".into())
        .spawn(move || {
            let Ok(conn) = Connection::session() else {
                eprintln!("yfiton: mpris: no session bus");
                return;
            };
            let mut last: Vec<PlayerInfo> = Vec::new();
            loop {
                let players = snapshot(&conn);
                if players != last {
                    last = players.clone();
                    let _ = ui.send_blocking(MprisEvent::Update(players));
                }
                std::thread::sleep(POLL);
            }
        })
        .expect("failed to spawn mpris thread");
}

fn snapshot(conn: &Connection) -> Vec<PlayerInfo> {
    let names: Vec<String> = match conn
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "ListNames",
            &(),
        )
        .and_then(|r| r.body().deserialize())
    {
        Ok(n) => n,
        Err(_) => return Vec::new(),
    };
    names
        .iter()
        .filter(|n| n.starts_with("org.mpris.MediaPlayer2."))
        .filter_map(|bus| query_player(conn, bus))
        .collect()
}

fn query_player(conn: &Connection, bus: &str) -> Option<PlayerInfo> {
    let root = zbus::blocking::Proxy::new(
        conn,
        bus,
        "/org/mpris/MediaPlayer2",
        "org.mpris.MediaPlayer2",
    )
    .ok()?;
    let player = zbus::blocking::Proxy::new(
        conn,
        bus,
        "/org/mpris/MediaPlayer2",
        "org.mpris.MediaPlayer2.Player",
    )
    .ok()?;

    let identity: String = root.get_property::<String>("Identity").unwrap_or_else(|_| {
        bus.trim_start_matches("org.mpris.MediaPlayer2.")
            .to_string()
    });

    let metadata: HashMap<String, OwnedValue> = player.get_property("Metadata").unwrap_or_default();

    let get_str = |key: &str| -> String {
        let Some(v) = metadata.get(key) else {
            return String::new();
        };
        let val: &Value = v;
        match val {
            Value::Str(s) => s.to_string(),
            _ => String::new(),
        }
    };
    let title = get_str("xesam:title");
    let artist: Vec<String> = metadata
        .get("xesam:artist")
        .map(|v| {
            let val: &Value = v;
            match val {
                Value::Array(arr) => arr
                    .iter()
                    .filter_map(|i| match i {
                        Value::Str(s) => Some(s.to_string()),
                        _ => None,
                    })
                    .collect(),
                Value::Str(s) => vec![s.to_string()],
                _ => Vec::new(),
            }
        })
        .unwrap_or_default();
    let art_url = get_str("mpris:artUrl");
    let art_path = art_url
        .strip_prefix("file://")
        .map(crate::params::unescape_uri)
        .filter(|p| std::path::Path::new(p).exists());

    let status: String = player.get_property("PlaybackStatus").unwrap_or_default();
    let playing = status == "Playing";
    let can_play_pause: bool = player.get_property("CanPlay").unwrap_or(false);
    let can_next: bool = player.get_property("CanGoNext").unwrap_or(false);
    let can_prev: bool = player.get_property("CanGoPrevious").unwrap_or(false);

    Some(PlayerInfo {
        bus: bus.to_string(),
        identity,
        title,
        artist: artist.join(", "),
        art_path,
        playing,
        can_play_pause,
        can_next,
        can_prev,
    })
}

/// Invoke a player method (Previous / PlayPause / Next) off-thread.
pub fn player_command(bus: &str, method: &str) {
    let bus = bus.to_string();
    let method = method.to_string();
    std::thread::spawn(move || {
        let Ok(conn) = Connection::session() else {
            return;
        };
        let Ok(proxy) = zbus::blocking::Proxy::new(
            &conn,
            bus.as_str(),
            "/org/mpris/MediaPlayer2",
            "org.mpris.MediaPlayer2.Player",
        ) else {
            return;
        };
        let _ = proxy.call_method::<_, ()>(method.as_str(), &());
    });
}
