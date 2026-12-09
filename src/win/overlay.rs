//! Full-desktop selection overlay.
//!
//! The desktop is frozen (a screenshot taken just before the overlay appears) and dimmed.
//! Hovering highlights the window under the cursor; clicking picks it. Dragging selects a
//! region. A magnifier shows exact pixels and colours. Everything is plain GDI on a
//! back-buffer with dirty-rect repaints, so it opens instantly and stays smooth on 4K.

use super::capture::WinInfo;
use super::gdi::{font, rgb, wide};
use crate::geom::Rect;
use image::RgbaImage;
use std::cell::Cell;
use std::ffi::c_void;
use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// Drag a rectangle. A plain click does nothing.
    Region,
    /// Hover a window, click to capture it.
    Window,
    /// Hover any UI element (button, panel, image…), click to capture it.
    Element,
    /// Click inside the area that scrolls (or drag a region).
    Scroll,
}

/// How the overlay ended.
pub enum Outcome {
    Selected(Selection),
    Cancelled,
    /// The capture bar asked for something else instead (e.g. full screen, or a delay).
    Switch(crate::ipc::Action, u32),
}

#[derive(Clone, Debug)]
pub struct Selection {
    /// Virtual-desktop coordinates.
    pub rect: Rect,
    /// The window that was clicked (None for dragged regions / full screens).
    pub hwnd: Option<HWND>,
    /// Where the user clicked (virtual-desktop coordinates) – used as the scroll point.
    pub click: (i32, i32),
    pub is_region: bool,
    pub mode: Mode,
}

struct Dib {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
}

impl Dib {
    unsafe fn new(screen: HDC, w: i32, h: i32) -> Option<Dib> {
        let mut bmi = BITMAPINFO::default();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = w;
        bmi.bmiHeader.biHeight = -h;
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB.0;
        let mut bits: *mut c_void = std::ptr::null_mut();
        let bmp = CreateDIBSection(
            screen,
            &bmi,
            DIB_RGB_COLORS,
            &mut bits,
            HANDLE::default(),
            0,
        )
        .ok()?;
        let dc = CreateCompatibleDC(screen);
        let old = SelectObject(dc, bmp);
        Some(Dib {
            dc,
            bmp,
            old,
            bits: bits as *mut u8,
        })
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bmp);
            let _ = DeleteDC(self.dc);
        }
    }
}

struct State {
    hwnd: HWND,
    origin: (i32, i32),
    w: i32,
    h: i32,
    bright: Dib,
    dim: Dib,
    back: Dib,
    wins: Vec<(HWND, Rect)>,
    monitors: Vec<Rect>,
    mode: Mode,
    magnifier: bool,
    cursor: (i32, i32),
    down: Option<(i32, i32)>,
    dragging: bool,
    hover: Option<usize>,
    last_bounds: Vec<Rect>,
    result: Option<Selection>,
    switch: Option<(crate::ipc::Action, u32)>,
    done: bool,
    font: HFONT,
    font_small: HFONT,
    finder: Option<super::element::Finder>,
    /// Element chain under the cursor (client coords), outermost first.
    chain: Vec<super::element::Elem>,
    level: usize,
}

thread_local! {
    static STATE: Cell<*mut State> = const { Cell::new(std::ptr::null_mut()) };
}

const MAG_SRC: i32 = 15;
const MAG_ZOOM: i32 = 9;
const MAG: i32 = MAG_SRC * MAG_ZOOM;

struct Decor {
    label: Option<(Rect, String)>,
    hint: (Rect, String),
    mag: Option<Rect>,
}

impl State {
    fn accent(&self) -> u32 {
        match self.mode {
            Mode::Region => 0x4F8CFF,
            Mode::Window => 0x4F8CFF,
            Mode::Element => 0x34C759,
            Mode::Scroll => 0xFF9F1C,
        }
    }

    fn client(&self) -> Rect {
        Rect::new(0, 0, self.w, self.h)
    }

    fn monitor_of(&self, x: i32, y: i32) -> Rect {
        self.monitors
            .iter()
            .copied()
            .find(|m| m.contains(x, y))
            .unwrap_or_else(|| self.client())
    }

