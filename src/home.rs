//! The main window: capture buttons, recent captures and settings.

use crate::config::{self, Config, Format};
use crate::ipc::{self, Action};
use crate::theme::{
    self, ACCENT, ACCENT_2, BG, BORDER, CARD, CARD_HOVER, DANGER, GOOD, MUTED, PANEL, TEXT,
};
use eframe::egui::{
    self, Align, Align2, Color32, ColorImage, CornerRadius, Frame, Layout, Margin, Pos2, Rect,
    RichText, Sense, Stroke, StrokeKind, TextureHandle, Ui, Vec2, ViewportCommand,
};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant, SystemTime};

#[derive(PartialEq, Eq, Clone, Copy)]
enum Tab {
    Capture,
    Recent,
    Settings,
}

type ThumbMsg = (usize, ColorImage, (u32, u32));

struct Thumb {
    path: PathBuf,
    name: String,
    when: String,
    tex: Option<TextureHandle>,
    dims: Option<(u32, u32)>,
}

pub struct Home {
    cfg: Config,
    saved_json: String,
    tab: Tab,
    status_checked: Instant,
    /// Action whose shortcut is being recorded right now.
    recording: Option<Action>,
    /// combo -> registered by another program?
    taken: std::collections::HashMap<String, bool>,
    taken_checked: Instant,
    daemon_ok: bool,
    /// Build of the running tray service (to spot an old one left running).
    daemon_build: Option<String>,
    autostart: bool,
    delay: u32,
    thumbs: Vec<Thumb>,
    thumb_rx: Option<Receiver<ThumbMsg>>,
    toast: Option<(String, Instant)>,
}

impl Home {
    fn new() -> Self {
        let cfg = config::load();
        let saved_json = serde_json::to_string(&cfg).unwrap_or_default();
        Home {
            cfg,
            saved_json,
            tab: Tab::Capture,
            status_checked: Instant::now(),
            recording: None,
            taken: Default::default(),
            taken_checked: Instant::now(),
            daemon_ok: ipc::daemon_running(),
            daemon_build: ipc::daemon_build(),
            autostart: crate::platform::autostart_enabled(),
            delay: 0,
            thumbs: vec![],
            thumb_rx: None,
            toast: None,
        }
    }

