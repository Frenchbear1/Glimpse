//! Layout and drawing of the capture popup ("Copied to clipboard" card with a preview and
//! Edit / Delete / Folder buttons). Platform independent so it can be tested.

use crate::render::{draw_text, measure_text, Fonts};
use image::RgbaImage;
use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Btn {
    Edit,
    Delete,
    Folder,
    /// Full-width "Add to clipboard with previous" button.
    Stack,
}

impl Btn {
    fn label(self) -> &'static str {
        match self {
            Btn::Edit => "Edit",
            Btn::Delete => "Delete",
            Btn::Folder => "Show in folder",
            Btn::Stack => "",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Preview,
    Close,
    Btn(Btn),
}

pub struct View<'a> {
    pub scale: f32,
    /// Card width in logical px.
    pub width: f32,
    /// Already scaled to `preview_size(...)`.
    pub preview: Option<&'a RgbaImage>,
    pub title: &'a str,
    pub info: Option<&'a str>,
    pub buttons: &'a [Btn],
    /// Text of the full-width "add to clipboard" button (None = hidden).
    pub stack_label: Option<&'a str>,
    /// The stack button already did its job (shown as done, not clickable-looking).
    pub stack_done: bool,
    pub hover: Option<Hit>,
    pub pressed: Option<Hit>,
    /// Remaining time (1 → 0); None hides the bar.
    pub progress: Option<f32>,
    /// Green check (done) or red (deleted / error).
    pub ok: bool,
    pub fonts: &'a Fonts,
}

pub const MARGIN: f32 = 16.0;
const PAD: f32 = 12.0;

#[derive(Clone, Copy, Debug)]
pub struct R {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl R {
    fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }
}

pub struct Layout {
    pub w: i32,
    pub h: i32,
    pub card: R,
    pub preview: Option<R>,
    pub title_y: f32,
    pub info_y: f32,
    pub close: R,
    pub buttons: Vec<(Btn, R)>,
}

/// Pixel size the preview thumbnail should be made at for an image of `dims`.
pub fn preview_size(width: f32, scale: f32, dims: (u32, u32)) -> (u32, u32) {
    let pw = ((width - PAD * 2.0) * scale).round().max(1.0);
    let natural = dims.1 as f32 * pw / dims.0.max(1) as f32;
    let ph = natural.min(pw * 0.62).max(24.0 * scale);
    (pw as u32, ph.round() as u32)
}

pub fn layout(v: &View) -> Layout {
    let s = v.scale;
    let m = MARGIN * s;
    let w = v.width * s;
    let pad = PAD * s;
    let mut y = m + pad;
    let preview = v.preview.map(|p| {
        let r = R {
            x: m + pad,
            y,
            w: p.width() as f32,
            h: p.height() as f32,
        };
        y += r.h + 10.0 * s;
        r
    });
    let title_y = y;
    let close = R {
        x: m + w - pad - 24.0 * s,
        y: y - 3.0 * s,
        w: 24.0 * s,
        h: 24.0 * s,
    };
    // The status row (check, title, ×) is always there so the popup can be closed.
    y += 22.0 * s;
    let info_y = if v.title.is_empty() {
        title_y + 2.0 * s // title hidden: the file info takes its place
    } else {
        y
    };
    if v.info.is_some() && !v.title.is_empty() {
        y += 18.0 * s;
    }
    let mut buttons = Vec::new();
    if v.stack_label.is_some() {
        y += 8.0 * s;
        buttons.push((
            Btn::Stack,
            R {
                x: m + pad,
                y,
                w: w - pad * 2.0,
                h: 32.0 * s,
            },
        ));
        y += 32.0 * s;
    }
    if !v.buttons.is_empty() {
        y += 8.0 * s;
        let gap = 8.0 * s;
        let n = v.buttons.len() as f32;
        let bw = (w - pad * 2.0 - gap * (n - 1.0)) / n;
        for (i, b) in v.buttons.iter().enumerate() {
            buttons.push((
                *b,
                R {
                    x: m + pad + i as f32 * (bw + gap),
                    y,
                    w: bw,
                    h: 32.0 * s,
                },
            ));
        }
        y += 32.0 * s;
    }
    y += pad + 2.0 * s;
    let card = R {
        x: m,
        y: m,
        w,
        h: y - m,
    };
    Layout {
        w: (w + 2.0 * m).ceil() as i32,
        h: (y + m).ceil() as i32,
        card,
        preview,
        title_y,
        info_y,
        close,
        buttons,
    }
}

