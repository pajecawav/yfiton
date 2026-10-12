//! NotifyParams: full freedesktop notification-spec parameter parsing,
//! ported one-to-one from swaync's notiModel.vala.

use std::collections::HashMap;

use zbus::zvariant::Value;

use crate::desktop::{self, DesktopEntry};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Urgency {
    Low,
    #[default]
    Normal,
    Critical,
}

impl Urgency {
    fn from_value(v: u8) -> Self {
        match v {
            0 => Urgency::Low,
            2 => Urgency::Critical,
            _ => Urgency::Normal,
        }
    }

    pub fn css_class(&self) -> &'static str {
        // swaync-compatible urgency class names (user themes target these)
        match self {
            Urgency::Low => "low",
            Urgency::Normal => "normal",
            Urgency::Critical => "critical",
        }
    }
}

/// Raw image data from the spec: (iiibiiay)
#[derive(Debug, Clone)]
pub struct ImageData {
    pub width: i32,
    pub height: i32,
    pub rowstride: i32,
    /// Kept for the CC history view (milestone 4) and spec parity.
    #[allow(dead_code)]
    pub has_alpha: bool,
    pub bits_per_sample: i32,
    pub channels: i32,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct Action {
    pub identifier: String,
    pub text: String,
}

/// Port of swaync's NotifyParams: everything the UI needs about a
/// notification, with all spec hints parsed up front.
#[derive(Debug, Clone)]
pub struct NotifyParams {
    pub applied_id: u32,
    pub app_name: String,
    #[allow(dead_code)] // used by the CC history (milestone 4)
    /// Kept for the CC history view (milestone 4) and spec parity.
    #[allow(dead_code)]
    pub replaces_id: u32,
    pub app_icon: String,
    pub summary: String,
    pub body: String,
    pub expire_timeout: i32,
    /// Epoch seconds; shown by the CC history view (milestone 4).
    #[allow(dead_code)]
    pub time: i64,

    pub default_action: Option<Action>,
    pub actions: Vec<Action>,
    pub inline_reply: Option<Action>,
    pub inline_reply_placeholder: Option<String>,

    // Hints
    pub action_icons: bool,
    pub image_data: Option<ImageData>,
    pub icon_data: Option<ImageData>,
    pub image_path: Option<String>,
    pub desktop_entry: Option<String>,
    pub category: String,
    pub sound_name: String,
    pub sound_file: String,
    pub resident: bool,
    pub transient: bool,
    pub urgency: Urgency,
    pub synchronous: Option<String>,
    /// Progress value hint (0..=100)
    pub value: Option<i32>,

    // swaync custom hints
    pub swaync_no_script: bool,
    pub swaync_bypass_dnd: bool,
    /// Raw string hints for the scripting environment (SWAYNC_HINT_*),
    /// image/icon data excluded like swaync does.
    pub hints_raw: Vec<(String, String)>,

    // Resolved
    pub desktop_entry_info: Option<DesktopEntry>,
    /// Grouping key (desktop_entry ?? app_name)
    pub name_id: String,
    pub display_name: String,
}

impl NotifyParams {
    #[allow(clippy::too_many_arguments)]
    pub fn parse(
        applied_id: u32,
        app_name: &str,
        replaces_id: u32,
        app_icon: &str,
        summary: &str,
        body: &str,
        actions: &[String],
        hints: &HashMap<String, Value<'_>>,
        expire_timeout: i32,
    ) -> Self {
        let mut p = Self {
            applied_id,
            app_name: app_name.to_owned(),
            replaces_id,
            app_icon: unescape_uri(app_icon),
            summary: summary.to_owned(),
            body: body.to_owned(),
            expire_timeout,
            time: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0),
            default_action: None,
            actions: Vec::new(),
            inline_reply: None,
            inline_reply_placeholder: None,
            action_icons: false,
            image_data: None,
            icon_data: None,
            image_path: None,
            desktop_entry: None,
            category: String::new(),
            sound_name: String::new(),
            sound_file: String::new(),
            resident: false,
            transient: false,
            urgency: Urgency::Normal,
            synchronous: None,
            value: None,
            swaync_no_script: false,
            swaync_bypass_dnd: false,
            hints_raw: Vec::new(),
            desktop_entry_info: None,
            name_id: String::new(),
            display_name: String::new(),
        };