    fn update_hover(&mut self) {
        let (x, y) = self.cursor;
        if self.mode == Mode::Region {
            self.hover = None;
            return;
        }
        self.hover = self.wins.iter().position(|(_, r)| r.contains(x, y));
        if self.mode == Mode::Element {
            // Keep showing the current element while the new lookup runs, if still inside it.
            let inside = self.chain.last().is_some_and(|e| e.rect.contains(x, y));
            if !inside {
                self.chain.clear();
            }
            if let Some(i) = self.hover {
                let hwnd = self.wins[i].0;
                if self.finder.is_none() {
                    self.finder = Some(super::element::Finder::start(self.hwnd));
                }
                let (ox, oy) = self.origin;
                if let Some(f) = self.finder.as_mut() {
                    f.request((x + ox, y + oy), hwnd);
                }
            }
        }
    }

    fn element_ready(&mut self) {
        let Some(f) = self.finder.as_ref() else {
            return;
        };
        let Some(((px, py), chain)) = f.take() else {
            return;
        };
        let (ox, oy) = self.origin;
        let client = self.client();
        let chain: Vec<super::element::Elem> = chain
            .into_iter()
            .filter_map(|e| {
                e.rect
                    .offset(-ox, -oy)
                    .intersect(&client)
                    .map(|r| super::element::Elem {
                        rect: r,
                        kind: e.kind,
                    })
            })
            .collect();
        let (cx, cy) = self.cursor;
        // Ignore stale answers for a spot the mouse has already left.
        let still = chain.last().is_some_and(|e| e.rect.contains(cx, cy))
            || ((px - ox - cx).abs() < 3 && (py - oy - cy).abs() < 3);
        if still && !chain.is_empty() {
            self.level = chain.len() - 1;
            self.chain = chain;
        }
    }

    fn sel(&self) -> Option<Rect> {
        if self.dragging {
            let (x0, y0) = self.down?;
            let (x1, y1) = self.cursor;
            return Rect::from_points(x0, y0, x1, y1).intersect(&self.client());
        }
        if self.mode == Mode::Element {
            if let Some(e) = self.chain.get(self.level) {
                return Some(e.rect);
            }
        }
        self.hover.map(|i| self.wins[i].1)
    }

    fn sel_kind(&self) -> Option<&str> {
        if self.dragging || self.mode != Mode::Element {
            return None;
        }
        self.chain
            .get(self.level)
            .map(|e| e.kind.as_str())
            .filter(|k| !k.is_empty())
    }

    unsafe fn text_size(&self, f: HFONT, s: &str) -> (i32, i32) {
        let old = SelectObject(self.back.dc, f);
        let mut sz = SIZE::default();
        let mut ws = wide(s);
        ws.pop();
        let _ = GetTextExtentPoint32W(self.back.dc, &ws, &mut sz);
        SelectObject(self.back.dc, old);
        (sz.cx, sz.cy)
    }

    unsafe fn decor(&self) -> Decor {
        let (cx, cy) = self.cursor;
        let mon = self.monitor_of(cx, cy);

        let hint_text = match self.mode {
            Mode::Region => "Drag to select an area   •   Space: whole screen   •   Esc: cancel",
            Mode::Window => "Click a window   •   or drag an area   •   Esc: cancel",
            Mode::Element => "Click an element   •   Scroll the wheel for bigger / smaller parts   •   Esc: cancel",
            Mode::Scroll => "Scrolling capture — click inside the area to scroll (or drag a region)   •   Esc: cancel",
        };
        let (tw, th) = self.text_size(self.font_small, hint_text);
        let hw = tw + 40;
        let hh = th + 18;
        // Bottom of the screen: the capture bar may be sitting at the top.
        let hint = (
            Rect::new(mon.x + (mon.w - hw) / 2, mon.bottom() - hh - 70, hw, hh),
            hint_text.to_string(),
        );

        let label = self.sel().map(|s| {
            let txt = match self.sel_kind() {
                Some(k) => format!("{k}  ·  {} × {}", s.w, s.h),
                None => format!("{} × {}", s.w, s.h),
            };
            let (tw, th) = self.text_size(self.font, &txt);
            let lw = tw + 22;
            let lh = th + 10;
            let smon = self.monitor_of(s.x.max(0), s.y.max(0));
            let mut x = s.x;
            let mut y = s.y - lh - 8;
            if y < smon.y {
                x = s.x + 8;
                y = s.y + 8;
            }
            x = x.clamp(smon.x, smon.right() - lw);
            (Rect::new(x, y, lw, lh), txt)
        });

        let mag = if self.magnifier {
            let total_h = MAG + 28;
            let mut x = cx + 28;
            let mut y = cy + 28;
            if x + MAG + 2 > mon.right() {
                x = cx - 28 - MAG;
            }
            if y + total_h + 2 > mon.bottom() {
                y = cy - 28 - total_h;
            }
            Some(Rect::new(x, y, MAG, total_h))
        } else {
            None
        };
        Decor { label, hint, mag }
    }

