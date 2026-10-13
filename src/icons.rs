//! Icon resolution, ported from swaync's functions.vala + notification.vala:
//! image-data > image-path (file/theme-icon) > icon-data, with fallback to
//! app_icon / desktop-entry icon / image-missing.

use gtk4 as gtk;
use gtk4::gdk;
use gtk4::glib;
use gtk4::prelude::*;

use crate::config::ImageVisibility;
use crate::params::{ImageData, NotifyParams};

/// Put a themed symbolic icon on a button; fall back to a text glyph when
/// the icon theme lacks it (headless rigs, minimal icon themes).
pub fn button_icon(btn: &impl gtk4::prelude::IsA<gtk::Button>, icon: &str, fallback: &str) {
    let b = btn.as_ref();
    let has = gdk::Display::default()
        .map(|d| gtk::IconTheme::for_display(&d).has_icon(icon))
        .unwrap_or(false);
    if has {
        b.set_icon_name(icon);
    } else {
        b.set_label(fallback);
    }
}

/// Convert spec image-data (pixbuf-style RGB/RGBA, non-premultiplied,
/// rowstrided) into a GdkTexture. gdk MemoryFormat::R8G8B8A8_PREMULTIPLIED
/// matches the pixbuf byte order, so we only premultiply and repack rows.
pub fn texture_from_image_data(d: &ImageData) -> Option<gdk::MemoryTexture> {
    let (w, h) = (d.width, d.height);
    if w <= 0 || h <= 0 || d.bits_per_sample != 8 {
        return None;
    }
    let src_bpp = match d.channels {
        3 => 3usize,
        4 => 4,
        _ => return None,
    };
    let src_stride = if d.rowstride > 0 {
        d.rowstride as usize
    } else {
        w as usize * src_bpp
    };
    let mut out = vec![0u8; w as usize * h as usize * 4];
    for y in 0..h as usize {
        for x in 0..w as usize {
            let src = y * src_stride + x * src_bpp;
            if src + src_bpp > d.data.len() {
                return None;
            }
            let (r, g, b, a) = match src_bpp {
                3 => (d.data[src], d.data[src + 1], d.data[src + 2], 255u8),
                _ => (
                    d.data[src],
                    d.data[src + 1],
                    d.data[src + 2],
                    d.data[src + 3],
                ),
            };
            let dst = (y * w as usize + x) * 4;
            out[dst] = mul(r, a);
            out[dst + 1] = mul(g, a);
            out[dst + 2] = mul(b, a);
            out[dst + 3] = a;
        }
    }
    let bytes = glib::Bytes::from_owned(out);
    Some(gdk::MemoryTexture::new(
        w,
        h,
        gdk::MemoryFormat::R8g8b8a8Premultiplied,
        &bytes,
        w as usize * 4,
    ))
}

#[inline]
fn mul(c: u8, a: u8) -> u8 {
    ((c as u16 * a as u16) / 255) as u8
}

fn set_image_uri(img: &gtk::Image, uri: &str, file_exists: bool, is_theme_icon: bool) {
    const URI_PREFIX: &str = "file://";
    let is_uri = uri.len() >= URI_PREFIX.len() && &uri[..URI_PREFIX.len()] == URI_PREFIX;

    if !is_theme_icon && (is_uri || file_exists) {
        let path = if is_uri {
            &uri[URI_PREFIX.len()..]
        } else {
            uri
        };
        let path = crate::params::unescape_uri(path);
        let file = gtk::gio::File::for_path(&path);
        if let Ok(texture) = gdk::Texture::from_file(&file) {
            img.set_paintable(Some(&texture));
            return;
        }
    }

    if img.storage_type() == gtk::ImageType::Empty
        && let Some(display) = gdk::Display::default()
    {
        let theme = gtk::IconTheme::for_display(&display);
        if theme.has_icon(uri) {
            img.set_icon_name(Some(uri));
        }
    }
}

fn uri_exists(uri: &str) -> (bool, bool) {
    // returns (exists, is_theme_icon)
    let path = uri.strip_prefix("file://").unwrap_or(uri);
    if std::path::Path::new(&crate::params::unescape_uri(path)).exists() {
        return (true, false);
    }
    if let Some(display) = gdk::Display::default() {
        let theme = gtk::IconTheme::for_display(&display);
        if theme.has_icon(uri) {
            return (true, true);
        }
    }
    (false, false)
}

/// Set the notification main image with swaync's priority chain.
pub fn set_notification_image(img: &gtk::Image, param: &NotifyParams, visibility: ImageVisibility) {
    if visibility == ImageVisibility::Never {
        img.set_visible(false);
        return;
    }

    let desktop_icon = param
        .desktop_entry_info
        .as_ref()
        .and_then(|e| e.icon.clone());

    // Main image priority: image-data > image-path > icon-data
    if let Some(data) = param.image_data.as_ref() {
        if let Some(tex) = texture_from_image_data(data) {
            img.set_paintable(Some(&tex));
        }
    } else if let Some(path) = param.image_path.as_ref().filter(|p| !p.is_empty()) {
        let (exists, theme) = uri_exists(path);
        if exists {
            set_image_uri(img, path, exists, theme);
        }
    } else if let Some(data) = param.icon_data.as_ref()
        && let Some(tex) = texture_from_image_data(data)
    {
        img.set_paintable(Some(&tex));
    }

    if img.storage_type() == gtk::ImageType::Empty {
        // Fallbacks: app_icon > desktop-entry icon > image-missing
        let app_icon = param.app_icon.as_str();
        if !app_icon.is_empty() {
            let (exists, _) = uri_exists(app_icon);
            set_image_uri(img, app_icon, exists, false);
        } else if let Some(icon) = desktop_icon.as_ref() {
            if std::path::Path::new(icon).is_absolute() {
                let file = gtk::gio::File::for_path(icon);
                if let Ok(texture) = gdk::Texture::from_file(&file) {
                    img.set_paintable(Some(&texture));
                }
            } else {
                img.set_icon_name(Some(icon));
            }
        } else if visibility == ImageVisibility::Always {
            img.set_icon_name(Some("image-missing"));
        } else {
            img.set_visible(false);
        }
    }
}