    fn load_recent(&mut self, ctx: &egui::Context) {
        let mut files: Vec<(PathBuf, SystemTime)> = std::fs::read_dir(&self.cfg.save_dir)
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .filter_map(|e| {
                        let p = e.path();
                        let ext = p.extension()?.to_str()?.to_ascii_lowercase();
                        if !matches!(ext.as_str(), "png" | "jpg" | "jpeg") {
                            return None;
                        }
                        Some((p, e.metadata().ok()?.modified().ok()?))
                    })
                    .collect()
            })
            .unwrap_or_default();
        files.sort_by_key(|f| std::cmp::Reverse(f.1));
        files.truncate(24);
        self.thumbs = files
            .iter()
            .map(|(p, t)| Thumb {
                path: p.clone(),
                name: p
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default(),
                when: chrono::DateTime::<chrono::Local>::from(*t)
                    .format("%b %e, %H:%M")
                    .to_string(),
                tex: None,
                dims: None,
            })
            .collect();
        let paths: Vec<PathBuf> = files.into_iter().map(|f| f.0).collect();
        let (tx, rx) = channel();
        self.thumb_rx = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            for (i, p) in paths.iter().enumerate() {
                let Ok(img) = image::open(p) else { continue };
                let img = img.to_rgba8();
                let dims = img.dimensions();
                // Tall scrolling captures: show the top of the page.
                let (w, h) = dims;
                let max_h = (w as f32 * 0.75) as u32;
                let img = if h > max_h {
                    image::imageops::crop_imm(&img, 0, 0, w, max_h.max(1)).to_image()
                } else {
                    img
                };
                let tw = 360u32;
                let th = ((img.height() as f32 / img.width() as f32) * tw as f32).max(1.0) as u32;
                let t = image::imageops::thumbnail(&img, tw, th);
                let ci = ColorImage::from_rgba_unmultiplied(
                    [t.width() as usize, t.height() as usize],
                    t.as_raw(),
                );
                if tx.send((i, ci, dims)).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        });
    }

    fn capture(&mut self, ctx: &egui::Context, a: Action) {
        ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
        let delay = if self.delay > 0 {
            self.delay * 1000
        } else {
            400
        };
        if !ipc::send(a, delay) {
            self.toast = Some(("Couldn't start the capture service".into(), Instant::now()));
        }
    }

    fn header(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::hover());
            logo(ui, r);
            ui.add_space(4.0);
            ui.vertical(|ui| {
                ui.add_space(1.0);
                ui.label(RichText::new("Glimpse").font(theme::bold(22.0)));
                ui.label(
                    RichText::new("Windows, regions, screens — and entire scrolling pages.")
                        .color(MUTED),
                );
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let outdated = self.daemon_ok && self.daemon_build.as_deref() != Some(ipc::BUILD);
                if outdated {
                    if theme::primary_button(ui, "Restart it").clicked() {
                        ipc::restart_daemon();
                        self.daemon_ok = ipc::daemon_running();
                        self.daemon_build = ipc::daemon_build();
                    }
                    ui.label(
                        RichText::new("⚠  An older Glimpse is running in the tray")
                            .color(theme::WARN),
                    );
                } else if self.daemon_ok {
                    ui.label(RichText::new("●  Running in the tray").color(GOOD));
                } else if ui.button("Start tray service").clicked() {
                    ipc::start_daemon();
                    self.daemon_ok = ipc::daemon_running();
                    self.daemon_build = ipc::daemon_build();
                }
            });
        });
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 22.0;
            for (t, name) in [
                (Tab::Capture, "Capture"),
                (Tab::Recent, "Recent"),
                (Tab::Settings, "Settings"),
            ] {
                let sel = self.tab == t;
                let g = ui
                    .painter()
                    .layout_no_wrap(name.to_string(), theme::bold(15.0), TEXT);
                let (rect, resp) =
                    ui.allocate_exact_size(g.size() + Vec2::new(0.0, 12.0), Sense::click());
                let col = if sel {
                    TEXT
                } else if resp.hovered() {
                    Color32::from_rgb(0xC8, 0xCC, 0xD4)
                } else {
                    MUTED
                };
                ui.painter().text(
                    rect.left_top(),
                    Align2::LEFT_TOP,
                    name,
                    theme::bold(15.0),
                    col,
                );
                if sel {
                    let y = rect.bottom() - 2.0;
                    ui.painter().line_segment(
                        [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
                        Stroke::new(2.5_f32, ACCENT),
                    );
                }
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if resp.clicked() {
                    self.tab = t;
                    if t == Tab::Recent {
                        self.load_recent(ui.ctx());
                    }
                }
            }
        });
        let r = ui.available_rect_before_wrap();
        ui.painter()
            .hline(r.x_range(), r.top(), Stroke::new(1.0_f32, BORDER));
        ui.add_space(14.0);
    }

    fn card(
        ui: &mut Ui,
        size: Vec2,
        title: &str,
        desc: &str,
        hotkey: &str,
        icon: impl FnOnce(&egui::Painter, Rect),
    ) -> bool {
        let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
        let hov = resp.hovered();
        let p = ui.painter();
        p.rect_filled(rect, 14.0, if hov { CARD_HOVER } else { CARD });
        p.rect_stroke(
            rect,
            14.0,
            Stroke::new(
                1.0_f32,
                if hov {
                    ACCENT.linear_multiply(0.6)
                } else {
                    BORDER
                },
            ),
            StrokeKind::Inside,
        );
        let ir = Rect::from_min_size(rect.min + Vec2::new(18.0, 18.0), Vec2::splat(44.0));
        p.rect_filled(ir, 12.0, ACCENT.linear_multiply(0.18));
        icon(p, ir.shrink(11.0));
        p.text(
            rect.min + Vec2::new(18.0, 78.0),
            Align2::LEFT_TOP,
            title,
            theme::bold(17.0),
            TEXT,
        );
        let galley = p.layout(
            desc.to_string(),
            egui::FontId::proportional(13.5),
            MUTED,
            rect.width() - 36.0,
        );
        p.galley(rect.min + Vec2::new(18.0, 104.0), galley, MUTED);
        if !hotkey.is_empty() {
            let g = p.layout_no_wrap(hotkey.to_string(), egui::FontId::proportional(12.5), TEXT);
            let chip = Rect::from_min_size(
                Pos2::new(rect.max.x - g.size().x - 34.0, rect.min.y + 18.0),
                g.size() + Vec2::new(16.0, 8.0),
            );
            p.rect_filled(chip, 6.0, BG);
            p.rect_stroke(chip, 6.0, Stroke::new(1.0_f32, BORDER), StrokeKind::Inside);
            p.galley(chip.min + Vec2::new(8.0, 4.0), g, TEXT);
        }
        if hov {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        resp.clicked()
    }

    fn capture_tab(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        // The capture bar is the main way in; show how to open it.
        Frame::new()
            .fill(ACCENT.linear_multiply(0.12))
            .stroke(Stroke::new(1.0_f32, ACCENT.linear_multiply(0.45)))
            .corner_radius(10)
            .inner_margin(Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let hk = self.cfg.hotkeys.first(Action::Bar);
                    let hk = hk.trim();
                    if hk.is_empty() {
                        ui.label("The capture bar has no hotkey — set one in Settings.");
                    } else {
                        ui.label("Press");
                        ui.label(
                            RichText::new(format!(" {hk} "))
                                .font(theme::bold(13.5))
                                .background_color(BG),
                        );
                        match self.cfg.bar_starts {
                            crate::config::StartTool::BarOnly => {
                                ui.label("anywhere to open the floating capture bar.");
                            }
                            t => {
                                ui.label(format!(
                                    "to start {} — the bar on top lets you switch tools.",
                                    t.label()
                                ));
                            }
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if theme::primary_button(ui, "Show capture bar").clicked() {
                            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                            ipc::send(Action::Bar, 0);
                        }
                    });
                });
            });
        ui.add_space(12.0);
        let gap = 14.0;
        let w = ((ui.available_width() - gap * 2.0) / 3.0).floor();
        let size = Vec2::new(w, 150.0);
        let cfg = self.cfg.clone();
        let mut action = None;
        let has_last = cfg.last_region.is_some();
        type Icon = fn(&egui::Painter, Rect);
        let cards: [(Action, &str, &str, Icon); 6] = [
            (
                Action::Smart,
                "Region",
                "Drag out any area. A magnifier helps you hit the exact pixel.",
                icon_region,
            ),
            (
                Action::Window,
                "Window",
                "Hover a window and click it.",
                icon_window,
            ),
            (
                Action::Element,
                "Element",
                "Any button, panel, image or list item in any app. Scroll to grow or shrink.",
                icon_element,
            ),
            (
                Action::Scroll,
                "Scrolling",
                "Click inside a page, chat or document — it scrolls and stitches it all.",
                icon_scroll,
            ),
            (
                Action::Full,
                "Full screen",
                "The whole monitor your mouse is on.",
                icon_screen,
            ),
            if has_last {
                (
                    Action::LastRegion,
                    "Last region",
                    "The exact same area again — great for before/after.",
                    icon_repeat as Icon,
                )
            } else {
                (
                    Action::AllScreens,
                    "All monitors",
                    "Every connected display in one image.",
                    icon_repeat as Icon,
                )
            },
        ];
        for row in cards.chunks(3) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for (a, t, d, icon) in row {
                    let hk = cfg.hotkeys.first(*a);
                    let fav = cfg.bar_starts.action() == Some(*a);
                    let hk = if fav {
                        let bar = cfg.hotkeys.first(Action::Bar);
                        if hk.is_empty() {
                            bar
                        } else if bar.is_empty() {
                            hk
                        } else {
                            format!("{bar} / {hk}")
                        }
                    } else {
                        hk
                    };
                    if Self::card(ui, size, t, d, &hk, icon) {
                        action = Some(*a);
                    }
                }
            });
            ui.add_space(gap - 8.0);
        }
        if let Some(a) = action {
            self.capture(&ctx, a);
        }
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Delay").color(MUTED));
            for (v, l) in [(0, "None"), (3, "3 s"), (5, "5 s"), (10, "10 s")] {
                ui.selectable_value(&mut self.delay, v, l);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Open image…").clicked() {
                    if let Some(p) = crate::platform::open_dialog(&self.cfg.save_dir) {
                        ipc::spawn_self(&["--edit", &p.to_string_lossy()]);
                    }
                }
                if ui.button("Screenshots folder").clicked() {
                    crate::platform::open_folder(&self.cfg.save_dir);
                }
            });
        });
        ui.add_space(14.0);
        Frame::new().fill(CARD).corner_radius(12).inner_margin(Margin::same(14)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Good to know").font(theme::bold(14.5)));
            ui.add_space(2.0);
            for t in [
                "In the capture overlay: Space = whole screen · Ctrl+A = every monitor · arrow keys nudge the cursor 1 px (Shift = 10 px) · right-click or Esc cancels.",
                "Scrolling capture: click inside the part that scrolls. Fixed headers, toolbars and sidebars are detected and left out automatically. Move the mouse or press Esc to stop early.",
                "The tray icon captures on left-click and has delayed captures and more on right-click.",
            ] {
                ui.label(RichText::new(format!("•  {t}")).color(MUTED));
            }
        });
    }

    fn recent_tab(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        if let Some(rx) = &self.thumb_rx {
            while let Ok((i, ci, dims)) = rx.try_recv() {
                if let Some(t) = self.thumbs.get_mut(i) {
                    t.tex = Some(ctx.load_texture(
                        format!("thumb{i}"),
                        ci,
                        egui::TextureOptions::LINEAR,
                    ));
                    t.dims = Some(dims);
                }
            }
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new(self.cfg.save_dir.display().to_string()).color(MUTED));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Refresh").clicked() {
                    self.load_recent(&ctx);
                }
                if ui.button("Open folder").clicked() {
                    crate::platform::open_folder(&self.cfg.save_dir);
                }
            });
        });
        ui.add_space(6.0);
        if self.thumbs.is_empty() {
            ui.add_space(60.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("No captures yet").font(theme::bold(17.0)));
                ui.label(RichText::new("Saved screenshots will show up here.").color(MUTED));
            });
            return;
        }
        let cols = 3;
        let gap = 12.0;
        let w = ((ui.available_width() - gap * (cols as f32 - 1.0) - 4.0) / cols as f32).floor();
        let h = w * 0.62 + 44.0;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut open: Option<PathBuf> = None;
                for row in self.thumbs.chunks(cols) {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        for t in row {
                            let (rect, resp) =
                                ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
                            let p = ui.painter();
                            let hov = resp.hovered();
                            p.rect_filled(rect, 12.0, if hov { CARD_HOVER } else { CARD });
                            let img_r = Rect::from_min_size(
                                rect.min + Vec2::splat(8.0),
                                Vec2::new(w - 16.0, h - 52.0),
                            );
                            p.rect_filled(img_r, 8.0, BG);
                            if let Some(tex) = &t.tex {
                                let ts = tex.size_vec2();
                                let s = (img_r.width() / ts.x).min(img_r.height() / ts.y);
                                let r = Rect::from_center_size(img_r.center(), ts * s);
                                p.image(
                                    tex.id(),
                                    r,
                                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                    Color32::WHITE,
                                );
                            }
                            let name = if t.name.len() > 34 {
                                format!("{}…", &t.name[..33])
                            } else {
                                t.name.clone()
                            };
                            p.text(
                                Pos2::new(rect.min.x + 12.0, img_r.max.y + 8.0),
                                Align2::LEFT_TOP,
                                name,
                                egui::FontId::proportional(13.0),
                                TEXT,
                            );
                            let sub = match t.dims {
                                Some((w, h)) => format!("{} · {w}×{h}", t.when),
                                None => t.when.clone(),
                            };
                            p.text(
                                Pos2::new(rect.min.x + 12.0, img_r.max.y + 25.0),
                                Align2::LEFT_TOP,
                                sub,
                                egui::FontId::proportional(11.5),
                                MUTED,
                            );
                            if hov {
                                ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            if resp.clicked() {
                                open = Some(t.path.clone());
                            }
                            resp.context_menu(|ui| {
                                if ui.button("Open in editor").clicked() {
                                    open = Some(t.path.clone());
                                    ui.close_menu();
                                }
                                if ui.button("Show in folder").clicked() {
                                    crate::platform::show_in_folder(&t.path);
                                    ui.close_menu();
                                }
                                if ui.button("Copy image").clicked() {
                                    if let Ok(i) = image::open(&t.path) {
                                        let _ = crate::export::copy_to_clipboard(&i.to_rgba8());
                                    }
                                    ui.close_menu();
                                }
                            });
                        }
                    });
                    ui.add_space(gap - 8.0);
                }
                if let Some(p) = open {
                    ipc::spawn_self(&["--edit", &p.to_string_lossy()]);
                }
            });
    }

    fn settings_tab(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.poll_recording(&ctx);
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_width(ui.available_width() - 14.0);
                section(
                ui,
                "Keyboard shortcuts",
                "Give any action as many shortcuts as you like. Click + Add, then press the keys.",
                |ui| self.shortcuts_ui(ui, &ctx),
            );
                section(
                    ui,
                    "Print Screen",
                    "What the capture-bar shortcut does. The bar stays on top while you select, so you can always switch tools there.",
                    |ui| {
                        row(ui, "Starts", "Your favourite tool opens right away.", |ui| {
                            for t in crate::config::StartTool::ALL.iter().rev() {
                                ui.selectable_value(&mut self.cfg.bar_starts, *t, t.label());
                            }
                        });
                        row(
                            ui,
                            "Show the bar while selecting",
                            "Click another tool in the bar (or press 1–4) to switch mid-selection.",
                            |ui| {
                                toggle(ui, &mut self.cfg.bar_during_capture);
                            },
                        );
                    },
                );
                section(ui, "After a capture", "Any combination of these.", |ui| {
                    row(
                        ui,
                        "Copy to the clipboard",
                        "Ready to paste the moment the capture closes.",
                        |ui| {
                            toggle(ui, &mut self.cfg.after_copy);
                        },
                    );
                    row(ui, "Play a sound", "Off by default. Pick your own sound file, or use a simple click.", |ui| {
                        toggle(ui, &mut self.cfg.sound);
                    });
                    if self.cfg.sound {
                        let name = self
                            .cfg
                            .sound_file
                            .as_ref()
                            .and_then(|p| p.file_name())
                            .map(|n| n.to_string_lossy().to_string());
                        let help = match &name {
                            Some(n) => format!("Using {n}"),
                            None => "Using the built-in click".to_string(),
                        };
                        row(ui, "Sound", &help, |ui| {
                            if ui.button("Test").clicked() {
                                crate::platform::play_capture_sound(self.cfg.sound_file.as_deref());
                            }
                            if name.is_some() && ui.button("Use built-in").clicked() {
                                self.cfg.sound_file = None;
                            }
                            if ui.button("Choose file…").clicked() {
                                let start = dirs::audio_dir().unwrap_or_else(|| self.cfg.save_dir.clone());
                                if let Some(src) = crate::platform::pick_sound(&start) {
                                    // Keep a copy so it still works if the original moves.
                                    let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("wav").to_ascii_lowercase();
                                    let dir = config::app_dir();
                                    // A new name each time: the tray service may still have the old one open.
                                    if let Ok(rd) = std::fs::read_dir(&dir) {
                                        for e in rd.flatten() {
                                            if e.file_name().to_string_lossy().starts_with("capture-sound") {
                                                let _ = std::fs::remove_file(e.path());
                                            }
                                        }
                                    }
                                    let dst = dir.join(format!("capture-sound-{}.{ext}", chrono::Local::now().timestamp_millis()));
                                    if std::fs::copy(&src, &dst).is_ok() {
                                        self.cfg.sound_file = Some(dst.clone());
                                        crate::platform::play_capture_sound(Some(&dst));
                                    }
                                }
                            }
                        });
                    }
                    row(
                        ui,
                        "Show the capture popup",
                        "A small card with a preview and Edit / Delete buttons. Set it up below.",
                        |ui| {
                            toggle(ui, &mut self.cfg.popup.enabled);
                        },
                    );
                    row(
                        ui,
                        "Save to the screenshots folder",
                        "Every capture is kept, with a timestamped name.",
                        |ui| {
                            toggle(ui, &mut self.cfg.after_save);
                        },
                    );
                    row(
                        ui,
                        "Open the editor straight away",
                        "Skips the popup and goes right to annotating.",
                        |ui| {
                            toggle(ui, &mut self.cfg.after_editor);
                        },
                    );
                    row(
                        ui,
                        "Also send a Windows notification",
                        "Goes to the Windows notification panel too (Focus Assist can hide these).",
                        |ui| {
                            toggle(ui, &mut self.cfg.after_notify);
                        },
                    );
                });
                if self.cfg.popup.enabled {
                    let ctx2 = ctx.clone();
                    section(ui, "Capture popup", "How the popup looks and where it shows up.", |ui| {
                        use crate::config::{Corner, PopupSize};
                        row(ui, "Position", "Where on the screen it appears.", |ui| {
                            ui.vertical(|ui| {
                                for line in [
                                    [Corner::TopLeft, Corner::TopCenter, Corner::TopRight],
                                    [Corner::BottomLeft, Corner::BottomCenter, Corner::BottomRight],
                                ] {
                                    ui.horizontal(|ui| {
                                        for c in line {
                                            let sel = self.cfg.popup.corner == c;
                                            if ui
                                                .add_sized([110.0, 28.0], egui::SelectableLabel::new(sel, c.label()))
                                                .clicked()
                                            {
                                                self.cfg.popup.corner = c;
                                            }
                                        }
                                    });
                                }
                            });
                        });
                        row(ui, "Size", "", |ui| {
                            ui.selectable_value(&mut self.cfg.popup.size, PopupSize::Large, "Large");
                            ui.selectable_value(&mut self.cfg.popup.size, PopupSize::Medium, "Medium");
                            ui.selectable_value(&mut self.cfg.popup.size, PopupSize::Small, "Small");
                        });
                        let mut forever = self.cfg.popup.seconds == 0;
                        row(
                            ui,
                            "Time on screen",
                            "The countdown pauses while your mouse is over it.",
                            |ui| {
                                ui.label(RichText::new("until I close it").color(MUTED));
                                if toggle(ui, &mut forever).changed() {
                                    self.cfg.popup.seconds = if forever { 0 } else { 6 };
                                }
                                if !forever {
                                    ui.add_space(8.0);
                                    ui.add(egui::Slider::new(&mut self.cfg.popup.seconds, 2..=30).suffix(" s"));
                                }
                            },
                        );
                        row(ui, "Show the preview", "A thumbnail of what you captured. Clicking it opens the editor.", |ui| {
                            toggle(ui, &mut self.cfg.popup.show_preview);
                        });
                        row(ui, "Show the title", "“Copied to clipboard”.", |ui| {
                            toggle(ui, &mut self.cfg.popup.show_title);
                        });
                        row(ui, "Show size and file name", "e.g. 1920 × 1080 · Glimpse 2026-12-09 17-34-02.png", |ui| {
                            toggle(ui, &mut self.cfg.popup.show_info);
                        });
                        row(ui, "Edit button", "", |ui| {
                            toggle(ui, &mut self.cfg.popup.btn_edit);
                        });
                        row(ui, "Delete button", "Deletes the file (and clears the clipboard if it still holds it).", |ui| {
                            toggle(ui, &mut self.cfg.popup.btn_delete);
                        });
                        row(
                            ui,
                            "Add-to-clipboard button",
                            "Puts this capture on the clipboard together with the previous ones, so one Ctrl+V pastes them all. Keep clicking it on each new capture to build a stack.",
                            |ui| {
                                toggle(ui, &mut self.cfg.popup.btn_stack);
                            },
                        );
                        row(ui, "Show in folder button", "Only when the capture was saved.", |ui| {
                            toggle(ui, &mut self.cfg.popup.btn_folder);
                        });
                        row(ui, "Try it", "Shows the popup with these settings.", |ui| {
                            if theme::primary_button(ui, "Preview popup").clicked() {
                                self.apply_changes();
                                ipc::send(Action::TestPopup, 0);
                                ctx2.request_repaint();
                            }
                        });
                    });
                }
                section(ui, "Saving", "", |ui| {
                    row(ui, "Screenshots folder", "", |ui| {
                        if ui.button("Browse…").clicked() {
                            if let Some(p) = crate::platform::pick_folder(&self.cfg.save_dir) {
                                self.cfg.save_dir = p;
                            }
                        }
                        let mut s = self.cfg.save_dir.display().to_string();
                        let w = (ui.available_width() - 8.0).max(160.0);
                        if ui
                            .add(egui::TextEdit::singleline(&mut s).desired_width(w))
                            .changed()
                        {
                            self.cfg.save_dir = PathBuf::from(s);
                        }
                    });
                    row(
                        ui,
                        "File format",
                        "PNG is lossless; JPEG files are smaller.",
                        |ui| {
                            ui.selectable_value(&mut self.cfg.format, Format::Jpg, "JPEG");
                            ui.selectable_value(&mut self.cfg.format, Format::Png, "PNG");
                        },
                    );
                    if self.cfg.format == Format::Jpg {
                        row(
                            ui,
                            "JPEG quality",
                            "Higher looks better but makes bigger files.",
                            |ui| {
                                ui.add(
                                    egui::Slider::new(&mut self.cfg.jpeg_quality, 40..=100)
                                        .suffix("%"),
                                );
                            },
                        );
                    }
                });
                section(ui, "Scrolling capture", "", |ui| {
                    row(
                        ui,
                        "Scroll to the top first",
                        "Start from the very top of the page.",
                        |ui| {
                            toggle(ui, &mut self.cfg.scroll_to_top);
                        },
                    );
                    row(
                        ui,
                        "Keep only the scrolling part",
                        "Leaves out fixed headers, browser toolbars and sidebars.",
                        |ui| {
                            toggle(ui, &mut self.cfg.scroll_trim);
                        },
                    );
                    row(
                        ui,
                        "Page settle time",
                        "Use Careful for pages that load images as you scroll.",
                        |ui| {
                            ui.selectable_value(&mut self.cfg.scroll_settle_ms, 260, "Careful");
                            ui.selectable_value(&mut self.cfg.scroll_settle_ms, 120, "Normal");
                            ui.selectable_value(&mut self.cfg.scroll_settle_ms, 60, "Fast");
                        },
                    );
                    row(
                        ui,
                        "Maximum height",
                        "Stops very long pages from growing forever.",
                        |ui| {
                            ui.add(
                                egui::Slider::new(&mut self.cfg.scroll_max_height, 5000..=60000)
                                    .step_by(1000.0)
                                    .suffix(" px"),
                            );
                        },
                    );
                });
                section(ui, "General", "", |ui| {
                    row(
                        ui,
                        "Magnifier",
                        "Zoomed view of the pixels under the cursor while selecting.",
                        |ui| {
                            toggle(ui, &mut self.cfg.show_magnifier);
                        },
                    );
                    row(
                        ui,
                        "Start with Windows",
                        "Runs quietly in the tray so the shortcuts always work.",
                        |ui| {
                            if toggle(ui, &mut self.autostart).changed() {
                                crate::platform::set_autostart(self.autostart);
                            }
                        },
                    );
                    row(
                        ui,
                        "Tray service",
                        &match (&self.daemon_build, self.daemon_ok) {
                            (Some(b), true) if b == ipc::BUILD => format!("Running (build {b})."),
                            (Some(b), true) => format!("Running an OLDER build ({b}) — click Restart."),
                            _ => "Not running — shortcuts won't work.".to_string(),
                        },
                        |ui| {
                            if self.daemon_ok {
                                if ui.button("Quit").clicked() {
                                    ipc::send(Action::Quit, 0);
                                    self.daemon_ok = false;
                                }
                                if ui.button("Restart").clicked() {
                                    ipc::restart_daemon();
                                    self.daemon_ok = ipc::daemon_running();
                                    self.daemon_build = ipc::daemon_build();
                                }
                            } else if theme::primary_button(ui, "Start").clicked() {
                                ipc::start_daemon();
                                self.daemon_ok = ipc::daemon_running();
                                self.daemon_build = ipc::daemon_build();
                            }
                        },
                    );
                    row(ui, "Version", &format!("Glimpse {} · build {}", env!("CARGO_PKG_VERSION"), ipc::BUILD), |_ui| {});
                row(ui, "Reset", "Restore every setting to its default.", |ui| {
                        if ui.button("Reset to defaults").clicked() {
                            let last = self.cfg.last_region;
                            let pos = self.cfg.bar_pos;
                            self.cfg = Config::default();
                            self.cfg.last_region = last;
                            self.cfg.bar_pos = pos;
                        }
                    });
                });
            });
    }

    fn poll_recording(&mut self, ctx: &egui::Context) {
        let Some(a) = self.recording else { return };
        // Two independent listeners: the window's own key events (works whenever Glimpse has
        // focus) and the system keyboard hook (needed for Print Screen and Win combos, which
        // the window never receives). Whichever reports first wins.
        let mut result: Option<Option<String>> = crate::platform::take_recorded();
        if result.is_none() {
            let win = crate::platform::win_key_down();
            ctx.input(|i| {
                for e in &i.events {
                    if std::env::var("GLIMPSE_DEBUG").is_ok() {
                        eprintln!("rec event: {e:?}");
                    }
                    let r = match e {
                        egui::Event::Copy => Some(Some("Ctrl+C".to_string())),
                        egui::Event::Cut => Some(Some("Ctrl+X".to_string())),
                        egui::Event::Paste(_) => Some(Some("Ctrl+V".to_string())),
                        egui::Event::Key {
                            key,
                            pressed: true,
                            repeat: false,
                            modifiers,
                            ..
                        } => {
                            if *key == egui::Key::Escape && !modifiers.any() {
                                Some(None)
                            } else {
                                egui_key_name(*key).map(|name| {
                                    let mut s = String::new();
                                    if modifiers.ctrl {
                                        s.push_str("Ctrl+");
                                    }
                                    if modifiers.alt {
                                        s.push_str("Alt+");
                                    }
                                    if modifiers.shift {
                                        s.push_str("Shift+");
                                    }
                                    if win {
                                        s.push_str("Win+");
                                    }
                                    s.push_str(&name);
                                    Some(s)
                                })
                            }
                        }
                        _ => None,
                    };
                    if r.is_some() {
                        result = r;
                        break;
                    }
                }
            });
        }
        if let Some(r) = result {
            self.recording = None;
            crate::platform::stop_recording();
            ipc::pause_hotkeys(false);
            if let Some(combo) = r {
                if let Some(list) = self.cfg.hotkeys.list_mut(a) {
                    if !list.iter().any(|k| crate::hotkey::same(k, &combo)) {
                        list.push(combo);
                    }
                }
            }
        }
    }

    fn start_recording(&mut self, ctx: &egui::Context, a: Action) {
        if self.recording.is_some() {
            crate::platform::stop_recording();
        }
        self.recording = Some(a);
        ipc::pause_hotkeys(true);
        crate::platform::start_recording(ctx);
    }

    fn cancel_recording(&mut self) {
        if self.recording.take().is_some() {
            crate::platform::stop_recording();
            ipc::pause_hotkeys(false);
        }
    }

    fn is_taken(&mut self, combo: &str) -> bool {
        if let Some(&t) = self.taken.get(combo) {
            return t;
        }
        // Check every shortcut in one go, with the tray service's own registrations released
        // so only *other* apps count.
        let all: Vec<String> = self
            .cfg
            .hotkeys
            .entries()
            .iter()
            .flat_map(|e| e.2.iter().cloned())
            .filter(|k| !self.taken.contains_key(k))
            .collect();
        ipc::hold_hotkeys(true);
        for k in all {
            let t = match crate::hotkey::parse(&k) {
                Ok((m, v)) => crate::platform::hotkey_taken(m, v),
                Err(_) => false,
            };
            self.taken.insert(k, t);
        }
        ipc::hold_hotkeys(false);
        *self.taken.get(combo).unwrap_or(&false)
    }

    fn shortcuts_ui(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        // Which actions use each combination (to flag duplicates).
        let mut users: Vec<((u32, u32), Action)> = Vec::new();
        for (a, _, list) in self.cfg.hotkeys.entries() {
            for k in list {
                if let Ok(p) = crate::hotkey::parse(k) {
                    users.push((p, a));
                }
            }
        }
        let names: Vec<(Action, &'static str)> = self
            .cfg
            .hotkeys
            .entries()
            .iter()
            .map(|e| (e.0, e.1))
            .collect();
        let label_of = move |a: Action| names.iter().find(|e| e.0 == a).map(|e| e.1).unwrap_or("");
        let entries: Vec<(Action, &'static str, Vec<String>)> = self
            .cfg
            .hotkeys
            .entries()
            .iter()
            .map(|e| (e.0, e.1, e.2.clone()))
            .collect();
        let mut remove: Option<(Action, usize)> = None;
        let mut record: Option<Action> = None;
        let mut cancel = false;
        for (i, (a, label, list)) in entries.iter().enumerate() {
            if i > 0 {
                ui.add_space(2.0);
                let r = ui.available_rect_before_wrap();
                ui.painter()
                    .hline(r.x_range(), r.top(), Stroke::new(1.0_f32, BORDER));
                ui.add_space(6.0);
            }
            let mut notes: Vec<(Color32, String)> = Vec::new();
            ui.horizontal_top(|ui| {
                let (lr, _) = ui.allocate_exact_size(Vec2::new(190.0, 30.0), Sense::hover());
                ui.painter().text(lr.left_center(), Align2::LEFT_CENTER, *label, theme::bold(14.0), TEXT);
                let add_w = 96.0;
                let chips_w = (ui.available_width() - add_w - 8.0).max(120.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(chips_w, 30.0),
                    Layout::left_to_right(Align::Center).with_main_wrap(true),
                    |ui| {
                        ui.set_min_width(chips_w);
                        ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                        if list.is_empty() && self.recording != Some(*a) {
                            ui.label(RichText::new("No shortcut").color(MUTED));
                        }
                        for (j, k) in list.iter().enumerate() {
                            let parsed = crate::hotkey::parse(k);
                            let mut level = 0; // 0 ok, 1 warn, 2 error
                            match &parsed {
                                Err(e) => {
                                    level = 2;
                                    notes.push((DANGER, format!("{k}: {e}")));
                                }
                                Ok(p) => {
                                    let others: Vec<&str> = users
                                        .iter()
                                        .filter(|(q, b)| q == p && b != a)
                                        .map(|(_, b)| label_of(*b))
                                        .collect();
                                    if !others.is_empty() {
                                        level = 2;
                                        notes.push((DANGER, format!("{k} is also set for “{}”. Only one of them will run.", others.join("”, “"))));
                                    } else if let Some(w) = crate::hotkey::well_known(p.0, p.1) {
                                        level = 1;
                                        notes.push((theme::WARN, format!("{k} is normally “{w}”. Glimpse will take it over everywhere.")));
                                    } else if self.is_taken(k) {
                                        level = 1;
                                        notes.push((
                                            theme::WARN,
                                            format!("{k} is also registered by another app or Windows. Glimpse gets it first, so the other app won't see it."),
                                        ));
                                    }
                                }
                            }
                            if key_chip(ui, k, level) {
                                remove = Some((*a, j));
                            }
                        }
                        if self.recording == Some(*a) {
                            let t = ctx.input(|i| i.time);
                            let pulse = 0.55 + 0.45 * ((t * 4.0).sin() as f32 * 0.5 + 0.5);
                            Frame::new()
                                .fill(ACCENT.linear_multiply(0.18))
                                .stroke(Stroke::new(1.5_f32, ACCENT.linear_multiply(pulse)))
                                .corner_radius(8)
                                .inner_margin(Margin::symmetric(10, 5))
                                .show(ui, |ui| {
                                    let m = crate::platform::live_mods();
                                    let mut held = String::new();
                                    for (f, n) in [
                                        (crate::hotkey::MOD_CONTROL, "Ctrl"),
                                        (crate::hotkey::MOD_ALT, "Alt"),
                                        (crate::hotkey::MOD_SHIFT, "Shift"),
                                        (crate::hotkey::MOD_WIN, "Win"),
                                    ] {
                                        if m & f != 0 {
                                            held.push_str(n);
                                            held.push_str(" + ");
                                        }
                                    }
                                    let t = if held.is_empty() {
                                        "Press a key combination…  (Esc cancels)".to_string()
                                    } else {
                                        format!("{held}…  now press a key")
                                    };
                                    ui.label(RichText::new(t).color(TEXT));
                                });
                            ctx.request_repaint();
                        }
                    },
                );
                ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 30.0), Layout::right_to_left(Align::Center), |ui| {
                    if self.recording == Some(*a) {
                        if ui.button("Cancel").clicked() {
                            cancel = true;
                        }
                    } else if ui.button("+  Add").clicked() {
                        record = Some(*a);
                    }
                });
            });
            for (c, n) in notes {
                ui.horizontal_wrapped(|ui| {
                    ui.add_space(194.0);
                    ui.label(RichText::new(format!("⚠  {n}")).color(c).size(12.5));
                });
            }
        }
        if let Some((a, j)) = remove {
            if let Some(l) = self.cfg.hotkeys.list_mut(a) {
                if j < l.len() {
                    l.remove(j);
                }
            }
        }
        if cancel {
            self.cancel_recording();
        }
        if let Some(a) = record {
            self.start_recording(ctx, a);
        }
        ui.add_space(6.0);
        ui.label(
            RichText::new(
                "Glimpse catches these keys before other apps do, so Print Screen works even if Windows or another tool uses it.",
            )
            .color(MUTED)
            .size(12.5),
        );
    }

    fn apply_changes(&mut self) {
        let j = serde_json::to_string(&self.cfg).unwrap_or_default();
        if j != self.saved_json {
            // Keep the last region the daemon may have written meanwhile.
            // Fields the tray service writes (last region, bar position) come from disk.
            let disk = config::load();
            self.cfg.last_region = disk.last_region.or(self.cfg.last_region);
            self.cfg.bar_pos = disk.bar_pos;
            config::save(&self.cfg);
            self.saved_json = serde_json::to_string(&self.cfg).unwrap_or_default();
            ipc::reload();
        }
    }
}

