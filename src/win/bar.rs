//! The floating capture bar (opened with PrintScreen or a custom hotkey).
//!
//! It's a per-pixel-alpha layered window drawn with tiny-skia, so it has smooth rounded corners
//! and a soft shadow, and it appears instantly. Drag it by any empty part to move it; the
//! position is remembered. It stays on top of every window until Esc, the × button, the
//! hotkey again, or a capture closes it.

use super::gdi::wide;
use crate::barui::{self, hit, in_bar, window_size, Item, View, ITEMS};
use crate::config;
use crate::ipc::{Action, WM_APP_ACTION};
use crate::render::Fonts;
use std::cell::Cell;
use std::ffi::c_void;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const WM_MOUSELEAVE_: u32 = 0x02A3;

struct State {
    hwnd: HWND,
    daemon: HWND,
    scale: f32,
    hover: Option<usize>,
    pressed: Option<usize>,
    delay: u32,
    last_enabled: bool,
    fonts: Fonts,
    pos: (i32, i32),
}

thread_local! {
    static STATE: Cell<*mut State> = const { Cell::new(std::ptr::null_mut()) };
}

fn st() -> Option<&'static mut State> {
    let p = STATE.with(|s| s.get());
    if p.is_null() {
        None
    } else {
        Some(unsafe { &mut *p })
    }
}

