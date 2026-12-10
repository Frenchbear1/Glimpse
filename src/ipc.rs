//! Talking to the tray daemon from the home/editor windows (simple posted window messages).

pub const DAEMON_CLASS: &str = "GlimpseDaemonWnd";

pub const BUILD: &str = env!("GLIMPSE_BUILD");

/// Window title of the tray service; includes the build so an outdated one can be spotted.
pub fn daemon_title() -> String {
    format!("Glimpse service {BUILD}")
}
#[allow(dead_code)]
pub const WM_APP_ACTION: u32 = 0x8000 + 10;
#[allow(dead_code)]
pub const WM_APP_RELOAD: u32 = 0x8000 + 11;
/// wParam 1 = pause global shortcuts (while the settings window records one), 0 = resume.
#[allow(dead_code)]
pub const WM_APP_PAUSE: u32 = 0x8000 + 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Action {
    Smart = 1,
    Scroll = 2,
    Full = 3,
    AllScreens = 4,
    LastRegion = 5,
    Home = 6,
    OpenFolder = 7,
    Quit = 8,
    Bar = 9,
    Window = 10,
    Element = 11,
    TestPopup = 12,
}

#[allow(dead_code)]
impl Action {
    pub fn from_u32(v: u32) -> Option<Action> {
        Some(match v {
            1 => Action::Smart,
            2 => Action::Scroll,
            3 => Action::Full,
            4 => Action::AllScreens,
            5 => Action::LastRegion,
            6 => Action::Home,
            7 => Action::OpenFolder,
            8 => Action::Quit,
            9 => Action::Bar,
            10 => Action::Window,
            11 => Action::Element,
            12 => Action::TestPopup,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            Action::Smart => "Region",
            Action::Window => "Window",
            Action::Element => "Element",
            Action::TestPopup => "Preview popup",
            Action::Scroll => "Scrolling capture",
            Action::Full => "Full screen",
            Action::AllScreens => "All monitors",
            Action::LastRegion => "Last region",
            Action::Home => "Open",
            Action::OpenFolder => "Open folder",
            Action::Quit => "Quit",
            Action::Bar => "Capture bar",
        }
    }
}

pub fn spawn_self(args: &[&str]) {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).args(args).spawn();
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::*;
    use windows::Win32::UI::WindowsAndMessaging::*;

    fn find() -> Option<HWND> {
        let cls: Vec<u16> = DAEMON_CLASS
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            FindWindowW(PCWSTR(cls.as_ptr()), PCWSTR::null())
                .ok()
                .filter(|h| !h.is_invalid())
        }
    }

    pub fn daemon_running() -> bool {
        find().is_some()
    }

    fn title_of(h: HWND) -> String {
        let mut buf = [0u16; 128];
        let n = unsafe { GetWindowTextW(h, &mut buf) }.max(0) as usize;
        String::from_utf16_lossy(&buf[..n])
    }

    /// Build id of the running tray service ("old" for builds before ids existed).
    pub fn daemon_build() -> Option<String> {
        let t = title_of(find()?);
        Some(
            t.strip_prefix("Glimpse service ")
                .map(|s| s.to_string())
                .unwrap_or_else(|| "old".into()),
        )
    }

    /// Closes whatever tray service is running and starts this build's.
    pub fn restart_daemon() {
        if let Some(h) = find() {
            unsafe {
                let _ = PostMessageW(h, WM_APP_ACTION, WPARAM(Action::Quit as usize), LPARAM(0));
            }
            for _ in 0..60 {
                std::thread::sleep(std::time::Duration::from_millis(50));
                if find().is_none() {
                    break;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
        let _ = ensure();
    }

    /// Is a tray service from *this* build running?
    pub fn current_daemon_running() -> bool {
        find().is_some_and(|h| title_of(h) == daemon_title())
    }

    /// If the tray service running is from an older (or different) Glimpse.exe, close it so
    /// this one can take over. Otherwise settings, popup changes etc. go to old code.
    pub fn stop_outdated_daemon() {
        let Some(h) = find() else { return };
        if title_of(h) == daemon_title() {
            return;
        }
        unsafe {
            let _ = PostMessageW(h, WM_APP_ACTION, WPARAM(Action::Quit as usize), LPARAM(0));
        }
        for _ in 0..60 {
            std::thread::sleep(std::time::Duration::from_millis(50));
            if find().is_none() {
                break;
            }
        }
        // let the old process release its single-instance lock
        std::thread::sleep(std::time::Duration::from_millis(300));
    }

    fn ensure() -> Option<HWND> {
        if let Some(h) = find() {
            return Some(h);
        }
        spawn_self(&["--daemon"]);
        for _ in 0..40 {
            std::thread::sleep(std::time::Duration::from_millis(50));
            if let Some(h) = find() {
                return Some(h);
            }
        }
        None
    }

    pub fn send(a: Action, delay_ms: u32) -> bool {
        let Some(h) = ensure() else { return false };
        unsafe {
            // Let the tray service bring its capture overlay to the front.
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            PostMessageW(
                h,
                WM_APP_ACTION,
                WPARAM(a as usize),
                LPARAM(delay_ms as isize),
            )
            .is_ok()
        }
    }

    pub fn reload() {
        if let Some(h) = find() {
            unsafe {
                let _ = PostMessageW(h, WM_APP_RELOAD, WPARAM(0), LPARAM(0));
            }
        }
    }

    pub fn start_daemon() {
        stop_outdated_daemon();
        let _ = ensure();
    }

    pub fn pause_hotkeys(p: bool) {
        send_pause(if p { 1 } else { 0 });
    }

    /// Temporarily drop the tray service's own registrations so a conflict check only sees
    /// *other* apps. `true` releases, `false` restores.
    pub fn hold_hotkeys(release: bool) {
        send_pause(if release { 2 } else { 3 });
    }

    fn send_pause(code: usize) {
        if let Some(h) = find() {
            unsafe {
                let mut res = 0usize;
                let _ = SendMessageTimeoutW(
                    h,
                    WM_APP_PAUSE,
                    WPARAM(code),
                    LPARAM(0),
                    SMTO_ABORTIFHUNG,
                    500,
                    Some(&mut res),
                );
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;
    pub fn daemon_running() -> bool {
        false
    }
    pub fn send(_a: Action, _delay_ms: u32) -> bool {
        false
    }
    pub fn reload() {}
    pub fn start_daemon() {}
    pub fn current_daemon_running() -> bool {
        false
    }
    pub fn stop_outdated_daemon() {}
    pub fn daemon_build() -> Option<String> {
        None
    }
    pub fn restart_daemon() {}
    pub fn pause_hotkeys(_p: bool) {}
    pub fn hold_hotkeys(_release: bool) {}
}

#[allow(unused_imports)]
pub use imp::*;
