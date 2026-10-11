use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ImageVisibility {
    Always,
    #[default]
    WhenAvailable,
    Never,
}

/// Config model. Defaults mirror swaync's ConfigModel one-to-one;
/// the JSON schema is being redesigned (see README) but stays JSON.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Default notification timeout in seconds (swaync: timeout)
    pub timeout: i32,
    /// Timeout for LOW urgency, seconds (swaync: timeout-low)
    pub timeout_low: i32,
    /// Timeout for CRITICAL, seconds; 0 = never expire (swaync: timeout-critical)
    pub timeout_critical: i32,
    /// Notification window width, px (swaync: notification-window-width)
    pub notification_window_width: i32,
    /// Main notification icon size, px (swaync: notification-icon-size)
    pub notification_icon_size: i32,
    pub image_visibility: ImageVisibility,
    /// Control center width, px
    pub control_center_width: i32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            timeout: 10,
            timeout_low: 5,
            timeout_critical: 0,
            notification_window_width: 500,
            notification_icon_size: 64,
            image_visibility: ImageVisibility::WhenAvailable,
            control_center_width: 426,
        }
    }
}

pub fn config_path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .expect("neither XDG_CONFIG_HOME nor HOME is set");
    base.join("yfiton").join("config.json")
}

pub fn load() -> Config {
    let path = config_path();
    match std::fs::read_to_string(&path) {
        Ok(raw) => match serde_json::from_str(&raw) {
            Ok(cfg) => cfg,
            Err(e) => {
                eprintln!(
                    "yfiton: invalid config {}: {e}; using defaults",
                    path.display()
                );
                Config::default()
            }
        },
        Err(_) => Config::default(),
    }
}