fn section(ui: &mut Ui, title: &str, help: &str, body: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(CARD)
        .corner_radius(12)
        .inner_margin(Margin::symmetric(18, 14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(title).font(theme::bold(16.0)));
            if !help.is_empty() {
                ui.label(RichText::new(help).color(MUTED).size(13.0));
            }
            ui.add_space(8.0);
            body(ui);
        });
    ui.add_space(12.0);
}

/// A settings row: title + explanation on the left, the control on the right.
fn row(ui: &mut Ui, title: &str, help: &str, control: impl FnOnce(&mut Ui)) {
    let full = ui.available_width();
    ui.horizontal(|ui| {
        let left_w = (full * 0.5).clamp(220.0, 420.0);
        ui.allocate_ui_with_layout(Vec2::new(left_w, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(left_w);
            ui.label(RichText::new(title).color(TEXT).size(14.5));
            if !help.is_empty() {
                ui.label(RichText::new(help).color(MUTED).size(12.5));
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.set_min_height(36.0);
            control(ui);
        });
    });
    ui.add_space(6.0);
}

/// iOS-style switch, much easier to see than a checkbox.
fn toggle(ui: &mut Ui, on: &mut bool) -> egui::Response {
    let (rect, mut resp) = ui.allocate_exact_size(Vec2::new(44.0, 24.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool(resp.id, *on);
    let off_col = if resp.hovered() {
        Color32::from_rgb(0x55, 0x5c, 0x6b)
    } else {
        Color32::from_rgb(0x46, 0x4c, 0x59)
    };
    let bg = lerp_color(off_col, ACCENT, t);
    ui.painter().rect_filled(rect, 12.0, bg);
    let x = egui::lerp(rect.left() + 12.0..=rect.right() - 12.0, t);
    ui.painter()
        .circle_filled(Pos2::new(x, rect.center().y), 9.0, Color32::WHITE);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

/// A shortcut drawn as key caps with a remove button. Returns true when ✕ is clicked.
fn key_chip(ui: &mut Ui, combo: &str, level: u8) -> bool {
    let border = match level {
        2 => DANGER,
        1 => theme::WARN,
        _ => BORDER,
    };
    let mut removed = false;
    Frame::new()
        .fill(BG)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(8)
        .inner_margin(Margin {
            left: 6,
            right: 4,
            top: 3,
            bottom: 3,
        })
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let parts: Vec<&str> = combo.split('+').map(|p| p.trim()).collect();
            for (i, p) in parts.iter().enumerate() {
                if i > 0 {
                    ui.label(RichText::new("+").color(MUTED).size(12.0));
                }
                Frame::new()
                    .fill(CARD_HOVER)
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(0x4a, 0x51, 0x60)))
                    .corner_radius(5)
                    .inner_margin(Margin::symmetric(7, 2))
                    .show(ui, |ui| {
                        ui.label(RichText::new(*p).font(theme::bold(12.5)).color(TEXT));
                    });
            }
            let (r, x) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::click());
            let col = if x.hovered() { DANGER } else { MUTED };
            if x.hovered() {
                ui.painter()
                    .rect_filled(r, 5.0, DANGER.linear_multiply(0.15));
            }
            let c = r.center();
            let d = 4.0;
            let st = Stroke::new(1.6_f32, col);
            ui.painter()
                .line_segment([c - Vec2::splat(d), c + Vec2::splat(d)], st);
            ui.painter()
                .line_segment([c + Vec2::new(d, -d), c + Vec2::new(-d, d)], st);
            if x.on_hover_text("Remove this shortcut").clicked() {
                removed = true;
            }
        });
    removed
}

