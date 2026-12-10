//! "Add to clipboard": stack several captures so one Ctrl+V pastes them all.
//!
//! The clipboard gets every capture at once, in the formats different apps understand:
//!  * a file list (CF_HDROP): Discord, Slack, Teams, Explorer, browser uploads and email
//!    attachments paste each screenshot as its own file;
//!  * HTML with one <img> per capture: Word, Outlook, OneNote and rich-text editors;
//!  * one combined image (all captures stacked top to bottom) as PNG and bitmap, for apps
//!    that take a single picture (Paint, image editors, chat boxes that only take images).

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::{CF_DIB, CF_HDROP};

thread_local! {
    /// Captures Glimpse last put on the clipboard, and the clipboard's sequence number right
    /// after, to know if they're still what's on it.
    static LAST: RefCell<(Vec<PathBuf>, u32)> = const { RefCell::new((Vec::new(), 0)) };
}

/// What's on the clipboard from earlier captures (call *before* copying a new capture).
pub fn current_stack() -> Vec<PathBuf> {
    let seq = super::popup::clipboard_seq();
    LAST.with(|l| {
        let l = l.borrow();
        if l.1 == seq {
            l.0.clone()
        } else {
            Vec::new()
        }
    })
}

/// A single new capture was just copied.
pub fn note_single(file: Option<PathBuf>) {
    let seq = super::popup::clipboard_seq();
    LAST.with(|l| *l.borrow_mut() = (file.into_iter().collect(), seq));
}

/// Drops a deleted capture from the stack we remember.
pub fn forget(file: &Path) {
    LAST.with(|l| l.borrow_mut().0.retain(|f| f != file));
}

fn global(bytes: &[u8]) -> Option<HGLOBAL> {
    unsafe {
        let h = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)).ok()?;
        let p = GlobalLock(h) as *mut u8;
        if p.is_null() {
            return None;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
        let _ = GlobalUnlock(h);
        Some(h)
    }
}

fn hdrop(files: &[PathBuf]) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(&20u32.to_le_bytes()); // pFiles: offset of the list
    v.extend_from_slice(&0i32.to_le_bytes()); // pt.x
    v.extend_from_slice(&0i32.to_le_bytes()); // pt.y
    v.extend_from_slice(&0u32.to_le_bytes()); // fNC
    v.extend_from_slice(&1u32.to_le_bytes()); // fWide
    for f in files {
        for c in f.to_string_lossy().encode_utf16() {
            v.extend_from_slice(&c.to_le_bytes());
        }
        v.extend_from_slice(&0u16.to_le_bytes());
    }
    v.extend_from_slice(&0u16.to_le_bytes());
    v
}

fn html(files: &[PathBuf]) -> Vec<u8> {
    let mut frag = String::new();
    for f in files {
        let url = format!("file:///{}", f.to_string_lossy().replace('\\', "/"));
        frag.push_str(&format!("<img src=\"{}\"><br>", url.replace('"', "%22")));
    }
    let head = "Version:0.9\r\nStartHTML:0000000000\r\nEndHTML:0000000000\r\nStartFragment:0000000000\r\nEndFragment:0000000000\r\n";
    let pre = "<html><body><!--StartFragment-->";
    let post = "<!--EndFragment--></body></html>";
    let start_html = head.len();
    let start_frag = start_html + pre.len();
    let end_frag = start_frag + frag.len();
    let end_html = end_frag + post.len();
    let head = head
        .replacen(
            "StartHTML:0000000000",
            &format!("StartHTML:{start_html:010}"),
            1,
        )
        .replacen("EndHTML:0000000000", &format!("EndHTML:{end_html:010}"), 1)
        .replacen(
            "StartFragment:0000000000",
            &format!("StartFragment:{start_frag:010}"),
            1,
        )
        .replacen(
            "EndFragment:0000000000",
            &format!("EndFragment:{end_frag:010}"),
            1,
        );
    let mut out = format!("{head}{pre}{frag}{post}").into_bytes();
    out.push(0);
    out
}