        p.parse_hints(hints);
        p.hints_raw = hints
            .iter()
            .filter(|(k, _)| !k.contains("image") && !k.contains("icon"))
            .map(|(k, v)| (k.clone(), hint_value_to_string(v)))
            .collect();
        p.parse_actions(actions);
        p.resolve_desktop_entry();

        p.name_id = p
            .desktop_entry
            .clone()
            .unwrap_or_else(|| p.app_name.clone());
        let display_name = p
            .desktop_entry_info
            .as_ref()
            .map(|e| e.display_name.clone())
            .or_else(|| p.desktop_entry.clone().or_else(|| Some(p.app_name.clone())))
            .unwrap_or_default();
        p.display_name = if display_name.is_empty() {
            "Unknown".to_string()
        } else {
            display_name
        };

        p
    }

    /// Raw hints for the scripting environment.
    pub fn hints_for_scripts(&self) -> &[(String, String)] {
        &self.hints_raw
    }

    /// Transient / ignore-CC semantics from swaync:
    /// a notification that lives only as a floating popup.
    pub fn ignore_cc(&self) -> bool {
        self.transient
    }

    pub fn bypass_dnd(&self) -> bool {
        self.urgency == Urgency::Critical || self.swaync_bypass_dnd
    }

    fn parse_hints(&mut self, hints: &HashMap<String, Value<'_>>) {
        for (key, value) in hints {
            match key.as_str() {
                "SWAYNC_NO_SCRIPT" => self.swaync_no_script = bool_ish(value),
                "SWAYNC_BYPASS_DND" => self.swaync_bypass_dnd = bool_ish(value),
                "value" => {
                    if let Value::I32(v) = value {
                        self.value = Some((*v).clamp(0, 100));
                    }
                }
                "synchronous" | "private-synchronous" | "x-canonical-private-synchronous" => {
                    if let Value::Str(s) = value {
                        self.synchronous = Some(s.to_string());
                    }
                }
                "action-icons" => self.action_icons = bool_ish(value),
                "image-data" | "image_data" => {
                    if self.image_data.is_none() {
                        self.image_data = parse_image_data(value);
                    }
                }
                "icon_data" => {
                    if self.icon_data.is_none() {
                        self.icon_data = parse_image_data(value);
                    }
                }
                "image-path" | "image_path" => {
                    if let Value::Str(s) = value {
                        self.image_path = Some(unescape_uri(s));
                    }
                }
                "desktop-entry" => {
                    if let Value::Str(s) = value {
                        self.desktop_entry = Some(s.to_string());
                    }
                }
                "category" => {
                    if let Value::Str(s) = value {
                        self.category = s.to_string();
                    }
                }
                "sound-name" => {
                    if let Value::Str(s) = value {
                        self.sound_name = s.to_string();
                    }
                }
                "sound-file" => {
                    if let Value::Str(s) = value {
                        self.sound_file = s.to_string();
                    }
                }
                "resident" => self.resident = bool_ish(value),
                "transient" => self.transient = bool_ish(value),
                "urgency" => {
                    if let Value::U8(b) = value {
                        self.urgency = Urgency::from_value(*b);
                    }
                }
                "x-kde-reply-placeholder-text" => {
                    if let Value::Str(s) = value {
                        self.inline_reply_placeholder = Some(s.to_string());
                    }
                }
                _ => {}
            }
        }
    }

    fn parse_actions(&mut self, actions: &[String]) {
        if actions.len() <= 1 || !actions.len().is_multiple_of(2) {
            return;
        }
        let mut parsed = Vec::new();
        for pair in actions.chunks(2) {
            let action = Action {
                identifier: pair[0].clone(),
                text: pair[1].clone(),
            };
            match action.identifier.to_lowercase().as_str() {
                "default" => self.default_action = Some(action),
                "inline-reply" => {
                    self.inline_reply = Some(Action {
                        text: if action.text.is_empty() {
                            "Reply".to_string()
                        } else {
                            action.text
                        },
                        ..action
                    });
                }
                _ => parsed.push(action),
            }
        }
        self.actions = parsed;
    }

