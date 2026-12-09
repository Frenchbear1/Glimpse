//! Small OS helpers used by the UI windows (with no-op fallbacks off Windows).

use std::path::{Path, PathBuf};

pub fn open_folder(p: &Path) {
    let _ = std::fs::create_dir_all(p);
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer").arg(p).spawn();
    #[cfg(not(windows))]
    let _ = std::process::Command::new("xdg-open").arg(p).spawn();
}

pub fn show_in_folder(p: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("explorer")
            .raw_arg(format!("/select,\"{}\"", p.display()))
            .spawn();
    }
    #[cfg(not(windows))]
    if let Some(d) = p.parent() {
        open_folder(d);
    }
}

pub fn save_dialog(dir: &Path, name: &str) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        rfd::FileDialog::new()
            .set_directory(dir)
            .set_file_name(name)
            .add_filter("PNG image", &["png"])
            .add_filter("JPEG image", &["jpg", "jpeg"])
            .save_file()
    }
    #[cfg(not(windows))]
    {
        Some(dir.join(name))
    }
}

pub fn open_dialog(dir: &Path) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        rfd::FileDialog::new()
            .set_directory(dir)
            .add_filter("Images", &["png", "jpg", "jpeg", "bmp", "gif", "webp"])
            .pick_file()
    }
    #[cfg(not(windows))]
    {
        let _ = dir;
        None
    }
}

pub fn pick_folder(dir: &Path) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        rfd::FileDialog::new().set_directory(dir).pick_folder()
    }
    #[cfg(not(windows))]
    {
        let _ = dir;
        None
    }
}

/// Work-area size of the primary monitor in logical points, plus the display scale factor.
pub fn screen_metrics() -> (f32, f32, f32) {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::UI::HiDpi::*;
        use windows::Win32::UI::WindowsAndMessaging::*;
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let dpi = GetDpiForSystem().max(96) as f32;
        let s = dpi / 96.0;
        let mut wa = windows::Win32::Foundation::RECT::default();
        let ok = SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut wa as *mut _ as *mut std::ffi::c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok();
        if ok {
            return (
                (wa.right - wa.left) as f32 / s,
                (wa.bottom - wa.top) as f32 / s,
                s,
            );
        }
        (
            GetSystemMetrics(SM_CXSCREEN) as f32 / s,
            GetSystemMetrics(SM_CYSCREEN) as f32 / s,
            s,
        )
    }
    #[cfg(not(windows))]
    (1600.0, 900.0, 1.0)
}

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

pub fn autostart_enabled() -> bool {
    #[cfg(windows)]
    unsafe {
        use windows::core::PCWSTR;
        use windows::Win32::System::Registry::*;
        let key = crate::win::gdi::wide(RUN_KEY);
        let val = crate::win::gdi::wide("Glimpse");
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(val.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            None,
            None,
        )
        .is_ok()
    }
    #[cfg(not(windows))]
    {
        let _ = RUN_KEY;
        false
    }
}

pub fn set_autostart(on: bool) {
    #[cfg(windows)]
    unsafe {
        use windows::core::PCWSTR;
        use windows::Win32::System::Registry::*;
        let key = crate::win::gdi::wide(RUN_KEY);
        let val = crate::win::gdi::wide("Glimpse");
        if on {
            let Ok(exe) = std::env::current_exe() else {
                return;
            };
            let cmd = crate::win::gdi::wide(&format!("\"{}\" --daemon", exe.display()));
            let _ = RegSetKeyValueW(
                HKEY_CURRENT_USER,
                PCWSTR(key.as_ptr()),
                PCWSTR(val.as_ptr()),
                REG_SZ.0,
                Some(cmd.as_ptr() as *const std::ffi::c_void),
                (cmd.len() * 2) as u32,
            );
        } else {
            let _ = RegDeleteKeyValueW(
                HKEY_CURRENT_USER,
                PCWSTR(key.as_ptr()),
                PCWSTR(val.as_ptr()),
            );
        }
    }
    #[cfg(not(windows))]
    let _ = on;
}