fn logo(ui: &Ui, r: Rect) {
    let p = ui.painter();
    p.rect_filled(r, 11.0, ACCENT);
    p.rect_filled(
        Rect::from_min_max(r.center(), r.max),
        CornerRadius {
            nw: 0,
            ne: 0,
            sw: 0,
            se: 11,
        },
        ACCENT_2.linear_multiply(0.85),
    );
    icon_region(p, r.shrink(10.0));
}

fn corners(p: &egui::Painter, r: Rect, st: Stroke) {
    let l = r.width() * 0.32;
    for (c, dx, dy) in [
        (r.left_top(), 1.0, 1.0),
        (r.right_top(), -1.0, 1.0),
        (r.left_bottom(), 1.0, -1.0),
        (r.right_bottom(), -1.0, -1.0),
    ] {
        p.line_segment([c, c + Vec2::new(l * dx, 0.0)], st);
        p.line_segment([c, c + Vec2::new(0.0, l * dy)], st);
    }
}

fn icon_region(p: &egui::Painter, r: Rect) {
    corners(p, r, Stroke::new(2.4_f32, Color32::WHITE));
    p.rect_filled(r.shrink(r.width() * 0.3), 2.0, Color32::WHITE);
}

fn icon_window(p: &egui::Painter, r: Rect) {
    let st = Stroke::new(2.2_f32, Color32::WHITE);
    let w = r.shrink2(Vec2::new(0.0, r.height() * 0.1));
    p.rect_stroke(w, 3.0, st, StrokeKind::Middle);
    let y = w.min.y + w.height() * 0.28;
    p.line_segment([Pos2::new(w.min.x, y), Pos2::new(w.max.x, y)], st);
}

