//! Minimal .desktop entry lookup (Name/Icon), a replacement for GLib's
//! DesktopAppInfo which is not exposed by the gio 0.22 bindings.
//! Search order follows the XDG data dir spec, mirroring swaync's
//! DesktopAppInfo usage (display name + icon only).

use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct DesktopEntry {
    pub display_name: String,
    pub icon: Option<String>,
}

/// Look up `<entry>.desktop` in the XDG application dirs.
/// `entry` must already have the `.desktop` suffix stripped.
pub fn lookup(entry: &str) -> Option<DesktopEntry> {
    let file = find_desktop_file(entry)?;
    let content = std::fs::read_to_string(file).ok()?;
    parse(&content)
}

fn application_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(xdh) = std::env::var_os("XDG_DATA_HOME") {
        dirs.push(PathBuf::from(xdh).join("applications"));
    } else if let Some(home) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(home).join(".local/share/applications"));
    }
    if let Some(xdd) = std::env::var_os("XDG_DATA_DIRS") {
        for d in std::env::split_paths(&xdd) {
            dirs.push(d.join("applications"));
        }
    }
    // System paths are always consulted: the lookup is read-only and safe
    // even under a scrubbed XDG_DATA_DIRS (headless test rigs).
    dirs.push(PathBuf::from("/usr/local/share/applications"));
    dirs.push(PathBuf::from("/usr/share/applications"));
    dirs
}

fn find_desktop_file(entry: &str) -> Option<PathBuf> {
    let name = if entry.ends_with(".desktop") {
        entry.to_string()
    } else {
        format!("{entry}.desktop")
    };
    for dir in application_dirs() {
        let candidate = dir.join(&name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn parse(content: &str) -> Option<DesktopEntry> {
    let mut in_entry = false;
    let mut display_name = None;
    let mut icon = None;
    for line in content.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line.eq_ignore_ascii_case("[desktop entry]");
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key.trim() {
            "Name" => display_name = Some(value.trim().to_string()),
            "Icon" => icon = Some(value.trim().to_string()),
            _ => {}
        }
    }
    display_name.map(|n| DesktopEntry {
        display_name: n,
        icon,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_name_and_icon() {
        let entry =
            parse("[Desktop Entry]\nType=Application\nName=Firefox\nIcon=firefox\nExec=firefox\n")
                .unwrap();
        assert_eq!(entry.display_name, "Firefox");
        assert_eq!(entry.icon.as_deref(), Some("firefox"));
    }

    #[test]
    fn ignores_other_sections() {
        let entry = parse("[Other]\nName=Wrong\n[Desktop Entry]\nName=Right\n").unwrap();
        assert_eq!(entry.display_name, "Right");
    }

    #[test]
    fn missing_name_is_none() {
        assert!(parse("[Desktop Entry]\nIcon=x\n").is_none());
    }
}
