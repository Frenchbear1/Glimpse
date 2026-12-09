//! Finds UI elements (buttons, panels, images, list items…) under the cursor in any app via
//! UI Automation, for the "Element" capture tool.
//!
//! Lookups run on a worker thread because they talk to other processes and can take a few
//! tens of milliseconds; the overlay stays smooth and just shows the newest answer.
//!
//! The overlay covers the screen, so asking "what's under this point" would find the overlay
//! itself. Instead we read the whole element tree of the app window under the cursor once
//! (known from before the overlay appeared) and hit-test it ourselves.

use crate::geom::Rect;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

pub const WM_ELEMENT_READY: u32 = 0x8000 + 50;

/// One level of the element chain, outermost (the window) first.
#[derive(Clone, Debug)]
pub struct Elem {
    pub rect: Rect,
    pub kind: String,
}

#[derive(Default)]
struct Inner {
    request: Option<((i32, i32), isize)>,
    result: Option<((i32, i32), Vec<Elem>)>,
    quit: bool,
}

pub struct Finder {
    shared: Arc<(Mutex<Inner>, Condvar)>,
    last_req: Option<(i32, i32)>,
}

impl Finder {
    /// `notify`: window that gets `WM_ELEMENT_READY` when an answer is ready.
    pub fn start(notify: HWND) -> Finder {
        let shared: Arc<(Mutex<Inner>, Condvar)> =
            Arc::new((Mutex::new(Inner::default()), Condvar::new()));
        let s2 = shared.clone();
        let notify = notify.0 as isize;
        std::thread::spawn(move || worker(s2, notify));
        Finder {
            shared,
            last_req: None,
        }
    }

    /// Asks for the element chain at a screen point inside top-level window `hwnd`.
    pub fn request(&mut self, pt: (i32, i32), hwnd: HWND) {
        if self.last_req == Some(pt) {
            return;
        }
        self.last_req = Some(pt);
        let (m, cv) = &*self.shared;
        if let Ok(mut g) = m.lock() {
            g.request = Some((pt, hwnd.0 as isize));
            cv.notify_one();
        }
    }

    pub fn take(&self) -> Option<((i32, i32), Vec<Elem>)> {
        self.shared.0.lock().ok().and_then(|mut g| g.result.take())
    }
}

impl Drop for Finder {
    fn drop(&mut self) {
        let (m, cv) = &*self.shared;
        if let Ok(mut g) = m.lock() {
            g.quit = true;
            cv.notify_one();
        }
    }
}

