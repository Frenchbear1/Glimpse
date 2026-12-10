//! Glimpse's own capture popup: a small floating card (preview, "Copied to clipboard",
//! Edit / Delete / Show in folder) that slides in, pauses while you hover it, and fades out.
//! Position, size, timing and contents come from Settings. Doesn't depend on Windows
//! notifications (which Focus Assist / Do Not Disturb can silently swallow).

use crate::config::{Corner, Popup as PopupCfg};
use crate::popupui::{self, Btn, Hit, View};
use crate::render::Fonts;
use image::RgbaImage;
use std::cell::Cell;
use std::ffi::c_void;
use std::path::PathBuf;
use std::time::Instant;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const TIMER: usize = 7;
const FADE_MS: f32 = 160.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    In,
    Shown,
    Out,
}

struct State {
    hwnd: HWND,
    fonts: Fonts,
    scale: f32,
    cfg: PopupCfg,
    thumb: Option<RgbaImage>,
    /// A small copy of the capture, to rebuild the preview if the size setting changes.
    full: Option<RgbaImage>,
    title: String,
    info: Option<String>,
    /// Buttons that make sense for this capture…
    buttons: Vec<Btn>,
    /// …and the ones the settings currently allow.
    visible_buttons: Vec<Btn>,
    ok: bool,
    file: Option<PathBuf>,
    saved: bool,
    /// Earlier captures still on the clipboard (for "Add to clipboard with previous").
    stack_base: Vec<PathBuf>,
    stacked: bool,
    stack_text: String,
    /// Settings preview: buttons are shown but do nothing.
    preview: bool,
    clip_seq: Option<u32>,
    hover: Option<Hit>,
    pressed: Option<Hit>,
    phase: Phase,
    t_phase: Instant,
    remaining_ms: f32,
    total_ms: f32,
    last_tick: Instant,
    alpha: f32,
    /// Final top-left position (physical px) and the direction it slides in from.
    pos: (i32, i32),
    slide: (i32, i32),
    size: (i32, i32),
}

thread_local! {
    static STATE: Cell<*mut State> = const { Cell::new(std::ptr::null_mut()) };
}

fn st() -> Option<&'static mut State> {
    let p = STATE.with(|s| s.get());
    (!p.is_null()).then(|| unsafe { &mut *p })
}

// ---------------------------------------------------------------- sound

static SHUTTER: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();

/// A short, soft synthetic click (used when sound is on but no file was chosen).
fn shutter_wav() -> &'static [u8] {
    SHUTTER.get_or_init(|| {
        let rate = 22050u32;
        let n = (rate as f32 * 0.16) as usize;
        let mut seed: u32 = 0x1234_5678;
        let mut samples = vec![0i16; n];
        let mut lp = 0f32;
        for (i, s) in samples.iter_mut().enumerate() {
            let t = i as f32 / rate as f32;
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let noise = (seed as f32 / u32::MAX as f32) * 2.0 - 1.0;
            // two clicks: shutter opening and closing
            let env = |start: f32, len: f32, amp: f32| {
                if t >= start {
                    amp * (-(t - start) / len).exp()
                } else {
                    0.0
                }
            };
            let e = env(0.0, 0.006, 1.0) + env(0.055, 0.012, 0.8);
            lp += (noise - lp) * 0.45; // soften the hiss
            let v = (lp * e * 0.35).clamp(-1.0, 1.0);
            *s = (v * i16::MAX as f32) as i16;
        }
        let data_len = (samples.len() * 2) as u32;
        let mut w = Vec::with_capacity(44 + data_len as usize);
        w.extend_from_slice(b"RIFF");
        w.extend_from_slice(&(36 + data_len).to_le_bytes());
        w.extend_from_slice(b"WAVEfmt ");
        w.extend_from_slice(&16u32.to_le_bytes());
        w.extend_from_slice(&1u16.to_le_bytes()); // PCM
        w.extend_from_slice(&1u16.to_le_bytes()); // mono
        w.extend_from_slice(&rate.to_le_bytes());
        w.extend_from_slice(&(rate * 2).to_le_bytes());
        w.extend_from_slice(&2u16.to_le_bytes());
        w.extend_from_slice(&16u16.to_le_bytes());
        w.extend_from_slice(b"data");
        w.extend_from_slice(&data_len.to_le_bytes());
        for s in samples {
            w.extend_from_slice(&s.to_le_bytes());
        }
        w
    })
}

