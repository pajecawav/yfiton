//! Keep the media widget in sync with players on the session bus.

use std::collections::HashMap;
use std::time::Instant;

use zbus::blocking::{Connection, MessageIterator, Proxy, fdo::DBusProxy};
use zbus::zvariant::{ObjectPath, OwnedValue, Value};

const PLAYER_PATH: &str = "/org/mpris/MediaPlayer2";
const PLAYER_INTERFACE: &str = "org.mpris.MediaPlayer2.Player";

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
    pub playback: Option<PlaybackPosition>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlaybackPosition {
    pub track: String,
    pub duration_us: i64,
    position_us: i64,
    sampled_at: Instant,
    rate: f64,
}

impl PlaybackPosition {
    pub fn position_us(&self) -> i64 {
        let elapsed_us = self.sampled_at.elapsed().as_secs_f64() * 1_000_000.0 * self.rate;
        self.position_us
            .saturating_add(elapsed_us as i64)
            .clamp(0, self.duration_us)
    }
}

pub enum MprisEvent {
    /// Full snapshot of visible players (empty list included).
    Update(Vec<PlayerInfo>),
}

pub fn spawn(ui: async_channel::Sender<MprisEvent>) {
    std::thread::Builder::new()
        .name("yfiton-mpris".into())
        .spawn(move || {
            if let Err(error) = watch(&ui) {
                eprintln!("yfiton: mpris: {error}");
            }
        })
        .expect("failed to spawn mpris thread");
}

fn watch(ui: &async_channel::Sender<MprisEvent>) -> zbus::Result<()> {
    let signals = Connection::session()?;
    let queries = Connection::session()?;
    let bus = DBusProxy::new(&signals)?;
    let messages = MessageIterator::from(&signals);
    for rule in [
        "type='signal',sender='org.freedesktop.DBus',interface='org.freedesktop.DBus',\
         member='NameOwnerChanged',arg0namespace='org.mpris.MediaPlayer2'",
        "type='signal',interface='org.freedesktop.DBus.Properties',member='PropertiesChanged',\
         path='/org/mpris/MediaPlayer2',arg0='org.mpris.MediaPlayer2.Player'",
        "type='signal',interface='org.mpris.MediaPlayer2.Player',member='Seeked',path='/org/mpris/MediaPlayer2'",
    ] {
        bus.add_match_rule(rule.try_into()?)?;
    }

    let mut previous = snapshot(&queries);
    if ui
        .send_blocking(MprisEvent::Update(previous.clone()))
        .is_err()
    {
        return Ok(());
    }
    for message in messages {
        let message = message?;
        if message.message_type() != zbus::message::Type::Signal {
            continue;
        }
        let players = snapshot(&queries);
        if players != previous {
            previous = players.clone();
            if ui.send_blocking(MprisEvent::Update(players)).is_err() {
                break;
            }
        }
    }
    Ok(())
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
    let mut players: Vec<_> = names
        .iter()
        .filter(|n| n.starts_with("org.mpris.MediaPlayer2."))
        .filter_map(|bus| query_player(conn, bus))
        .collect();
    players.sort_by(|a, b| a.bus.cmp(&b.bus));
    players
}

fn query_player(conn: &Connection, bus: &str) -> Option<PlayerInfo> {
    let root = Proxy::new(conn, bus, PLAYER_PATH, "org.mpris.MediaPlayer2").ok()?;
    let player = Proxy::new(conn, bus, PLAYER_PATH, PLAYER_INTERFACE).ok()?;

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

    let status: String = player.get_property("PlaybackStatus").ok()?;
    let playing = status == "Playing";
    let can_play_pause = player
        .get_property(if playing { "CanPause" } else { "CanPlay" })
        .unwrap_or(false);
    let can_next: bool = player.get_property("CanGoNext").unwrap_or(false);
    let can_prev: bool = player.get_property("CanGoPrevious").unwrap_or(false);
    let can_seek: bool = player.get_property("CanSeek").unwrap_or(false);
    let playback = can_seek
        .then(|| playback_position(&player, &metadata, playing))
        .flatten();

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
        playback,
    })
}

fn playback_position(
    player: &Proxy<'_>,
    metadata: &HashMap<String, OwnedValue>,
    playing: bool,
) -> Option<PlaybackPosition> {
    let track: &Value = metadata.get("mpris:trackid")?;
    let Value::ObjectPath(track) = track else {
        return None;
    };
    let duration: &Value = metadata.get("mpris:length")?;
    let Value::I64(duration_us) = duration else {
        return None;
    };
    if *duration_us <= 0 || track.as_str() == "/org/mpris/MediaPlayer2/TrackList/NoTrack" {
        return None;
    }
    let position_us = player.get_property::<i64>("Position").ok()?;
    let rate = if playing {
        player
            .get_property::<f64>("Rate")
            .ok()
            .filter(|rate| rate.is_finite())
            .unwrap_or(1.0)
    } else {
        0.0
    };
    Some(PlaybackPosition {
        track: track.to_string(),
        duration_us: *duration_us,
        position_us,
        sampled_at: Instant::now(),
        rate,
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
        let Ok(proxy) = Proxy::new(&conn, bus.as_str(), PLAYER_PATH, PLAYER_INTERFACE) else {
            return;
        };
        let _ = proxy.call_method::<_, ()>(method.as_str(), &());
    });
}

pub fn seek(bus: String, track: String, position_us: i64) {
    std::thread::spawn(move || {
        let Ok(conn) = Connection::session() else {
            return;
        };
        let Ok(proxy) = Proxy::new(&conn, bus.as_str(), PLAYER_PATH, PLAYER_INTERFACE) else {
            return;
        };
        if let Ok(track) = ObjectPath::try_from(track.as_str()) {
            let _ = proxy.call_method("SetPosition", &(track, position_us));
        }
    });
}
