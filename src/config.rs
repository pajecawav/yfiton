use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

use crate::delivery::{DeliveryRule, NotificationRule};
use crate::params::NotifyParams;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ImageVisibility {
    Always,
    #[default]
    WhenAvailable,
    Never,
}

/// One button of a buttons-grid / menubar widget.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ButtonDef {
    pub label: String,
    /// Command line executed through `sh -c`.
    pub command: String,
    /// Executed on right click (optional).
    #[serde(default)]
    pub command_alt: Option<String>,
}

/// Per-widget configuration, keyed by widget name in `widget-config`.
/// Mirrors the swaync widget options that yfiton implements.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case", deny_unknown_fields)]
pub enum WidgetConfig {
    Title {
        #[serde(default = "default_title_format")]
        format: String,
    },
    Dnd {
        #[serde(default)]
        text: Option<String>,
    },
    Label {
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        clear_all_button: Option<bool>,
    },
    ButtonsGrid {
        #[serde(default)]
        buttons: Vec<ButtonDef>,
    },
    Menubar {
        #[serde(default)]
        buttons: Vec<ButtonDef>,
    },
    Calendar {
        /// Placeholder; the calendar widget has no options yet.
        #[serde(default)]
        placeholder: Option<String>,
    },
    Inhibitors {
        #[serde(default)]
        text: Option<String>,
    },
    Backlight {
        /// Placeholder; uses /sys/class/backlight auto-detection.
        #[serde(default)]
        device: Option<String>,
    },
}

fn default_title_format() -> String {
    "Notifications".to_string()
}

/// Scripting: a command run on receiving/acting on a matching notification.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Script {
    /// Command line executed through `sh -c`.
    pub exec: String,
    #[serde(default)]
    pub run_on: ScriptRunOn,
    // Matchers; empty matches everything.
    #[serde(default)]
    pub app_name: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub urgency: Option<u8>,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub desktop_entry: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScriptRunOn {
    #[default]
    Receive,
    Action,
}

/// Config model. Defaults mirror swaync's ConfigModel; schema redesigned:
/// widgets are a named list with typed per-widget configuration.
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
    /// Control center shell layer: top (default), overlay, bottom,
    /// background (swaync: control-center-layer)
    pub control_center_layer: String,
    /// Popup shell layer: overlay (default), top, bottom, background
    /// (swaync: notification-window-layer)
    pub notification_window_layer: String,
    /// Hide the control center when a notification action is invoked.
    pub hide_on_action: bool,
    /// Text shown when there are no notifications (swaync: text-empty)
    pub text_empty: String,
    /// Ordered widget names rendered in the control center.
    pub widgets: Vec<String>,
    /// Typed per-widget options keyed by widget name.
    pub widget_config: HashMap<String, WidgetConfig>,
    /// Ordered, first-match delivery rules.
    pub notification_rules: Vec<NotificationRule>,
    /// Notification scripts (SWAYNC_* env compatible).
    pub scripts: Vec<Script>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            timeout: 10,
            timeout_low: 5,
            timeout_critical: 0,
            notification_window_width: 396,
            notification_icon_size: 20,
            image_visibility: ImageVisibility::WhenAvailable,
            control_center_width: 408,
            control_center_layer: "top".to_string(),
            notification_window_layer: "overlay".to_string(),
            hide_on_action: true,
            text_empty: "No notifications".to_string(),
            widgets: vec![
                "title".to_string(),
                "dnd".to_string(),
                "notifications".to_string(),
            ],
            widget_config: HashMap::new(),
            notification_rules: Vec::new(),
            scripts: Vec::new(),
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

pub fn css_path() -> PathBuf {
    config_path().parent().unwrap().join("theme.css")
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

// Global config snapshot: read from click handlers and script hooks that
// live below the widget layer; updated on startup and reload.
static GLOBAL: std::sync::RwLock<Option<Config>> = std::sync::RwLock::new(None);

pub fn current() -> Config {
    GLOBAL.read().unwrap().clone().unwrap_or_default()
}

pub fn set_current(cfg: &Config) {
    *GLOBAL.write().unwrap() = Some(cfg.clone());
}

pub fn notification_rule(param: &NotifyParams) -> Option<DeliveryRule> {
    let config = GLOBAL.read().unwrap();
    config
        .as_ref()?
        .notification_rules
        .iter()
        .find(|rule| {
            !rule.app.is_empty() && (rule.app == param.name_id || rule.app == param.app_name)
        })
        .map(|rule| rule.delivery)
}

/// Daemon state persistence (DnD flag), a file-based replacement for
/// swaync's gsettings key.
fn state_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("yfiton").join("state.json"))
}

pub fn load_dnd() -> bool {
    let Some(path) = state_path() else {
        return false;
    };
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .and_then(|v| v.get("dnd").and_then(|d| d.as_bool()))
        .unwrap_or(false)
}

pub fn save_dnd(dnd: bool) {
    let Some(path) = state_path() else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, format!("{{\"dnd\": {dnd}}}"));
}

pub fn load_app_mutes() -> HashMap<String, i64> {
    state_path()
        .and_then(|path| std::fs::read(path.with_file_name("app-mutes.json")).ok())
        .and_then(|data| serde_json::from_slice(&data).ok())
        .unwrap_or_default()
}

pub fn save_app_mutes(mutes: &HashMap<String, i64>) -> std::io::Result<()> {
    let Some(path) = state_path() else {
        return Ok(());
    };
    let path = path.with_file_name("app-mutes.json");
    let temp = path.with_extension("json.tmp");
    std::fs::create_dir_all(path.parent().unwrap())?;
    std::fs::write(&temp, serde_json::to_vec(mutes)?)?;
    std::fs::rename(temp, path)
}