pub fn play_shutter() {
    use windows::Win32::Media::Audio::*;
    let wav = shutter_wav();
    unsafe {
        let _ = PlaySoundW(
            PCWSTR(wav.as_ptr() as *const u16),
            None,
            SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
        );
    }
}

// ---------------------------------------------------------------- clipboard

pub fn clipboard_seq() -> u32 {
    unsafe { windows::Win32::System::DataExchange::GetClipboardSequenceNumber() }
}

fn clear_clipboard_if_ours(seq: Option<u32>) {
    use windows::Win32::System::DataExchange::*;
    if seq.is_some_and(|s| s == clipboard_seq()) {
        unsafe {
            if OpenClipboard(None).is_ok() {
                let _ = EmptyClipboard();
                let _ = CloseClipboard();
            }
        }
    }
}

// ---------------------------------------------------------------- window

/// The popup as it should look *right now*, applying the current settings to everything we
/// know about the capture (so toggles in Settings take effect even on a popup that's showing).
fn view(s: &State) -> View<'_> {
    let c = &s.cfg;
    View {
        scale: s.scale,
        width: c.size.width(),
        preview: s.thumb.as_ref().filter(|_| c.show_preview),
        title: if c.show_title || !s.ok { &s.title } else { "" },
        info: s.info.as_deref().filter(|_| c.show_info),
        buttons: &s.visible_buttons,
        stack_label: (c.btn_stack
            && (s.preview || (s.file.is_some() && (s.stacked || !s.stack_base.is_empty()))))
        .then_some(s.stack_text.as_str()),
        stack_done: s.stacked,
        hover: s.hover,
        pressed: s.pressed,
        progress: (s.total_ms > 0.0 && s.phase != Phase::Out).then(|| s.remaining_ms / s.total_ms),
        ok: s.ok,
        fonts: &s.fonts,
    }
}

fn present(s: &mut State) {
    let (buf, w, h) = popupui::render(&view(s));
    s.size = (w, h);
    let k = 1.0 - s.alpha;
    let pos = POINT {
        x: s.pos.0 + (s.slide.0 as f32 * k) as i32,
        y: s.pos.1 + (s.slide.1 as f32 * k) as i32,
    };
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
            let size = SIZE { cx: w, cy: h };
            let src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: 0,
                BlendFlags: 0,
                SourceConstantAlpha: (s.alpha.clamp(0.0, 1.0) * 255.0) as u8,
                AlphaFormat: 1,
            };
            let r = UpdateLayeredWindow(
                s.hwnd,
                screen,
                Some(&pos),
                Some(&size),
                mem,
                Some(&src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            if let Err(e) = r {
                crate::config::log(&format!("popup: UpdateLayeredWindow failed: {e}"));
            }
            SelectObject(mem, old);
            let _ = DeleteObject(bmp);
        }
        let _ = DeleteDC(mem);
        ReleaseDC(HWND::default(), screen);
    }
}

fn hide(s: &mut State) {
    unsafe {
        let _ = KillTimer(s.hwnd, TIMER);
        let _ = ShowWindow(s.hwnd, SW_HIDE);
    }
    s.thumb = None;
}

fn start_out(s: &mut State) {
    if s.phase != Phase::Out {
        s.phase = Phase::Out;
        s.t_phase = Instant::now();
    }
}

fn wait_for_file(p: &std::path::Path) -> bool {
    // The capture is saved in the background; give it a moment if a button is clicked instantly.
    for _ in 0..100 {
        if std::fs::metadata(p).map(|m| m.len() > 0).unwrap_or(false) {
            super::hud::sleep_pump(60); // let the writer finish
            return true;
        }
        super::hud::sleep_pump(30);
    }
    false
}

fn act(s: &mut State, h: Hit) {
    // No animation ticks while a button waits for the background save to finish.
    unsafe {
        let _ = KillTimer(s.hwnd, TIMER);
    }
    act_inner(s, h);
    s.last_tick = Instant::now();
    unsafe {
        let _ = SetTimer(s.hwnd, TIMER, 15, None);
    }
}

