//! The capture editor: zoom/pan, crop, annotate, copy, save.

use crate::config::{self, Config};
use crate::render::{self, Fonts, Rgba, Shape, P};
use crate::theme::{self, ACCENT, BG, BORDER, CARD_HOVER, MUTED, PANEL, TEXT};
use eframe::egui::{
    self, Align, Align2, Color32, ColorImage, CursorIcon, FontId, Frame, Id, Key, KeyboardShortcut,
    Layout, Margin, Modifiers, Painter, PointerButton, Pos2, Rect, Sense, Shape as EShape, Stroke,
    StrokeKind, TextureHandle, TextureOptions, Ui, Vec2, ViewportCommand,
};
use image::RgbaImage;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tool {
    Pan,
    Crop,
    Arrow,
    Rect,
    Ellipse,
    Line,
    Pen,
    Highlight,
    Text,
    Pixelate,
    Step,
    Picker,
}

const TOOLS: &[(Tool, &str, Key)] = &[
    (Tool::Pan, "Move / pan  (V, or hold Space)", Key::V),
    (Tool::Crop, "Crop  (C)", Key::C),
    (Tool::Arrow, "Arrow  (A)", Key::A),
    (Tool::Rect, "Rectangle  (R)", Key::R),
    (Tool::Ellipse, "Ellipse  (E)", Key::E),
    (Tool::Line, "Line  (L)", Key::L),
    (Tool::Pen, "Pen  (P)", Key::P),
    (Tool::Highlight, "Highlighter  (H)", Key::H),
    (Tool::Text, "Text  (T)", Key::T),
    (Tool::Pixelate, "Pixelate / redact  (B)", Key::B),
    (Tool::Step, "Numbered steps  (N)", Key::N),
    (Tool::Picker, "Colour picker  (I)", Key::I),
];

const PALETTE: [Rgba; 9] = [
    [0xFF, 0x3B, 0x30, 255],
    [0xFF, 0x95, 0x00, 255],
    [0xFF, 0xD6, 0x0A, 255],
    [0x34, 0xC7, 0x59, 255],
    [0x0A, 0x84, 0xFF, 255],
    [0xBF, 0x5A, 0xF2, 255],
    [0xFF, 0x2D, 0x92, 255],
    [0xFF, 0xFF, 0xFF, 255],
    [0x16, 0x16, 0x1a, 255],
];

const TILE: u32 = 2048;
const HISTORY_MAX: usize = 60;

#[derive(Clone)]
struct Doc {
    base: Arc<RgbaImage>,
    shapes: Vec<Shape>,
}

struct Tile {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    tex: Option<TextureHandle>,
    dirty: bool,
}

enum Drag {
    None,
    Shape(Shape),
    Crop(P),
}

struct TextDraft {
    pos: P,
    text: String,
    focus: bool,
}

pub struct Editor {
    history: Vec<Doc>,
    hi: usize,
    composite: RgbaImage,
    tiles: Vec<Tile>,
    fonts: Fonts,

    tool: Tool,
    prev_tool: Tool,
    color: Rgba,
    width: f32,
    fill: bool,
    text_size: f32,

    zoom: f32,
    origin: Vec2,
    need_fit: bool,
    canvas: Rect,
    actions_w: f32,
    hover_px: Option<(i32, i32)>,

    drag: Drag,
    crop: Option<(P, P)>,
    text: Option<TextDraft>,

    cfg: Config,
    save_path: Option<PathBuf>,
    unsaved: bool,
    confirm_close: bool,
    allow_close: bool,
    toast: Option<(String, Instant, bool)>,
    tx: Sender<(String, bool)>,
    rx: Receiver<(String, bool)>,
}

fn c32(c: Rgba) -> Color32 {
    Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3])
}

fn premultiply(img: &mut RgbaImage) {
    for p in img.pixels_mut() {
        let a = p[3] as u32;
        if a < 255 {
            for k in 0..3 {
                p[k] = ((p[k] as u32 * a + 127) / 255) as u8;
            }
        }
    }
}