fn icon_element(p: &egui::Painter, r: Rect) {
    let st = Stroke::new(2.0_f32, Color32::WHITE);
    let b = Rect::from_min_max(r.min, r.min + r.size() * 0.72);
    for seg in [
        [b.left_top(), b.right_top()],
        [b.right_top(), b.right_bottom()],
        [b.right_bottom(), b.left_bottom()],
        [b.left_bottom(), b.left_top()],
    ] {
        p.extend(egui::Shape::dashed_line(&seg, st, 4.0, 3.0));
    }
    let o = r.min + r.size() * 0.42;
    let k = r.width() * 0.58;
    p.add(egui::Shape::convex_polygon(
        vec![
            o,
            o + Vec2::new(k * 0.95, k * 0.42),
            o + Vec2::new(k * 0.45, k * 0.55),
            o + Vec2::new(k * 0.32, k * 0.98),
        ],
        Color32::WHITE,
        Stroke::NONE,
    ));
}

fn icon_scroll(p: &egui::Painter, r: Rect) {
    let st = Stroke::new(2.2_f32, Color32::WHITE);
    let page = Rect::from_min_max(
        r.min + Vec2::new(r.width() * 0.15, 0.0),
        r.max - Vec2::new(r.width() * 0.15, 0.0),
    );
    p.rect_stroke(page, 3.0, st, StrokeKind::Middle);
    for i in 1..4 {
        let y = page.min.y + page.height() * i as f32 / 4.5;
        p.line_segment(
            [
                Pos2::new(page.min.x + 4.0, y),
                Pos2::new(page.max.x - 4.0, y),
            ],
            Stroke::new(1.6_f32, Color32::WHITE),
        );
    }
    let c = Pos2::new(page.center().x, page.max.y - 4.0);
    p.add(egui::Shape::convex_polygon(
        vec![
            c + Vec2::new(-5.0, -5.0),
            c + Vec2::new(5.0, -5.0),
            c + Vec2::new(0.0, 1.0),
        ],
        Color32::WHITE,
        Stroke::NONE,
    ));
}