/// All captures stacked top to bottom on white, with a small gap.
fn combined(files: &[PathBuf]) -> Option<image::RgbaImage> {
    let imgs: Vec<image::RgbaImage> = files
        .iter()
        .filter_map(|f| image::open(f).ok().map(|i| i.to_rgba8()))
        .collect();
    if imgs.is_empty() {
        return None;
    }
    let gap = 12u32;
    let w = imgs.iter().map(|i| i.width()).max().unwrap_or(1);
    let h: u32 = imgs.iter().map(|i| i.height()).sum::<u32>() + gap * (imgs.len() as u32 - 1);
    let mut out = image::RgbaImage::from_pixel(w, h, image::Rgba([255, 255, 255, 255]));
    let mut y = 0i64;
    for i in &imgs {
        image::imageops::overlay(&mut out, i, 0, y);
        y += i.height() as i64 + gap as i64;
    }
    Some(out)
}

fn dib(img: &image::RgbaImage) -> Vec<u8> {
    let (w, h) = img.dimensions();
    let mut v = Vec::with_capacity(40 + (w * h * 4) as usize);
    v.extend_from_slice(&40u32.to_le_bytes());
    v.extend_from_slice(&(w as i32).to_le_bytes());
    v.extend_from_slice(&(h as i32).to_le_bytes()); // bottom-up
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&32u16.to_le_bytes());
    v.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    v.extend_from_slice(&(w * h * 4).to_le_bytes());
    v.extend_from_slice(&[0u8; 16]);
    for y in (0..h).rev() {
        for x in 0..w {
            let p = img.get_pixel(x, y).0;
            v.extend_from_slice(&[p[2], p[1], p[0], 255]);
        }
    }
    v
}

fn png(img: &image::RgbaImage) -> Option<Vec<u8>> {
    use image::ImageEncoder;
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new_with_quality(
        &mut out,
        image::codecs::png::CompressionType::Fast,
        image::codecs::png::FilterType::Adaptive,
    )
    .write_image(
        img.as_raw(),
        img.width(),
        img.height(),
        image::ExtendedColorType::Rgba8,
    )
    .ok()?;
    Some(out)
}

/// Puts all `files` on the clipboard together. Returns how many were placed.
pub fn set_files(files: &[PathBuf]) -> Result<usize, String> {
    let files: Vec<PathBuf> = files.iter().filter(|f| f.is_file()).cloned().collect();
    if files.is_empty() {
        return Err("No files to copy".into());
    }
    let combo = combined(&files);
    unsafe {
        let mut opened = false;
        for _ in 0..20 {
            if OpenClipboard(None).is_ok() {
                opened = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        if !opened {
            return Err("The clipboard is busy".into());
        }
        let _ = EmptyClipboard();
        let put = |fmt: u32, bytes: &[u8]| {
            if let Some(h) = global(bytes) {
                let _ = SetClipboardData(fmt, HANDLE(h.0));
            }
        };
        put(CF_HDROP.0 as u32, &hdrop(&files));
        let reg = |name: &str| {
            let w = super::gdi::wide(name);
            RegisterClipboardFormatW(PCWSTR(w.as_ptr()))
        };
        // Copy (not move) when pasted into Explorer.
        put(reg("Preferred DropEffect"), &1u32.to_le_bytes());
        put(reg("HTML Format"), &html(&files));
        if let Some(img) = &combo {
            if let Some(p) = png(img) {
                put(reg("PNG"), &p);
            }
            put(CF_DIB.0 as u32, &dib(img));
        }
        let _ = CloseClipboard();
    }
    let seq = super::popup::clipboard_seq();
    let n = files.len();
    LAST.with(|l| *l.borrow_mut() = (files, seq));
    Ok(n)
}