pub fn hit(l: &Layout, x: f32, y: f32) -> Option<Hit> {
    if l.close.contains(x, y) {
        return Some(Hit::Close);
    }
    for (b, r) in &l.buttons {
        if r.contains(x, y) {
            return Some(Hit::Btn(*b));
        }
    }
    if l.preview.is_some_and(|r| r.contains(x, y)) {
        return Some(Hit::Preview);
    }
    None
}

pub fn in_card(l: &Layout, x: f32, y: f32) -> bool {
    l.card.contains(x, y)
}

fn rrect(r: R, rad: f32) -> Option<tiny_skia::Path> {
    let (x, y, w, h) = (r.x, r.y, r.w, r.h);
    let rad = rad.min(w / 2.0).min(h / 2.0);
    let mut pb = PathBuilder::new();
    pb.move_to(x + rad, y);
    pb.line_to(x + w - rad, y);
    pb.quad_to(x + w, y, x + w, y + rad);
    pb.line_to(x + w, y + h - rad);
    pb.quad_to(x + w, y + h, x + w - rad, y + h);
    pb.line_to(x + rad, y + h);
    pb.quad_to(x, y + h, x, y + h - rad);
    pb.line_to(x, y + rad);
    pb.quad_to(x, y, x + rad, y);
    pb.close();
    pb.finish()
}

fn paint(c: [u8; 4]) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(c[0], c[1], c[2], c[3]);
    p.anti_alias = true;
    p
}