fn icon_screen(p: &egui::Painter, r: Rect) {
    let st = Stroke::new(2.2_f32, Color32::WHITE);
    let scr = Rect::from_min_max(r.min, Pos2::new(r.max.x, r.min.y + r.height() * 0.72));
    p.rect_stroke(scr, 3.0, st, StrokeKind::Middle);
    p.line_segment(
        [
            Pos2::new(r.center().x, scr.max.y),
            Pos2::new(r.center().x, r.max.y - 1.0),
        ],
        st,
    );
    p.line_segment(
        [
            Pos2::new(r.min.x + 5.0, r.max.y - 1.0),
            Pos2::new(r.max.x - 5.0, r.max.y - 1.0),
        ],
        st,
    );
}

fn icon_repeat(p: &egui::Painter, r: Rect) {
    let st = Stroke::new(2.2_f32, Color32::WHITE);
    let c = r.center();
    let rad = r.width() * 0.45;
    let pts: Vec<Pos2> = (0..=24)
        .map(|i| {
            let a = -0.4 + i as f32 / 24.0 * 5.2;
            c + Vec2::new(a.cos() * rad, a.sin() * rad)
        })
        .collect();
    let end = *pts.last().unwrap();
    p.add(egui::Shape::line(pts, st));
    p.add(egui::Shape::convex_polygon(
        vec![
            end + Vec2::new(-6.0, -1.0),
            end + Vec2::new(3.0, -6.0),
            end + Vec2::new(3.0, 4.0),
        ],
        Color32::WHITE,
        Stroke::NONE,
    ));
}

