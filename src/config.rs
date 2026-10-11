use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Minimal config for the skeleton. Full schema lands in milestone 2.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Default notification timeout in milliseconds (used when expire_timeout == 0)
    pub timeout: u32,
    /// Control center width in pixels
    pub control_center_width: i32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            timeout: 10_000,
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