fn act_inner(s: &mut State, h: Hit) {
    if s.preview {
        // Preview from Settings: nothing real to edit, delete or copy.
        if h == Hit::Close {
            start_out(s);
        }
        return;
    }
    match h {
        Hit::Close => start_out(s),
        Hit::Preview | Hit::Btn(Btn::Edit) => {
            if let Some(f) = s.file.clone() {
                if wait_for_file(&f) {
                    let fs = f.to_string_lossy().to_string();
                    if s.saved {
                        crate::ipc::spawn_self(&["--edit", &fs, "--saved", &fs]);
                    } else {
                        crate::ipc::spawn_self(&["--edit", &fs]);
                    }
                }
            }
            start_out(s);
        }
        Hit::Btn(Btn::Delete) => {
            if let Some(f) = s.file.take() {
                if wait_for_file(&f) {
                    let _ = std::fs::remove_file(&f);
                }
                super::clipstack::forget(&f);
            }
            clear_clipboard_if_ours(s.clip_seq);
            s.title = "Screenshot deleted".into();
            s.info = None;
            s.buttons.clear();
            s.visible_buttons.clear();
            s.thumb = None;
            s.full = None;
            s.ok = false;
            s.hover = None;
            s.total_ms = 1400.0;
            s.remaining_ms = 1400.0;
            reposition(s);
            present(s);
        }
        Hit::Btn(Btn::Stack) => {
            if s.stacked {
                return;
            }
            let Some(f) = s.file.clone() else { return };
            if !wait_for_file(&f) {
                return;
            }
            let mut files = s.stack_base.clone();
            for p in &files {
                wait_for_file(p);
            }
            files.push(f);
            match super::clipstack::set_files(&files) {
                Ok(n) => {
                    s.stacked = true;
                    s.stack_text = format!("✓  {n} screenshots on the clipboard");
                    s.title = format!("{n} screenshots ready to paste");
                    // give a moment longer to read it
                    s.remaining_ms = s.remaining_ms.max(2500.0);
                }
                Err(e) => {
                    s.stack_text = format!("Couldn't combine: {e}");
                }
            }
            s.hover = None;
            reposition(s);
            present(s);
        }
        Hit::Btn(Btn::Folder) => {
            if let Some(f) = s.file.clone() {
                if wait_for_file(&f) {
                    crate::platform::show_in_folder(&f);
                }
            }
            start_out(s);
        }
    }
}

fn work_area_at_cursor() -> crate::geom::Rect {
    unsafe {
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let hm = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hm, &mut mi).as_bool() {
            super::capture::rect_from(&mi.rcWork)
        } else {
            super::capture::virtual_rect()
        }
    }
}

fn scale_at(r: crate::geom::Rect) -> f32 {
    unsafe {
        let hm = MonitorFromPoint(
            POINT {
                x: r.x + r.w / 2,
                y: r.y + r.h / 2,
            },
            MONITOR_DEFAULTTONEAREST,
        );
        let (mut dx, mut dy) = (96u32, 96u32);
        if GetDpiForMonitor(hm, MDT_EFFECTIVE_DPI, &mut dx, &mut dy).is_ok() {
            dx.max(96) as f32 / 96.0
        } else {
            1.0
        }
    }
}

fn filter_buttons(s: &mut State) {
    let c = &s.cfg;
    s.visible_buttons = s
        .buttons
        .iter()
        .copied()
        .filter(|b| match b {
            Btn::Edit => c.btn_edit,
            Btn::Delete => c.btn_delete,
            Btn::Folder => c.btn_folder,
            Btn::Stack => false,
        })
        .collect();
}

/// Settings changed: restyle the popup if it's on screen.
pub fn apply_settings(cfg: &PopupCfg) {
    let Some(s) = st() else { return };
    let size_changed = s.cfg.size != cfg.size;
    s.cfg = cfg.clone();
    filter_buttons(s);
    if !unsafe { IsWindowVisible(s.hwnd).as_bool() } {
        return;
    }
    if size_changed {
        s.thumb = s.full.as_ref().map(|img| make_thumb(img, cfg, s.scale));
    }
    s.hover = None;
    reposition(s);
    present(s);
}

fn make_thumb(img: &RgbaImage, cfg: &PopupCfg, scale: f32) -> RgbaImage {
    let (pw, ph) = popupui::preview_size(cfg.size.width(), scale, img.dimensions());
    // Tall captures (scrolling pages): show the top of the page.
    let (w, h) = img.dimensions();
    let want_h = ((ph as f32 / pw as f32) * w as f32).round() as u32;
    let src = if want_h < h {
        image::imageops::crop_imm(img, 0, 0, w, want_h.max(1)).to_image()
    } else {
        img.clone()
    };
    image::imageops::thumbnail(&src, pw, ph)
}