impl eframe::App for Home {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.status_checked.elapsed() > Duration::from_secs(2) {
            if self.taken_checked.elapsed() > Duration::from_secs(15) {
                self.taken.clear();
                self.taken_checked = Instant::now();
            }
            self.daemon_ok = ipc::daemon_running();
            self.daemon_build = ipc::daemon_build();
            self.status_checked = Instant::now();
            // pick up the last region saved by the daemon
            let disk = config::load();
            if disk.last_region != self.cfg.last_region {
                self.cfg.last_region = disk.last_region;
                self.saved_json = serde_json::to_string(&self.cfg).unwrap_or_default();
            }
        }
        ctx.request_repaint_after(Duration::from_secs(2));
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(PANEL)
                    .inner_margin(Margin::symmetric(24, 20)),
            )
            .show(ctx, |ui| {
                self.header(ui);
                match self.tab {
                    Tab::Capture => {
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width() - 14.0);
                                self.capture_tab(ui)
                            });
                    }
                    Tab::Recent => self.recent_tab(ui),
                    Tab::Settings => self.settings_tab(ui),
                }
                if let Some((m, at)) = &self.toast {
                    if at.elapsed() < Duration::from_secs(3) {
                        ui.label(RichText::new(m).color(DANGER));
                    }
                }
            });
        self.apply_changes();
    }
}