/// Makes the native title bar match the app (dark, same colour as the top of the window),
/// so the window looks like one piece instead of having a white strip on top. Windows 11.
pub fn style_titlebar(cc: &eframe::CreationContext<'_>, rgb: u32) {
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows::Win32::Foundation::{BOOL, COLORREF, HWND};
        use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};
        let Ok(h) = cc.window_handle() else { return };
        let RawWindowHandle::Win32(w) = h.as_raw() else {
            return;
        };
        let hwnd = HWND(w.hwnd.get() as *mut std::ffi::c_void);
        let bgr = |c: u32| COLORREF(((c >> 16) & 0xff) | (c & 0xff00) | ((c & 0xff) << 16));
        unsafe {
            let dark = BOOL(1);
            let set = |attr: i32, v: *const std::ffi::c_void, n: u32| {
                let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(attr), v, n);
            };
            set(20, &dark as *const _ as _, 4); // DWMWA_USE_IMMERSIVE_DARK_MODE
            let cap = bgr(rgb);
            set(35, &cap as *const _ as _, 4); // DWMWA_CAPTION_COLOR
            set(34, &cap as *const _ as _, 4); // DWMWA_BORDER_COLOR
            let text = bgr(0x9AA0AB);
            set(36, &text as *const _ as _, 4); // DWMWA_TEXT_COLOR
        }
    }
    #[cfg(not(windows))]
    let _ = (cc, rgb);
}

/// Is this combination already registered by another program (or Windows)?
pub fn hotkey_taken(mods: u32, vk: u32) -> bool {
    #[cfg(windows)]
    return crate::win::keys::taken_by_other_app(mods, vk);
    #[cfg(not(windows))]
    {
        let _ = (mods, vk);
        false
    }
}

pub fn start_recording(ctx: &eframe::egui::Context) {
    #[cfg(windows)]
    crate::win::keys::start_recording(ctx);
    #[cfg(not(windows))]
    let _ = ctx;
}

pub fn stop_recording() {
    #[cfg(windows)]
    crate::win::keys::stop_recording();
}

/// `Some(Some(combo))` when a combination was pressed, `Some(None)` when cancelled.
pub fn take_recorded() -> Option<Option<String>> {
    #[cfg(windows)]
    return crate::win::keys::take_recorded().map(|r| match r {
        crate::win::keys::Recorded::Combo(s) => Some(s),
        crate::win::keys::Recorded::Cancelled => None,
    });
    #[cfg(not(windows))]
    None
}

/// Is a Windows key held right now? (egui doesn't report it as a modifier.)
pub fn win_key_down() -> bool {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::UI::Input::KeyboardAndMouse::*;
        let d = |v: VIRTUAL_KEY| (GetAsyncKeyState(v.0 as i32) as u16 & 0x8000) != 0;
        d(VK_LWIN) || d(VK_RWIN)
    }
    #[cfg(not(windows))]
    false
}

/// Modifier keys held right now while recording a shortcut (MOD_* flags).
pub fn live_mods() -> u32 {
    #[cfg(windows)]
    return crate::win::keys::live_mods();
    #[cfg(not(windows))]
    0
}

/// Plays the capture sound: the chosen file (wav / mp3 / wma…), or the built-in click.
pub fn play_capture_sound(file: Option<&Path>) {
    #[cfg(windows)]
    {
        match file.filter(|f| f.is_file()) {
            Some(f) => unsafe {
                use windows::core::PCWSTR;
                use windows::Win32::Media::Multimedia::mciSendStringW;
                let send = |cmd: String| {
                    let w = crate::win::gdi::wide(&cmd);
                    mciSendStringW(
                        PCWSTR(w.as_ptr()),
                        None,
                        windows::Win32::Foundation::HWND::default(),
                    )
                };
                let _ = send("close glimpse_snd".into());
                let _ = send(format!(
                    "open \"{}\" type mpegvideo alias glimpse_snd",
                    f.display()
                ));
                let _ = send("play glimpse_snd from 0".into());
            },
            None => crate::win::popup::play_shutter(),
        }
    }
    #[cfg(not(windows))]
    let _ = file;
}

pub fn pick_sound(dir: &Path) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        rfd::FileDialog::new()
            .set_directory(dir)
            .add_filter("Sounds", &["wav", "mp3", "wma", "m4a", "aac"])
            .pick_file()
    }
    #[cfg(not(windows))]
    {
        let _ = dir;
        None
    }
}