/// Works out the final position from the configured corner (and the slide-in direction).
fn reposition(s: &mut State) {
    let wa = work_area_at_cursor();
    let l = popupui::layout(&view(s));
    let (w, h) = (l.w, l.h);
    let m = (popupui::MARGIN * s.scale) as i32; // shadow margin is already transparent
    let gap = (6.0 * s.scale) as i32 - m;
    let x = match s.cfg.corner {
        Corner::TopLeft | Corner::BottomLeft => wa.x + gap,
        Corner::TopRight | Corner::BottomRight => wa.right() - w - gap,
        Corner::TopCenter | Corner::BottomCenter => wa.x + (wa.w - w) / 2,
    };
    let top = matches!(
        s.cfg.corner,
        Corner::TopLeft | Corner::TopRight | Corner::TopCenter
    );
    let y = if top {
        wa.y + gap
    } else {
        wa.bottom() - h - gap
    };
    s.pos = (x, y);
    let d = (14.0 * s.scale) as i32;
    s.slide = if top { (0, -d) } else { (0, d) };
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(s) = st() else {
        return DefWindowProcW(hwnd, msg, wp, lp);
    };
    let xy = |lp: LPARAM| {
        (
            (lp.0 & 0xffff) as i16 as f32,
            ((lp.0 >> 16) & 0xffff) as i16 as f32,
        )
    };
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_NCHITTEST => {
            let (sx, sy) = xy(lp);
            let mut pt = POINT {
                x: sx as i32,
                y: sy as i32,
            };
            let _ = ScreenToClient(hwnd, &mut pt);
            let l = popupui::layout(&view(s));
            if popupui::in_card(&l, pt.x as f32, pt.y as f32) {
                LRESULT(HTCLIENT as isize)
            } else {
                LRESULT(HTTRANSPARENT as isize)
            }
        }
        WM_SETCURSOR => {
            let c = if s.hover.is_some() {
                IDC_HAND
            } else {
                IDC_ARROW
            };
            SetCursor(LoadCursorW(None, c).unwrap_or_default());
            LRESULT(1)
        }
        WM_MOUSEMOVE => {
            let (x, y) = xy(lp);
            let h = popupui::hit(&popupui::layout(&view(s)), x, y);
            if h != s.hover {
                s.hover = h;
                present(s);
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
        0x02A3 => {
            // WM_MOUSELEAVE
            s.hover = None;
            s.pressed = None;
            present(s);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = xy(lp);
            s.pressed = popupui::hit(&popupui::layout(&view(s)), x, y);
            SetCapture(hwnd);
            present(s);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let _ = ReleaseCapture();
            let (x, y) = xy(lp);
            let h = popupui::hit(&popupui::layout(&view(s)), x, y);
            let p = s.pressed.take();
            if let (Some(h), true) = (h, h == p) {
                act(s, h);
            } else {
                present(s);
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            start_out(s);
            LRESULT(0)
        }
        WM_TIMER => {
            let now = Instant::now();
            let dt = now.duration_since(s.last_tick).as_secs_f32() * 1000.0;
            s.last_tick = now;
            let t = now.duration_since(s.t_phase).as_secs_f32() * 1000.0;
            match s.phase {
                Phase::In => {
                    s.alpha = (t / FADE_MS).min(1.0);
                    if s.alpha >= 1.0 {
                        s.phase = Phase::Shown;
                        s.t_phase = now;
                    }
                }
                Phase::Shown => {
                    if s.total_ms > 0.0 && s.hover.is_none() && s.pressed.is_none() {
                        s.remaining_ms -= dt;
                        if s.remaining_ms <= 0.0 {
                            start_out(s);
                        }
                    }
                }
                Phase::Out => {
                    s.alpha = 1.0 - (t / FADE_MS).min(1.0);
                    if s.alpha <= 0.0 {
                        hide(s);
                        return LRESULT(0);
                    }
                }
            }
            present(s);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn ensure_window() -> Option<&'static mut State> {
    if let Some(s) = st() {
        return Some(s);
    }
    unsafe {
        let hinst = GetModuleHandleW(None).ok()?;
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: w!("GlimpsePopup"),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("GlimpsePopup"),
            w!("Glimpse"),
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
        .ok()?;
        // Never show up in later screenshots.
        let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
        let s = Box::new(State {
            hwnd,
            fonts: Fonts::load(),
            scale: 1.0,
            cfg: PopupCfg::default(),
            thumb: None,
            full: None,
            title: String::new(),
            info: None,
            buttons: vec![],
            visible_buttons: vec![],
            ok: true,
            file: None,
            saved: false,
            stack_base: Vec::new(),
            stacked: false,
            stack_text: String::new(),
            preview: false,
            clip_seq: None,
            hover: None,
            pressed: None,
            phase: Phase::In,
            t_phase: Instant::now(),
            remaining_ms: 0.0,
            total_ms: 0.0,
            last_tick: Instant::now(),
            alpha: 0.0,
            pos: (0, 0),
            slide: (0, 0),
            size: (0, 0),
        });
        STATE.with(|c| c.set(Box::into_raw(s)));
    }
    st()
}

/// Shows the popup for a fresh capture (replacing any popup already on screen).
pub fn show(
    img: &RgbaImage,
    file: Option<PathBuf>,
    saved: bool,
    copied: bool,
    clip_seq: Option<u32>,
    stack_base: Vec<PathBuf>,
    cfg: &PopupCfg,
) {
    let Some(s) = ensure_window() else {
        crate::config::log("popup: could not create the popup window");
        return;
    };
    crate::config::log(&format!(
        "popup: build {} settings {:?}",
        crate::ipc::BUILD,
        cfg
    ));
    s.stacked = false;
    s.preview = false;
    s.stack_text = format!("Add to clipboard with previous ({})", stack_base.len() + 1);
    s.stack_base = stack_base;
    let wa = work_area_at_cursor();
    s.scale = scale_at(wa);
    s.cfg = cfg.clone();
    // Keep a modest copy (top of the image, max ~900 px wide) for live re-styling.
    let (iw, ih) = img.dimensions();
    let cw = iw.min(900);
    let small = image::imageops::thumbnail(
        &image::imageops::crop_imm(img, 0, 0, iw, ih.min(iw)).to_image(),
        cw,
        ((ih.min(iw) as f32 / iw as f32) * cw as f32).max(1.0) as u32,
    );
    s.thumb = Some(make_thumb(img, cfg, s.scale));
    s.full = Some(small);
    s.title = match (copied, saved) {
        (true, _) => "Copied to clipboard".into(),
        (false, true) => "Screenshot saved".into(),
        _ => "Screenshot taken".into(),
    };
    s.info = Some({
        let (w, h) = img.dimensions();
        match (&file, saved) {
            (Some(f), true) => format!(
                "{w} × {h}  ·  {}",
                f.file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default()
            ),
            _ => format!("{w} × {h}"),
        }
    });
    s.buttons.clear();
    if file.is_some() {
        s.buttons.push(Btn::Edit);
        s.buttons.push(Btn::Delete);
        if saved {
            s.buttons.push(Btn::Folder);
        }
    }
    filter_buttons(s);
    s.ok = true;
    s.file = file;
    s.saved = saved;
    s.clip_seq = clip_seq;
    s.hover = None;
    s.pressed = None;
    s.total_ms = cfg.seconds as f32 * 1000.0;
    s.remaining_ms = s.total_ms;
    s.phase = Phase::In;
    s.t_phase = Instant::now();
    s.last_tick = Instant::now();
    s.alpha = 0.0;
    reposition(s);
    present(s);
    unsafe {
        let _ = SetWindowPos(
            s.hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        let _ = SetTimer(s.hwnd, TIMER, 15, None);
    }
}

/// "Preview popup" from Settings: shows the newest screenshot (or a sample) with the current settings.
pub fn show_test(cfg: &crate::config::Config) {
    let newest = std::fs::read_dir(&cfg.save_dir).ok().and_then(|rd| {
        rd.flatten()
            .filter(|e| {
                e.path()
                    .extension()
                    .and_then(|x| x.to_str())
                    .is_some_and(|x| {
                        matches!(x.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg")
                    })
            })
            .max_by_key(|e| e.metadata().and_then(|m| m.modified()).ok())
            .map(|e| e.path())
    });
    let img = newest
        .as_ref()
        .and_then(|p| image::open(p).ok())
        .map(|i| i.to_rgba8())
        .unwrap_or_else(|| {
            RgbaImage::from_fn(1280, 720, |x, y| {
                image::Rgba([40 + (x / 8) as u8, 60 + (y / 6) as u8, 200, 255])
            })
        });
    if cfg.sound {
        crate::platform::play_capture_sound(cfg.sound_file.as_deref());
    }
    // Preview only: no file means Delete can't remove anything real.
    show(&img, None, false, true, None, Vec::new(), &cfg.popup);
    if let Some(s) = st() {
        if let Some(p) = newest {
            s.info = Some(format!(
                "Preview  ·  {}",
                p.file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default()
            ));
        }
        // All buttons (filtered by the settings), but harmless: there's no real file.
        s.buttons = vec![Btn::Edit, Btn::Delete, Btn::Folder];
        s.preview = true;
        s.stack_text = "Add to clipboard with previous (2)".into();
        filter_buttons(s);
        reposition(s);
        present(s);
    }
}