fn present(st: &State) {
    let (buf, w, h) = barui::render(&View {
        scale: st.scale,
        hover: st.hover,
        pressed: st.pressed,
        delay: st.delay,
        last_enabled: st.last_enabled,
        active: super::overlay::active_mode().map(item_for_mode),
        fonts: &st.fonts,
    });
    unsafe {
        let screen = GetDC(HWND::default());
        let mem = CreateCompatibleDC(screen);
        let mut bmi = BITMAPINFO::default();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = w;
        bmi.bmiHeader.biHeight = -h;
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB.0;
        let mut bits: *mut c_void = std::ptr::null_mut();
        if let Ok(bmp) = CreateDIBSection(
            screen,
            &bmi,
            DIB_RGB_COLORS,
            &mut bits,
            HANDLE::default(),
            0,
        ) {
            std::ptr::copy_nonoverlapping(buf.as_ptr(), bits as *mut u8, buf.len());
            let old = SelectObject(mem, bmp);
            let pos = POINT {
                x: st.pos.0,
                y: st.pos.1,
            };
            let size = SIZE { cx: w, cy: h };
            let src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: 0,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: 1,
            };
            let _ = UpdateLayeredWindow(
                st.hwnd,
                screen,
                Some(&pos),
                Some(&size),
                mem,
                Some(&src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            SelectObject(mem, old);
            let _ = DeleteObject(bmp);
        }
        let _ = DeleteDC(mem);
        ReleaseDC(HWND::default(), screen);
    }
}

fn dpi_scale_at(x: i32, y: i32) -> f32 {
    unsafe {
        let hm = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let (mut dx, mut dy) = (96u32, 96u32);
        if GetDpiForMonitor(hm, MDT_EFFECTIVE_DPI, &mut dx, &mut dy).is_ok() {
            dx.max(96) as f32 / 96.0
        } else {
            1.0
        }
    }
}

pub fn is_visible() -> bool {
    st().map(|s| unsafe { IsWindowVisible(s.hwnd).as_bool() })
        .unwrap_or(false)
}

pub fn hide() {
    if let Some(s) = st() {
        s.hover = None;
        s.pressed = None;
        unsafe {
            let _ = ShowWindow(s.hwnd, SW_HIDE);
        }
    }
}

pub fn toggle() {
    if is_visible() {
        hide();
    } else {
        show();
    }
}

fn item_for_mode(m: super::overlay::Mode) -> Item {
    use super::overlay::Mode;
    match m {
        Mode::Region => Item::Select,
        Mode::Window => Item::Window,
        Mode::Element => Item::Element,
        Mode::Scroll => Item::Scroll,
    }
}

/// Re-draws the bar (e.g. after the running tool changed).
pub fn refresh() {
    if let Some(s) = st() {
        if is_visible() {
            present(s);
        }
    }
}

/// Shows the bar on top of the selection overlay without taking keyboard focus from it.
pub fn show_over_overlay() {
    show_inner(false);
}

pub fn show() {
    show_inner(true);
}

fn show_inner(activate: bool) {
    let Some(s) = st() else { return };
    let cfg = config::load();
    s.last_enabled = cfg.last_region.is_some();
    s.hover = None;
    s.pressed = None;

    // Remembered position if it's still on a screen, otherwise top-centre of the cursor's monitor.
    let monitors = super::capture::monitors();
    let pos = cfg
        .bar_pos
        .filter(|&(x, y)| monitors.iter().any(|m| m.contains(x + 60, y + 30)));
    let (x, y) = match pos {
        Some(p) => p,
        None => {
            let m = super::capture::monitor_at_cursor();
            let sc = dpi_scale_at(m.x + 1, m.y + 1);
            let (w, _) = window_size(sc);
            (m.x + (m.w - w) / 2, m.y + (4.0 * sc) as i32)
        }
    };
    let (w, h) = window_size(1.0);
    s.scale = dpi_scale_at(x + w / 2, y + h / 2);
    s.pos = (x, y);
    present(s);
    unsafe {
        let _ = SetWindowPos(
            s.hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE
                | SWP_NOSIZE
                | SWP_SHOWWINDOW
                | if activate {
                    SET_WINDOW_POS_FLAGS(0)
                } else {
                    SWP_NOACTIVATE
                },
        );
        if activate {
            super::gdi::force_foreground(s.hwnd);
        }
    }
}

fn activate(st: &mut State, i: usize) {
    let it = ITEMS[i].0;
    // While a selection is running, the bar switches tools instead of starting a new capture.
    if super::overlay::is_active() {
        use super::overlay::{self as ov, Mode};
        let delay = st.delay * 1000;
        let mode = match it {
            Item::Select => Some(Mode::Region),
            Item::Window => Some(Mode::Window),
            Item::Element => Some(Mode::Element),
            Item::Scroll => Some(Mode::Scroll),
            _ => None,
        };
        match (it, mode) {
            (_, Some(m)) if delay == 0 => {
                ov::set_mode(m);
                present(st);
            }
            (Item::Select, _) => ov::switch_to(Action::Smart, delay),
            (Item::Window, _) => ov::switch_to(Action::Window, delay),
            (Item::Element, _) => ov::switch_to(Action::Element, delay),
            (Item::Scroll, _) => ov::switch_to(Action::Scroll, delay),
            (Item::Screen, _) => ov::switch_to(Action::Full, delay.max(120)),
            (Item::All, _) => ov::switch_to(Action::AllScreens, delay.max(120)),
            (Item::Last, _) if st.last_enabled => ov::switch_to(Action::LastRegion, delay.max(120)),
            (Item::Delay, _) => {
                st.delay = match st.delay {
                    0 => 3,
                    3 => 5,
                    5 => 10,
                    _ => 0,
                };
                present(st);
            }
            (Item::Settings, _) => ov::switch_to(Action::Home, 0),
            (Item::Close, _) => {
                ov::cancel();
                hide();
            }
            _ => {}
        }
        return;
    }
    let delay_ms = if st.delay > 0 { st.delay * 1000 } else { 120 };
    let post = |a: Action, d: u32| unsafe {
        let _ = PostMessageW(
            st.daemon,
            WM_APP_ACTION,
            WPARAM(a as usize),
            LPARAM(d as isize),
        );
    };
    match it {
        Item::Select => post(Action::Smart, delay_ms),
        Item::Window => post(Action::Window, delay_ms),
        Item::Element => post(Action::Element, delay_ms),
        Item::Scroll => post(Action::Scroll, delay_ms),
        Item::Screen => post(Action::Full, delay_ms),
        Item::All => post(Action::AllScreens, delay_ms),
        Item::Last => {
            if !st.last_enabled {
                return;
            }
            post(Action::LastRegion, delay_ms)
        }
        Item::Delay => {
            st.delay = match st.delay {
                0 => 3,
                3 => 5,
                5 => 10,
                _ => 0,
            };
            present(st);
            return;
        }
        Item::Settings => post(Action::Home, 0),
        Item::Close | Item::Grip | Item::Sep => {}
    }
    hide();
}

fn xy(lp: LPARAM) -> (i32, i32) {
    (
        (lp.0 & 0xffff) as i16 as i32,
        ((lp.0 >> 16) & 0xffff) as i16 as i32,
    )
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(st) = st() else {
        return DefWindowProcW(hwnd, msg, wp, lp);
    };
    match msg {
        WM_NCHITTEST => {
            let (sx, sy) = xy(lp);
            let mut pt = POINT { x: sx, y: sy };
            let _ = ScreenToClient(hwnd, &mut pt);
            if !in_bar(st.scale, pt.x, pt.y) {
                LRESULT(HTTRANSPARENT as isize)
            } else if hit(st.scale, pt.x, pt.y).is_some() {
                LRESULT(HTCLIENT as isize)
            } else {
                LRESULT(HTCAPTION as isize)
            }
        }
        WM_MOUSEMOVE => {
            let (x, y) = xy(lp);
            let h = hit(st.scale, x, y);
            if h != st.hover {
                st.hover = h;
                present(st);
            }
            let mut tme = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            let _ = TrackMouseEvent(&mut tme);
            LRESULT(0)
        }
        WM_MOUSELEAVE_ | WM_NCMOUSEMOVE => {
            if st.hover.is_some() {
                st.hover = None;
                st.pressed = None;
                present(st);
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = xy(lp);
            st.pressed = hit(st.scale, x, y);
            SetCapture(hwnd);
            present(st);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let _ = ReleaseCapture();
            let (x, y) = xy(lp);
            let h = hit(st.scale, x, y);
            let p = st.pressed.take();
            if let (Some(i), true) = (h, h == p) {
                activate(st, i);
            } else {
                present(st);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = VIRTUAL_KEY(wp.0 as u16);
            let find = |want: Item| ITEMS.iter().position(|i| i.0 == want);
            let target = match vk {
                VK_ESCAPE => {
                    hide();
                    None
                }
                VK_RETURN | VK_1 => find(Item::Select),
                VK_2 => find(Item::Window),
                VK_3 => find(Item::Element),
                VK_4 => find(Item::Scroll),
                VK_5 => find(Item::Screen),
                VK_6 => find(Item::All),
                VK_7 => find(Item::Last),
                VK_D => find(Item::Delay),
                _ => None,
            };
            if let Some(i) = target {
                activate(st, i);
            }
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => {
            // Keep keyboard focus on the selection overlay while it's open.
            if super::overlay::is_active() {
                LRESULT(MA_NOACTIVATE as isize)
            } else {
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
        WM_ACTIVATE => {
            // Stay on top even when another window is clicked; only Esc / × / the hotkey close it.
            let _ = SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
            LRESULT(0)
        }
        WM_EXITSIZEMOVE => {
            let mut r = RECT::default();
            let _ = GetWindowRect(hwnd, &mut r);
            st.pos = (r.left, r.top);
            let mut cfg = config::load();
            cfg.bar_pos = Some(st.pos);
            config::save(&cfg);
            LRESULT(0)
        }
        WM_DPICHANGED => {
            st.scale = ((wp.0 & 0xffff) as f32 / 96.0).max(1.0);
            let r = &*(lp.0 as *const RECT);
            st.pos = (r.left, r.top);
            present(st);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// Creates the (hidden) bar window. Call once on the daemon thread.
pub fn init(daemon: HWND) {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: w!("GlimpseBar"),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let title = wide("Glimpse capture bar");
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            w!("GlimpseBar"),
            PCWSTR(title.as_ptr()),
            WS_POPUP,
            0,
            0,
            10,
            10,
            None,
            None,
            hinst,
            None,
        ) else {
            return;
        };
        // Never appear in screenshots, even if it's on screen during a capture.
        let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
        let state = Box::new(State {
            hwnd,
            daemon,
            scale: 1.0,
            hover: None,
            pressed: None,
            delay: 0,
            last_enabled: false,
            fonts: Fonts::load(),
            pos: (0, 0),
        });
        STATE.with(|s| s.set(Box::into_raw(state)));
    }
}