    unsafe fn bounds(&self) -> Vec<Rect> {
        let d = self.decor();
        let mut v = vec![d.hint.0.inflate(2)];
        if let Some((r, _)) = d.label {
            v.push(r.inflate(2));
        }
        if let Some(r) = d.mag {
            v.push(r.inflate(3));
        }
        if let Some(s) = self.sel() {
            v.push(s.inflate(4));
        }
        if let Some((a, b)) = self.guides() {
            v.push(a);
            v.push(b);
        }
        v
    }

    /// Crosshair lines across the monitor in Region mode (before dragging).
    fn guides(&self) -> Option<(Rect, Rect)> {
        if self.mode != Mode::Region || self.dragging {
            return None;
        }
        let (cx, cy) = self.cursor;
        let m = self.monitor_of(cx, cy);
        Some((Rect::new(m.x, cy, m.w, 1), Rect::new(cx, m.y, 1, m.h)))
    }

    unsafe fn invalidate_all(&mut self) {
        let _ = InvalidateRect(self.hwnd, None, false);
        self.last_bounds = self.bounds();
    }

    unsafe fn invalidate(&mut self) {
        let new = self.bounds();
        for r in self.last_bounds.iter().chain(new.iter()) {
            let rc = RECT {
                left: r.x,
                top: r.y,
                right: r.right(),
                bottom: r.bottom(),
            };
            let _ = InvalidateRect(self.hwnd, Some(&rc), false);
        }
        self.last_bounds = new;
    }

    unsafe fn fill(&self, r: Rect, color: u32) {
        let br = CreateSolidBrush(rgb(color));
        let rc = RECT {
            left: r.x,
            top: r.y,
            right: r.right(),
            bottom: r.bottom(),
        };
        FillRect(self.back.dc, &rc, br);
        let _ = DeleteObject(br);
    }

    unsafe fn pill(&self, r: Rect, color: u32, radius: i32) {
        let dc = self.back.dc;
        let br = CreateSolidBrush(rgb(color));
        let ob = SelectObject(dc, br);
        let op = SelectObject(dc, GetStockObject(NULL_PEN));
        let _ = RoundRect(dc, r.x, r.y, r.right() + 1, r.bottom() + 1, radius, radius);
        SelectObject(dc, ob);
        SelectObject(dc, op);
        let _ = DeleteObject(br);
    }

    unsafe fn text(&self, r: Rect, s: &str, f: HFONT, color: u32) {
        let dc = self.back.dc;
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, rgb(color));
        let of = SelectObject(dc, f);
        let mut ws = wide(s);
        ws.pop();
        let mut rc = RECT {
            left: r.x,
            top: r.y,
            right: r.right(),
            bottom: r.bottom(),
        };
        DrawTextW(
            dc,
            &mut ws,
            &mut rc,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        SelectObject(dc, of);
    }

    unsafe fn pixel(&self, x: i32, y: i32) -> Option<(u8, u8, u8)> {
        if x < 0 || y < 0 || x >= self.w || y >= self.h {
            return None;
        }
        let i = (y as usize * self.w as usize + x as usize) * 4;
        let p = self.bright.bits.add(i);
        Some((*p.add(2), *p.add(1), *p))
    }

