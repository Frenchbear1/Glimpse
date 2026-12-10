//! The tray daemon: tray icon + global hotkeys, runs captures and hands results off.

use super::capture::{grab, list_windows, monitor_at_cursor, virtual_rect};
use super::gdi::wide;
use super::hud::{sleep_pump, Hud};
use super::overlay::{self, Mode};
use super::scroll;
use crate::config::{self, Config};
use crate::geom::Rect;
use crate::ipc::{self, Action, WM_APP_ACTION, WM_APP_PAUSE, WM_APP_RELOAD};
use image::RgbaImage;
use std::cell::RefCell;
use std::sync::Arc;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const WM_TRAY: u32 = WM_APP + 1;
const TRAY_ID: u32 = 1;

struct Daemon {
    icon: HICON,
    taskbar_created: u32,
}

thread_local! {
    static D: RefCell<Option<Daemon>> = const { RefCell::new(None) };
}

fn icon_from_png(size: i32) -> HICON {
    let img = image::load_from_memory(crate::icon::PNG)
        .map(|i| i.to_rgba8())
        .unwrap_or_else(|_| RgbaImage::from_pixel(1, 1, image::Rgba([80, 140, 255, 255])));
    let img = image::imageops::resize(
        &img,
        size as u32,
        size as u32,
        image::imageops::FilterType::Lanczos3,
    );
    let mut bgra = Vec::with_capacity((size * size * 4) as usize);
    for p in img.pixels() {
        bgra.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
    }
    let mask_stride = (((size + 15) / 16) * 2) as usize;
    let mask = vec![0u8; mask_stride * size as usize];
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        CreateIcon(hinst, size, size, 1, 32, mask.as_ptr(), bgra.as_ptr()).unwrap_or_default()
    }
}

fn tray_data(hwnd: HWND, icon: HICON) -> NOTIFYICONDATAW {
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ID,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        hIcon: icon,
        ..Default::default()
    };
    let tip = wide("Glimpse — click for the capture bar, right-click for more");
    for (i, c) in tip.iter().take(nid.szTip.len() - 1).enumerate() {
        nid.szTip[i] = *c;
    }
    nid
}

fn add_tray(hwnd: HWND, icon: HICON) {
    unsafe {
        let nid = tray_data(hwnd, icon);
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
    }
}

thread_local! {
    static BACKUP: RefCell<Vec<(i32, Action)>> = const { RefCell::new(Vec::new()) };
}

fn unregister_backup(hwnd: HWND) {
    BACKUP.with(|b| {
        for (id, _) in b.borrow_mut().drain(..) {
            unsafe {
                let _ = UnregisterHotKey(hwnd, id);
            }
        }
    });
}

/// Also registers every shortcut the classic way. If the keyboard hook works it swallows the
/// key first and these never fire; if the hook can't run on this PC, they take over.
fn register_backup(hwnd: HWND, cfg: &Config) {
    unregister_backup(hwnd);
    let mut list = Vec::new();
    let mut id = 0x100;
    for (a, _, keys) in cfg.hotkeys.entries() {
        for k in keys {
            if let Ok((m, vk)) = crate::hotkey::parse(k) {
                let ok = unsafe {
                    RegisterHotKey(
                        hwnd,
                        id,
                        windows::Win32::UI::Input::KeyboardAndMouse::HOT_KEY_MODIFIERS(m | 0x4000),
                        vk,
                    )
                    .is_ok()
                };
                if ok {
                    list.push((id, a));
                }
                id += 1;
            }
        }
    }
    BACKUP.with(|b| *b.borrow_mut() = list);
}

