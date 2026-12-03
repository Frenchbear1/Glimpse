//! Saving and copying images.

use crate::config::Config;
use image::RgbaImage;
use std::path::{Path, PathBuf};

pub fn next_path(cfg: &Config) -> PathBuf {
    let _ = std::fs::create_dir_all(&cfg.save_dir);
    let stamp = chrono::Local::now().format("%Y-%m-%d %H-%M-%S");
    let ext = cfg.format.ext();
    let mut p = cfg.save_dir.join(format!("Glimpse {stamp}.{ext}"));
    let mut n = 2;
    while p.exists() {
        p = cfg.save_dir.join(format!("Glimpse {stamp} ({n}).{ext}"));
        n += 1;
    }
    p
}

pub fn save(img: &RgbaImage, path: &Path, jpeg_quality: u8) -> Result<(), String> {
    use image::codecs::jpeg::JpegEncoder;
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    use image::ImageEncoder;
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let w = std::io::BufWriter::new(file);
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("png")
        .to_ascii_lowercase();
    let res = if ext == "jpg" || ext == "jpeg" {
        let rgb = image::DynamicImage::ImageRgba8(img.clone()).to_rgb8();
        JpegEncoder::new_with_quality(w, jpeg_quality.clamp(10, 100)).write_image(
            rgb.as_raw(),
            rgb.width(),
            rgb.height(),
            image::ExtendedColorType::Rgb8,
        )
    } else {
        PngEncoder::new_with_quality(w, CompressionType::Fast, FilterType::Adaptive).write_image(
            img.as_raw(),
            img.width(),
            img.height(),
            image::ExtendedColorType::Rgba8,
        )
    };
    res.map_err(|e| e.to_string())
}

pub fn copy_to_clipboard(img: &RgbaImage) -> Result<(), String> {
    let mut cb = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    cb.set_image(arboard::ImageData {
        width: img.width() as usize,
        height: img.height() as usize,
        bytes: std::borrow::Cow::Borrowed(img.as_raw()),
    })
    .map_err(|e| e.to_string())
}
