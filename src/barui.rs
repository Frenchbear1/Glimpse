//! Drawing and layout of the floating capture bar (platform independent so it can be tested).

use crate::render::{draw_text, measure_text, Fonts};
use tiny_skia::{FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform};

pub struct View<'a> {
    pub scale: f32,
    pub hover: Option<usize>,
    pub pressed: Option<usize>,
    pub delay: u32,
    pub last_enabled: bool,
    /// The tool currently running (highlighted while selecting).
    pub active: Option<Item>,
    pub fonts: &'a Fonts,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Item {
    Grip,
    Sep,
    Select,
    Window,
    Element,
    Scroll,
    Screen,
    All,
    Last,
    Delay,
    Settings,
    Close,
}

pub const ITEMS: &[(Item, f32)] = &[
    (Item::Grip, 26.0),
    (Item::Select, 66.0),
    (Item::Window, 66.0),
    (Item::Element, 66.0),
    (Item::Scroll, 70.0),
    (Item::Screen, 66.0),
    (Item::All, 74.0),
    (Item::Last, 70.0),
    (Item::Sep, 13.0),
    (Item::Delay, 76.0),
    (Item::Sep, 13.0),
    (Item::Settings, 44.0),
    (Item::Close, 44.0),
];

const H: f32 = 64.0;
const PAD: f32 = 8.0;
const MARGIN: f32 = 18.0; // room for the shadow

pub fn bar_width() -> f32 {
    ITEMS.iter().map(|i| i.1).sum::<f32>() + PAD * 2.0
}

/// Item rectangles in window pixels: (index, item, x, y, w, h)
pub fn layout(s: f32) -> Vec<(usize, Item, f32, f32, f32, f32)> {
    let mut x = (MARGIN + PAD) * s;
    let y = (MARGIN + 7.0) * s;
    let h = (H - 14.0) * s;
    ITEMS
        .iter()
        .enumerate()
        .map(|(i, &(it, w))| {
            let r = (i, it, x, y, w * s, h);
            x += w * s;
            r
        })
        .collect()
}

pub fn window_size(s: f32) -> (i32, i32) {
    (
        ((bar_width() + MARGIN * 2.0) * s).ceil() as i32,
        ((H + MARGIN * 2.0) * s).ceil() as i32,
    )
}

pub fn hit(scale: f32, x: i32, y: i32) -> Option<usize> {
    let (x, y) = (x as f32, y as f32);
    layout(scale)
        .into_iter()
        .find(|&(_, it, ix, iy, iw, ih)| {
            !matches!(it, Item::Grip | Item::Sep)
                && x >= ix
                && x < ix + iw
                && y >= iy
                && y < iy + ih
        })
        .map(|r| r.0)
}

pub fn in_bar(scale: f32, x: i32, y: i32) -> bool {
    let s = scale;
    let (x, y) = (x as f32, y as f32);
    x >= MARGIN * s && y >= MARGIN * s && x < (MARGIN + bar_width()) * s && y < (MARGIN + H) * s
}

fn rrect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let r = r.min(w / 2.0).min(h / 2.0);
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.quad_to(x + w, y, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + h - r);
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
    pb.finish()
}

fn paint(r: u8, g: u8, b: u8, a: u8) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(r, g, b, a);
    p.anti_alias = true;
    p
}

struct Ico<'a> {
    pm: &'a mut Pixmap,
    cx: f32,
    cy: f32,
    u: f32, // half-size of the icon box
    col: (u8, u8, u8, u8),
    w: f32,
}

