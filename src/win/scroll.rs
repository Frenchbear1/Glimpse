//! Scrolling capture engine: drives the mouse wheel over the chosen area, waits for the page
//! to settle after each scroll, and feeds frames to the stitcher. Adapts the scroll step to
//! the page, recovers when it overshoots, and stops at the end of the page, on Esc, or when
//! the user moves the mouse.

use super::capture::{grab, monitor_at};
use super::hud::{sleep_pump, Hud};
use super::overlay::Selection;
use crate::config::Config;
use crate::stitch::{Push, Stitcher};
use image::RgbaImage;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

fn wheel(notches: i32) {
    if notches == 0 {
        return;
    }
    let delta: i32 = if notches > 0 { 120 } else { -120 };
    let one = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: delta as u32,
                dwFlags: MOUSEEVENTF_WHEEL,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    let inputs = vec![one; notches.unsigned_abs() as usize];
    unsafe {
        SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

fn esc_pressed() -> bool {
    unsafe { (GetAsyncKeyState(VK_ESCAPE.0 as i32) as u16 & 0x8000) != 0 }
}

fn cursor_moved(home: (i32, i32)) -> bool {
    let (x, y) = super::capture::cursor_pos();
    (x - home.0).abs() > 8 || (y - home.1).abs() > 8
}

/// Same picture, ignoring small animations (a "now playing" icon, a blinking caret, a
/// progress bar): at most ~1.5% of rows may differ.
fn same(a: &RgbaImage, b: &RgbaImage) -> bool {
    if a.dimensions() != b.dimensions() {
        return false;
    }
    let (w, h) = a.dimensions();
    let stride = w as usize * 4;
    let allowed = (h as usize / 66).max(1);
    let mut diff = 0;
    for (ra, rb) in a
        .as_raw()
        .chunks_exact(stride)
        .zip(b.as_raw().chunks_exact(stride))
    {
        if ra != rb {
            diff += 1;
            if diff > allowed {
                return false;
            }
        }
    }
    true
}

/// Grabs frames until two consecutive ones are identical (smooth scrolling has finished),
/// or the time budget runs out (animations).
fn settled(rect: crate::geom::Rect, settle_ms: u64) -> Option<RgbaImage> {
    let start = Instant::now();
    let budget = Duration::from_millis((settle_ms * 8).clamp(400, 2500));
    sleep_pump(settle_ms / 2 + 15);
    let mut prev = grab(rect)?;
    loop {
        sleep_pump((settle_ms / 3).max(25));
        let cur = grab(rect)?;
        if same(&prev, &cur) || start.elapsed() > budget {
            return Some(cur);
        }
        prev = cur;
    }
}

pub enum Outcome {
    Done(RgbaImage),
    Cancelled,
}

pub fn run(sel: &Selection, cfg: &Config) -> Result<Outcome, String> {
    let rect = sel.rect;
    let point = sel.click;
    let settle = cfg.scroll_settle_ms.clamp(30, 1000) as u64;
    let mon = monitor_at(point.0, point.1);
    let hud = Hud::new();

    unsafe {
        let target = sel.hwnd.unwrap_or_else(|| {
            let h = WindowFromPoint(POINT {
                x: point.0,
                y: point.1,
            });
            GetAncestor(h, GA_ROOT)
        });
        if !target.is_invalid() {
            let _ = SetForegroundWindow(target);
        }
        let _ = SetCursorPos(point.0, point.1);
    }
    hud.show("Scrolling capture…  Esc or move the mouse to stop", mon);
    sleep_pump(180);

    if cfg.scroll_to_top {
        hud.show("Going to the top…", mon);
        let mut last = settled(rect, settle).ok_or("Screen capture failed")?;
        for _ in 0..80 {
            if esc_pressed() {
                return Ok(Outcome::Cancelled);
            }
            wheel(15);
            let f = settled(rect, settle).ok_or("Screen capture failed")?;
            if same(&f, &last) {
                break;
            }
            last = f;
        }
    }

    let first = settled(rect, settle).ok_or("Screen capture failed")?;
    let mut st = Stitcher::new(first, cfg.scroll_trim);
    let mut notches: i32 = 2;
    // Pixels scrolled per wheel notch, learned from the page as we go.
    let mut per_notch: Option<f32> = None;
    let mut same_count = 0;
    let mut lost_count = 0;
    let max_h = cfg.scroll_max_height.max(1000);
    let mut stopped_by_user = false;

    loop {
        if esc_pressed() || cursor_moved(point) {
            stopped_by_user = true;
            break;
        }
        hud.show(
            &format!(
                "Scrolling capture…  {} frames · {} px   (Esc to stop)",
                st.frames,
                st.height()
            ),
            mon,
        );
        wheel(-notches);
        let Some(f) = settled(rect, settle) else {
            break;
        };
        let hint = per_notch.map(|p| (p * notches as f32).round() as u32);
        match st.push_with_hint(f, hint) {
            Push::Appended(dy) => {
                same_count = 0;
                lost_count = 0;
                let p = dy as f32 / notches as f32;
                per_notch = Some(match per_notch {
                    Some(old) if dy < (rect.h as u32) / 2 => old * 0.5 + p * 0.5,
                    _ => p,
                });
                // Aim for ~50% of the visible area per step: big steps, safe overlap.
                if let (Some(a), Some(p)) = (st.area(), per_notch) {
                    if p > 1.0 {
                        notches = ((a.h() as f32 * 0.5 / p).floor() as i32).clamp(1, 25);
                    }
                }
            }
            Push::Same => {
                same_count += 1;
                if same_count >= 2 {
                    break; // reached the end
                }
                sleep_pump(settle * 2);
            }
            Push::Lost => {
                // Probably scrolled further than the visible area (no overlap left):
                // go back most of the way and continue with smaller steps.
                lost_count += 1;
                crate::config::log(&format!(
                    "scroll: lost track (notches {notches}, per notch {per_notch:?})"
                ));
                if lost_count > 4 {
                    break;
                }
                let back = (notches * 2 / 3).max(1);
                let net = (notches - back).max(1);
                wheel(back);
                notches = (notches / 2).max(1);
                if let Some(f) = settled(rect, settle) {
                    let hint = per_notch.map(|p| (p * net as f32) as u32);
                    if let Push::Appended(_) = st.push_with_hint(f, hint) {
                        lost_count = 0;
                    }
                }
            }
        }
        if st.height() >= max_h {
            break;
        }
    }
    hud.hide();
    if stopped_by_user && st.frames <= 1 && esc_pressed() {
        return Ok(Outcome::Cancelled);
    }
    let mut img = st.finish();
    if img.height() > max_h {
        img = image::imageops::crop_imm(&img, 0, 0, img.width(), max_h).to_image();
    }
    Ok(Outcome::Done(img))
}
