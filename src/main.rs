#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
#![cfg_attr(not(windows), allow(dead_code))]

//! Glimpse — a lightweight screenshot tool for Windows.
//!
//! One small executable, three roles:
//!   glimpse.exe                → tray service (if not running) + main window
//!   glimpse.exe --daemon       → tray service only (used for "start with Windows")
//!   glimpse.exe --home         → main window
//!   glimpse.exe --edit <file>  → editor for an image / capture
//!   glimpse.exe --capture bar|smart|scroll|full|all|last [--delay <s>]

mod barui;
mod config;
mod editor;
mod export;
mod geom;
mod home;
mod hotkey;
mod icon;
mod ipc;
mod platform;
mod popupui;
mod rawimg;
mod render;
mod stitch;
mod theme;
#[cfg(windows)]
mod win;

use std::path::PathBuf;

fn arg_value(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(|s| s.as_str()) {
        Some("--edit") => {
            let path = args
                .get(2)
                .filter(|a| !a.starts_with("--"))
                .map(PathBuf::from);
            let saved = arg_value(&args, "--saved").map(PathBuf::from);
            editor::run(path, saved);
        }
        Some("--home") => home::run(),
        Some("--daemon") => {
            #[cfg(windows)]
            {
                ipc::stop_outdated_daemon();
                win::daemon::run();
            }
        }
        Some("--capture") => {
            let a = match args.get(2).map(|s| s.as_str()) {
                Some("scroll") => ipc::Action::Scroll,
                Some("full") => ipc::Action::Full,
                Some("all") => ipc::Action::AllScreens,
                Some("last") => ipc::Action::LastRegion,
                Some("bar") => ipc::Action::Bar,
                _ => ipc::Action::Smart,
            };
            let delay = arg_value(&args, "--delay")
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(0);
            ipc::send(a, delay * 1000);
        }
        #[cfg(windows)]
        Some(u) if u.starts_with("glimpse:") => win::notify::handle_url(u),
        Some(p) if !p.starts_with("--") && std::path::Path::new(p).is_file() => {
            // "Open with Glimpse" on an image file.
            editor::run(Some(PathBuf::from(p)), None);
        }
        _ => {
            #[cfg(windows)]
            {
                if ipc::current_daemon_running() {
                    home::run();
                } else {
                    // Replace a tray service left running by an older Glimpse.exe.
                    ipc::stop_outdated_daemon();
                    ipc::spawn_self(&["--home"]);
                    win::daemon::run();
                }
            }
            #[cfg(not(windows))]
            home::run();
        }
    }
}