impl Ico<'_> {
    fn p(&self, x: f32, y: f32) -> (f32, f32) {
        (self.cx + x * self.u, self.cy + y * self.u)
    }
    fn poly(&mut self, pts: &[(f32, f32)], close: bool) {
        let mut pb = PathBuilder::new();
        let (x, y) = self.p(pts[0].0, pts[0].1);
        pb.move_to(x, y);
        for &(a, b) in &pts[1..] {
            let (x, y) = self.p(a, b);
            pb.line_to(x, y);
        }
        if close {
            pb.close();
        }
        if let Some(path) = pb.finish() {
            let st = Stroke {
                width: self.w,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Default::default()
            };
            let c = self.col;
            self.pm.stroke_path(
                &path,
                &paint(c.0, c.1, c.2, c.3),
                &st,
                Transform::identity(),
                None,
            );
        }
    }
    fn fill_poly(&mut self, pts: &[(f32, f32)]) {
        let mut pb = PathBuilder::new();
        let (x, y) = self.p(pts[0].0, pts[0].1);
        pb.move_to(x, y);
        for &(a, b) in &pts[1..] {
            let (x, y) = self.p(a, b);
            pb.line_to(x, y);
        }
        pb.close();
        if let Some(path) = pb.finish() {
            let c = self.col;
            self.pm.fill_path(
                &path,
                &paint(c.0, c.1, c.2, c.3),
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
    }
    fn rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, r: f32, fill: bool) {
        let (ax, ay) = self.p(x0, y0);
        let (bx, by) = self.p(x1, y1);
        if let Some(path) = rrect(ax, ay, bx - ax, by - ay, r * self.u) {
            let c = self.col;
            if fill {
                self.pm.fill_path(
                    &path,
                    &paint(c.0, c.1, c.2, c.3),
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            } else {
                let st = Stroke {
                    width: self.w,
                    line_join: LineJoin::Round,
                    ..Default::default()
                };
                self.pm.stroke_path(
                    &path,
                    &paint(c.0, c.1, c.2, c.3),
                    &st,
                    Transform::identity(),
                    None,
                );
            }
        }
    }
    fn arc(&mut self, r: f32, a0: f32, a1: f32) -> (f32, f32) {
        let n = 24;
        let pts: Vec<(f32, f32)> = (0..=n)
            .map(|i| {
                let a = a0 + (a1 - a0) * i as f32 / n as f32;
                (a.cos() * r, a.sin() * r)
            })
            .collect();
        self.poly(&pts, false);
        *pts.last().unwrap()
    }
    fn dot(&mut self, x: f32, y: f32, r: f32) {
        let (px, py) = self.p(x, y);
        if let Some(path) = PathBuilder::from_circle(px, py, r * self.u) {
            let c = self.col;
            self.pm.fill_path(
                &path,
                &paint(c.0, c.1, c.2, c.3),
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
    }
}

fn draw_icon(ico: &mut Ico, it: Item) {
    match it {
        Item::Select => {
            for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                ico.poly(
                    &[
                        (sx * 0.9, sy * 0.35),
                        (sx * 0.9, sy * 0.9),
                        (sx * 0.35, sy * 0.9),
                    ],
                    false,
                );
            }
            ico.rect(-0.3, -0.3, 0.3, 0.3, 0.12, true);
        }
        Item::Window => {
            ico.rect(-0.95, -0.8, 0.95, 0.8, 0.14, false);
            ico.poly(&[(-0.95, -0.38), (0.95, -0.38)], false);
            ico.dot(-0.68, -0.59, 0.09);
            ico.dot(-0.42, -0.59, 0.09);
        }
        Item::Element => {
            // a dashed box with a pointer clicking it
            for (a, b) in [
                ((-0.95, -0.8), (-0.45, -0.8)),
                ((-0.15, -0.8), (0.35, -0.8)),
                ((-0.95, -0.8), (-0.95, -0.3)),
                ((-0.95, 0.0), (-0.95, 0.4)),
                ((-0.95, 0.4), (-0.55, 0.4)),
                ((0.55, -0.8), (0.55, -0.45)),
            ] {
                ico.poly(&[a, b], false);
            }
            ico.fill_poly(&[
                (-0.2, -0.3),
                (0.95, 0.3),
                (0.38, 0.42),
                (0.6, 0.95),
                (0.36, 1.0),
                (0.15, 0.52),
                (-0.2, 0.85),
            ]);
        }
        Item::Scroll => {
            ico.rect(-0.62, -0.95, 0.62, 0.95, 0.18, false);
            ico.poly(&[(-0.3, -0.5), (0.3, -0.5)], false);
            ico.poly(&[(-0.3, -0.15), (0.3, -0.15)], false);
            ico.poly(&[(0.0, 0.1), (0.0, 0.62)], false);
            ico.poly(&[(-0.25, 0.4), (0.0, 0.65), (0.25, 0.4)], false);
        }
        Item::Screen => {
            ico.rect(-0.95, -0.8, 0.95, 0.5, 0.12, false);
            ico.poly(&[(0.0, 0.5), (0.0, 0.85)], false);
            ico.poly(&[(-0.45, 0.88), (0.45, 0.88)], false);
        }
        Item::All => {
            ico.rect(-0.95, -0.55, 0.25, 0.35, 0.1, false);
            ico.rect(-0.25, -0.9, 0.95, 0.0, 0.1, false);
            ico.poly(&[(-0.35, 0.35), (-0.35, 0.7)], false);
            ico.poly(&[(-0.7, 0.75), (0.0, 0.75)], false);
        }
        Item::Last => {
            let (ex, ey) = ico.arc(0.78, -0.6, 4.4);
            ico.fill_poly(&[
                (ex - 0.32, ey - 0.08),
                (ex + 0.12, ey - 0.38),
                (ex + 0.14, ey + 0.2),
            ]);
        }
        Item::Delay => {
            ico.arc(0.85, 0.0, std::f32::consts::TAU);
            ico.poly(&[(0.0, -0.5), (0.0, 0.0), (0.38, 0.22)], false);
        }
        Item::Settings => {
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::FRAC_PI_4;
                let (c, s) = (a.cos(), a.sin());
                ico.w *= 1.9;
                ico.poly(&[(c * 0.62, s * 0.62), (c * 0.88, s * 0.88)], false);
                ico.w /= 1.9;
            }
            ico.arc(0.6, 0.0, std::f32::consts::TAU);
            ico.arc(0.24, 0.0, std::f32::consts::TAU);
        }
        Item::Close => {
            ico.poly(&[(-0.55, -0.55), (0.55, 0.55)], false);
            ico.poly(&[(0.55, -0.55), (-0.55, 0.55)], false);
        }
        Item::Grip => {
            for y in [-0.6, 0.0, 0.6] {
                for x in [-0.28, 0.28] {
                    ico.dot(x, y, 0.13);
                }
            }
        }
        Item::Sep => {}
    }
}

fn label(it: Item, delay: u32) -> String {
    match it {
        Item::Select => "Region".into(),
        Item::Window => "Window".into(),
        Item::Element => "Element".into(),
        Item::Scroll => "Scrolling".into(),
        Item::Screen => "Screen".into(),
        Item::All => "All screens".into(),
        Item::Last => "Last area".into(),
        Item::Delay => {
            if delay == 0 {
                "No delay".into()
            } else {
                format!("{delay} s delay")
            }
        }
        _ => String::new(),
    }
}

/// Renders the bar into premultiplied BGRA.
pub fn render(st: &View) -> (Vec<u8>, i32, i32) {
    let s = st.scale;
    let (w, h) = window_size(s);
    let mut pm = Pixmap::new(w as u32, h as u32).expect("pixmap");
    let (bx, by, bw, bh) = (MARGIN * s, MARGIN * s, bar_width() * s, H * s);
    let radius = 16.0 * s;

    // soft shadow
    for i in 0..14 {
        let g = i as f32 * s;
        if let Some(p) = rrect(
            bx - g,
            by - g + 4.0 * s,
            bw + 2.0 * g,
            bh + 2.0 * g,
            radius + g,
        ) {
            let a = (14 - i) as u8;
            pm.fill_path(
                &p,
                &paint(0, 0, 0, a),
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
    }
    if let Some(p) = rrect(bx, by, bw, bh, radius) {
        pm.fill_path(
            &p,
            &paint(28, 31, 38, 255),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
        let st = Stroke {
            width: 1.0 * s,
            ..Default::default()
        };
        pm.stroke_path(
            &p,
            &paint(255, 255, 255, 22),
            &st,
            Transform::identity(),
            None,
        );
    }

    let items = layout(s);
    for &(i, it, x, y, iw, ih) in &items {
        let enabled = it != Item::Last || st.last_enabled;
        let hovered = st.hover == Some(i) && enabled;
        let pressed = st.pressed == Some(i) && hovered;
        if st.active == Some(it) && !hovered {
            if let Some(p) = rrect(x + 2.0 * s, y, iw - 4.0 * s, ih, 10.0 * s) {
                pm.fill_path(
                    &p,
                    &paint(38, 62, 110, 255),
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                );
                let st2 = Stroke {
                    width: 1.2 * s,
                    ..Default::default()
                };
                pm.stroke_path(
                    &p,
                    &paint(79, 140, 255, 255),
                    &st2,
                    Transform::identity(),
                    None,
                );
            }
        }
        if hovered {
            let (r, g, b) = if it == Item::Close {
                (200, 60, 60)
            } else if pressed {
                (60, 92, 160)
            } else {
                (46, 52, 64)
            };
            if let Some(p) = rrect(x + 2.0 * s, y, iw - 4.0 * s, ih, 10.0 * s) {
                pm.fill_path(
                    &p,
                    &paint(r, g, b, 255),
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
        }
        if it == Item::Sep {
            let cx = x + iw / 2.0;
            if let Some(p) = rrect(cx - 0.5 * s, y + 10.0 * s, 1.0 * s, ih - 20.0 * s, 0.5 * s) {
                pm.fill_path(
                    &p,
                    &paint(255, 255, 255, 30),
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
            continue;
        }
        let alpha = if enabled { 255 } else { 80 };
        let col = match it {
            Item::Grip => (120, 126, 138, 255),
            _ if st.active == Some(it) => (150, 190, 255, 255),
            _ => (232, 234, 237, alpha),
        };
        let icon_only = matches!(it, Item::Settings | Item::Close | Item::Grip);
        let cy = if icon_only {
            y + ih / 2.0
        } else {
            y + 15.0 * s
        };
        let u = if it == Item::Grip { 7.0 * s } else { 9.5 * s };
        let mut ico = Ico {
            pm: &mut pm,
            cx: x + iw / 2.0,
            cy,
            u,
            col,
            w: 1.7 * s,
        };
        draw_icon(&mut ico, it);
    }

    // text (bar body is opaque, so straight blending into the premultiplied buffer is exact)
    let mut img = image::RgbaImage::from_raw(w as u32, h as u32, pm.take()).expect("img");
    let size = 11.5 * s;
    for &(i, it, x, y, iw, ih) in &items {
        let t = label(it, st.delay);
        if t.is_empty() {
            continue;
        }
        let enabled = it != Item::Last || st.last_enabled;
        let hovered = st.hover == Some(i) && enabled;
        let (tw, th) = measure_text(&st.fonts.regular, &t, size);
        let col = if !enabled {
            [90, 94, 104, 255]
        } else if hovered || (it == Item::Delay && st.delay > 0) {
            [255, 255, 255, 255]
        } else {
            [178, 184, 194, 255]
        };
        draw_text(
            &mut img,
            &st.fonts.regular,
            &t,
            x + (iw - tw) / 2.0,
            y + ih - th - 5.0 * s,
            size,
            col,
        );
    }
    let mut buf = img.into_raw();
    for p in buf.chunks_exact_mut(4) {
        p.swap(0, 2);
    }
    (buf, w, h)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn renders_bar() {
        let fonts = Fonts::load();
        for (scale, hover) in [(1.0, Some(2)), (1.5, Some(10))] {
            let (mut buf, w, h) = render(&View {
                scale,
                hover,
                pressed: None,
                delay: 3,
                last_enabled: false,
                active: Some(Item::Element),
                fonts: &fonts,
            });
            assert_eq!(buf.len(), (w * h * 4) as usize);
            if let Ok(dir) = std::env::var("GLIMPSE_TEST_OUT_DIR") {
                // composite over a light desktop-ish background to eyeball it
                for p in buf.chunks_exact_mut(4) {
                    p.swap(0, 2);
                    let a = p[3] as u32;
                    for c in &mut p[..3] {
                        *c = (*c as u32 + 225 * (255 - a) / 255).min(255) as u8;
                    }
                    p[3] = 255;
                }
                image::RgbaImage::from_raw(w as u32, h as u32, buf)
                    .unwrap()
                    .save(format!("{dir}/bar_{scale}.png"))
                    .unwrap();
            }
        }
    }
}
