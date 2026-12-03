//! The tray daemon: tray icon + global hotkeys, runs captures and hands results off.

use super::capture::{grab, list_windows, monitor_at_cursor, virtual_rect};
use super::gdi::wide;
use super::hud::{sleep_pump, Hud};
use super::overlay::{self, Mode};
use super::scroll;
use crate::config::{self, Config, Status};
use crate::geom::Rect;
use crate::ipc::{self, Action, WM_APP_ACTION, WM_APP_RELOAD};
use image::RgbaImage;
use std::cell::RefCell;
use std::sync::Arc;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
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

fn register_hotkeys(hwnd: HWND, cfg: &Config) {
    let mut status = Status::default();
    let list = [
        (Action::Bar, &cfg.hotkey_bar),
        (Action::Smart, &cfg.hotkey_smart),
        (Action::Scroll, &cfg.hotkey_scroll),
        (Action::Full, &cfg.hotkey_full),
        (Action::LastRegion, &cfg.hotkey_last),
    ];
    for (a, s) in list {
        unsafe {
            let _ = UnregisterHotKey(hwnd, a as i32);
        }
        if s.trim().is_empty() {
            continue;
        }
        match crate::hotkey::parse(s) {
            Ok((mods, vk)) => unsafe {
                let ok =
                    RegisterHotKey(hwnd, a as i32, HOT_KEY_MODIFIERS(mods | MOD_NOREPEAT.0), vk);
                if ok.is_err() {
                    status.hotkey_errors.push(format!(
                        "{s} ({}) is already used by another app or by Windows",
                        a.label()
                    ));
                }
            },
            Err(e) => status
                .hotkey_errors
                .push(format!("{} hotkey: {e}", a.label())),
        }
    }
    config::save_status(&status);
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
            &format!("Capture window or region{}", hk(&cfg.hotkey_smart)),
        );
        item(
            menu,
            Action::Scroll as usize,
            &format!("Scrolling capture (whole page){}", hk(&cfg.hotkey_scroll)),
        );
        item(
            menu,
            Action::Full as usize,
            &format!("Full screen{}", hk(&cfg.hotkey_full)),
        );
        item(menu, Action::AllScreens as usize, "All monitors");
        if cfg.last_region.is_some() {
            item(
                menu,
                Action::LastRegion as usize,
                &format!("Repeat last region{}", hk(&cfg.hotkey_last)),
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
            let _ = PostMessageW(hwnd, WM_APP_ACTION, WPARAM(wp.0), LPARAM(0));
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
            register_hotkeys(hwnd, &config::load());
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
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            PCWSTR(cls.as_ptr()),
            w!("Glimpse"),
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
        super::bar::init(hwnd);
        register_hotkeys(hwnd, &config::load());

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
            super::bar::toggle();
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

    let result: Result<Option<(RgbaImage, Option<Rect>)>, String> = (|| match a {
        Action::Smart => {
            let vr = virtual_rect();
            let wins = list_windows();
            let shot = grab(vr).ok_or("Screen capture failed")?;
            let Some(sel) = overlay::select(&shot, vr, &wins, Mode::Smart, cfg.show_magnifier)
            else {
                return Ok(None);
            };
            let r = sel.rect.offset(-vr.x, -vr.y);
            let img =
                image::imageops::crop_imm(&shot, r.x as u32, r.y as u32, r.w as u32, r.h as u32)
                    .to_image();
            Ok(Some((img, sel.is_region.then_some(sel.rect))))
        }
        Action::Scroll => {
            let vr = virtual_rect();
            let wins = list_windows();
            let shot = grab(vr).ok_or("Screen capture failed")?;
            let Some(sel) = overlay::select(&shot, vr, &wins, Mode::Scroll, cfg.show_magnifier)
            else {
                return Ok(None);
            };
            drop(shot);
            sleep_pump(60);
            match scroll::run(&sel, &cfg)? {
                scroll::Outcome::Done(img) => Ok(Some((img, None))),
                scroll::Outcome::Cancelled => Ok(None),
            }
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
                cfg.last_region = Some(r);
                config::save(&cfg);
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
}

fn deliver(img: RgbaImage, cfg: &Config) {
    let img = Arc::new(img);
    let mut saved: Option<std::path::PathBuf> = None;
    let mut jobs = Vec::new();
    if cfg.after_save {
        let path = crate::export::next_path(cfg);
        saved = Some(path.clone());
        let im = img.clone();
        let q = cfg.jpeg_quality;
        jobs.push(std::thread::spawn(move || {
            let _ = crate::export::save(&im, &path, q);
        }));
    }
    if cfg.after_copy {
        let im = img.clone();
        jobs.push(std::thread::spawn(move || {
            let _ = crate::export::copy_to_clipboard(&im);
        }));
    }
    if cfg.after_editor {
        let tmp = crate::rawimg::temp_path();
        if crate::rawimg::write_raw(&tmp, &img).is_ok() {
            let tmp_s = tmp.to_string_lossy().to_string();
            let mut args = vec!["--edit".to_string(), tmp_s];
            if let Some(p) = &saved {
                args.push("--saved".into());
                args.push(p.to_string_lossy().to_string());
            }
            let refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
            ipc::spawn_self(&refs);
        }
    } else {
        let msg = match (cfg.after_copy, cfg.after_save) {
            (true, true) => "✓  Copied and saved",
            (true, false) => "✓  Copied to clipboard",
            (false, true) => "✓  Saved",
            _ => "✓  Captured",
        };
        Hud::new().flash(msg, monitor_at_cursor(), 1100);
    }
    // Saving / copying finish in the background.
    drop(jobs);
}