fn unpremultiply(img: &mut RgbaImage) {
    for p in img.pixels_mut() {
        let a = p[3] as u32;
        if a > 0 && a < 255 {
            for k in 0..3 {
                p[k] = ((p[k] as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
}

impl Editor {
    fn new(mut img: RgbaImage, saved: Option<PathBuf>) -> Self {
        premultiply(&mut img);
        let (tx, rx) = channel();
        let mut e = Editor {
            history: vec![Doc {
                base: Arc::new(img.clone()),
                shapes: vec![],
            }],
            hi: 0,
            composite: img,
            tiles: vec![],
            fonts: Fonts::load(),
            tool: Tool::Arrow,
            prev_tool: Tool::Arrow,
            color: PALETTE[0],
            width: 4.0,
            fill: false,
            text_size: 28.0,
            zoom: 1.0,
            origin: Vec2::ZERO,
            need_fit: true,
            canvas: Rect::NOTHING,
            actions_w: 380.0,
            hover_px: None,
            drag: Drag::None,
            crop: None,
            text: None,
            cfg: config::load(),
            save_path: saved,
            unsaved: false,
            confirm_close: false,
            allow_close: false,
            toast: None,
            tx,
            rx,
        };
        e.rebuild_tiles();
        e
    }

    // ---------- document ----------

    fn doc(&self) -> &Doc {
        &self.history[self.hi]
    }

    fn rebuild_tiles(&mut self) {
        let (w, h) = self.composite.dimensions();
        let same_grid = self.tiles.first().map(|_| {
            let tw: u32 = self.tiles.iter().filter(|t| t.y == 0).map(|t| t.w).sum();
            let th: u32 = self.tiles.iter().filter(|t| t.x == 0).map(|t| t.h).sum();
            tw == w && th == h
        });
        if same_grid == Some(true) {
            for t in &mut self.tiles {
                t.dirty = true;
            }
            return;
        }
        self.tiles.clear();
        let mut y = 0;
        while y < h {
            let th = TILE.min(h - y);
            let mut x = 0;
            while x < w {
                let tw = TILE.min(w - x);
                self.tiles.push(Tile {
                    x,
                    y,
                    w: tw,
                    h: th,
                    tex: None,
                    dirty: true,
                });
                x += tw;
            }
            y += th;
        }
    }

    fn rebuild(&mut self) {
        let d = self.doc().clone();
        self.composite = (*d.base).clone();
        for s in &d.shapes {
            render::draw(&mut self.composite, s, &self.fonts);
        }
        self.rebuild_tiles();
    }

    fn mark_dirty(&mut self, b: (f32, f32, f32, f32)) {
        for t in &mut self.tiles {
            let (x0, y0, x1, y1) = (
                t.x as f32,
                t.y as f32,
                (t.x + t.w) as f32,
                (t.y + t.h) as f32,
            );
            if b.0 < x1 && b.2 > x0 && b.1 < y1 && b.3 > y0 {
                t.dirty = true;
            }
        }
    }

    fn push(&mut self, doc: Doc) {
        self.history.truncate(self.hi + 1);
        self.history.push(doc);
        if self.history.len() > HISTORY_MAX {
            self.history.remove(0);
        }
        self.hi = self.history.len() - 1;
        self.unsaved = true;
    }

    fn add_shape(&mut self, s: Shape) {
        let mut d = self.doc().clone();
        d.shapes.push(s.clone());
        self.push(d);
        render::draw(&mut self.composite, &s, &self.fonts);
        let b = render::bounds(&s, &self.fonts);
        self.mark_dirty(b);
    }

    fn set_base(&mut self, img: RgbaImage) {
        self.push(Doc {
            base: Arc::new(img),
            shapes: vec![],
        });
        self.rebuild();
        self.need_fit = true;
    }

    fn undo(&mut self) {
        if self.hi > 0 {
            let dims = self.composite.dimensions();
            self.hi -= 1;
            self.rebuild();
            self.unsaved = true;
            if self.composite.dimensions() != dims {
                self.need_fit = true;
            }
        }
    }

    fn redo(&mut self) {
        if self.hi + 1 < self.history.len() {
            let dims = self.composite.dimensions();
            self.hi += 1;
            self.rebuild();
            self.unsaved = true;
            if self.composite.dimensions() != dims {
                self.need_fit = true;
            }
        }
    }

    fn next_step(&self) -> u32 {
        self.doc()
            .shapes
            .iter()
            .filter(|s| matches!(s, Shape::Step { .. }))
            .count() as u32
            + 1
    }

    fn apply_crop(&mut self) {
        let Some((a, b)) = self.crop.take() else {
            return;
        };
        let (w, h) = self.composite.dimensions();
        let x0 = a[0].min(b[0]).clamp(0.0, w as f32) as u32;
        let y0 = a[1].min(b[1]).clamp(0.0, h as f32) as u32;
        let x1 = a[0].max(b[0]).clamp(0.0, w as f32).round() as u32;
        let y1 = a[1].max(b[1]).clamp(0.0, h as f32).round() as u32;
        if x1 <= x0 + 1 || y1 <= y0 + 1 {
            return;
        }
        let img = image::imageops::crop_imm(&self.composite, x0, y0, x1 - x0, y1 - y0).to_image();
        self.set_base(img);
        self.toast(format!("Cropped to {} × {}", x1 - x0, y1 - y0), false);
    }

    fn auto_trim(&mut self) {
        match render::content_bounds(&self.composite) {
            Some((x0, y0, x1, y1))
                if (x0, y0, x1, y1) != (0, 0, self.composite.width(), self.composite.height()) =>
            {
                let img =
                    image::imageops::crop_imm(&self.composite, x0, y0, x1 - x0, y1 - y0).to_image();
                self.set_base(img);
                self.toast("Trimmed empty borders".into(), false);
            }
            _ => self.toast("Nothing to trim".into(), false),
        }
    }

    // ---------- output ----------

    fn export(&self) -> RgbaImage {
        let mut img = self.composite.clone();
        unpremultiply(&mut img);
        img
    }

    fn toast(&mut self, s: String, err: bool) {
        self.toast = Some((s, Instant::now(), err));
    }

    fn copy(&mut self, ctx: &egui::Context) {
        let img = self.export();
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let r = crate::export::copy_to_clipboard(&img);
            let _ = tx.send(match r {
                Ok(()) => ("Copied to clipboard".into(), false),
                Err(e) => (format!("Copy failed: {e}"), true),
            });
            ctx.request_repaint();
        });
        self.unsaved = false;
    }

    fn save(&mut self, ctx: &egui::Context, save_as: bool) {
        let path = if save_as || self.save_path.is_none() {
            if save_as {
                let name = self
                    .save_path
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| {
                        crate::export::next_path(&self.cfg)
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_else(|| "Glimpse.png".into())
                    });
                let dir = self
                    .save_path
                    .as_ref()
                    .and_then(|p| p.parent().map(|d| d.to_path_buf()))
                    .unwrap_or_else(|| self.cfg.save_dir.clone());
                match crate::platform::save_dialog(&dir, &name) {
                    Some(p) => p,
                    None => return,
                }
            } else {
                crate::export::next_path(&self.cfg)
            }
        } else {
            self.save_path.clone().unwrap()
        };
        let img = self.export();
        let tx = self.tx.clone();
        let q = self.cfg.jpeg_quality;
        let ctx = ctx.clone();
        let p2 = path.clone();
        std::thread::spawn(move || {
            let r = crate::export::save(&img, &p2, q);
            let name = p2
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let _ = tx.send(match r {
                Ok(()) => (format!("Saved {name}"), false),
                Err(e) => (format!("Save failed: {e}"), true),
            });
            ctx.request_repaint();
        });
        self.save_path = Some(path);
        self.unsaved = false;
    }

    // ---------- view ----------

    fn scale(&self, ppp: f32) -> f32 {
        self.zoom / ppp
    }

    fn to_screen(&self, p: P, ppp: f32) -> Pos2 {
        let s = self.scale(ppp);
        self.canvas.min + self.origin + Vec2::new(p[0] * s, p[1] * s)
    }

    fn to_img(&self, p: Pos2, ppp: f32) -> P {
        let s = self.scale(ppp);
        let v = (p - self.canvas.min - self.origin) / s;
        [v.x, v.y]
    }

    fn img_size_pts(&self, ppp: f32) -> Vec2 {
        let (w, h) = self.composite.dimensions();
        Vec2::new(w as f32, h as f32) * self.scale(ppp)
    }

    fn fit(&mut self, ppp: f32) {
        let (w, h) = self.composite.dimensions();
        let (w, h) = (w as f32, h as f32);
        let avail = self.canvas.shrink(28.0);
        if avail.width() <= 0.0 || avail.height() <= 0.0 {
            return;
        }
        let fit_both = (avail.width() / w).min(avail.height() / h) * ppp;
        let fit_w = (avail.width() / w) * ppp;
        let tall = h > w * 2.0 && fit_both < 0.5;
        self.zoom = if tall {
            fit_w.min(1.0)
        } else {
            fit_both.min(1.0)
        };
        let size = self.img_size_pts(ppp);
        let x = (self.canvas.width() - size.x) / 2.0;
        let y = if tall {
            28.0
        } else {
            (self.canvas.height() - size.y) / 2.0
        };
        self.origin = Vec2::new(x, y);
    }

    fn set_zoom_at(&mut self, at: Pos2, z: f32, ppp: f32) {
        let z = z.clamp(0.02, 40.0);
        let p = self.to_img(at, ppp);
        self.zoom = z;
        let s = self.scale(ppp);
        self.origin = at - self.canvas.min - Vec2::new(p[0] * s, p[1] * s);
    }

    fn clamp_view(&mut self, ppp: f32) {
        let size = self.img_size_pts(ppp);
        let cw = self.canvas.width();
        let ch = self.canvas.height();
        let m = 80.0;
        self.origin.x = self.origin.x.clamp(
            (m - size.x).min(cw / 2.0 - size.x / 2.0),
            (cw - m).max(cw / 2.0 - size.x / 2.0),
        );
        self.origin.y = self.origin.y.clamp(
            (m - size.y).min(ch / 2.0 - size.y / 2.0),
            (ch - m).max(ch / 2.0 - size.y / 2.0),
        );
    }

    // ---------- UI ----------

    fn upload_visible(&mut self, ctx: &egui::Context, ppp: f32) {
        let opts = TextureOptions {
            magnification: egui::TextureFilter::Nearest,
            minification: egui::TextureFilter::Linear,
            mipmap_mode: Some(egui::TextureFilter::Linear),
            ..TextureOptions::LINEAR
        };
        let canvas = self.canvas;
        let s = self.scale(ppp);
        let origin = canvas.min + self.origin;
        let (iw, _) = self.composite.dimensions();
        for (i, t) in self.tiles.iter_mut().enumerate() {
            let r = Rect::from_min_size(
                origin + Vec2::new(t.x as f32 * s, t.y as f32 * s),
                Vec2::new(t.w as f32 * s, t.h as f32 * s),
            );
            if !r.intersects(canvas) {
                continue;
            }
            if t.dirty || t.tex.is_none() {
                let mut buf = Vec::with_capacity((t.w * t.h * 4) as usize);
                let raw = self.composite.as_raw();
                for y in t.y..t.y + t.h {
                    let s0 = ((y * iw + t.x) * 4) as usize;
                    buf.extend_from_slice(&raw[s0..s0 + (t.w * 4) as usize]);
                }
                let ci = ColorImage::from_rgba_premultiplied([t.w as usize, t.h as usize], &buf);
                match &mut t.tex {
                    Some(tex) => tex.set(ci, opts),
                    None => t.tex = Some(ctx.load_texture(format!("tile{i}"), ci, opts)),
                }
                t.dirty = false;
            }
        }
    }

    fn tool_button(ui: &mut Ui, tool: Tool, selected: bool, tip: &str) -> egui::Response {
        let (rect, resp) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::click());
        let bg = if selected {
            ACCENT
        } else if resp.hovered() {
            CARD_HOVER
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, 8.0, bg);
        let col = if selected { Color32::WHITE } else { TEXT };
        paint_tool_icon(ui.painter(), rect.shrink(8.0), tool, col);
        resp.on_hover_text(tip)
    }

    fn toolbar(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        // Actions stay pinned on the right; tools wrap onto a second row when the window is narrow.
        ui.horizontal_top(|ui| {
            let tools_w = (ui.available_width() - self.actions_w - 16.0).max(120.0);
            ui.allocate_ui_with_layout(
                Vec2::new(tools_w, 0.0),
                Layout::left_to_right(Align::Center).with_main_wrap(true),
                |ui| {
                    ui.set_max_width(tools_w);
                    self.toolbar_tools(ui);
                },
            );
            let w = ui
                .with_layout(Layout::right_to_left(Align::Min), |ui| {
                    self.toolbar_actions(ui, ctx);
                    ui.min_rect().width()
                })
                .inner;
            if (w - self.actions_w).abs() > 0.5 {
                self.actions_w = w;
                ctx.request_repaint();
            }
        });
    }

    fn toolbar_tools(&mut self, ui: &mut Ui) {
        ui.spacing_mut().slider_width = 120.0;
        ui.spacing_mut().item_spacing.x = 2.0;
        for &(t, tip, _) in TOOLS {
            if Self::tool_button(ui, t, self.tool == t, tip).clicked() {
                self.select_tool(t);
            }
        }
        ui.add_space(8.0);
        ui.separator();
        ui.add_space(6.0);
        ui.spacing_mut().item_spacing.x = 4.0;
        for c in PALETTE {
            let (rect, resp) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::click());
            let sel = self.color[..3] == c[..3];
            let center = rect.center();
            if sel {
                ui.painter()
                    .circle_stroke(center, 10.0, Stroke::new(2.0_f32, Color32::WHITE));
            } else if resp.hovered() {
                ui.painter()
                    .circle_stroke(center, 10.0, Stroke::new(1.0_f32, MUTED));
            }
            ui.painter().circle_filled(center, 7.0, c32(c));
            if c == [0xFF, 0xFF, 0xFF, 255] || c == [0x16, 0x16, 0x1a, 255] {
                ui.painter()
                    .circle_stroke(center, 7.0, Stroke::new(1.0_f32, BORDER));
            }
            if resp.clicked() {
                self.color = c;
            }
        }
        let mut c = c32(self.color);
        if egui::color_picker::color_edit_button_srgba(
            ui,
            &mut c,
            egui::color_picker::Alpha::Opaque,
        )
        .on_hover_text("Custom colour")
        .changed()
        {
            self.color = [c.r(), c.g(), c.b(), 255];
        }
        ui.add_space(8.0);
        ui.separator();
        ui.add_space(4.0);
        ui.spacing_mut().item_spacing.x = 6.0;
        match self.tool {
            Tool::Text => {
                ui.label(egui::RichText::new("Size").color(MUTED));
                ui.add(
                    egui::Slider::new(&mut self.text_size, 10.0..=160.0)
                        .integer()
                        .show_value(true),
                );
            }
            Tool::Pan | Tool::Crop | Tool::Picker | Tool::Highlight => {}
            _ => {
                let label = if self.tool == Tool::Pixelate {
                    "Block"
                } else {
                    "Size"
                };
                ui.label(egui::RichText::new(label).color(MUTED));
                ui.add(
                    egui::Slider::new(&mut self.width, 1.0..=40.0)
                        .integer()
                        .show_value(true),
                );
                if matches!(self.tool, Tool::Rect | Tool::Ellipse) {
                    ui.toggle_value(&mut self.fill, "Fill");
                }
            }
        }
    }

    fn toolbar_actions(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.menu_button("More", |ui| {
                ui.set_min_width(220.0);
                if ui.button("New capture").clicked() {
                    ui.close_menu();
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                    crate::ipc::send(crate::ipc::Action::Smart, 350);
                }
                if ui.button("Open image…  (Ctrl+O)").clicked() {
                    ui.close_menu();
                    self.open_image();
                }
                ui.separator();
                if ui.button("Trim empty borders").clicked() {
                    ui.close_menu();
                    self.auto_trim();
                }
                if ui.button("Copy and close").clicked() {
                    ui.close_menu();
                    let img = self.export();
                    let _ = crate::export::copy_to_clipboard(&img);
                    self.allow_close = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
                ui.separator();
                if let Some(p) = self.save_path.clone() {
                    if ui.button("Show in folder").clicked() {
                        ui.close_menu();
                        crate::platform::show_in_folder(&p);
                    }
                }
                if ui.button("Open screenshots folder").clicked() {
                    ui.close_menu();
                    crate::platform::open_folder(&self.cfg.save_dir);
                }
            });
            if ui
                .button("Save as…")
                .on_hover_text("Ctrl+Shift+S")
                .clicked()
            {
                self.save(ctx, true);
            }
            if theme::primary_button(ui, "Save")
                .on_hover_text("Ctrl+S")
                .clicked()
            {
                self.save(ctx, false);
            }
            if ui.button("Copy").on_hover_text("Ctrl+C").clicked() {
                self.copy(ctx);
            }
            ui.add_space(6.0);
            if ui
                .add_enabled(self.hi + 1 < self.history.len(), egui::Button::new("Redo"))
                .on_hover_text("Ctrl+Y")
                .clicked()
            {
                self.redo();
            }
            if ui
                .add_enabled(self.hi > 0, egui::Button::new("Undo"))
                .on_hover_text("Ctrl+Z")
                .clicked()
            {
                self.undo();
            }
        }
    }

    fn select_tool(&mut self, t: Tool) {
        self.commit_text();
        if t != Tool::Crop {
            self.crop = None;
        }
        if t == Tool::Picker && self.tool != Tool::Picker {
            self.prev_tool = self.tool;
        }
        self.tool = t;
    }

    fn open_image(&mut self) {
        let dir = self.cfg.save_dir.clone();
        if let Some(p) = crate::platform::open_dialog(&dir) {
            match crate::rawimg::load_any(&p) {
                Ok(mut img) => {
                    premultiply(&mut img);
                    self.history = vec![Doc {
                        base: Arc::new(img.clone()),
                        shapes: vec![],
                    }];
                    self.hi = 0;
                    self.composite = img;
                    self.tiles.clear();
                    self.rebuild_tiles();
                    self.save_path = Some(p);
                    self.unsaved = false;
                    self.need_fit = true;
                }
                Err(e) => self.toast(e, true),
            }
        }
    }

    fn commit_text(&mut self) {
        if let Some(t) = self.text.take() {
            let text = t.text.trim_end().to_string();
            if !text.trim().is_empty() {
                self.add_shape(Shape::Text {
                    pos: t.pos,
                    text,
                    color: self.color,
                    size: self.text_size,
                });
            }
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        let typing = ctx.wants_keyboard_input();
        let sc = |m: Modifiers, k: Key| KeyboardShortcut::new(m, k);
        let cs = Modifiers::COMMAND | Modifiers::SHIFT;
        let mut copy = false;
        ctx.input_mut(|i| {
            if !typing {
                copy = i.events.iter().any(|e| matches!(e, egui::Event::Copy));
            }
        });
        if copy {
            self.copy(ctx);
        }
        if ctx.input_mut(|i| i.consume_shortcut(&sc(cs, Key::S))) {
            self.save(ctx, true);
        }
        if ctx.input_mut(|i| i.consume_shortcut(&sc(Modifiers::COMMAND, Key::S))) {
            self.save(ctx, false);
        }
        if ctx.input_mut(|i| i.consume_shortcut(&sc(Modifiers::COMMAND, Key::O))) {
            self.open_image();
        }
        if typing {
            return;
        }
        if ctx.input_mut(|i| {
            i.consume_shortcut(&sc(cs, Key::Z))
                || i.consume_shortcut(&sc(Modifiers::COMMAND, Key::Y))
        }) {
            self.redo();
        }
        if ctx.input_mut(|i| i.consume_shortcut(&sc(Modifiers::COMMAND, Key::Z))) {
            self.undo();
        }
        let ppp = ctx.pixels_per_point();
        if ctx.input_mut(|i| i.consume_shortcut(&sc(Modifiers::COMMAND, Key::Num0))) {
            self.need_fit = true;
        }
        if ctx.input_mut(|i| i.consume_shortcut(&sc(Modifiers::COMMAND, Key::Num1))) {
            let c = self.canvas.center();
            self.set_zoom_at(c, 1.0, ppp);
        }
        if ctx.input_mut(|i| {
            i.consume_shortcut(&sc(Modifiers::COMMAND, Key::Equals))
                || i.consume_shortcut(&sc(Modifiers::COMMAND, Key::Plus))
        }) {
            let c = self.canvas.center();
            self.set_zoom_at(c, self.zoom * 1.25, ppp);
        }
        if ctx.input_mut(|i| i.consume_shortcut(&sc(Modifiers::COMMAND, Key::Minus))) {
            let c = self.canvas.center();
            self.set_zoom_at(c, self.zoom / 1.25, ppp);
        }
        let (enter, esc, mods) = ctx.input(|i| {
            (
                i.key_pressed(Key::Enter),
                i.key_pressed(Key::Escape),
                i.modifiers,
            )
        });
        if enter && self.crop.is_some() {
            self.apply_crop();
        }
        if esc {
            if self.crop.is_some() {
                self.crop = None;
            } else if !matches!(self.drag, Drag::None) {
                self.drag = Drag::None;
            }
        }
        if mods.is_none() {
            for &(t, _, k) in TOOLS {
                if ctx.input(|i| i.key_pressed(k)) {
                    self.select_tool(t);
                }
            }
        }
    }

    fn build_shape(&self, start: P, p: P, shift: bool) -> Option<Shape> {
        let mut b = p;
        if shift {
            match self.tool {
                Tool::Rect | Tool::Ellipse | Tool::Highlight | Tool::Pixelate => {
                    let d = (b[0] - start[0]).abs().max((b[1] - start[1]).abs());
                    b = [
                        start[0] + d * (b[0] - start[0]).signum(),
                        start[1] + d * (b[1] - start[1]).signum(),
                    ];
                }
                Tool::Line | Tool::Arrow => {
                    let dx = b[0] - start[0];
                    let dy = b[1] - start[1];
                    let len = (dx * dx + dy * dy).sqrt();
                    let ang = dy.atan2(dx);
                    let snap =
                        (ang / std::f32::consts::FRAC_PI_4).round() * std::f32::consts::FRAC_PI_4;
                    b = [start[0] + len * snap.cos(), start[1] + len * snap.sin()];
                }
                _ => {}
            }
        }
        let (color, width, fill) = (self.color, self.width, self.fill);
        Some(match self.tool {
            Tool::Rect => Shape::Rect {
                a: start,
                b,
                color,
                width,
                fill,
            },
            Tool::Ellipse => Shape::Ellipse {
                a: start,
                b,
                color,
                width,
                fill,
            },
            Tool::Arrow => Shape::Arrow {
                a: start,
                b,
                color,
                width,
            },
            Tool::Line => Shape::Line {
                a: start,
                b,
                color,
                width,
            },
            Tool::Pen => Shape::Pen {
                pts: vec![start, b],
                color,
                width,
            },
            Tool::Highlight => Shape::Highlight {
                a: start,
                b,
                color: highlighter_color(color),
            },
            Tool::Pixelate => Shape::Pixelate {
                a: start,
                b,
                block: 4.0 + width * 1.2,
            },
            _ => return None,
        })
    }

    fn canvas_ui(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let rect = ui.max_rect();
        self.canvas = rect;
        let ppp = ctx.pixels_per_point();
        let resp = ui.allocate_rect(rect, Sense::click_and_drag());
        if self.need_fit {
            self.fit(ppp);
            self.need_fit = false;
        }

        // Zoom (Ctrl+wheel / pinch) and scroll.
        if resp.hovered() {
            let (zd, sd) = ui.input(|i| (i.zoom_delta(), i.smooth_scroll_delta));
            if zd != 1.0 {
                if let Some(p) = resp.hover_pos() {
                    self.set_zoom_at(p, self.zoom * zd, ppp);
                }
            }
            if sd != Vec2::ZERO {
                self.origin += sd;
            }
        }

        let typing = ctx.wants_keyboard_input();
        let space = !typing && ui.input(|i| i.key_down(Key::Space));
        let shift = ui.input(|i| i.modifiers.shift);
        let pan_mode = self.tool == Tool::Pan || space;
        let pointer = resp.hover_pos().or(resp.interact_pointer_pos());
        self.hover_px = pointer.map(|p| {
            let q = self.to_img(p, ppp);
            (q[0].floor() as i32, q[1].floor() as i32)
        });
        let (iw, ih) = self.composite.dimensions();
        let clamp = |p: P| [p[0].clamp(0.0, iw as f32), p[1].clamp(0.0, ih as f32)];

        if resp.dragged_by(PointerButton::Middle)
            || (pan_mode && resp.dragged_by(PointerButton::Primary))
        {
            self.origin += resp.drag_delta();
            ctx.set_cursor_icon(CursorIcon::Grabbing);
        } else if resp.drag_started_by(PointerButton::Primary) {
            self.commit_text();
            let start = ui
                .input(|i| i.pointer.press_origin())
                .map(|p| self.to_img(p, ppp))
                .unwrap_or([0.0, 0.0]);
            let now = pointer.map(|p| self.to_img(p, ppp)).unwrap_or(start);
            match self.tool {
                Tool::Crop => {
                    let s = clamp(start);
                    self.drag = Drag::Crop(s);
                    self.crop = Some((s, clamp(now)));
                }
                Tool::Pan | Tool::Text | Tool::Step | Tool::Picker => {}
                _ => {
                    if let Some(s) = self.build_shape(start, now, shift) {
                        self.drag = Drag::Shape(s);
                    }
                }
            }
        } else if resp.dragged_by(PointerButton::Primary) {
            if let Some(p) = pointer.map(|p| self.to_img(p, ppp)) {
                let min = 1.2 / self.scale(ppp).max(0.01);
                match &mut self.drag {
                    Drag::Crop(s) => {
                        let s = *s;
                        self.crop = Some((s, clamp(p)));
                    }
                    Drag::Shape(Shape::Pen { pts, .. }) => {
                        let l = *pts.last().unwrap();
                        if (p[0] - l[0]).abs() + (p[1] - l[1]).abs() > min {
                            pts.push(p);
                        }
                    }
                    Drag::Shape(sh) => {
                        let start = match sh {
                            Shape::Rect { a, .. }
                            | Shape::Ellipse { a, .. }
                            | Shape::Arrow { a, .. }
                            | Shape::Line { a, .. }
                            | Shape::Highlight { a, .. }
                            | Shape::Pixelate { a, .. } => *a,
                            _ => p,
                        };
                        if let Some(n) = self.build_shape(start, p, shift) {
                            self.drag = Drag::Shape(n);
                        }
                    }
                    Drag::None => {}
                }
            }
        }
        if resp.drag_stopped_by(PointerButton::Primary) {
            match std::mem::replace(&mut self.drag, Drag::None) {
                Drag::Shape(s) => {
                    if shape_is_meaningful(&s) {
                        self.add_shape(s);
                    }
                }
                Drag::Crop(_) => {
                    if let Some((a, b)) = self.crop {
                        if (a[0] - b[0]).abs() < 3.0 || (a[1] - b[1]).abs() < 3.0 {
                            self.crop = None;
                        }
                    }
                }
                Drag::None => {}
            }
        }
        if resp.clicked_by(PointerButton::Primary) && !pan_mode {
            if let Some(p) = pointer.map(|p| self.to_img(p, ppp)) {
                match self.tool {
                    Tool::Text => {
                        let had = self.text.is_some();
                        self.commit_text();
                        if !had {
                            let off = self.text_size * 0.6;
                            self.text = Some(TextDraft {
                                pos: [p[0], p[1] - off],
                                text: String::new(),
                                focus: true,
                            });
                        }
                    }
                    Tool::Step => {
                        let n = self.next_step();
                        let radius = 9.0 + self.width * 1.6;
                        self.add_shape(Shape::Step {
                            c: p,
                            n,
                            color: self.color,
                            radius,
                        });
                    }
                    Tool::Picker => {
                        let (x, y) = (p[0].floor() as i64, p[1].floor() as i64);
                        if x >= 0 && y >= 0 && (x as u32) < iw && (y as u32) < ih {
                            let c = self.composite.get_pixel(x as u32, y as u32).0;
                            self.color = [c[0], c[1], c[2], 255];
                            let hex = format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2]);
                            self.toast(format!("Picked {hex}"), false);
                            self.tool = self.prev_tool;
                        }
                    }
                    Tool::Crop => self.crop = None,
                    _ => {}
                }
            }
        }

        self.clamp_view(ppp);
        self.upload_visible(ctx, ppp);

        // ---- paint ----
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, BG);
        let size = self.img_size_pts(ppp);
        let img_rect = Rect::from_min_size(rect.min + self.origin, size);
        painter.rect_filled(
            img_rect.translate(Vec2::new(0.0, 6.0)).expand(6.0),
            10.0,
            Color32::from_black_alpha(70),
        );
        // checkerboard for transparency
        painter.rect_filled(img_rect, 0.0, Color32::from_gray(200));
        let s = self.scale(ppp);
        for t in &self.tiles {
            let r = Rect::from_min_size(
                rect.min + self.origin + Vec2::new(t.x as f32 * s, t.y as f32 * s),
                Vec2::new(t.w as f32 * s, t.h as f32 * s),
            );
            if let (true, Some(tex)) = (r.intersects(rect), &t.tex) {
                painter.image(
                    tex.id(),
                    r,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
        }
        painter.rect_stroke(
            img_rect,
            0.0,
            Stroke::new(1.0_f32, Color32::from_white_alpha(18)),
            StrokeKind::Outside,
        );

        if let Drag::Shape(sh) = &self.drag {
            self.paint_preview(&painter, sh, ppp);
        }
        if let Some((a, b)) = self.crop {
            let ra = self.to_screen(a, ppp);
            let rb = self.to_screen(b, ppp);
            let cr = Rect::from_two_pos(ra, rb);
            let dim = Color32::from_black_alpha(150);
            let full = img_rect.intersect(rect);
            for r in [
                Rect::from_min_max(full.min, Pos2::new(full.max.x, cr.min.y)),
                Rect::from_min_max(Pos2::new(full.min.x, cr.max.y), full.max),
                Rect::from_min_max(
                    Pos2::new(full.min.x, cr.min.y),
                    Pos2::new(cr.min.x, cr.max.y),
                ),
                Rect::from_min_max(
                    Pos2::new(cr.max.x, cr.min.y),
                    Pos2::new(full.max.x, cr.max.y),
                ),
            ] {
                if r.is_positive() {
                    painter.rect_filled(r, 0.0, dim);
                }
            }
            painter.rect_stroke(
                cr,
                0.0,
                Stroke::new(1.5_f32, Color32::WHITE),
                StrokeKind::Outside,
            );
            for i in 1..3 {
                let f = i as f32 / 3.0;
                let x = cr.min.x + cr.width() * f;
                let y = cr.min.y + cr.height() * f;
                painter.line_segment(
                    [Pos2::new(x, cr.min.y), Pos2::new(x, cr.max.y)],
                    Stroke::new(1.0_f32, Color32::from_white_alpha(60)),
                );
                painter.line_segment(
                    [Pos2::new(cr.min.x, y), Pos2::new(cr.max.x, y)],
                    Stroke::new(1.0_f32, Color32::from_white_alpha(60)),
                );
            }
            let w = (a[0] - b[0]).abs().round() as i32;
            let h = (a[1] - b[1]).abs().round() as i32;
            if matches!(self.drag, Drag::None) {
                // floating action bar
                let pos = Pos2::new(cr.max.x, cr.max.y + 10.0);
                egui::Area::new(Id::new("crop_bar"))
                    .order(egui::Order::Foreground)
                    .fixed_pos(pos - Vec2::new(250.0, 0.0))
                    .show(ctx, |ui| {
                        Frame::popup(ui.style()).show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new(format!("{w} × {h}")).color(MUTED));
                                if theme::primary_button(ui, "Crop  ⏎").clicked() {
                                    self.apply_crop();
                                }
                                if ui.button("Cancel").clicked() {
                                    self.crop = None;
                                }
                            });
                        });
                    });
            } else {
                painter.text(
                    cr.left_top() - Vec2::new(0.0, 6.0),
                    Align2::LEFT_BOTTOM,
                    format!("{w} × {h}"),
                    FontId::proportional(13.0),
                    Color32::WHITE,
                );
            }
        }

        if pan_mode {
            if resp.hovered() && !resp.dragged() {
                ctx.set_cursor_icon(CursorIcon::Grab);
            }
        } else if resp.hovered() {
            ctx.set_cursor_icon(match self.tool {
                Tool::Text => CursorIcon::Text,
                Tool::Picker => CursorIcon::Cell,
                _ => CursorIcon::Crosshair,
            });
        }

        self.text_ui(ctx, ppp);
    }

    fn text_ui(&mut self, ctx: &egui::Context, ppp: f32) {
        let Some(mut t) = self.text.take() else {
            return;
        };
        let s = self.scale(ppp);
        let pos = self.to_screen(t.pos, ppp);
        let font_px = (self.text_size * s).max(6.0);
        let (mw, _) =
            render::measure_text(&self.fonts.regular, &format!("{}W", t.text), self.text_size);
        let color = c32(self.color);
        let mut commit = false;
        let mut cancel = false;
        egui::Area::new(Id::new("text_draft"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .show(ctx, |ui| {
                let out = egui::TextEdit::multiline(&mut t.text)
                    .font(FontId::proportional(font_px))
                    .text_color(color)
                    .frame(false)
                    .margin(Margin::ZERO)
                    .desired_rows(1)
                    .desired_width((mw * s).max(40.0))
                    .clip_text(false)
                    .hint_text(egui::RichText::new("Type…").color(color.linear_multiply(0.5)))
                    .return_key(Some(KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter)))
                    .show(ui);
                let r = out.response.rect.expand(4.0);
                ui.painter()
                    .rect_stroke(r, 4.0, Stroke::new(1.0_f32, ACCENT), StrokeKind::Outside);
                if t.focus {
                    out.response.request_focus();
                    t.focus = false;
                } else if out.response.has_focus() {
                    let (enter, shift, esc) = ui.input(|i| {
                        (
                            i.key_pressed(Key::Enter),
                            i.modifiers.shift,
                            i.key_pressed(Key::Escape),
                        )
                    });
                    if enter && !shift {
                        commit = true;
                    }
                    if esc {
                        cancel = true;
                    }
                } else if out.response.lost_focus() {
                    commit = true;
                }
            });
        if cancel {
            return;
        }
        self.text = Some(t);
        if commit {
            self.commit_text();
        }
    }

    fn paint_preview(&self, p: &Painter, s: &Shape, ppp: f32) {
        let sc = self.scale(ppp);
        let sp = |q: P| self.to_screen(q, ppp);
        match s {
            Shape::Rect {
                a,
                b,
                color,
                width,
                fill,
            } => {
                let r = Rect::from_two_pos(sp(*a), sp(*b));
                if *fill {
                    p.rect_filled(r, 0.0, c32(*color));
                } else {
                    p.rect_stroke(
                        r,
                        0.0,
                        Stroke::new(width * sc, c32(*color)),
                        StrokeKind::Middle,
                    );
                }
            }
            Shape::Ellipse {
                a,
                b,
                color,
                width,
                fill,
            } => {
                let r = Rect::from_two_pos(sp(*a), sp(*b));
                let radius = r.size() / 2.0;
                if *fill {
                    p.add(EShape::ellipse_filled(r.center(), radius, c32(*color)));
                } else {
                    p.add(EShape::ellipse_stroke(
                        r.center(),
                        radius,
                        Stroke::new(width * sc, c32(*color)),
                    ));
                }
            }
            Shape::Line { a, b, color, width } => {
                p.line_segment([sp(*a), sp(*b)], Stroke::new(width * sc, c32(*color)));
            }
            Shape::Arrow { a, b, color, width } => {
                let (end, tri) = render::arrow_geometry(*a, *b, *width);
                p.line_segment([sp(*a), sp(end)], Stroke::new(width * sc, c32(*color)));
                p.add(EShape::convex_polygon(
                    tri.iter().map(|q| sp(*q)).collect(),
                    c32(*color),
                    Stroke::NONE,
                ));
            }
            Shape::Pen { pts, color, width } => {
                p.add(EShape::line(
                    pts.iter().map(|q| sp(*q)).collect(),
                    Stroke::new(width * sc, c32(*color)),
                ));
            }
            Shape::Highlight { a, b, color } => {
                let c = c32(*color);
                p.rect_filled(
                    Rect::from_two_pos(sp(*a), sp(*b)),
                    0.0,
                    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), 110),
                );
            }
            Shape::Pixelate { a, b, .. } => {
                let r = Rect::from_two_pos(sp(*a), sp(*b));
                p.rect_filled(r, 0.0, Color32::from_black_alpha(60));
                let st = Stroke::new(1.5_f32, Color32::WHITE);
                for seg in [
                    [r.left_top(), r.right_top()],
                    [r.right_top(), r.right_bottom()],
                    [r.right_bottom(), r.left_bottom()],
                    [r.left_bottom(), r.left_top()],
                ] {
                    p.extend(EShape::dashed_line(&seg, st, 6.0, 4.0));
                }
            }
            Shape::Text { .. } | Shape::Step { .. } => {}
        }
    }

    fn status_bar(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let ppp = ctx.pixels_per_point();
        ui.horizontal(|ui| {
            let (w, h) = self.composite.dimensions();
            ui.label(egui::RichText::new(format!("{w} × {h} px")).color(MUTED));
            ui.separator();
            ui.label(egui::RichText::new(format!("{:.0}%", self.zoom * 100.0)).color(MUTED));
            if ui.small_button("Fit").on_hover_text("Ctrl+0").clicked() {
                self.need_fit = true;
            }
            if ui.small_button("100%").on_hover_text("Ctrl+1").clicked() {
                let c = self.canvas.center();
                self.set_zoom_at(c, 1.0, ppp);
            }
            if let Some((x, y)) = self.hover_px {
                if x >= 0 && y >= 0 && (x as u32) < w && (y as u32) < h {
                    ui.separator();
                    ui.label(egui::RichText::new(format!("{x}, {y}")).color(MUTED));
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some((msg, at, err)) = &self.toast {
                    if at.elapsed() < Duration::from_millis(2600) {
                        let col = if *err { theme::DANGER } else { theme::GOOD };
                        ui.label(egui::RichText::new(msg).color(col));
                        ctx.request_repaint_after(Duration::from_millis(300));
                    }
                } else if let Some(p) = &self.save_path {
                    ui.label(
                        egui::RichText::new(p.display().to_string())
                            .color(MUTED)
                            .small(),
                    );
                }
                ui.label(
                    egui::RichText::new("Ctrl+wheel zoom · Space+drag pan · Shift constrains")
                        .color(MUTED.linear_multiply(0.7))
                        .small(),
                );
            });
        });
    }

    fn close_guard(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close {
            let annotated = self.unsaved && (!self.doc().shapes.is_empty() || self.hi > 0);
            if annotated {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.confirm_close = true;
            }
        }
        if self.confirm_close {
            let mut close = false;
            let mut keep = false;
            egui::Modal::new(Id::new("confirm_close")).show(ctx, |ui| {
                ui.set_width(340.0);
                ui.heading("Keep your edits?");
                ui.label(
                    egui::RichText::new(
                        "This capture has changes that haven't been saved or copied.",
                    )
                    .color(MUTED),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if theme::primary_button(ui, "Save").clicked() {
                        self.save(ctx, false);
                        close = true;
                    }
                    if ui.button("Copy").clicked() {
                        let img = self.export();
                        let _ = crate::export::copy_to_clipboard(&img);
                        close = true;
                    }
                    if ui.button("Discard").clicked() {
                        close = true;
                    }
                    if ui.button("Cancel").clicked() {
                        keep = true;
                    }
                });
            });
            if close {
                self.allow_close = true;
                self.confirm_close = false;
                // let the background save finish
                std::thread::sleep(Duration::from_millis(50));
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            if keep {
                self.confirm_close = false;
            }
        }
    }
}

