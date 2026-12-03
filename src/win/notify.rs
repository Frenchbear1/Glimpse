//! Windows toast notifications ("Screenshot copied" with a preview and Edit / Delete buttons).
//!
//! Glimpse is a plain exe (not a Store package), so it registers:
//!  * an AppUserModelID under HKCU so Windows will show its toasts (with name + icon), and
//!  * a `glimpse:` URL protocol so the toast buttons can launch `Glimpse.exe glimpse:edit?…`.
//!
//! Both live under HKCU and are refreshed every time the tray service starts.

use super::gdi::wide;
use std::path::{Path, PathBuf};
use windows::core::{HSTRING, PCWSTR};
use windows::Data::Xml::Dom::XmlDocument;
use windows::Win32::System::Registry::*;
use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};

pub const AUMID: &str = "Glimpse.Screenshot";

fn set_str(key: &str, name: Option<&str>, value: &str) {
    let k = wide(key);
    let v = wide(value);
    let n = name.map(wide);
    unsafe {
        let _ = RegSetKeyValueW(
            HKEY_CURRENT_USER,
            PCWSTR(k.as_ptr()),
            n.as_ref()
                .map(|n| PCWSTR(n.as_ptr()))
                .unwrap_or(PCWSTR::null()),
            REG_SZ.0,
            Some(v.as_ptr() as *const std::ffi::c_void),
            (v.len() * 2) as u32,
        );
    }
}

/// Registers the toast identity and the `glimpse:` protocol for the current exe.
pub fn register() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let icon = crate::config::app_dir().join("icon.png");
    let _ = std::fs::write(&icon, crate::icon::PNG);

    let base = format!(r"Software\Classes\AppUserModelId\{AUMID}");
    set_str(&base, Some("DisplayName"), "Glimpse");
    set_str(&base, Some("IconUri"), &icon.to_string_lossy());
    set_str(&base, Some("IconBackgroundColor"), "FF1C1F26");

    set_str(r"Software\Classes\glimpse", None, "URL:Glimpse");
    set_str(r"Software\Classes\glimpse", Some("URL Protocol"), "");
    set_str(
        r"Software\Classes\glimpse\DefaultIcon",
        None,
        &format!("\"{}\",0", exe.display()),
    );
    set_str(
        r"Software\Classes\glimpse\shell\open\command",
        None,
        &format!("\"{}\" \"%1\"", exe.display()),
    );
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// Percent-encodes everything except unreserved characters.
pub fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn file_uri(p: &Path) -> String {
    format!("file:///{}", p.to_string_lossy().replace('\\', "/"))
}

/// A small 2:1 preview (top of the image for tall scrolling captures) for the toast.
pub fn write_preview(img: &image::RgbaImage) -> Option<PathBuf> {
    let dir = std::env::temp_dir().join("Glimpse");
    let _ = std::fs::create_dir_all(&dir);
    // keep the folder from growing: drop old previews
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            let old = e
                .metadata()
                .and_then(|m| m.modified())
                .map(|t| t.elapsed().map(|d| d.as_secs() > 3600).unwrap_or(false))
                .unwrap_or(false);
            if old && e.file_name().to_string_lossy().starts_with("preview-") {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    let (w, h) = img.dimensions();
    let ch = h.min((w / 2).max(1));
    let top = image::imageops::crop_imm(img, 0, 0, w, ch).to_image();
    let tw = 728u32.min(w).max(1);
    let th = ((ch as f32 / w as f32) * tw as f32).max(1.0) as u32;
    let small = image::imageops::thumbnail(&top, tw, th);
    let p = dir.join(format!(
        "preview-{}-{}.png",
        std::process::id(),
        chrono::Local::now().timestamp_millis()
    ));
    small.save(&p).ok()?;
    Some(p)
}

/// Shows "Screenshot copied" with a preview and Edit / Delete buttons.
pub fn show_capture(
    file: &Path,
    preview: Option<&Path>,
    dims: (u32, u32),
    copied: bool,
    saved: bool,
) -> windows::core::Result<()> {
    let enc = url_encode(&file.to_string_lossy());
    let title = match (copied, saved) {
        (true, _) => "Screenshot copied to clipboard",
        (false, true) => "Screenshot saved",
        _ => "Screenshot taken",
    };
    let sub = if saved {
        format!(
            "{} × {} · saved as {}",
            dims.0,
            dims.1,
            file.file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default()
        )
    } else {
        format!("{} × {}", dims.0, dims.1)
    };
    let img = preview
        .map(|p| {
            format!(
                r#"<image placement="hero" src="{}"/>"#,
                xml_escape(&file_uri(p))
            )
        })
        .unwrap_or_default();
    let xml = format!(
        r#"<toast launch="glimpse:edit?{enc}" activationType="protocol">
  <visual>
    <binding template="ToastGeneric">
      <text>{}</text>
      <text>{}</text>
      {img}
    </binding>
  </visual>
  <actions>
    <action content="Edit" activationType="protocol" arguments="glimpse:edit?{enc}"/>
    <action content="Delete" activationType="protocol" arguments="glimpse:delete?{enc}"/>
  </actions>
</toast>"#,
        xml_escape(title),
        xml_escape(&sub),
    );
    show_xml(&xml)
}

pub fn show_simple(title: &str, body: &str) -> windows::core::Result<()> {
    let xml = format!(
        r#"<toast><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text></binding></visual></toast>"#,
        xml_escape(title),
        xml_escape(body)
    );
    show_xml(&xml)
}

fn show_xml(xml: &str) -> windows::core::Result<()> {
    unsafe {
        let _ = windows::Win32::System::WinRT::RoInitialize(
            windows::Win32::System::WinRT::RO_INIT_MULTITHREADED,
        );
    }
    let doc = XmlDocument::new()?;
    doc.LoadXml(&HSTRING::from(xml))?;
    let toast = ToastNotification::CreateToastNotification(&doc)?;
    let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(AUMID))?;
    notifier.Show(&toast)
}

/// Handles `glimpse:edit?…` / `glimpse:delete?…` from toast buttons.
pub fn handle_url(url: &str) {
    let rest = url.trim_start_matches("glimpse:").trim_start_matches("//");
    let (verb, arg) = rest.split_once('?').unwrap_or((rest, ""));
    let path = PathBuf::from(url_decode(arg));
    match verb.trim_end_matches('/') {
        "edit" => {
            if path.is_file() {
                let cfg = crate::config::load();
                // Only treat it as "already saved" when it lives in the screenshots folder.
                let saved = path.starts_with(&cfg.save_dir).then(|| path.clone());
                crate::editor::run(Some(path), saved);
            }
        }
        "delete" => {
            if path.is_file() {
                let _ = std::fs::remove_file(&path);
                let _ = show_simple(
                    "Screenshot deleted",
                    "It's still on your clipboard until you copy something else.",
                );
            }
        }
        _ => {}
    }
}