pub fn run() {
    std::thread::spawn(ipc::start_daemon);
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Glimpse")
            .with_inner_size([880.0, 720.0])
            .with_min_inner_size([720.0, 560.0])
            .with_icon(std::sync::Arc::new(crate::icon::egui_icon())),
        centered: true,
        ..Default::default()
    };
    let _ = eframe::run_native(
        "Glimpse",
        opts,
        Box::new(|cc| {
            theme::apply(&cc.egui_ctx);
            crate::platform::style_titlebar(cc, 0x1c1f26);
            Ok(Box::new(Home::new()))
        }),
    );
}

/// Name of an egui key in Glimpse's shortcut syntax (None for keys that can't be bound).
fn egui_key_name(k: egui::Key) -> Option<String> {
    use egui::Key::*;
    let n = k.name();
    Some(match k {
        A | B | C | D | E | F | G | H | I | J | K | L | M | N | O | P | Q | R | S | T | U | V
        | W | X | Y | Z => n.to_string(),
        Num0 | Num1 | Num2 | Num3 | Num4 | Num5 | Num6 | Num7 | Num8 | Num9 => n.to_string(),
        F1 | F2 | F3 | F4 | F5 | F6 | F7 | F8 | F9 | F10 | F11 | F12 | F13 | F14 | F15 | F16
        | F17 | F18 | F19 | F20 => n.to_string(),
        Space => "Space".into(),
        Tab => "Tab".into(),
        Enter => "Enter".into(),
        Backspace => "Backspace".into(),
        Insert => "Insert".into(),
        Delete => "Delete".into(),
        Home => "Home".into(),
        End => "End".into(),
        PageUp => "PageUp".into(),
        PageDown => "PageDown".into(),
        ArrowLeft => "Left".into(),
        ArrowRight => "Right".into(),
        ArrowUp => "Up".into(),
        ArrowDown => "Down".into(),
        Minus => "-".into(),
        Equals | Plus => "=".into(),
        Comma => ",".into(),
        Period => ".".into(),
        Slash => "/".into(),
        Semicolon => ";".into(),
        Backtick => "`".into(),
        OpenBracket => "[".into(),
        CloseBracket => "]".into(),
        Backslash => "\\".into(),
        Quote => "'".into(),
        _ => return None,
    })
}
