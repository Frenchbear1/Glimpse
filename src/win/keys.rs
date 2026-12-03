//! Global keyboard shortcuts via a low-level keyboard hook.
//!
//! `RegisterHotKey` fails whenever another program (or Windows' own Snipping Tool) already owns
//! a key such as Print Screen, and it never retries. A low-level hook sees every key press
//! first, so Glimpse's shortcuts always work, and the key is swallowed so nothing else reacts.
//! The hook runs on its own thread so slow work elsewhere can't stall typing system-wide.
//!
//! The same machinery powers shortcut *recording* in the settings window.

use crate::hotkey::{MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN};
use crate::ipc::{Action, WM_APP_ACTION};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::Mutex;
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

static BINDINGS: Mutex<Vec<(Action, u32, u32)>> = Mutex::new(Vec::new());
static HELD: Mutex<Option<HashSet<u32>>> = Mutex::new(None);
static TARGET: AtomicIsize = AtomicIsize::new(0);
static PAUSED: AtomicBool = AtomicBool::new(false);

fn is_modifier(vk: u32) -> bool {
    matches!(vk, 0x10 | 0x11 | 0x12 | 0x5B | 0x5C | 0xA0..=0xA5)
}

unsafe fn current_mods() -> u32 {
    let d = |v: VIRTUAL_KEY| (GetAsyncKeyState(v.0 as i32) as u16 & 0x8000) != 0;
    let mut m = 0;
    if d(VK_CONTROL) {
        m |= MOD_CONTROL;
    }
    if d(VK_SHIFT) {
        m |= MOD_SHIFT;
    }
    if d(VK_MENU) {
        m |= MOD_ALT;
    }
    if d(VK_LWIN) || d(VK_RWIN) {
        m |= MOD_WIN;
    }
    m
}

/// Taps an unused key so swallowing Win/Alt combos doesn't open Start or a menu bar.
pub unsafe fn tap_dummy() {
    let k = |up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(0xE8),
                wScan: 0,
                dwFlags: if up {
                    KEYEVENTF_KEYUP
                } else {
                    KEYBD_EVENT_FLAGS(0)
                },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    SendInput(&[k(false), k(true)], std::mem::size_of::<INPUT>() as i32);
}

unsafe extern "system" fn hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && !PAUSED.load(Ordering::Relaxed) {
        let k = &*(lp.0 as *const KBDLLHOOKSTRUCT);
        let injected = k.flags.0 & LLKHF_INJECTED.0 != 0;
        let msg = wp.0 as u32;
        let vk = k.vkCode;
        if !injected && !is_modifier(vk) {
            let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
            let held = held.get_or_insert_with(HashSet::new);
            if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
                let mods = current_mods();
                let hit = BINDINGS.lock().ok().and_then(|b| {
                    b.iter()
                        .find(|(_, m, v)| *m == mods && *v == vk)
                        .map(|b| b.0)
                });
                if let Some(a) = hit {
                    if held.insert(vk) {
                        crate::config::log(&format!("shortcut {:?} pressed", a));
                        // first press (not auto-repeat)
                        let t = HWND(TARGET.load(Ordering::Relaxed) as *mut _);
                        let _ = PostMessageW(t, WM_APP_ACTION, WPARAM(a as usize), LPARAM(0));
                        if mods & (MOD_WIN | MOD_ALT) != 0 {
                            tap_dummy();
                        }
                    }
                    return LRESULT(1);
                }
            } else if (msg == WM_KEYUP || msg == WM_SYSKEYUP) && held.remove(&vk) {
                return LRESULT(1);
            }
        }
    }
    CallNextHookEx(None, code, wp, lp)
}

/// Installs the hook on a dedicated thread; matching presses are posted to `target`.
pub fn start(target: HWND) {
    TARGET.store(target.0 as isize, Ordering::Relaxed);
    std::thread::spawn(|| unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let Ok(h) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), hinst, 0) else {
            return;
        };
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = UnhookWindowsHookEx(h);
    });
}

pub fn set_bindings(cfg: &crate::config::Config) {
    let mut v = Vec::new();
    for (a, _, list) in cfg.hotkeys.entries() {
        for s in list {
            if let Ok((m, k)) = crate::hotkey::parse(s) {
                v.push((a, m, k));
            }
        }
    }
    if let Ok(mut b) = BINDINGS.lock() {
        *b = v;
    }
}

pub fn is_paused() -> bool {
    PAUSED.load(Ordering::Relaxed)
}

pub fn set_paused(p: bool) {
    PAUSED.store(p, Ordering::Relaxed);
}

/// Is this combination registered by some other program (or Windows)?
pub fn taken_by_other_app(mods: u32, vk: u32) -> bool {
    unsafe {
        let id = 0xB7F0;
        let ok = RegisterHotKey(None, id, HOT_KEY_MODIFIERS(mods | MOD_NOREPEAT.0), vk).is_ok();
        if ok {
            let _ = UnregisterHotKey(None, id);
        }
        !ok
    }
}

