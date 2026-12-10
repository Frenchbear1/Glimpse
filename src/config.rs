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

pub const CONFIG_VERSION: u32 = 6;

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
    /// Glimpse's own floating popup after a capture.
    pub popup: Popup,
    /// Play a sound after a capture (off by default).
    pub sound: bool,
    /// Your own sound (copied into Glimpse's folder); None = the built-in click.
    pub sound_file: Option<PathBuf>,
    /// What the capture-bar shortcut (Print Screen) starts.
    pub bar_starts: StartTool,
    /// Keep the capture bar on top while selecting, so you can switch tools.
    pub bar_during_capture: bool,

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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StartTool {
    /// Only show the bar; pick a tool there.
    BarOnly,
    Region,
    Window,
    Element,
    Scroll,
    Screen,
}

impl StartTool {
    pub const ALL: [StartTool; 6] = [
        StartTool::BarOnly,
        StartTool::Region,
        StartTool::Window,
        StartTool::Element,
        StartTool::Scroll,
        StartTool::Screen,
    ];
    pub fn label(self) -> &'static str {
        match self {
            StartTool::BarOnly => "Just the bar",
            StartTool::Region => "Region",
            StartTool::Window => "Window",
            StartTool::Element => "Element",
            StartTool::Scroll => "Scrolling",
            StartTool::Screen => "Full screen",
        }
    }
    pub fn action(self) -> Option<crate::ipc::Action> {
        use crate::ipc::Action;
        Some(match self {
            StartTool::BarOnly => return None,
            StartTool::Region => Action::Smart,
            StartTool::Window => Action::Window,
            StartTool::Element => Action::Element,
            StartTool::Scroll => Action::Scroll,
            StartTool::Screen => Action::Full,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Corner {
    BottomRight,
    BottomCenter,
    BottomLeft,
    TopRight,
    TopCenter,
    TopLeft,
}

impl Corner {
    pub fn label(self) -> &'static str {
        match self {
            Corner::BottomRight => "Bottom right",
            Corner::BottomCenter => "Bottom centre",
            Corner::BottomLeft => "Bottom left",
            Corner::TopRight => "Top right",
            Corner::TopCenter => "Top centre",
            Corner::TopLeft => "Top left",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PopupSize {
    Small,
    Medium,
    Large,
}

impl PopupSize {
    pub fn width(self) -> f32 {
        match self {
            PopupSize::Small => 270.0,
            PopupSize::Medium => 340.0,
            PopupSize::Large => 430.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Popup {
    pub enabled: bool,
    pub corner: Corner,
    pub size: PopupSize,
    /// Seconds on screen (0 = until closed). The timer pauses while the mouse is over it.
    pub seconds: u32,
    pub show_preview: bool,
    /// "Copied to clipboard" line.
    pub show_title: bool,
    pub show_info: bool,
    pub btn_edit: bool,
    pub btn_delete: bool,
    pub btn_folder: bool,
    /// "Add to clipboard with previous" – paste several captures with one Ctrl+V.
    pub btn_stack: bool,
}

impl Default for Popup {
    fn default() -> Self {
        Popup {
            enabled: true,
            corner: Corner::BottomRight,
            size: PopupSize::Medium,
            seconds: 6,
            show_preview: true,
            show_title: true,
            show_info: true,
            btn_edit: true,
            btn_delete: true,
            btn_folder: true,
            btn_stack: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Hotkeys {
    pub bar: Vec<String>,
    pub smart: Vec<String>,
    pub window: Vec<String>,
    pub element: Vec<String>,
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
            window: vec![],
            element: vec![],
            scroll: vec!["Ctrl+PrintScreen".into()],
            full: vec!["Shift+PrintScreen".into()],
            all: vec![],
            last: vec!["Ctrl+Shift+PrintScreen".into()],
        }
    }
}

impl Hotkeys {
    /// (action, label, shortcuts) for every bindable action, in display order.
    pub fn entries(&self) -> [(crate::ipc::Action, &'static str, &Vec<String>); 8] {
        use crate::ipc::Action::*;
        [
            (Bar, "Capture bar / favourite tool", &self.bar),
            (Smart, "Region", &self.smart),
            (Window, "Window", &self.window),
            (Element, "Element", &self.element),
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
            Window => &mut self.window,
            Element => &mut self.element,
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
            after_notify: false,
            popup: Popup::default(),
            sound: false,
            sound_file: None,
            bar_starts: StartTool::Region,
            bar_during_capture: true,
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
    let cfg: Config = std::fs::read_to_string(config_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let (cfg, changed) = migrate(cfg);
    if changed {
        save(&cfg);
    }
    cfg
}

/// Upgrades settings written by an older Glimpse, exactly once: the version is
/// always bumped afterwards, so later loads keep the user's choices.
fn migrate(mut cfg: Config) -> (Config, bool) {
    if cfg.version >= CONFIG_VERSION {
        return (cfg, false);
    }
    if cfg.version < 4 {
        // v4: captures go straight to the clipboard with a notification instead of the editor.
        cfg.after_editor = false;
        cfg.after_notify = true;
        cfg.after_copy = true;
    }
    if cfg.version < 5 {
        // v5: Glimpse's own popup replaces the Windows notification.
        cfg.after_notify = false;
        cfg.popup = Popup::default();
    }
    if cfg.version < 6 {
        // v6: silent by default; you can pick your own sound.
        cfg.sound = false;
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
    }
    cfg.version = CONFIG_VERSION;
    (cfg, true)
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn popup_settings_round_trip() {
        let mut c = Config::default();
        c.popup.show_info = false;
        c.popup.btn_edit = false;
        c.popup.corner = Corner::TopLeft;
        c.popup.seconds = 0;
        let j = serde_json::to_string_pretty(&c).unwrap();
        let back: Config = serde_json::from_str(&j).unwrap();
        assert_eq!(back.popup, c.popup);
        assert_eq!(back.version, CONFIG_VERSION);
    }

    #[test]
    fn older_settings_migrate_once_then_stick() {
        // A file saved by an older build (version 4) with the popup customised.
        let mut old = Config::default();
        old.version = 4;
        old.popup.show_title = false;
        let (cfg, changed) = migrate(old);
        assert!(changed);
        assert_eq!(cfg.version, CONFIG_VERSION);
        // The user now changes popup settings; they must survive the next load.
        let mut cfg = cfg;
        cfg.popup.show_title = false;
        cfg.popup.btn_delete = false;
        cfg.popup.corner = Corner::TopLeft;
        cfg.sound = true;
        let json = serde_json::to_string(&cfg).unwrap();
        let (again, changed) = migrate(serde_json::from_str(&json).unwrap());
        assert!(!changed);
        assert!(!again.popup.show_title);
        assert!(!again.popup.btn_delete);
        assert_eq!(again.popup.corner, Corner::TopLeft);
        assert!(again.sound);
    }
}
