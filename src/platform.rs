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
