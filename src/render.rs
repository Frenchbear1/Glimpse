//! Annotation model + rasterisation into the image (tiny-skia for shapes, ab_glyph for text).

use ab_glyph::{Font, FontVec, PxScale, ScaleFont};
use image::RgbaImage;
use tiny_skia::{FillRule, LineCap, LineJoin, Paint, PathBuilder, PixmapMut, Stroke, Transform};

pub type P = [f32; 2];
pub type Rgba = [u8; 4];

#[derive(Clone, Debug)]
pub enum Shape {
    Rect {
        a: P,
        b: P,
        color: Rgba,
        width: f32,
        fill: bool,
    },
    Ellipse {
        a: P,
        b: P,
        color: Rgba,
        width: f32,
        fill: bool,
    },
    Arrow {
        a: P,
        b: P,
        color: Rgba,
        width: f32,
    },
    Line {
        a: P,
        b: P,
        color: Rgba,
        width: f32,
    },
    Pen {
        pts: Vec<P>,
        color: Rgba,
        width: f32,
    },
    Highlight {
        a: P,
        b: P,
        color: Rgba,
    },
    Text {
        pos: P,
        text: String,
        color: Rgba,
        size: f32,
    },
    Pixelate {
        a: P,
        b: P,
        block: f32,
    },
    Step {
        c: P,
        n: u32,
        color: Rgba,
        radius: f32,
    },
}

pub struct Fonts {
    pub regular: FontVec,
    pub bold: FontVec,
}

