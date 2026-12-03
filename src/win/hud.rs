//! A small floating status pill ("Scrolling… 4 frames", "Copied ✓").
//! It is click-through and excluded from screen capture, so it never ends up in a screenshot.

use super::gdi::{font, wide};
use crate::geom::Rect;
use std::cell::RefCell;
use std::time::{Duration, Instant};
use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

thread_local! {
    static TEXT: RefCell<String> = const { RefCell::new(String::new()) };
    static FONT: RefCell<HFONT> = RefCell::new(HFONT::default());
}

pub struct Hud {
    hwnd: HWND,
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let bg = CreateSolidBrush(COLORREF(0x00241f1c));
            FillRect(hdc, &rc, bg);
            let _ = DeleteObject(bg);
            SetBkMode(hdc, TRANSPARENT);
            SetTextColor(hdc, COLORREF(0x00ffffff));
            let f = FONT.with(|f| *f.borrow());
            let old = SelectObject(hdc, f);
            let mut text = TEXT.with(|t| wide(&t.borrow()));
            text.pop(); // DrawTextW takes the slice without the NUL
            DrawTextW(
                hdc,
                &mut text,
                &mut rc,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
            SelectObject(hdc, old);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

impl Hud {
    pub fn new() -> Hud {
        unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(wndproc),
                hInstance: hinst.into(),
                lpszClassName: w!("GlimpseHud"),
                ..Default::default()
            };
            RegisterClassExW(&wc);
            FONT.with(|f| {
                if f.borrow().is_invalid() {
                    *f.borrow_mut() = font(19, 600);
                }
            });
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT,
                w!("GlimpseHud"),
                w!(""),
                WS_POPUP,
                0,
                0,
                10,
                10,
                None,
                None,
                hinst,
                None,
            )
            .unwrap_or_default();
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 238, LWA_ALPHA);
            let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
            Hud { hwnd }
        }
    }

    /// Shows the pill near the bottom of `mon` (virtual-desktop coordinates).
    pub fn show(&self, text: &str, mon: Rect) {
        TEXT.with(|t| *t.borrow_mut() = text.to_string());
        unsafe {
            let hdc = GetDC(self.hwnd);
            let f = FONT.with(|f| *f.borrow());
            let old = SelectObject(hdc, f);
            let mut sz = SIZE::default();
            let mut wt = wide(text);
            wt.pop();
            let _ = GetTextExtentPoint32W(hdc, &wt, &mut sz);
            SelectObject(hdc, old);
            ReleaseDC(self.hwnd, hdc);
            let w = sz.cx + 48;
            let h = sz.cy + 24;
            let x = mon.x + (mon.w - w) / 2;
            let y = mon.y + mon.h - h - 72;
            let _ = SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                x,
                y,
                w,
                h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let rgn = CreateRoundRectRgn(0, 0, w + 1, h + 1, h, h);
            SetWindowRgn(self.hwnd, rgn, true);
            let _ = InvalidateRect(self.hwnd, None, true);
            let _ = UpdateWindow(self.hwnd);
        }
    }

    pub fn hide(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    /// Shows a message for a moment, then hides it.
    pub fn flash(&self, text: &str, mon: Rect, ms: u64) {
        self.show(text, mon);
        sleep_pump(ms);
        self.hide();
    }
}

impl Drop for Hud {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

/// Processes pending window messages for this thread.
pub fn pump() {
    unsafe {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// Sleeps while keeping this thread's windows responsive.
pub fn sleep_pump(ms: u64) {
    let end = Instant::now() + Duration::from_millis(ms);
    loop {
        pump();
        let now = Instant::now();
        if now >= end {
            break;
        }
        std::thread::sleep((end - now).min(Duration::from_millis(8)));
    }
}
