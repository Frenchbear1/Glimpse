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

pub const CONFIG_VERSION: u32 = 4;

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
    /// Windows notification with a preview and Edit / Delete buttons.
    pub after_notify: bool,

    /// Keyboard shortcuts (any number per action).
    pub hotkeys: Hotkeys,

    // Pre-v3 single hotkeys, read only for migration.
    #[serde(skip_serializing, rename = "hotkey_bar")]
    old_bar: Option<String>,
    #[serde(skip_serializing, rename = "hotkey_smart")]
    old_smart: Option<String>,
    #[serde(skip_serializing, rename = "hotkey_scroll")]
    old_scroll: Option<String>,
    #[serde(skip_serializing, rename = "hotkey_full")]
    old_full: Option<String>,
    #[serde(skip_serializing, rename = "hotkey_last")]
    old_last: Option<String>,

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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Hotkeys {
    pub bar: Vec<String>,
    pub smart: Vec<String>,
    pub scroll: Vec<String>,
    pub full: Vec<String>,
    pub all: Vec<String>,
    pub last: Vec<String>,
}

impl Default for Hotkeys {
    fn default() -> Self {
        Hotkeys {
            bar: vec!["PrintScreen".into()],
            smart: vec![],
            scroll: vec!["Ctrl+PrintScreen".into()],
            full: vec!["Shift+PrintScreen".into()],
            all: vec![],
            last: vec!["Ctrl+Shift+PrintScreen".into()],
        }
    }
}

impl Hotkeys {
    /// (action, label, shortcuts) for every bindable action, in display order.
    pub fn entries(&self) -> [(crate::ipc::Action, &'static str, &Vec<String>); 6] {
        use crate::ipc::Action::*;
        [
            (Bar, "Open the capture bar", &self.bar),
            (Smart, "Window or region", &self.smart),
            (Scroll, "Scrolling capture", &self.scroll),
            (Full, "Full screen", &self.full),
            (AllScreens, "All monitors", &self.all),
            (LastRegion, "Repeat last region", &self.last),
        ]
    }

    pub fn list_mut(&mut self, a: crate::ipc::Action) -> Option<&mut Vec<String>> {
        use crate::ipc::Action::*;
        Some(match a {
            Bar => &mut self.bar,
            Smart => &mut self.smart,
            Scroll => &mut self.scroll,
            Full => &mut self.full,
            AllScreens => &mut self.all,
            LastRegion => &mut self.last,
            _ => return None,
        })
    }

    /// First shortcut for an action (for menus and hints), or "".
    pub fn first(&self, a: crate::ipc::Action) -> String {
        self.entries()
            .iter()
            .find(|e| e.0 == a)
            .and_then(|e| e.2.first().cloned())
            .unwrap_or_default()
    }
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
            after_editor: false,
            after_notify: true,
            hotkeys: Hotkeys::default(),
            old_bar: None,
            old_smart: None,
            old_scroll: None,
            old_full: None,
            old_last: None,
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

pub fn load() -> Config {
    let mut cfg: Config = std::fs::read_to_string(config_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    if cfg.version < 4 {
        // v4: captures go straight to the clipboard with a notification instead of the editor.
        cfg.after_editor = false;
        cfg.after_notify = true;
        cfg.after_copy = true;
    }
    if cfg.version < 3 {
        // v2 made PrintScreen open the bar; v3 allows several shortcuts per action.
        let one = |s: &Option<String>| -> Option<Vec<String>> {
            s.as_ref().map(|s| {
                if s.trim().is_empty() {
                    vec![]
                } else {
                    vec![s.trim().to_string()]
                }
            })
        };
        let mut hk = Hotkeys::default();
        if cfg.version >= 2 {
            if let Some(v) = one(&cfg.old_bar) {
                hk.bar = v;
            }
            if let Some(v) = one(&cfg.old_smart) {
                hk.smart = v;
            }
        }
        if let Some(v) = one(&cfg.old_scroll) {
            hk.scroll = v;
        }
        if let Some(v) = one(&cfg.old_full) {
            hk.full = v;
        }
        if let Some(v) = one(&cfg.old_last) {
            hk.last = v;
        }
        hk.smart
            .retain(|s| !hk.bar.iter().any(|b| b.eq_ignore_ascii_case(s)));
        cfg.hotkeys = hk;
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

/// Appends a line to %APPDATA%\\Glimpse\\log.txt (kept small) – for diagnosing hooks etc.
pub fn log(msg: &str) {
    use std::io::Write;
    let p = app_dir().join("log.txt");
    if std::fs::metadata(&p)
        .map(|m| m.len() > 256 * 1024)
        .unwrap_or(false)
    {
        let _ = std::fs::remove_file(&p);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(p)
    {
        let _ = writeln!(
            f,
            "{} [{}] {msg}",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
            std::process::id()
        );
    }
}