impl Fonts {
    pub fn load() -> Fonts {
        let load = |paths: &[&str]| -> Option<FontVec> {
            paths
                .iter()
                .find_map(|p| std::fs::read(p).ok())
                .and_then(|b| FontVec::try_from_vec(b).ok())
        };
        let fallback = || {
            let defs = eframe::egui::FontDefinitions::default();
            let data = defs
                .font_data
                .get("Ubuntu-Light")
                .or_else(|| defs.font_data.values().next())
                .map(|d| d.font.to_vec())
                .unwrap_or_default();
            FontVec::try_from_vec(data).expect("built-in font")
        };
        let regular = load(&[
            r"C:\Windows\Fonts\segoeuisb.ttf",
            r"C:\Windows\Fonts\segoeui.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        ])
        .unwrap_or_else(fallback);
        let bold = load(&[
            r"C:\Windows\Fonts\segoeuib.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
        ])
        .unwrap_or_else(|| load(&[r"C:\Windows\Fonts\segoeui.ttf"]).unwrap_or_else(fallback));
        Fonts { regular, bold }
    }
}

fn norm(a: P, b: P) -> (f32, f32, f32, f32) {
    (
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[0].max(b[0]),
        a[1].max(b[1]),
    )
}

fn paint(color: Rgba) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(color[0], color[1], color[2], color[3]);
    p.anti_alias = true;
    p
}

fn stroke(width: f32) -> Stroke {
    Stroke {
        width: width.max(0.5),
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Default::default()
    }
}

/// Arrow geometry shared by the preview and the rasteriser: (shaft end, head triangle).
pub fn arrow_geometry(a: P, b: P, width: f32) -> (P, [P; 3]) {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let len = (dx * dx + dy * dy).sqrt().max(0.001);
    let (ux, uy) = (dx / len, dy / len);
    let head = (width * 3.2 + 9.0).min(len * 0.6);
    let half = head * 0.55;
    let base = [b[0] - ux * head, b[1] - uy * head];
    let left = [base[0] - uy * half, base[1] + ux * half];
    let right = [base[0] + uy * half, base[1] - ux * half];
    let shaft_end = [b[0] - ux * head * 0.6, b[1] - uy * head * 0.6];
    (shaft_end, [b, left, right])
}

/// Bounding box (image px) touched by a shape, for partial texture refreshes.
pub fn bounds(s: &Shape, fonts: &Fonts) -> (f32, f32, f32, f32) {
    let pad_box = |a: P, b: P, pad: f32| {
        let (x0, y0, x1, y1) = norm(a, b);
        (x0 - pad, y0 - pad, x1 + pad, y1 + pad)
    };
    match s {
        Shape::Rect { a, b, width, .. }
        | Shape::Ellipse { a, b, width, .. }
        | Shape::Line { a, b, width, .. } => pad_box(*a, *b, width + 2.0),
        Shape::Arrow { a, b, width, .. } => pad_box(*a, *b, width * 4.0 + 12.0),
        Shape::Highlight { a, b, .. } | Shape::Pixelate { a, b, .. } => pad_box(*a, *b, 2.0),
        Shape::Pen { pts, width, .. } => {
            let mut bb = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
            for p in pts {
                bb = (
                    bb.0.min(p[0]),
                    bb.1.min(p[1]),
                    bb.2.max(p[0]),
                    bb.3.max(p[1]),
                );
            }
            (
                bb.0 - width - 2.0,
                bb.1 - width - 2.0,
                bb.2 + width + 2.0,
                bb.3 + width + 2.0,
            )
        }
        Shape::Text {
            pos, text, size, ..
        } => {
            let (w, h) = measure_text(&fonts.regular, text, *size);
            (
                pos[0] - 4.0,
                pos[1] - 4.0,
                pos[0] + w + 8.0,
                pos[1] + h + 8.0,
            )
        }
        Shape::Step { c, radius, .. } => (
            c[0] - radius - 3.0,
            c[1] - radius - 3.0,
            c[0] + radius + 3.0,
            c[1] + radius + 3.0,
        ),
    }
}

pub fn draw(img: &mut RgbaImage, s: &Shape, fonts: &Fonts) {
    if let Shape::Pixelate { a, b, block } = s {
        pixelate(img, *a, *b, *block);
        return;
    }
    if let Shape::Text {
        pos,
        text,
        color,
        size,
    } = s
    {
        draw_text(img, &fonts.regular, text, pos[0], pos[1], *size, *color);
        return;
    }
    let (w, h) = img.dimensions();
    let Some(mut pm) = PixmapMut::from_bytes(img.as_mut(), w, h) else {
        return;
    };
    let t = Transform::identity();
    match s {
        Shape::Rect {
            a,
            b,
            color,
            width,
            fill,
        } => {
            let (x0, y0, x1, y1) = norm(*a, *b);
            if let Some(r) = tiny_skia::Rect::from_ltrb(x0, y0, x1.max(x0 + 1.0), y1.max(y0 + 1.0))
            {
                let path = PathBuilder::from_rect(r);
                if *fill {
                    pm.fill_path(&path, &paint(*color), FillRule::Winding, t, None);
                } else {
                    let st = Stroke {
                        line_join: LineJoin::Miter,
                        ..stroke(*width)
                    };
                    pm.stroke_path(&path, &paint(*color), &st, t, None);
                }
            }
        }
        Shape::Ellipse {
            a,
            b,
            color,
            width,
            fill,
        } => {
            let (x0, y0, x1, y1) = norm(*a, *b);
            if let Some(r) = tiny_skia::Rect::from_ltrb(x0, y0, x1.max(x0 + 1.0), y1.max(y0 + 1.0))
            {
                if let Some(path) = PathBuilder::from_oval(r) {
                    if *fill {
                        pm.fill_path(&path, &paint(*color), FillRule::Winding, t, None);
                    } else {
                        pm.stroke_path(&path, &paint(*color), &stroke(*width), t, None);
                    }
                }
            }
        }
        Shape::Line { a, b, color, width } => {
            let mut pb = PathBuilder::new();
            pb.move_to(a[0], a[1]);
            pb.line_to(b[0], b[1]);
            if let Some(path) = pb.finish() {
                pm.stroke_path(&path, &paint(*color), &stroke(*width), t, None);
            }
        }
        Shape::Arrow { a, b, color, width } => {
            let (end, tri) = arrow_geometry(*a, *b, *width);
            let mut pb = PathBuilder::new();
            pb.move_to(a[0], a[1]);
            pb.line_to(end[0], end[1]);
            if let Some(path) = pb.finish() {
                pm.stroke_path(&path, &paint(*color), &stroke(*width), t, None);
            }
            let mut pb = PathBuilder::new();
            pb.move_to(tri[0][0], tri[0][1]);
            pb.line_to(tri[1][0], tri[1][1]);
            pb.line_to(tri[2][0], tri[2][1]);
            pb.close();
            if let Some(path) = pb.finish() {
                pm.fill_path(&path, &paint(*color), FillRule::Winding, t, None);
                let st = Stroke {
                    width: 1.5,
                    line_join: LineJoin::Round,
                    ..Default::default()
                };
                pm.stroke_path(&path, &paint(*color), &st, t, None);
            }
        }
        Shape::Pen { pts, color, width } => {
            if pts.is_empty() {
                return;
            }
            let mut pb = PathBuilder::new();
            pb.move_to(pts[0][0], pts[0][1]);
            if pts.len() == 1 {
                pb.line_to(pts[0][0] + 0.01, pts[0][1]);
            }
            for i in 1..pts.len() {
                // smooth through midpoints
                let p = pts[i - 1];
                let q = pts[i];
                let m = [(p[0] + q[0]) / 2.0, (p[1] + q[1]) / 2.0];
                pb.quad_to(p[0], p[1], m[0], m[1]);
            }
            let l = pts[pts.len() - 1];
            pb.line_to(l[0], l[1]);
            if let Some(path) = pb.finish() {
                pm.stroke_path(&path, &paint(*color), &stroke(*width), t, None);
            }
        }
        Shape::Highlight { a, b, color } => {
            let (x0, y0, x1, y1) = norm(*a, *b);
            if let Some(r) = tiny_skia::Rect::from_ltrb(x0, y0, x1.max(x0 + 1.0), y1.max(y0 + 1.0))
            {
                let mut p = paint([color[0], color[1], color[2], 255]);
                p.blend_mode = tiny_skia::BlendMode::Multiply;
                pm.fill_rect(r, &p, t, None);
            }
        }
        Shape::Step {
            c,
            n,
            color,
            radius,
        } => {
            if let Some(path) = PathBuilder::from_circle(c[0], c[1], *radius) {
                pm.fill_path(&path, &paint(*color), FillRule::Winding, t, None);
                let st = Stroke {
                    width: (radius * 0.12).max(1.5),
                    ..Default::default()
                };
                pm.stroke_path(&path, &paint([255, 255, 255, 255]), &st, t, None);
            }
            let label = n.to_string();
            let size = radius * if label.len() > 1 { 1.05 } else { 1.25 };
            let (tw, th) = measure_text(&fonts.bold, &label, size);
            let fg = if luminance(*color) > 0.6 {
                [20, 20, 24, 255]
            } else {
                [255, 255, 255, 255]
            };
            draw_text(
                img,
                &fonts.bold,
                &label,
                c[0] - tw / 2.0,
                c[1] - th / 2.0 - size * 0.04,
                size,
                fg,
            );
        }
        Shape::Pixelate { .. } | Shape::Text { .. } => {}
    }
}

pub fn luminance(c: Rgba) -> f32 {
    (0.299 * c[0] as f32 + 0.587 * c[1] as f32 + 0.114 * c[2] as f32) / 255.0
}

fn pixelate(img: &mut RgbaImage, a: P, b: P, block: f32) {
    let (w, h) = img.dimensions();
    let (x0, y0, x1, y1) = norm(a, b);
    let x0 = x0.max(0.0) as u32;
    let y0 = y0.max(0.0) as u32;
    let x1 = (x1.max(0.0) as u32).min(w);
    let y1 = (y1.max(0.0) as u32).min(h);
    let bs = block.max(2.0) as u32;
    let mut by = y0;
    while by < y1 {
        let ey = (by + bs).min(y1);
        let mut bx = x0;
        while bx < x1 {
            let ex = (bx + bs).min(x1);
            let mut sum = [0u64; 3];
            let mut n = 0u64;
            for y in by..ey {
                for x in bx..ex {
                    let p = img.get_pixel(x, y).0;
                    sum[0] += p[0] as u64;
                    sum[1] += p[1] as u64;
                    sum[2] += p[2] as u64;
                    n += 1;
                }
            }
            if let (Some(r), Some(g), Some(b)) = (
                sum[0].checked_div(n),
                sum[1].checked_div(n),
                sum[2].checked_div(n),
            ) {
                let c = image::Rgba([r as u8, g as u8, b as u8, 255]);
                for y in by..ey {
                    for x in bx..ex {
                        img.put_pixel(x, y, c);
                    }
                }
            }
            bx = ex;
        }
        by = ey;
    }
}

pub fn measure_text(font: &FontVec, text: &str, size: f32) -> (f32, f32) {
    let sf = font.as_scaled(PxScale::from(size));
    let line_h = sf.height() + sf.line_gap();
    let mut w = 0f32;
    let mut lines = 0;
    for line in text.split('\n') {
        lines += 1;
        let mut x = 0f32;
        let mut prev = None;
        for ch in line.chars() {
            let g = sf.glyph_id(ch);
            if let Some(p) = prev {
                x += sf.kern(p, g);
            }
            x += sf.h_advance(g);
            prev = Some(g);
        }
        w = w.max(x);
    }
    (w, sf.height() + line_h * (lines.max(1) - 1) as f32)
}

/// Draws text with its top-left at (x, y).
pub fn draw_text(
    img: &mut RgbaImage,
    font: &FontVec,
    text: &str,
    x: f32,
    y: f32,
    size: f32,
    color: Rgba,
) {
    let (w, h) = img.dimensions();
    let sf = font.as_scaled(PxScale::from(size));
    let line_h = sf.height() + sf.line_gap();
    let mut base = y + sf.ascent();
    for line in text.split('\n') {
        let mut cx = x;
        let mut prev = None;
        for ch in line.chars() {
            let gid = sf.glyph_id(ch);
            if let Some(p) = prev {
                cx += sf.kern(p, gid);
            }
            let glyph = gid.with_scale_and_position(PxScale::from(size), ab_glyph::point(cx, base));
            cx += sf.h_advance(gid);
            prev = Some(gid);
            if let Some(og) = font.outline_glyph(glyph) {
                let bb = og.px_bounds();
                og.draw(|gx, gy, cov| {
                    let px = bb.min.x as i32 + gx as i32;
                    let py = bb.min.y as i32 + gy as i32;
                    if px < 0 || py < 0 || px >= w as i32 || py >= h as i32 {
                        return;
                    }
                    let a = cov.clamp(0.0, 1.0) * color[3] as f32 / 255.0;
                    let d = img.get_pixel_mut(px as u32, py as u32);
                    for (dc, &sc) in d.0.iter_mut().zip(color.iter()).take(3) {
                        *dc = (sc as f32 * a + *dc as f32 * (1.0 - a)).round() as u8;
                    }
                });
            }
        }
        base += line_h;
    }
}

/// Bounding box of everything that isn't the uniform border colour (for "Trim").
pub fn content_bounds(img: &RgbaImage) -> Option<(u32, u32, u32, u32)> {
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    let bg = img.get_pixel(0, 0).0;
    let differs = |p: &image::Rgba<u8>| {
        (p[0] as i32 - bg[0] as i32).abs()
            + (p[1] as i32 - bg[1] as i32).abs()
            + (p[2] as i32 - bg[2] as i32).abs()
            > 24
    };
    let mut x0 = w;
    let mut y0 = h;
    let mut x1 = 0;
    let mut y1 = 0;
    for (x, y, p) in img.enumerate_pixels() {
        if differs(p) {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x + 1);
            y1 = y1.max(y + 1);
        }
    }
    (x1 > x0 && y1 > y0).then_some((x0, y0, x1, y1))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn draws_everything() {
        let fonts = Fonts::load();
        let mut img = RgbaImage::from_fn(640, 360, |x, y| {
            image::Rgba(
                [235, 238, 242, 255]
                    .map(|v: u8| v.saturating_sub(((x / 40 + y / 40) % 2) as u8 * 12)),
            )
        });
        let red = [255, 59, 48, 255];
        let shapes = vec![
            Shape::Rect {
                a: [20.0, 20.0],
                b: [180.0, 110.0],
                color: red,
                width: 4.0,
                fill: false,
            },
            Shape::Ellipse {
                a: [200.0, 20.0],
                b: [330.0, 110.0],
                color: [10, 132, 255, 255],
                width: 4.0,
                fill: false,
            },
            Shape::Arrow {
                a: [360.0, 110.0],
                b: [520.0, 30.0],
                color: red,
                width: 5.0,
            },
            Shape::Line {
                a: [540.0, 30.0],
                b: [620.0, 110.0],
                color: [52, 199, 89, 255],
                width: 3.0,
            },
            Shape::Pen {
                pts: (0..40)
                    .map(|i| [20.0 + i as f32 * 5.0, 180.0 + (i as f32 * 0.4).sin() * 20.0])
                    .collect(),
                color: [191, 90, 242, 255],
                width: 4.0,
            },
            Shape::Highlight {
                a: [240.0, 160.0],
                b: [420.0, 200.0],
                color: [255, 230, 120, 255],
            },
            Shape::Text {
                pos: [240.0, 165.0],
                text: "Hello Glimpse".into(),
                color: [20, 20, 24, 255],
                size: 28.0,
            },
            Shape::Pixelate {
                a: [440.0, 150.0],
                b: [620.0, 230.0],
                block: 12.0,
            },
            Shape::Step {
                c: [60.0, 290.0],
                n: 1,
                color: red,
                radius: 18.0,
            },
            Shape::Step {
                c: [120.0, 290.0],
                n: 12,
                color: [255, 214, 10, 255],
                radius: 18.0,
            },
            Shape::Text {
                pos: [170.0, 270.0],
                text: "Multi-line\ntext works".into(),
                color: red,
                size: 22.0,
            },
        ];
        for s in &shapes {
            draw(&mut img, s, &fonts);
        }
        if let Ok(p) = std::env::var("GLIMPSE_TEST_OUT") {
            img.save(p).unwrap();
        }
        assert!(img.pixels().any(|p| p.0 == [255, 59, 48, 255]));
    }
}