    unsafe fn paint(&self, hdc: HDC, rc: RECT) {
        let r = Rect::new(rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top);
        if r.is_empty() {
            return;
        }
        let b = self.back.dc;
        let _ = BitBlt(b, r.x, r.y, r.w, r.h, self.dim.dc, r.x, r.y, SRCCOPY);
        let accent = self.accent();
        if let Some(s) = self.sel() {
            if let Some(i) = s.intersect(&r) {
                let _ = BitBlt(b, i.x, i.y, i.w, i.h, self.bright.dc, i.x, i.y, SRCCOPY);
            }
            let t = 2;
            self.fill(Rect::new(s.x - t, s.y - t, s.w + 2 * t, t), accent);
            self.fill(Rect::new(s.x - t, s.bottom(), s.w + 2 * t, t), accent);
            self.fill(Rect::new(s.x - t, s.y, t, s.h), accent);
            self.fill(Rect::new(s.right(), s.y, t, s.h), accent);
        }
        if let Some((a, b)) = self.guides() {
            self.fill(a, 0x6E9BFF);
            self.fill(b, 0x6E9BFF);
        }
        let d = self.decor();
        self.pill(d.hint.0, 0x1c1f24, d.hint.0.h);
        self.text(d.hint.0, &d.hint.1, self.font_small, 0xE8EAED);
        if let Some((lr, txt)) = &d.label {
            self.pill(*lr, accent, 10);
            self.text(*lr, txt, self.font, 0xFFFFFF);
        }
        if let Some(m) = d.mag {
            let (cx, cy) = self.cursor;
            SetStretchBltMode(b, COLORONCOLOR);
            self.fill(Rect::new(m.x - 2, m.y - 2, MAG + 4, MAG + 4), 0xFFFFFF);
            let _ = StretchBlt(
                b,
                m.x,
                m.y,
                MAG,
                MAG,
                self.bright.dc,
                cx - MAG_SRC / 2,
                cy - MAG_SRC / 2,
                MAG_SRC,
                MAG_SRC,
                SRCCOPY,
            );
            // centre pixel box
            let c = Rect::new(
                m.x + (MAG_SRC / 2) * MAG_ZOOM,
                m.y + (MAG_SRC / 2) * MAG_ZOOM,
                MAG_ZOOM,
                MAG_ZOOM,
            );
            let frame = |r: Rect, col: u32| {
                self.fill(Rect::new(r.x, r.y, r.w, 1), col);
                self.fill(Rect::new(r.x, r.bottom() - 1, r.w, 1), col);
                self.fill(Rect::new(r.x, r.y, 1, r.h), col);
                self.fill(Rect::new(r.right() - 1, r.y, 1, r.h), col);
            };
            frame(c.inflate(1), 0x000000);
            frame(c, 0xFFFFFF);
            let info = Rect::new(m.x - 2, m.y + MAG + 2, MAG + 4, 26);
            self.fill(info, 0x1c1f24);
            let col = self
                .pixel(cx, cy)
                .map(|(r, g, b)| format!("#{r:02X}{g:02X}{b:02X}"))
                .unwrap_or_default();
            let txt = format!("{}, {}   {}", cx + self.origin.0, cy + self.origin.1, col);
            self.text(info, &txt, self.font_small, 0xE8EAED);
        }
        let _ = BitBlt(hdc, r.x, r.y, r.w, r.h, b, r.x, r.y, SRCCOPY);
    }

    fn finish(&mut self, rect: Rect, hwnd: Option<HWND>, is_region: bool) {
        let (ox, oy) = self.origin;
        let click = if is_region {
            rect.center()
        } else {
            self.cursor
        };
        self.result = Some(Selection {
            rect: rect.offset(ox, oy),
            hwnd,
            click: (click.0 + ox, click.1 + oy),
            is_region,
            mode: self.mode,
        });
        self.done = true;
    }
}