    fn resolve_desktop_entry(&mut self) {
        let mut entries: Vec<String> = Vec::new();
        if let Some(de) = &self.desktop_entry {
            let de = de.replace(".desktop", "");
            entries.push(de.clone());
            entries.push(de.to_lowercase());
        }
        if !self.app_name.is_empty() {
            let an = self.app_name.replace(".desktop", "");
            entries.push(an.clone());
            entries.push(an.to_lowercase());
        }
        for entry in entries {
            if let Some(info) = desktop::lookup(&entry) {
                self.desktop_entry_info = Some(info);
                break;
            }
        }
    }
}

fn hint_value_to_string(value: &Value<'_>) -> String {
    match value {
        Value::U8(v) => v.to_string(),
        Value::Bool(v) => v.to_string(),
        Value::I16(v) => v.to_string(),
        Value::U16(v) => v.to_string(),
        Value::I32(v) => v.to_string(),
        Value::U32(v) => v.to_string(),
        Value::I64(v) => v.to_string(),
        Value::U64(v) => v.to_string(),
        Value::F64(v) => v.to_string(),
        Value::Str(v) => v.to_string(),
        _ => "data".to_string(),
    }
}

fn bool_ish(value: &Value<'_>) -> bool {
    match value {
        Value::Bool(b) => *b,
        Value::I32(i) => *i == 1,
        Value::U32(u) => *u == 1,
        _ => false,
    }
}

fn parse_image_data(value: &Value<'_>) -> Option<ImageData> {
    // The spec passes (iiibiiay); GVariant structures arrive as Value::Structure.
    let Value::Structure(structure) = value else {
        return None;
    };
    let fields = structure.fields();
    if fields.len() != 7 {
        return None;
    }
    let get_i32 = |v: &Value<'_>| -> Option<i32> {
        match v {
            Value::I32(i) => Some(*i),
            _ => None,
        }
    };
    let width = get_i32(&fields[0])?;
    let height = get_i32(&fields[1])?;
    let rowstride = get_i32(&fields[2])?;
    let has_alpha = matches!(fields[3], Value::Bool(true));
    let bits_per_sample = get_i32(&fields[4])?;
    let channels = get_i32(&fields[5])?;
    let Value::Array(arr) = &fields[6] else {
        return None;
    };
    let data: Option<Vec<u8>> = arr
        .iter()
        .map(|v| match v {
            Value::U8(b) => Some(*b),
            _ => None,
        })
        .collect();
    let data = data?;
    Some(ImageData {
        width,
        height,
        rowstride,
        has_alpha,
        bits_per_sample,
        channels,
        data: data.to_vec(),
    })
}

