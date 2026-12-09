//! Finds UI elements (buttons, panels, images, list items…) under the cursor in any app via
//! UI Automation, for the "Element" capture tool.
//!
//! Lookups run on a worker thread because they talk to other processes and can take a few
//! tens of milliseconds; the overlay stays smooth and just shows the newest answer.
//!
//! The overlay covers the screen, so asking "what's under this point" would find the overlay
//! itself. Instead we start from the app window under the cursor (known from before the
//! overlay appeared) and walk down its element tree, always into the smallest child that
//! contains the point.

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
            let cond = uia.ControlViewCondition()?;
            Ok((cache, cond))
        }
    };
    let Ok((cache, cond)) = setup() else { return };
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
        let chain = unsafe { chain_at(&uia, &cache, &cond, HWND(hwnd as *mut _), pt) };
        if let Ok(mut g) = m.lock() {
            if g.quit {
                return;
            }
            g.result = Some((pt, chain));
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
    let rect = el.CachedBoundingRectangle().ok().and_then(|r| {
        let rc = Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top);
        (!rc.is_empty()).then_some(rc)
    });
    let kind = el
        .CachedLocalizedControlType()
        .map(|b| b.to_string())
        .unwrap_or_default();
    let name = el.CachedName().map(|b| b.to_string()).unwrap_or_default();
    let name: String = name.chars().take(28).collect();
    let label = match (kind.is_empty(), name.trim().is_empty()) {
        (false, false) => format!("{kind} “{}”", name.trim()),
        (false, true) => kind,
        (true, false) => format!("“{}”", name.trim()),
        _ => String::new(),
    };
    (rect, label)
}

unsafe fn chain_at(
    uia: &IUIAutomation,
    cache: &IUIAutomationCacheRequest,
    cond: &IUIAutomationCondition,
    hwnd: HWND,
    pt: (i32, i32),
) -> Vec<Elem> {
    let mut out = Vec::new();
    let Ok(root) = uia.ElementFromHandleBuildCache(hwnd, cache) else {
        return out;
    };
    let (r, k) = describe(&root);
    let Some(r) = r else { return out };
    out.push(Elem {
        rect: r,
        kind: if k.is_empty() { "window".into() } else { k },
    });
    let started = Instant::now();
    let mut cur = root;
    let mut cur_area = r.w as i64 * r.h as i64;
    for _ in 0..60 {
        if started.elapsed() > Duration::from_millis(700) {
            break;
        }
        let Ok(kids) = cur.FindAllBuildCache(TreeScope_Children, cond, cache) else {
            break;
        };
        let n = kids.Length().unwrap_or(0);
        let mut best: Option<(IUIAutomationElement, Rect, String, i64)> = None;
        for i in 0..n.min(4000) {
            let Ok(el) = kids.GetElement(i) else { continue };
            let (Some(rc), kind) = describe(&el) else {
                continue;
            };
            if !rc.contains(pt.0, pt.1) {
                continue;
            }
            let area = rc.w as i64 * rc.h as i64;
            if best.as_ref().is_none_or(|b| area < b.3) {
                best = Some((el, rc, kind, area));
            }
        }
        let Some((el, rc, kind, area)) = best else {
            break;
        };
        // Skip wrappers that are exactly the same size as their parent.
        if area < cur_area || out.last().map(|e| e.rect) != Some(rc) {
            out.push(Elem { rect: rc, kind });
        }
        cur = el;
        cur_area = area;
    }
    out
}