fn fill(pm: &mut Pixmap, r: R, rad: f32, c: [u8; 4]) {
    if let Some(p) = rrect(r, rad) {
        pm.fill_path(
            &p,
            &paint(c),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
}

/// Renders to premultiplied BGRA for `UpdateLayeredWindow`.
pub fn render(v: &View) -> (Vec<u8>, i32, i32) {
    let l = layout(v);
    let s = v.scale;
    let mut pm = Pixmap::new(l.w as u32, l.h as u32).expect("pixmap");
    let rad = 14.0 * s;
    for i in 0..12 {
        let g = i as f32 * s;
        let r = R {
            x: l.card.x - g,
            y: l.card.y - g + 4.0 * s,
            w: l.card.w + 2.0 * g,
            h: l.card.h + 2.0 * g,
        };
        fill(&mut pm, r, rad + g, [0, 0, 0, (16 - i) as u8]);
    }
    fill(&mut pm, l.card, rad, [27, 30, 37, 255]);
    if let Some(p) = rrect(l.card, rad) {
        let st = Stroke {
            width: 1.0 * s,
            ..Default::default()
        };
        pm.stroke_path(
            &p,
            &paint([255, 255, 255, 24]),
            &st,
            Transform::identity(),
            None,
        );
    }

    // status dot with a check (or a cross)
    let c = (l.card.x + PAD * s + 9.0 * s, l.title_y + 9.0 * s);
    if let Some(p) = PathBuilder::from_circle(c.0, c.1, 9.0 * s) {
        let col = if v.ok {
            [52, 199, 89, 255]
        } else {
            [235, 87, 87, 255]
        };
        pm.fill_path(
            &p,
            &paint(col),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
    let mut pb = PathBuilder::new();
    if v.ok {
        pb.move_to(c.0 - 4.0 * s, c.1);
        pb.line_to(c.0 - 1.0 * s, c.1 + 3.0 * s);
        pb.line_to(c.0 + 4.5 * s, c.1 - 3.5 * s);
    } else {
        pb.move_to(c.0 - 3.5 * s, c.1 - 3.5 * s);
        pb.line_to(c.0 + 3.5 * s, c.1 + 3.5 * s);
        pb.move_to(c.0 + 3.5 * s, c.1 - 3.5 * s);
        pb.line_to(c.0 - 3.5 * s, c.1 + 3.5 * s);
    }
    if let Some(p) = pb.finish() {
        let st = Stroke {
            width: 2.0 * s,
            line_cap: tiny_skia::LineCap::Round,
            line_join: tiny_skia::LineJoin::Round,
            ..Default::default()
        };
        pm.stroke_path(
            &p,
            &paint([255, 255, 255, 255]),
            &st,
            Transform::identity(),
            None,
        );
    }

    // close ×
    if v.hover == Some(Hit::Close) {
        fill(&mut pm, l.close, 6.0 * s, [52, 57, 68, 255]);
    }
    let cc = (l.close.x + l.close.w / 2.0, l.close.y + l.close.h / 2.0);
    let d = 4.5 * s;
    let mut pb = PathBuilder::new();
    pb.move_to(cc.0 - d, cc.1 - d);
    pb.line_to(cc.0 + d, cc.1 + d);
    pb.move_to(cc.0 + d, cc.1 - d);
    pb.line_to(cc.0 - d, cc.1 + d);
    if let Some(p) = pb.finish() {
        let st = Stroke {
            width: 1.6 * s,
            line_cap: tiny_skia::LineCap::Round,
            ..Default::default()
        };
        pm.stroke_path(
            &p,
            &paint([170, 176, 188, 255]),
            &st,
            Transform::identity(),
            None,
        );
    }

    // buttons
    for (b, r) in &l.buttons {
        let hov = v.hover == Some(Hit::Btn(*b));
        let pressed = v.pressed == Some(Hit::Btn(*b)) && hov;
        let col = match (b, hov, pressed) {
            (Btn::Stack, _, _) if v.stack_done => [34, 92, 58, 255],
            (Btn::Stack, true, false) => [79, 140, 255, 255],
            (Btn::Stack, false, _) => [45, 72, 125, 255],
            (_, true, true) => [70, 100, 170, 255],
            (Btn::Delete, true, _) => [190, 62, 62, 255],
            (Btn::Edit, true, _) => [79, 140, 255, 255],
            (_, true, _) => [58, 64, 78, 255],
            (Btn::Edit, false, _) => [45, 72, 125, 255],
            _ => [43, 48, 58, 255],
        };
        fill(&mut pm, *r, 8.0 * s, col);
    }

    // progress (time left)
    if let Some(p) = v.progress {
        let full = l.card.w - 2.0 * rad;
        let r = R {
            x: l.card.x + rad,
            y: l.card.y + l.card.h - 3.0 * s,
            w: full * p.clamp(0.0, 1.0),
            h: 2.0 * s,
        };
        if r.w > 0.5 {
            fill(&mut pm, r, 1.0 * s, [79, 140, 255, 200]);
        }
    }

    let mut img = RgbaImage::from_raw(l.w as u32, l.h as u32, pm.take()).expect("img");

    // preview with rounded corners
    if let (Some(p), Some(r)) = (v.preview, l.preview) {
        let rr = 8.0 * s;
        let (x0, y0) = (r.x.round() as i64, r.y.round() as i64);
        let (pw, ph) = (p.width() as f32, p.height() as f32);
        let dim = v.hover == Some(Hit::Preview);
        for (px, py, c) in p.enumerate_pixels() {
            let (fx, fy) = (px as f32 + 0.5, py as f32 + 0.5);
            // distance outside the rounded corner
            let cx = if fx < rr {
                rr - fx
            } else if fx > pw - rr {
                fx - (pw - rr)
            } else {
                0.0
            };
            let cy = if fy < rr {
                rr - fy
            } else if fy > ph - rr {
                fy - (ph - rr)
            } else {
                0.0
            };
            let cov = if cx > 0.0 && cy > 0.0 {
                (rr + 0.5 - (cx * cx + cy * cy).sqrt()).clamp(0.0, 1.0)
            } else {
                1.0
            };
            if cov <= 0.0 {
                continue;
            }
            let (dx, dy) = (x0 + px as i64, y0 + py as i64);
            if dx < 0 || dy < 0 || dx >= l.w as i64 || dy >= l.h as i64 {
                continue;
            }
            let d = img.get_pixel_mut(dx as u32, dy as u32);
            let a = cov * c[3] as f32 / 255.0;
            for k in 0..3 {
                let mut v = c[k] as f32;
                if dim {
                    v *= 0.55;
                }
                d[k] = (v * a + d[k] as f32 * (1.0 - a)).round() as u8;
            }
        }
        if dim {
            let t = "Click to edit";
            let size = 13.0 * s;
            let (tw, th) = measure_text(&v.fonts.regular, t, size);
            draw_text(
                &mut img,
                &v.fonts.regular,
                t,
                r.x + (r.w - tw) / 2.0,
                r.y + (r.h - th) / 2.0,
                size,
                [255, 255, 255, 255],
            );
        }
    }

    // text
    let tsize = 14.0 * s;
    let tx = l.card.x + PAD * s + 26.0 * s;
    draw_text(
        &mut img,
        &v.fonts.regular,
        v.title,
        tx,
        l.title_y,
        tsize,
        [240, 242, 245, 255],
    );
    if let Some(info) = v.info {
        let isize = 12.0 * s;
        let max_w = l.card.w - PAD * 2.0 * s - 26.0 * s;
        let mut chars: Vec<char> = info.chars().collect();
        let mut t = info.to_string();
        while measure_text(&v.fonts.regular, &t, isize).0 > max_w && chars.len() > 4 {
            chars.pop();
            t = chars.iter().collect::<String>() + "…";
        }
        draw_text(
            &mut img,
            &v.fonts.regular,
            &t,
            tx,
            l.info_y,
            isize,
            [150, 156, 168, 255],
        );
    }
    for (b, r) in &l.buttons {
        let size = 12.5 * s;
        let text = if *b == Btn::Stack {
            v.stack_label.unwrap_or("")
        } else {
            b.label()
        };
        let (tw, th) = measure_text(&v.fonts.regular, text, size);
        draw_text(
            &mut img,
            &v.fonts.regular,
            text,
            r.x + (r.w - tw) / 2.0,
            r.y + (r.h - th) / 2.0,
            size,
            [240, 242, 245, 255],
        );
    }

    let mut buf = img.into_raw();
    for p in buf.chunks_exact_mut(4) {
        p.swap(0, 2);
    }
    (buf, l.w, l.h)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn renders_popup() {
        let fonts = Fonts::load();
        let src = RgbaImage::from_fn(1600, 900, |x, y| {
            image::Rgba([(x / 7) as u8, (y / 4) as u8, 180, 255])
        });
        let (pw, ph) = preview_size(340.0, 1.25, src.dimensions());
        let thumb = image::imageops::thumbnail(&src, pw, ph);
        for (name, hover, preview) in [
            ("a", Some(Hit::Btn(Btn::Edit)), true),
            ("b", Some(Hit::Preview), true),
            ("c", None, false),
            ("d", None, true),
        ] {
            let minimal = name == "d";
            let v = View {
                scale: 1.25,
                width: 340.0,
                preview: preview.then_some(&thumb),
                title: if minimal { "" } else { "Copied to clipboard" },
                info: Some("1600 × 900  ·  Glimpse 2026-12-09 12-48-03.png"),
                stack_label: (!minimal).then_some("Add to clipboard with previous (3)"),
                stack_done: false,
                buttons: if minimal {
                    &[]
                } else {
                    &[Btn::Edit, Btn::Delete, Btn::Folder]
                },
                hover,
                pressed: None,
                progress: Some(0.6),
                ok: true,
                fonts: &fonts,
            };
            let (mut buf, w, h) = render(&v);
            if let Ok(dir) = std::env::var("GLIMPSE_TEST_OUT_DIR") {
                for p in buf.chunks_exact_mut(4) {
                    p.swap(0, 2);
                    let a = p[3] as u32;
                    for c in &mut p[..3] {
                        *c = (*c as u32 + 225 * (255 - a) / 255).min(255) as u8;
                    }
                    p[3] = 255;
                }
                RgbaImage::from_raw(w as u32, h as u32, buf)
                    .unwrap()
                    .save(format!("{dir}/popup_{name}.png"))
                    .unwrap();
            }
        }
    }
}