fn lparam_xy(lp: LPARAM) -> (i32, i32) {
    (
        (lp.0 & 0xffff) as i16 as i32,
        ((lp.0 >> 16) & 0xffff) as i16 as i32,
    )
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let p = STATE.with(|s| s.get());
    if p.is_null() {
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    let st = &mut *p;
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_SETCURSOR => {
            SetCursor(LoadCursorW(None, IDC_CROSS).unwrap_or_default());
            LRESULT(1)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            st.paint(hdc, ps.rcPaint);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            st.cursor = lparam_xy(lp);
            if let Some((x0, y0)) = st.down {
                let (x, y) = st.cursor;
                if !st.dragging && ((x - x0).abs() > 4 || (y - y0).abs() > 4) {
                    st.dragging = true;
                }
            }
            if !st.dragging {
                st.update_hover();
            }
            st.invalidate();
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            st.cursor = lparam_xy(lp);
            st.down = Some(st.cursor);
            SetCapture(hwnd);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let _ = ReleaseCapture();
            st.cursor = lparam_xy(lp);
            if st.dragging {
                if let Some(s) = st.sel() {
                    if s.w >= 3 && s.h >= 3 {
                        st.finish(s, None, true);
                        return LRESULT(0);
                    }
                }
                st.dragging = false;
                st.down = None;
                st.update_hover();
                st.invalidate();
            } else {
                st.down = None;
                match st.mode {
                    // A plain click in Region mode is almost always a slip: ignore it.
                    Mode::Region => {}
                    Mode::Element => {
                        let h = st.hover.map(|i| st.wins[i].0);
                        if let Some(r) = st.sel() {
                            st.finish(r, h, false);
                        }
                    }
                    Mode::Window | Mode::Scroll => {
                        st.update_hover();
                        if let Some(i) = st.hover {
                            let (h, r) = st.wins[i];
                            st.finish(r, Some(h), false);
                        } else {
                            let m = st.monitor_of(st.cursor.0, st.cursor.1);
                            st.finish(m, None, false);
                        }
                    }
                }
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            if st.mode == Mode::Element && !st.chain.is_empty() {
                let delta = ((wp.0 >> 16) & 0xffff) as i16;
                if delta > 0 && st.level > 0 {
                    st.level -= 1; // bigger: the parent
                } else if delta < 0 && st.level + 1 < st.chain.len() {
                    st.level += 1; // smaller: back towards the innermost
                }
                st.invalidate();
            }
            LRESULT(0)
        }
        super::element::WM_ELEMENT_READY => {
            st.element_ready();
            st.invalidate();
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            if st.dragging {
                st.dragging = false;
                st.down = None;
                let _ = ReleaseCapture();
                st.update_hover();
                st.invalidate();
            } else {
                st.done = true;
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = VIRTUAL_KEY(wp.0 as u16);
            let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            match vk {
                VK_ESCAPE => st.done = true,
                VK_1 | VK_2 | VK_3 | VK_4 => {
                    let m = match vk {
                        VK_1 => Mode::Region,
                        VK_2 => Mode::Window,
                        VK_3 => Mode::Element,
                        _ => Mode::Scroll,
                    };
                    st.mode = m;
                    st.dragging = false;
                    st.down = None;
                    st.chain.clear();
                    st.update_hover();
                    st.invalidate_all();
                    super::bar::refresh();
                }
                VK_SPACE => {
                    let m = st.monitor_of(st.cursor.0, st.cursor.1);
                    st.finish(m, None, false);
                }
                VK_RETURN => {
                    if let Some(s) = st.sel() {
                        let h = if st.dragging {
                            None
                        } else {
                            st.hover.map(|i| st.wins[i].0)
                        };
                        let reg = st.dragging;
                        st.finish(s, h, reg);
                    }
                }
                VK_A if ctrl => {
                    let c = st.client();
                    st.finish(c, None, false);
                }
                VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN => {
                    let step = if shift { 10 } else { 1 };
                    let (dx, dy) = match vk {
                        VK_LEFT => (-step, 0),
                        VK_RIGHT => (step, 0),
                        VK_UP => (0, -step),
                        _ => (0, step),
                    };
                    let mut pt = POINT::default();
                    let _ = GetCursorPos(&mut pt);
                    let _ = SetCursorPos(pt.x + dx, pt.y + dy);
                }
                _ => {}
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// Shows the overlay over the frozen `shot` (which covers `vr`, the virtual desktop) and
/// returns what the user picked.
pub fn select(
    shot: &RgbaImage,
    vr: Rect,
    wins: &[WinInfo],
    mode: Mode,
    magnifier: bool,
    on_shown: impl FnOnce(),
) -> Outcome {
    select_inner(shot, vr, wins, mode, magnifier, on_shown).unwrap_or(Outcome::Cancelled)
}

/// Is the selection overlay on screen right now?
pub fn is_active() -> bool {
    !STATE.with(|s| s.get()).is_null()
}

pub fn active_mode() -> Option<Mode> {
    let p = STATE.with(|s| s.get());
    (!p.is_null()).then(|| unsafe { (*p).mode })
}

/// Switches the running overlay to another tool (from the capture bar).
pub fn set_mode(m: Mode) {
    let p = STATE.with(|s| s.get());
    if p.is_null() {
        return;
    }
    unsafe {
        let st = &mut *p;
        if st.mode != m {
            st.mode = m;
            st.dragging = false;
            st.down = None;
            st.chain.clear();
            st.update_hover();
            st.invalidate_all();
        }
    }
}

/// Ends the overlay so the daemon runs `a` instead (after `delay_ms`).
pub fn switch_to(a: crate::ipc::Action, delay_ms: u32) {
    let p = STATE.with(|s| s.get());
    if !p.is_null() {
        unsafe {
            (*p).switch = Some((a, delay_ms));
            (*p).done = true;
            let _ = PostMessageW((*p).hwnd, WM_NULL, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn cancel() {
    let p = STATE.with(|s| s.get());
    if !p.is_null() {
        unsafe {
            (*p).done = true;
            let _ = PostMessageW((*p).hwnd, WM_NULL, WPARAM(0), LPARAM(0));
        }
    }
}

fn select_inner(
    shot: &RgbaImage,
    vr: Rect,
    wins: &[WinInfo],
    mode: Mode,
    magnifier: bool,
    on_shown: impl FnOnce(),
) -> Option<Outcome> {
    unsafe {
        let hinst = GetModuleHandleW(None).ok()?;
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_CROSS).unwrap_or_default(),
            lpszClassName: w!("GlimpseOverlay"),
            ..Default::default()
        };
        RegisterClassExW(&wc);

        let (w, h) = (vr.w, vr.h);
        let screen = GetDC(HWND::default());
        let bright = Dib::new(screen, w, h);
        let dim = Dib::new(screen, w, h);
        let back = Dib::new(screen, w, h);
        ReleaseDC(HWND::default(), screen);
        let (bright, dim, back) = (bright?, dim?, back?);

        let n = w as usize * h as usize;
        let src = shot.as_raw();
        let bb = std::slice::from_raw_parts_mut(bright.bits, n * 4);
        let db = std::slice::from_raw_parts_mut(dim.bits, n * 4);
        for i in 0..n {
            let s = &src[i * 4..i * 4 + 4];
            bb[i * 4] = s[2];
            bb[i * 4 + 1] = s[1];
            bb[i * 4 + 2] = s[0];
            bb[i * 4 + 3] = 255;
            db[i * 4] = ((s[2] as u32 * 105) >> 8) as u8 + 6;
            db[i * 4 + 1] = ((s[1] as u32 * 100) >> 8) as u8 + 3;
            db[i * 4 + 2] = ((s[0] as u32 * 100) >> 8) as u8;
            db[i * 4 + 3] = 255;
        }

        let client = Rect::new(0, 0, w, h);
        let wins: Vec<(HWND, Rect)> = wins
            .iter()
            .filter_map(|wi| {
                wi.rect
                    .offset(-vr.x, -vr.y)
                    .intersect(&client)
                    .map(|r| (wi.hwnd, r))
            })
            .collect();
        let monitors = super::capture::monitors()
            .into_iter()
            .map(|m| m.offset(-vr.x, -vr.y))
            .collect();
        let (cx, cy) = super::capture::cursor_pos();

        let mut st = Box::new(State {
            hwnd: HWND::default(),
            origin: (vr.x, vr.y),
            w,
            h,
            bright,
            dim,
            back,
            wins,
            monitors,
            mode,
            magnifier,
            cursor: (cx - vr.x, cy - vr.y),
            down: None,
            dragging: false,
            hover: None,
            last_bounds: Vec::new(),
            result: None,
            switch: None,
            done: false,
            font: font(18, 600),
            font_small: font(15, 500),
            finder: None,
            chain: Vec::new(),
            level: 0,
        });
        // Paint the frozen frame into the back buffer once.
        let _ = BitBlt(st.back.dc, 0, 0, w, h, st.dim.dc, 0, 0, SRCCOPY);
        let raw: *mut State = &mut *st;
        STATE.with(|s| s.set(raw));

        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            w!("GlimpseOverlay"),
            w!("Glimpse"),
            WS_POPUP,
            vr.x,
            vr.y,
            w,
            h,
            None,
            None,
            hinst,
            None,
        );
        let Ok(hwnd) = hwnd else {
            STATE.with(|s| s.set(std::ptr::null_mut()));
            return None;
        };
        (*raw).hwnd = hwnd;
        (*raw).update_hover();
        let _ = ShowWindow(hwnd, SW_SHOW);
        super::gdi::force_foreground(hwnd);
        let _ = InvalidateRect(hwnd, None, false);
        on_shown();

        let mut msg = MSG::default();
        while !std::ptr::read_volatile(&(*raw).done) {
            let r = GetMessageW(&mut msg, None, 0, 0);
            if r.0 == 0 {
                PostQuitMessage(0);
                break;
            }
            if r.0 == -1 {
                break;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = DestroyWindow(hwnd);
        STATE.with(|s| s.set(std::ptr::null_mut()));
        let _ = DeleteObject(st.font);
        let _ = DeleteObject(st.font_small);
        st.finder = None;
        Some(if let Some((a, d)) = st.switch.take() {
            Outcome::Switch(a, d)
        } else if let Some(sel) = st.result.take() {
            Outcome::Selected(sel)
        } else {
            Outcome::Cancelled
        })
    }
}