fn highlighter_color(c: Rgba) -> Rgba {
    // Pastel version so multiply-blending reads like a marker.
    let l = |v: u8| (v as u32 * 55 / 100 + 255 * 45 / 100) as u8;
    [l(c[0]), l(c[1]), l(c[2]), 255]
}

fn shape_is_meaningful(s: &Shape) -> bool {
    let big = |a: &P, b: &P| (a[0] - b[0]).abs() > 2.0 || (a[1] - b[1]).abs() > 2.0;
    match s {
        Shape::Rect { a, b, .. }
        | Shape::Ellipse { a, b, .. }
        | Shape::Arrow { a, b, .. }
        | Shape::Line { a, b, .. }
        | Shape::Highlight { a, b, .. }
        | Shape::Pixelate { a, b, .. } => big(a, b),
        Shape::Pen { pts, .. } => pts.len() >= 2,
        _ => true,
    }
}

/// Small vector icons for the tool buttons.
fn paint_tool_icon(p: &Painter, r: Rect, tool: Tool, col: Color32) {
    let st = Stroke::new(1.8_f32, col);
    let c = r.center();
    let at = |x: f32, y: f32| Pos2::new(r.min.x + r.width() * x, r.min.y + r.height() * y);
    match tool {
        Tool::Pan => {
            p.line_segment([at(0.5, 0.05), at(0.5, 0.95)], st);
            p.line_segment([at(0.05, 0.5), at(0.95, 0.5)], st);
            for (tip, l, rr) in [
                (at(0.5, 0.0), at(0.35, 0.18), at(0.65, 0.18)),
                (at(0.5, 1.0), at(0.35, 0.82), at(0.65, 0.82)),
                (at(0.0, 0.5), at(0.18, 0.35), at(0.18, 0.65)),
                (at(1.0, 0.5), at(0.82, 0.35), at(0.82, 0.65)),
            ] {
                p.add(EShape::convex_polygon(vec![tip, l, rr], col, Stroke::NONE));
            }
        }
        Tool::Crop => {
            p.add(EShape::line(
                vec![at(0.25, 0.0), at(0.25, 0.75), at(1.0, 0.75)],
                st,
            ));
            p.add(EShape::line(
                vec![at(0.0, 0.25), at(0.75, 0.25), at(0.75, 1.0)],
                st,
            ));
        }
        Tool::Arrow => {
            p.line_segment([at(0.1, 0.9), at(0.78, 0.22)], st);
            p.add(EShape::convex_polygon(
                vec![at(0.95, 0.05), at(0.45, 0.2), at(0.8, 0.55)],
                col,
                Stroke::NONE,
            ));
        }
        Tool::Rect => {
            p.rect_stroke(r.shrink2(Vec2::new(0.0, 2.5)), 2.0, st, StrokeKind::Middle);
        }
        Tool::Ellipse => {
            p.circle_stroke(c, r.width() * 0.48, st);
        }
        Tool::Line => {
            p.line_segment([at(0.08, 0.92), at(0.92, 0.08)], st);
        }
        Tool::Pen => {
            let pts: Vec<Pos2> = (0..=16)
                .map(|i| {
                    let t = i as f32 / 16.0;
                    at(
                        0.05 + 0.9 * t,
                        0.55 + (t * 9.0).sin() * 0.25 * (1.0 - t * 0.4),
                    )
                })
                .collect();
            p.add(EShape::line(pts, st));
        }
        Tool::Highlight => {
            p.rect_filled(
                Rect::from_min_max(at(0.0, 0.3), at(1.0, 0.7)),
                2.0,
                Color32::from_rgba_unmultiplied(255, 214, 10, 150),
            );
            p.line_segment([at(0.1, 0.5), at(0.9, 0.5)], Stroke::new(1.6_f32, col));
        }
        Tool::Text => {
            p.text(
                c + Vec2::new(0.0, 0.5),
                Align2::CENTER_CENTER,
                "T",
                theme::bold(19.0),
                col,
            );
        }
        Tool::Pixelate => {
            let n = 3;
            let cell = r.width() / n as f32;
            for y in 0..n {
                for x in 0..n {
                    let a = if (x + y) % 2 == 0 { 255 } else { 90 };
                    let rr = Rect::from_min_size(
                        Pos2::new(r.min.x + x as f32 * cell, r.min.y + y as f32 * cell),
                        Vec2::splat(cell - 1.0),
                    );
                    p.rect_filled(
                        rr,
                        1.0,
                        Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), a),
                    );
                }
            }
        }
        Tool::Step => {
            p.circle_filled(c, r.width() * 0.5, col);
            let fg = if col == Color32::WHITE { ACCENT } else { PANEL };
            p.text(
                c + Vec2::new(0.0, 0.5),
                Align2::CENTER_CENTER,
                "1",
                theme::bold(13.0),
                fg,
            );
        }
        Tool::Picker => {
            p.line_segment([at(0.15, 0.85), at(0.62, 0.38)], Stroke::new(2.2_f32, col));
            p.circle_filled(at(0.75, 0.25), r.width() * 0.2, col);
            p.circle_filled(at(0.12, 0.88), 1.6, col);
        }
    }
}