// ---------------------------------------------------------------- recording

pub enum Recorded {
    Combo(String),
    Cancelled,
}

static REC_RESULT: Mutex<Option<Recorded>> = Mutex::new(None);
static REC_THREAD: Mutex<Option<u32>> = Mutex::new(None);
static REC_CTX: Mutex<Option<eframe::egui::Context>> = Mutex::new(None);

unsafe extern "system" fn rec_hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let k = &*(lp.0 as *const KBDLLHOOKSTRUCT);
        let msg = wp.0 as u32;
        let vk = k.vkCode;
        if k.flags.0 & LLKHF_INJECTED.0 == 0
            && (msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN)
            && !is_modifier(vk)
        {
            let mods = current_mods();
            let r = if vk == 0x1B && mods == 0 {
                Recorded::Cancelled
            } else {
                match crate::hotkey::format(mods, vk) {
                    Some(s) => Recorded::Combo(s),
                    None => return LRESULT(1), // unsupported key: keep waiting
                }
            };
            if let Ok(mut g) = REC_RESULT.lock() {
                if g.is_none() {
                    *g = Some(r);
                }
            }
            if mods & (MOD_WIN | MOD_ALT) != 0 {
                tap_dummy();
            }
            if let Some(ctx) = REC_CTX.lock().ok().and_then(|c| c.clone()) {
                ctx.request_repaint();
            }
            PostQuitMessage(0);
            return LRESULT(1);
        }
    }
    CallNextHookEx(None, code, wp, lp)
}

static POLLING: AtomicBool = AtomicBool::new(false);
static LIVE_MODS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Modifiers currently held (for showing "Ctrl + Shift + …" while recording).
pub fn live_mods() -> u32 {
    LIVE_MODS.load(Ordering::Relaxed)
}

/// Third, hook-free way to record: poll the keyboard state. Catches keys the window never
/// gets (Print Screen, Win combos) even if a keyboard hook can't be installed.
fn start_polling() {
    POLLING.store(true, Ordering::Relaxed);
    std::thread::spawn(|| unsafe {
        let mut was = [false; 256];
        for (vk, w) in was.iter_mut().enumerate() {
            *w = (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0;
        }
        while POLLING.load(Ordering::Relaxed) {
            std::thread::sleep(std::time::Duration::from_millis(8));
            let mods = current_mods();
            LIVE_MODS.store(mods, Ordering::Relaxed);
            for vk in 0x08u32..0xFF {
                if is_modifier(vk) || matches!(vk, 0x01..=0x06) {
                    continue;
                }
                let st = GetAsyncKeyState(vk as i32) as u16;
                let down = st & 0x8000 != 0;
                let pressed = down && !was[vk as usize];
                was[vk as usize] = down;
                if !pressed {
                    continue;
                }
                let r = if vk == 0x1B && mods == 0 {
                    Some(Recorded::Cancelled)
                } else {
                    crate::hotkey::format(mods, vk).map(Recorded::Combo)
                };
                if let Some(r) = r {
                    if let Ok(mut g) = REC_RESULT.lock() {
                        if g.is_none() {
                            *g = Some(r);
                        }
                    }
                    if let Some(ctx) = REC_CTX.lock().ok().and_then(|c| c.clone()) {
                        ctx.request_repaint();
                    }
                    POLLING.store(false, Ordering::Relaxed);
                    break;
                }
            }
        }
        LIVE_MODS.store(0, Ordering::Relaxed);
    });
}

/// Starts listening for the next key combination (Esc cancels). Poll with [`take_recorded`].
pub fn start_recording(ctx: &eframe::egui::Context) {
    stop_recording();
    start_polling();
    if let Ok(mut c) = REC_CTX.lock() {
        *c = Some(ctx.clone());
    }
    if let Ok(mut g) = REC_RESULT.lock() {
        *g = None;
    }
    std::thread::spawn(|| unsafe {
        let tid = windows::Win32::System::Threading::GetCurrentThreadId();
        if let Ok(mut t) = REC_THREAD.lock() {
            *t = Some(tid);
        }
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let Ok(h) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(rec_hook), hinst, 0) else {
            return;
        };
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = UnhookWindowsHookEx(h);
        if let Ok(mut t) = REC_THREAD.lock() {
            *t = None;
        }
    });
}

pub fn stop_recording() {
    POLLING.store(false, Ordering::Relaxed);
    if let Some(tid) = REC_THREAD.lock().ok().and_then(|t| *t) {
        unsafe {
            let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn take_recorded() -> Option<Recorded> {
    REC_RESULT.lock().ok().and_then(|mut g| g.take())
}
