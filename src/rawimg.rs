//! Fast hand-off of captures from the tray daemon to an editor process
//! (uncompressed, so even a 30 000 px scrolling capture opens instantly).

use image::RgbaImage;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

const MAGIC: &[u8; 4] = b"GLMP";

pub fn temp_path() -> PathBuf {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("glimpse-{}-{}.raw", std::process::id(), n))
}

pub fn write_raw(path: &Path, img: &RgbaImage) -> std::io::Result<()> {
    let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
    f.write_all(MAGIC)?;
    f.write_all(&img.width().to_le_bytes())?;
    f.write_all(&img.height().to_le_bytes())?;
    f.write_all(img.as_raw())?;
    f.flush()
}

fn read_raw(path: &Path) -> Option<RgbaImage> {
    let mut f = std::fs::File::open(path).ok()?;
    let mut hdr = [0u8; 12];
    f.read_exact(&mut hdr).ok()?;
    if &hdr[..4] != MAGIC {
        return None;
    }
    let w = u32::from_le_bytes(hdr[4..8].try_into().ok()?);
    let h = u32::from_le_bytes(hdr[8..12].try_into().ok()?);
    let mut buf = vec![0u8; w as usize * h as usize * 4];
    f.read_exact(&mut buf).ok()?;
    RgbaImage::from_raw(w, h, buf)
}

/// Loads a capture hand-off file (deleting it afterwards) or any normal image file.
pub fn load_any(path: &Path) -> Result<RgbaImage, String> {
    if path.extension().and_then(|e| e.to_str()) == Some("raw") {
        let img = read_raw(path).ok_or("Could not read capture")?;
        let _ = std::fs::remove_file(path);
        Ok(img)
    } else {
        image::open(path)
            .map(|i| i.to_rgba8())
            .map_err(|e| format!("Could not open image: {e}"))
    }
}
