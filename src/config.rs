use crate::geom::Rect;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Format {
    Png,
    Jpg,
}

impl Format {
    pub fn ext(self) -> &'static str {
        match self {
            Format::Png => "png",
            Format::Jpg => "jpg",
        }
    }
}

pub const CONFIG_VERSION: u32 = 2;

fn zero() -> u32 {
    0
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    #[serde(default = "zero")]
    pub version: u32,

    pub save_dir: PathBuf,
    pub format: Format,
    pub jpeg_quality: u8,

    /// What happens after a capture.
    pub after_copy: bool,
    pub after_save: bool,
    pub after_editor: bool,

    /// Opens the floating capture bar.
    pub hotkey_bar: String,
    pub hotkey_smart: String,
    pub hotkey_scroll: String,
    pub hotkey_full: String,
    pub hotkey_last: String,

    /// Scrolling capture.
    pub scroll_to_top: bool,
    pub scroll_trim: bool,
    pub scroll_max_height: u32,
    /// How long the page must stay still before a frame is grabbed (ms).
    pub scroll_settle_ms: u32,

    pub show_magnifier: bool,
    pub last_region: Option<Rect>,
    /// Where the floating bar was last dragged to (window top-left, physical px).
    pub bar_pos: Option<(i32, i32)>,
}

impl Default for Config {
    fn default() -> Self {
        let pics = dirs::picture_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        Self {
            version: CONFIG_VERSION,
            save_dir: pics.join("Glimpse"),
            format: Format::Png,
            jpeg_quality: 92,
            after_copy: true,
            after_save: true,
            after_editor: true,
            hotkey_bar: "PrintScreen".into(),
            hotkey_smart: String::new(),
            hotkey_scroll: "Ctrl+PrintScreen".into(),
            hotkey_full: "Shift+PrintScreen".into(),
            hotkey_last: "Ctrl+Shift+PrintScreen".into(),
            scroll_to_top: true,
            scroll_trim: true,
            scroll_max_height: 30000,
            scroll_settle_ms: 120,
            show_magnifier: true,
            last_region: None,
            bar_pos: None,
        }
    }
}

pub fn app_dir() -> PathBuf {
    let d = dirs::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("Glimpse");
    let _ = std::fs::create_dir_all(&d);
    d
}

fn config_path() -> PathBuf {
    app_dir().join("config.json")
}

fn status_path() -> PathBuf {
    app_dir().join("status.json")
}

pub fn load() -> Config {
    let mut cfg: Config = std::fs::read_to_string(config_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    if cfg.version < CONFIG_VERSION {
        // v2: PrintScreen now opens the capture bar instead of capturing directly.
        if cfg
            .hotkey_smart
            .trim()
            .eq_ignore_ascii_case(cfg.hotkey_bar.trim())
        {
            cfg.hotkey_smart.clear();
        }
        cfg.version = CONFIG_VERSION;
        save(&cfg);
    }
    cfg
}

pub fn save(cfg: &Config) {
    if let Ok(s) = serde_json::to_string_pretty(cfg) {
        let _ = std::fs::write(config_path(), s);
    }
}

/// Written by the tray daemon so the home window can show problems (e.g. hotkeys taken).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Status {
    pub hotkey_errors: Vec<String>,
}

pub fn save_status(s: &Status) {
    if let Ok(j) = serde_json::to_string_pretty(s) {
        let _ = std::fs::write(status_path(), j);
    }
}

pub fn load_status() -> Status {
    std::fs::read_to_string(status_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}