fn show_menu(hwnd: HWND) {
    let cfg = config::load();
    unsafe {
        let menu = CreatePopupMenu().unwrap_or_default();
        let delay = CreatePopupMenu().unwrap_or_default();
        let item = |m: HMENU, id: usize, text: &str| {
            let t = wide(text);
            let _ = AppendMenuW(m, MF_STRING, id, PCWSTR(t.as_ptr()));
        };
        let hk = |s: &str| {
            if s.is_empty() {
                String::new()
            } else {
                format!("\t{s}")
            }
        };
        item(
            menu,
            Action::Smart as usize,
            &format!(
                "Capture window or region{}",
                hk(&cfg.hotkeys.first(Action::Smart))
            ),
        );
        item(
            menu,
            Action::Scroll as usize,
            &format!(
                "Scrolling capture (whole page){}",
                hk(&cfg.hotkeys.first(Action::Scroll))
            ),
        );
        item(
            menu,
            Action::Full as usize,
            &format!("Full screen{}", hk(&cfg.hotkeys.first(Action::Full))),
        );
        item(
            menu,
            Action::AllScreens as usize,
            &format!("All monitors{}", hk(&cfg.hotkeys.first(Action::AllScreens))),
        );
        if cfg.last_region.is_some() {
            item(
                menu,
                Action::LastRegion as usize,
                &format!(
                    "Repeat last region{}",
                    hk(&cfg.hotkeys.first(Action::LastRegion))
                ),
            );
        }
        for s in [3usize, 5, 10] {
            item(
                delay,
                Action::Smart as usize | (s << 8),
                &format!("Window or region in {s} s"),
            );
        }
        for s in [3usize, 5, 10] {
            item(
                delay,
                Action::Full as usize | (s << 8),
                &format!("Full screen in {s} s"),
            );
        }
        let dl = wide("Delayed capture");
        let _ = AppendMenuW(menu, MF_POPUP, delay.0 as usize, PCWSTR(dl.as_ptr()));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        item(menu, Action::Home as usize, "Open Glimpse…");
        item(menu, Action::OpenFolder as usize, "Open screenshots folder");
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        item(menu, Action::Quit as usize, "Quit");
        let _ = SetMenuDefaultItem(menu, Action::Bar as u32, 0);

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
            pt.x,
            pt.y,
            0,
            hwnd,
            None,
        );
        let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        let cmd = cmd.0 as usize;
        if cmd != 0 {
            let a = cmd & 0xff;
            let secs = cmd >> 8;
            let _ = PostMessageW(
                hwnd,
                WM_APP_ACTION,
                WPARAM(a),
                LPARAM((secs * 1000) as isize),
            );
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let taskbar_created = D.with(|d| d.borrow().as_ref().map(|d| d.taskbar_created).unwrap_or(0));
    if msg == taskbar_created && msg != 0 {
        let icon = D.with(|d| d.borrow().as_ref().map(|d| d.icon).unwrap_or_default());
        add_tray(hwnd, icon);
        return LRESULT(0);
    }
    match msg {
        WM_HOTKEY => {
            // Backup path: only reached if the keyboard hook didn't already handle the key.
            let a = BACKUP.with(|b| {
                b.borrow()
                    .iter()
                    .find(|(id, _)| *id as usize == wp.0)
                    .map(|x| x.1)
            });
            if let (Some(a), false) = (a, super::keys::is_paused()) {
                let _ = PostMessageW(hwnd, WM_APP_ACTION, WPARAM(a as usize), LPARAM(0));
            }
            LRESULT(0)
        }
        WM_TRAY => {
            let ev = (lp.0 & 0xffff) as u32;
            match ev {
                WM_LBUTTONUP => {
                    let _ = PostMessageW(
                        hwnd,
                        WM_APP_ACTION,
                        WPARAM(Action::Smart as usize),
                        LPARAM(250),
                    );
                }
                WM_RBUTTONUP | WM_CONTEXTMENU => show_menu(hwnd),
                _ => {}
            }
            LRESULT(0)
        }
        WM_APP_RELOAD => {
            let cfg = config::load();
            super::popup::apply_settings(&cfg.popup);
            super::keys::set_bindings(&cfg);
            register_backup(hwnd, &cfg);
            LRESULT(0)
        }
        WM_APP_PAUSE => {
            // 1 = recording a shortcut (pause), 0 = resume,
            // 2 = briefly release registrations (settings checks for conflicts), 3 = restore.
            match wp.0 {
                1 => {
                    super::keys::set_paused(true);
                    unregister_backup(hwnd);
                }
                2 => unregister_backup(hwnd),
                _ => {
                    super::keys::set_paused(false);
                    register_backup(hwnd, &config::load());
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

pub fn run() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _mutex = CreateMutexW(None, true, w!("Local\\GlimpseDaemonMutex"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return;
        }
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let cls = wide(ipc::DAEMON_CLASS);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            lpszClassName: PCWSTR(cls.as_ptr()),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let title = wide(&ipc::daemon_title());
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            PCWSTR(cls.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            hinst,
            None,
        ) else {
            return;
        };
        let icon = icon_from_png(GetSystemMetrics(SM_CXSMICON).max(16));
        let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
        D.with(|d| {
            *d.borrow_mut() = Some(Daemon {
                icon,
                taskbar_created,
            })
        });
        add_tray(hwnd, icon);
        super::notify::register();
        // Keep "start with Windows" pointing at this exe (it may have been moved/renamed).
        if crate::platform::autostart_enabled() {
            crate::platform::set_autostart(true);
        }
        super::bar::init(hwnd);
        let cfg0 = config::load();
        super::keys::set_bindings(&cfg0);
        super::keys::start(hwnd);
        register_backup(hwnd, &cfg0);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.hwnd == hwnd && msg.message == WM_APP_ACTION {
                if let Some(a) = Action::from_u32(msg.wParam.0 as u32) {
                    run_action(hwnd, a, msg.lParam.0 as u64);
                }
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let nid = tray_data(hwnd, icon);
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        let _ = DestroyIcon(icon);
    }
}

fn run_action(hwnd: HWND, a: Action, delay_ms: u64) {
    let mut cfg = config::load();
    match a {
        Action::Bar => {
            // Print Screen: start the favourite tool straight away (with the bar on top to
            // switch), or just show the bar.
            match cfg.bar_starts.action() {
                Some(fav) if !super::bar::is_visible() => run_action(hwnd, fav, delay_ms),
                _ => super::bar::toggle(),
            }
            return;
        }
        Action::TestPopup => {
            super::popup::show_test(&cfg);
            return;
        }
        Action::Home => {
            ipc::spawn_self(&["--home"]);
            return;
        }
        Action::OpenFolder => {
            let _ = std::fs::create_dir_all(&cfg.save_dir);
            let _ = std::process::Command::new("explorer")
                .arg(&cfg.save_dir)
                .spawn();
            return;
        }
        Action::Quit => {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            return;
        }
        _ => {}
    }

    super::bar::hide();
    if delay_ms > 0 && delay_ms < 1000 {
        sleep_pump(delay_ms);
    } else if delay_ms >= 1000 {
        let hud = Hud::new();
        let secs = delay_ms.div_ceil(1000);
        for s in (1..=secs).rev() {
            hud.show(&format!("Capturing in {s}…"), monitor_at_cursor());
            sleep_pump(1000);
        }
        hud.hide();
        sleep_pump(150);
    }

    let mut switch: Option<(Action, u32)> = None;
    let result: Result<Option<(RgbaImage, Option<Rect>)>, String> = (|| match a {
        Action::Smart | Action::Window | Action::Element | Action::Scroll => {
            let mode = match a {
                Action::Window => Mode::Window,
                Action::Element => Mode::Element,
                Action::Scroll => Mode::Scroll,
                _ => Mode::Region,
            };
            let vr = virtual_rect();
            let wins = list_windows();
            let shot = grab(vr).ok_or("Screen capture failed")?;
            let with_bar = cfg.bar_during_capture;
            let outcome = overlay::select(&shot, vr, &wins, mode, cfg.show_magnifier, || {
                if with_bar {
                    super::bar::show_over_overlay();
                }
            });
            super::bar::hide();
            let sel = match outcome {
                overlay::Outcome::Selected(sel) => sel,
                overlay::Outcome::Cancelled => return Ok(None),
                overlay::Outcome::Switch(next, d) => {
                    switch = Some((next, d));
                    return Ok(None);
                }
            };
            if sel.mode == Mode::Scroll {
                drop(shot);
                sleep_pump(60);
                return match scroll::run(&sel, &cfg)? {
                    scroll::Outcome::Done(img) => Ok(Some((img, None))),
                    scroll::Outcome::Cancelled => Ok(None),
                };
            }
            let r = sel.rect.offset(-vr.x, -vr.y);
            let img =
                image::imageops::crop_imm(&shot, r.x as u32, r.y as u32, r.w as u32, r.h as u32)
                    .to_image();
            Ok(Some((img, sel.is_region.then_some(sel.rect))))
        }
        Action::Full => {
            let m = monitor_at_cursor();
            Ok(grab(m).map(|i| (i, None)))
        }
        Action::AllScreens => Ok(grab(virtual_rect()).map(|i| (i, None))),
        Action::LastRegion => {
            let r = cfg
                .last_region
                .ok_or("No region captured yet — drag a region first")?;
            let r = r
                .intersect(&virtual_rect())
                .ok_or("The last region is off-screen now")?;
            Ok(grab(r).map(|i| (i, Some(r))))
        }
        _ => Ok(None),
    })();

    match result {
        Ok(Some((img, region))) => {
            if let Some(r) = region {
                // Re-read so settings changed meanwhile aren't overwritten.
                let mut fresh = config::load();
                fresh.last_region = Some(r);
                config::save(&fresh);
                cfg.last_region = Some(r);
            }
            deliver(img, &cfg);
        }
        Ok(None) => {}
        Err(e) => Hud::new().flash(&format!("⚠  {e}"), monitor_at_cursor(), 2200),
    }
    // Drain hotkeys pressed while we were busy.
    unsafe {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, hwnd, WM_APP_ACTION, WM_APP_ACTION, PM_REMOVE).as_bool() {}
    }
    // The capture bar asked for a different capture while the overlay was open.
    if let Some((next, d)) = switch {
        run_action(hwnd, next, d as u64);
    }
}

fn deliver(img: RgbaImage, cfg: &Config) {
    let img = Arc::new(img);
    if cfg.sound {
        crate::platform::play_capture_sound(cfg.sound_file.as_deref());
    }
    let popup = cfg.popup.enabled && !cfg.after_editor;
    let notify = cfg.after_notify && !cfg.after_editor;
    // A file is needed for saving and for the popup's buttons (edit, delete, stacking).
    let file: Option<std::path::PathBuf> = if cfg.after_save {
        Some(crate::export::next_path(cfg))
    } else if popup || notify {
        let dir = std::env::temp_dir().join("Glimpse");
        let _ = std::fs::create_dir_all(&dir);
        Some(dir.join(format!(
            "Capture {}.png",
            chrono::Local::now().format("%Y-%m-%d %H-%M-%S")
        )))
    } else {
        None
    };
    // Earlier captures still on the clipboard (before this one replaces them).
    let stack_base = super::clipstack::current_stack();
    // The clipboard comes first so it's ready the instant the capture closes.
    let mut clip_seq = None;
    if cfg.after_copy {
        match crate::export::copy_to_clipboard(&img) {
            Ok(()) => {
                super::clipstack::note_single(file.clone());
                clip_seq = Some(super::popup::clipboard_seq());
            }
            Err(e) => {
                Hud::new().flash(&format!("⚠  Couldn't copy: {e}"), monitor_at_cursor(), 1800)
            }
        }
    }
    if cfg.after_editor {
        let tmp = crate::rawimg::temp_path();
        if crate::rawimg::write_raw(&tmp, &img).is_ok() {
            let mut args = vec!["--edit".to_string(), tmp.to_string_lossy().to_string()];
            if let (true, Some(p)) = (cfg.after_save, &file) {
                args.push("--saved".into());
                args.push(p.to_string_lossy().to_string());
            }
            let refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
            ipc::spawn_self(&refs);
        }
    }
    if popup {
        super::popup::show(
            &img,
            file.clone(),
            cfg.after_save,
            cfg.after_copy,
            clip_seq,
            stack_base,
            &cfg.popup,
        );
    } else if !notify && !cfg.after_editor {
        let msg = match (cfg.after_copy, cfg.after_save) {
            (true, true) => "✓  Copied and saved",
            (true, false) => "✓  Copied to clipboard",
            (false, true) => "✓  Saved",
            _ => "✓  Captured",
        };
        Hud::new().flash(msg, monitor_at_cursor(), 1100);
    }
    // Save (and the optional Windows notification) in the background.
    if let Some(path) = file {
        let q = cfg.jpeg_quality;
        let (copied, saved) = (cfg.after_copy, cfg.after_save);
        std::thread::spawn(move || {
            if crate::export::save(&img, &path, q).is_err() {
                return;
            }
            if notify {
                let preview = super::notify::write_preview(&img);
                let _ = super::notify::show_capture(
                    &path,
                    preview.as_deref(),
                    img.dimensions(),
                    copied,
                    saved,
                );
            }
        });
    }
}