fn worker(shared: Arc<(Mutex<Inner>, Condvar)>, notify: isize) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let uia: Option<IUIAutomation> =
        unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok() };
    let Some(uia) = uia else {
        crate::config::log("element: UI Automation unavailable");
        return;
    };
    let setup = || -> windows::core::Result<(IUIAutomationCacheRequest, IUIAutomationCondition)> {
        unsafe {
            let cache = uia.CreateCacheRequest()?;
            cache.AddProperty(UIA_BoundingRectanglePropertyId)?;
            cache.AddProperty(UIA_LocalizedControlTypePropertyId)?;
            cache.AddProperty(UIA_NamePropertyId)?;
            cache.AddProperty(UIA_IsOffscreenPropertyId)?;
            // Every element, not just the "control view" (which hides most web page content).
            let cond = uia.CreateTrueCondition()?;
            Ok((cache, cond))
        }
    };
    let Ok((cache, cond)) = setup() else { return };
    // One snapshot of each app window's whole element tree per overlay session. The screen is
    // frozen while selecting, so after the first read every hover answer is instant.
    let mut snapshots: std::collections::HashMap<isize, Vec<Elem>> = Default::default();
    let (m, cv) = &*shared;
    loop {
        let req = {
            let mut g = match m.lock() {
                Ok(g) => g,
                Err(_) => return,
            };
            while g.request.is_none() && !g.quit {
                g = match cv.wait(g) {
                    Ok(g) => g,
                    Err(_) => return,
                };
            }
            if g.quit {
                return;
            }
            g.request.take().unwrap()
        };
        let (pt, hwnd) = req;
        let items = snapshots.entry(hwnd).or_insert_with(|| unsafe {
            let h = HWND(hwnd as *mut _);
            let t = Instant::now();
            let mut v = snapshot(&uia, &cache, &cond, h);
            if v.len() < 40 {
                // Chromium/Electron build their accessibility tree only once something asks
                // for it; give them a moment and read again.
                std::thread::sleep(Duration::from_millis(400));
                let again = snapshot(&uia, &cache, &cond, h);
                if again.len() > v.len() {
                    v = again;
                }
            }
            crate::config::log(&format!(
                "element: {} elements in {:?}",
                v.len(),
                t.elapsed()
            ));
            v
        });
        let chain = chain_for(items, pt);
        if let Ok(mut g) = m.lock() {
            if g.quit {
                return;
            }
            // Only answer the newest question.
            if g.request.is_none() {
                g.result = Some((pt, chain));
            }
        }
        unsafe {
            let _ = PostMessageW(
                HWND(notify as *mut _),
                WM_ELEMENT_READY,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

unsafe fn describe(el: &IUIAutomationElement) -> (Option<Rect>, String) {
    if el.CachedIsOffscreen().map(|b| b.as_bool()).unwrap_or(false) {
        return (None, String::new());
    }
    let rect = el.CachedBoundingRectangle().ok().and_then(|r| {
        let rc = Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top);
        (rc.w > 1 && rc.h > 1).then_some(rc)
    });
    let kind = el
        .CachedLocalizedControlType()
        .map(|b| b.to_string())
        .unwrap_or_default();
    let name = el.CachedName().map(|b| b.to_string()).unwrap_or_default();
    let name: String = name.trim().chars().take(28).collect();
    let label = match (kind.is_empty(), name.is_empty()) {
        (false, false) => format!("{kind} “{name}”"),
        (false, true) => kind,
        (true, false) => format!("“{name}”"),
        _ => String::new(),
    };
    (rect, label)
}

/// Every visible element in the window (one cross-process call for the whole tree).
unsafe fn snapshot(
    uia: &IUIAutomation,
    cache: &IUIAutomationCacheRequest,
    cond: &IUIAutomationCondition,
    hwnd: HWND,
) -> Vec<Elem> {
    let mut out = Vec::new();
    let Ok(root) = uia.ElementFromHandleBuildCache(hwnd, cache) else {
        return out;
    };
    let win = describe(&root).0;
    if let Ok(all) = root.FindAllBuildCache(TreeScope_Subtree, cond, cache) {
        let n = all.Length().unwrap_or(0).min(60_000);
        out.reserve(n as usize);
        for i in 0..n {
            let Ok(el) = all.GetElement(i) else { continue };
            let (Some(mut r), kind) = describe(&el) else {
                continue;
            };
            if let Some(w) = win {
                match r.intersect(&w) {
                    Some(c) => r = c,
                    None => continue,
                }
            }
            out.push(Elem { rect: r, kind });
        }
    }
    if out.is_empty() {
        if let Some(w) = win {
            out.push(Elem {
                rect: w,
                kind: "window".into(),
            });
        }
    }
    out
}

/// All elements under the point, biggest (the window) first, smallest (innermost) last.
fn chain_for(items: &[Elem], pt: (i32, i32)) -> Vec<Elem> {
    let mut hits: Vec<&Elem> = items
        .iter()
        .filter(|e| e.rect.contains(pt.0, pt.1))
        .collect();
    hits.sort_by_key(|e| std::cmp::Reverse(e.rect.w as i64 * e.rect.h as i64));
    let mut out: Vec<Elem> = Vec::new();
    for e in hits {
        match out.last_mut() {
            // Same box as the previous level (wrappers): keep one, prefer a descriptive label.
            Some(last) if last.rect == e.rect => {
                if last.kind.is_empty() || (!e.kind.is_empty() && e.kind.contains('“')) {
                    last.kind = e.kind.clone();
                }
            }
            _ => out.push(e.clone()),
        }
    }
    out
}
