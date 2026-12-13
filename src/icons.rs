//! Icon resolution, ported from swaync's functions.vala + notification.vala:
//! image-data > image-path (file/theme-icon) > icon-data, with fallback to
//! app_icon / desktop-entry icon / image-missing.

use gtk4 as gtk;
use gtk4::gdk;
use gtk4::glib;
use gtk4::prelude::*;

use crate::config::ImageVisibility;
use crate::params::{ImageData, NotifyParams};

pub fn add_notification_icon_fallbacks(theme: &gtk::IconTheme) {
    gtk::gio::resources_register_include!("yfiton.gresource")
        .expect("register bundled notification icons");
    theme.add_resource_path("/io/github/pajecawav/yfiton/icons");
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
    let source_row = (w as usize).checked_mul(src_bpp)?;
    let source_len = ((h - 1) as usize)
        .checked_mul(src_stride)?
        .checked_add(source_row)?;
    if src_stride < source_row || d.data.len() < source_len {
        return None;
    }
    let output_row = (w as usize).checked_mul(4)?;
    let mut out = vec![0u8; output_row.checked_mul(h as usize)?];
    for y in 0..h as usize {
        for x in 0..w as usize {
            let src = y * src_stride + x * src_bpp;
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
        output_row,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[gtk4::test]
    fn notification_bells_resolve_without_a_system_icon_theme() {
        let theme = gtk::IconTheme::new();
        theme.set_search_path(&[]);
        theme.set_resource_path(&[]);
        theme.set_theme_name(Some("yfiton-test-no-icons"));
        add_notification_icon_fallbacks(&theme);

        for name in [
            "preferences-system-notifications-symbolic",
            "notifications-disabled-symbolic",
        ] {
            assert!(theme.has_icon(name), "missing {name}");
            let icon = theme.lookup_icon(
                name,
                &[],
                16,
                1,
                gtk::TextDirection::Ltr,
                gtk::IconLookupFlags::empty(),
            );
            assert!(icon.is_symbolic(), "{name} cannot be recolored");
            let file = icon.file().expect("expected an icon file");
            assert!(
                file.uri()
                    .starts_with("resource:///io/github/pajecawav/yfiton/icons/")
            );
        }
    }
}