/// Port of Vala's Uri.unescape_string (percent-decoding only).
pub fn unescape_uri(s: &str) -> String {
    fn hex(b: u8) -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    }

    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push(hi * 16 + lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use zbus::zvariant::Structure;

    fn hints<'a>(pairs: Vec<(&'a str, Value<'a>)>) -> HashMap<String, Value<'a>> {
        pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
    }

    #[test]
    fn urgency_from_byte() {
        assert_eq!(Urgency::from_value(0), Urgency::Low);
        assert_eq!(Urgency::from_value(1), Urgency::Normal);
        assert_eq!(Urgency::from_value(2), Urgency::Critical);
        assert_eq!(Urgency::from_value(9), Urgency::Normal);
    }

    #[test]
    fn parses_standard_hints() {
        let hs = hints(vec![
            ("urgency", Value::U8(2)),
            ("category", Value::Str("email.arrived".into())),
            ("desktop-entry", Value::Str("thunderbird".into())),
            ("transient", Value::Bool(true)),
            ("resident", Value::I32(1)),
            ("image-path", Value::Str("file:///tmp/a%20b.png".into())),
        ]);
        let p = NotifyParams::parse(1, "tb", 0, "", "Sum", "Body", &[], &hs, 0);
        assert_eq!(p.urgency, Urgency::Critical);
        assert_eq!(p.category, "email.arrived");
        assert_eq!(p.desktop_entry.as_deref(), Some("thunderbird"));
        assert!(p.transient);
        assert!(p.resident);
        assert_eq!(p.image_path.as_deref(), Some("file:///tmp/a b.png"));
        assert!(p.ignore_cc());
        assert!(p.bypass_dnd());
    }

    #[test]
    fn bypass_dnd_hint() {
        let hs = hints(vec![("SWAYNC_BYPASS_DND", Value::I32(1))]);
        let p = NotifyParams::parse(1, "x", 0, "", "s", "b", &[], &hs, 0);
        assert!(p.bypass_dnd());
    }

    #[test]
    fn actions_parsed() {
        let actions: Vec<String> = vec![
            "default".into(),
            "Open".into(),
            "inline-reply".into(),
            "".into(),
            "mail-reply".into(),
            "Reply to all".into(),
        ]
        .into_iter()
        .collect();
        let p = NotifyParams::parse(1, "x", 0, "", "s", "b", &actions, &HashMap::new(), 0);
        assert_eq!(p.default_action.as_ref().unwrap().text, "Open");
        let ir = p.inline_reply.as_ref().unwrap();
        assert_eq!(ir.text, "Reply");
        assert_eq!(ir.identifier, "inline-reply");
        assert_eq!(p.actions.len(), 1);
        assert_eq!(p.actions[0].identifier, "mail-reply");
    }

    #[test]
    fn odd_actions_dropped() {
        let actions = vec!["only".to_string()];
        let p = NotifyParams::parse(1, "x", 0, "", "s", "b", &actions, &HashMap::new(), 0);
        assert!(p.actions.is_empty());
        assert!(p.default_action.is_none());
    }

    #[test]
    fn image_data_structure() {
        // (iiibiiay) with a 1x1 RGBA image
        let structure =
            Structure::from((1i32, 1i32, 4i32, true, 8i32, 4i32, vec![255u8, 0, 0, 255]));
        let hs = hints(vec![("image-data", Value::Structure(structure))]);
        let p = NotifyParams::parse(1, "x", 0, "", "s", "b", &[], &hs, 0);
        let img = p.image_data.as_ref().unwrap();
        assert_eq!((img.width, img.height, img.channels), (1, 1, 4));
        assert!(img.has_alpha);
        assert_eq!(img.data, vec![255, 0, 0, 255]);
    }

    #[test]
    fn image_data_preferred_over_icon_data() {
        let mk = |v: u8| Structure::from((1i32, 1i32, 4i32, true, 8i32, 4i32, vec![v]));
        let hs = hints(vec![
            ("icon_data", Value::Structure(mk(7))),
            ("image-data", Value::Structure(mk(9))),
        ]);
        let p = NotifyParams::parse(1, "x", 0, "", "s", "b", &[], &hs, 0);
        assert_eq!(p.image_data.unwrap().data, vec![9]);
        assert_eq!(p.icon_data.unwrap().data, vec![7]);
    }

    #[test]
    fn synchronous_and_value() {
        let hs = hints(vec![
            (
                "x-canonical-private-synchronous",
                Value::Str("volume".into()),
            ),
            ("value", Value::I32(150)),
        ]);
        let p = NotifyParams::parse(1, "x", 0, "", "s", "b", &[], &hs, 0);
        assert_eq!(p.synchronous.as_deref(), Some("volume"));
        assert_eq!(p.value, Some(100)); // clamped
    }

    #[test]
    fn unescape() {
        assert_eq!(unescape_uri("a%20b%c3%a9"), "a bé");
        assert_eq!(unescape_uri("plain/path"), "plain/path");
        assert_eq!(unescape_uri("100%"), "100%");
    }
}