impl eframe::App for Editor {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        while let Ok((m, e)) = self.rx.try_recv() {
            self.toast(m, e);
        }
        self.close_guard(ctx);
        self.shortcuts(ctx);
        egui::TopBottomPanel::top("toolbar")
            .frame(
                Frame::new()
                    .fill(PANEL)
                    .inner_margin(Margin::symmetric(10, 8)),
            )
            .show_separator_line(false)
            .show(ctx, |ui| self.toolbar(ui, ctx));
        egui::TopBottomPanel::bottom("status")
            .frame(
                Frame::new()
                    .fill(PANEL)
                    .inner_margin(Margin::symmetric(12, 4)),
            )
            .show_separator_line(false)
            .show(ctx, |ui| self.status_bar(ui, ctx));
        egui::CentralPanel::default()
            .frame(Frame::new().fill(BG))
            .show(ctx, |ui| self.canvas_ui(ui, ctx));
    }
}

pub fn run(path: Option<PathBuf>, saved: Option<PathBuf>) {
    let img = match &path {
        Some(p) => crate::rawimg::load_any(p),
        None => match crate::platform::open_dialog(&config::load().save_dir) {
            Some(p) => crate::rawimg::load_any(&p),
            None => {
                #[cfg(not(windows))]
                {
                    Ok(RgbaImage::from_fn(1200, 800, |x, y| {
                        image::Rgba([(x % 255) as u8, (y % 255) as u8, 160, 255])
                    }))
                }
                #[cfg(windows)]
                {
                    return;
                }
            }
        },
    };
    let img = match img {
        Ok(i) => i,
        Err(e) => {
            eprintln!("{e}");
            return;
        }
    };
    let saved =
        saved.or_else(|| path.filter(|p| p.extension().and_then(|e| e.to_str()) != Some("raw")));
    let (sw, sh, scale) = crate::platform::screen_metrics();
    let (iw, ih) = (img.width() as f32 / scale, img.height() as f32 / scale);
    let w = (iw + 60.0).clamp(820.0, sw * 0.92);
    let h = (ih + 150.0).clamp(520.0, sh * 0.92);
    let maximize = iw + 60.0 > sw * 0.92 || ih + 150.0 > sh * 0.92;
    let title = format!("Glimpse — {} × {}", img.width(), img.height());
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(title)
            .with_inner_size([w, h])
            .with_min_inner_size([760.0, 420.0])
            .with_maximized(maximize)
            .with_icon(Arc::new(crate::icon::egui_icon())),
        centered: true,
        ..Default::default()
    };
    let _ = eframe::run_native(
        "Glimpse Editor",
        opts,
        Box::new(move |cc| {
            theme::apply(&cc.egui_ctx);
            crate::platform::style_titlebar(cc, 0x1c1f26);
            Ok(Box::new(Editor::new(img, saved)))
        }),
    );
}
