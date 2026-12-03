//! Scrolling-capture stitcher.
//!
//! Frames are grabbed from the same screen rectangle while the content underneath scrolls.
//! The stitcher:
//!  1. finds the *scrolling area* automatically (the part of the frame that changes when the
//!     page scrolls), so fixed headers, toolbars, sidebars and footers are never repeated;
//!  2. works out exactly how far each new frame moved (row-hash voting, with a fuzzy fallback
//!     for pages that don't scroll pixel-perfectly);
//!  3. appends only the newly revealed rows.

use image::RgbaImage;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub x0: u32,
    pub x1: u32,
    pub y0: u32,
    pub y1: u32,
}

impl Area {
    pub fn w(&self) -> u32 {
        self.x1 - self.x0
    }
    pub fn h(&self) -> u32 {
        self.y1 - self.y0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Push {
    /// New frame accepted; this many new rows were appended.
    Appended(u32),
    /// Frame is identical to the previous one (end of page, or nothing scrolled).
    Same,
    /// Couldn't line the frame up with the previous one.
    Lost,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shift {
    Same,
    By(u32),
    Unknown,
}

const PIXEL_DIFF: i32 = 30;
const MIN_OVERLAP: u32 = 12;

#[inline]
fn row(img: &RgbaImage, y: u32, x0: u32, x1: u32) -> &[u8] {
    let w = img.width() as usize;
    let s = (y as usize * w + x0 as usize) * 4;
    let e = (y as usize * w + x1 as usize) * 4;
    &img.as_raw()[s..e]
}

#[inline]
fn pdiff(a: &[u8], b: &[u8]) -> i32 {
    (a[0] as i32 - b[0] as i32).abs()
        + (a[1] as i32 - b[1] as i32).abs()
        + (a[2] as i32 - b[2] as i32).abs()
}

/// Bounding box of pixels that differ noticeably between two same-sized frames.
pub fn diff_bbox(a: &RgbaImage, b: &RgbaImage) -> Option<Area> {
    let (w, h) = a.dimensions();
    let mut bb: Option<Area> = None;
    for y in 0..h {
        let ra = row(a, y, 0, w);
        let rb = row(b, y, 0, w);
        if ra == rb {
            continue;
        }
        let mut first = None;
        let mut last = 0;
        for x in 0..w as usize {
            if pdiff(&ra[x * 4..x * 4 + 4], &rb[x * 4..x * 4 + 4]) > PIXEL_DIFF {
                if first.is_none() {
                    first = Some(x as u32);
                }
                last = x as u32;
            }
        }
        if let Some(f) = first {
            bb = Some(match bb {
                None => Area {
                    x0: f,
                    x1: last + 1,
                    y0: y,
                    y1: y + 1,
                },
                Some(o) => Area {
                    x0: o.x0.min(f),
                    x1: o.x1.max(last + 1),
                    y0: o.y0,
                    y1: y + 1,
                },
            });
        }
    }
    bb
}

fn flat_row(img: &RgbaImage, y: u32, x0: u32, x1: u32) -> Option<[u8; 4]> {
    let r = row(img, y, x0, x1);
    let first = [r[0], r[1], r[2], r[3]];
    if r.chunks_exact(4).all(|p| p == first) {
        Some(first)
    } else {
        None
    }
}

fn flat_col(img: &RgbaImage, x: u32, y0: u32, y1: u32) -> Option<[u8; 4]> {
    let first = img.get_pixel(x, y0).0;
    if (y0..y1).all(|y| img.get_pixel(x, y).0 == first) {
        Some(first)
    } else {
        None
    }
}

/// Most common colour inside the area (sampled) – the page background.
fn background(img: &RgbaImage, a: &Area) -> [u8; 4] {
    let mut counts: HashMap<[u8; 4], u32> = HashMap::new();
    let sx = (a.w() / 64).max(1);
    let sy = (a.h() / 64).max(1);
    for y in (a.y0..a.y1).step_by(sy as usize) {
        for x in (a.x0..a.x1).step_by(sx as usize) {
            *counts.entry(img.get_pixel(x, y).0).or_default() += 1;
        }
    }
    counts
        .into_iter()
        .max_by_key(|e| e.1)
        .map(|e| e.0)
        .unwrap_or([255; 4])
}

/// Grows the detected area over plain page-background bands (margins / whitespace) that
/// couldn't be told apart from static UI on the first scroll, so page edges aren't cropped.
fn grow_over_plain(prev: &RgbaImage, cur: &RgbaImage, mut a: Area) -> Area {
    let (w, h) = cur.dimensions();
    let c = Some(background(cur, &a));
    while a.y1 < h && flat_row(cur, a.y1, a.x0, a.x1) == c && flat_row(prev, a.y1, a.x0, a.x1) == c
    {
        a.y1 += 1;
    }
    while a.y0 > 0
        && flat_row(cur, a.y0 - 1, a.x0, a.x1) == c
        && flat_row(prev, a.y0 - 1, a.x0, a.x1) == c
    {
        a.y0 -= 1;
    }
    while a.x1 < w && flat_col(cur, a.x1, a.y0, a.y1) == c && flat_col(prev, a.x1, a.y0, a.y1) == c
    {
        a.x1 += 1;
    }
    while a.x0 > 0
        && flat_col(cur, a.x0 - 1, a.y0, a.y1) == c
        && flat_col(prev, a.x0 - 1, a.y0, a.y1) == c
    {
        a.x0 -= 1;
    }
    a
}

#[derive(Clone, Copy, Debug)]
struct RowSig {
    hash: u64,
    flat: bool,
}

const FEAT_BUCKETS: usize = 16;

struct Sigs {
    rows: Vec<RowSig>,
    /// Coarse luminance profile per row (for the fuzzy matcher).
    feats: Vec<[u32; FEAT_BUCKETS]>,
    bucket_px: u32,
}

fn signatures(img: &RgbaImage, a: &Area, x1: u32) -> Sigs {
    let x1 = x1.max(a.x0 + 1);
    let n = (x1 - a.x0) as usize;
    let bucket_px = (n / FEAT_BUCKETS).max(1);
    let mut rows = Vec::with_capacity(a.h() as usize);
    let mut feats = Vec::with_capacity(a.h() as usize);
    for y in a.y0..a.y1 {
        let r = row(img, y, a.x0, x1);
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let mut flat = true;
        let mut f = [0u32; FEAT_BUCKETS];
        let first = &r[0..4];
        for (i, p) in r.chunks_exact(4).enumerate() {
            let v = u32::from_le_bytes([p[0], p[1], p[2], 0]);
            h = (h ^ v as u64).wrapping_mul(0x0100_0000_01b3);
            h ^= h >> 29;
            if flat && p != first {
                flat = false;
            }
            let lum = (p[0] as u32 * 3 + p[1] as u32 * 6 + p[2] as u32) / 10;
            let b = (i / bucket_px).min(FEAT_BUCKETS - 1);
            f[b] += lum;
        }
        rows.push(RowSig { hash: h, flat });
        feats.push(f);
    }
    Sigs {
        rows,
        feats,
        bucket_px: bucket_px as u32,
    }
}

/// How far did `cur` scroll relative to `prev`? (`cur[j] == prev[j + dy]`)
fn find_shift(prev: &Sigs, cur: &Sigs) -> Shift {
    let n = prev.rows.len();
    if n == 0 || cur.rows.len() != n {
        return Shift::Unknown;
    }
    if prev
        .rows
        .iter()
        .zip(&cur.rows)
        .all(|(a, b)| a.hash == b.hash)
    {
        return Shift::Same;
    }

    // 1. Exact row-hash voting.
    let mut map: HashMap<u64, Vec<usize>> = HashMap::new();
    for (i, r) in prev.rows.iter().enumerate() {
        if !r.flat {
            map.entry(r.hash).or_default().push(i);
        }
    }
    let mut votes = vec![0u32; n];
    for (j, r) in cur.rows.iter().enumerate() {
        if r.flat {
            continue;
        }
        if let Some(list) = map.get(&r.hash) {
            if list.len() > 12 {
                continue; // too common (e.g. repeated separators) to be informative
            }
            for &i in list {
                if i > j {
                    votes[i - j] += 1;
                }
            }
        }
    }
    let mut cands: Vec<(usize, u32)> = votes
        .iter()
        .enumerate()
        .filter(|&(dy, &v)| v > 0 && (n - dy) as u32 >= MIN_OVERLAP)
        .map(|(dy, &v)| (dy, v))
        .collect();
    cands.sort_by_key(|c| std::cmp::Reverse(c.1));
    let mut best: Option<(usize, f32)> = None;
    for &(dy, _) in cands.iter().take(4) {
        let (mut m, mut t) = (0u32, 0u32);
        for j in 0..n - dy {
            let a = &prev.rows[j + dy];
            let b = &cur.rows[j];
            if a.flat && b.flat {
                continue;
            }
            t += 1;
            if a.hash == b.hash {
                m += 1;
            }
        }
        if t == 0 {
            continue;
        }
        let score = m as f32 / t as f32;
        if m >= 3.min(t) && score >= 0.55 && best.is_none_or(|(_, s)| score > s) {
            best = Some((dy, score));
        }
    }
    if let Some((dy, _)) = best {
        return Shift::By(dy as u32);
    }

    // 2. Fuzzy fallback: compare coarse luminance profiles.
    fuzzy_shift(prev, cur)
}

fn fuzzy_shift(prev: &Sigs, cur: &Sigs) -> Shift {
    let n = prev.feats.len();
    if (n as u32) < MIN_OVERLAP * 2 {
        return Shift::Unknown;
    }
    let norm = prev.bucket_px as f32;
    let err_at = |dy: usize| -> f32 {
        let mut s: u64 = 0;
        let cnt = n - dy;
        for j in 0..cnt {
            let a = &prev.feats[j + dy];
            let b = &cur.feats[j];
            for k in 0..FEAT_BUCKETS {
                s += (a[k] as i64 - b[k] as i64).unsigned_abs();
            }
        }
        s as f32 / (cnt * FEAT_BUCKETS) as f32 / norm
    };
    let e0 = err_at(0);
    if e0 < 1.0 {
        return Shift::Same;
    }
    let mut errs = Vec::with_capacity(n);
    for dy in 1..=(n - MIN_OVERLAP as usize) {
        errs.push((dy, err_at(dy)));
    }
    let Some(&(bdy, be)) = errs.iter().min_by(|a, b| a.1.total_cmp(&b.1)) else {
        return Shift::Unknown;
    };
    // Must be clearly good, clearly better than "not moved", and unambiguous.
    let second = errs
        .iter()
        .filter(|(dy, _)| (*dy as i64 - bdy as i64).abs() > 3)
        .map(|x| x.1)
        .fold(f32::MAX, f32::min);
    if be < 4.0 && be * 2.0 < e0 && be * 1.4 < second {
        Shift::By(bdy as u32)
    } else {
        Shift::Unknown
    }
}

pub struct Stitcher {
    trim: bool,
    first: RgbaImage,
    prev: RgbaImage,
    prev_sigs: Option<Sigs>,
    area: Option<Area>,
    sig_x1: u32,
    strips: Vec<RgbaImage>,
    added: u32,
    pub frames: u32,
}

impl Stitcher {
    pub fn new(first: RgbaImage, trim: bool) -> Self {
        Self {
            trim,
            prev: first.clone(),
            first,
            prev_sigs: None,
            area: None,
            sig_x1: 0,
            strips: Vec::new(),
            added: 0,
            frames: 1,
        }
    }

    pub fn area(&self) -> Option<Area> {
        self.area
    }

    /// Height the finished image would have right now.
    pub fn height(&self) -> u32 {
        self.first.height() + self.added
    }

    pub fn push(&mut self, cur: RgbaImage) -> Push {
        if cur.dimensions() != self.first.dimensions() {
            return Push::Lost;
        }
        if self.area.is_none() {
            let Some(bb) = diff_bbox(&self.prev, &cur) else {
                return Push::Same;
            };
            let (w, h) = cur.dimensions();
            let a = if bb.w() < 24 || bb.h() < 24 {
                Area {
                    x0: 0,
                    x1: w,
                    y0: 0,
                    y1: h,
                }
            } else {
                grow_over_plain(&self.prev, &cur, bb)
            };
            // Ignore the right edge when matching rows: scrollbar thumbs move with every scroll.
            let cut = if a.w() > 200 { 24 } else { 0 };
            self.sig_x1 = a.x1 - cut;
            self.area = Some(a);
            self.prev_sigs = Some(signatures(&self.prev, &a, self.sig_x1));
        }
        let a = self.area.unwrap();
        let cs = signatures(&cur, &a, self.sig_x1);
        match find_shift(self.prev_sigs.as_ref().unwrap(), &cs) {
            Shift::Same => Push::Same,
            Shift::Unknown => Push::Lost,
            Shift::By(dy) => {
                let dy = dy.min(a.h());
                let strip =
                    image::imageops::crop_imm(&cur, 0, a.y1 - dy, cur.width(), dy).to_image();
                self.strips.push(strip);
                self.added += dy;
                self.frames += 1;
                self.prev = cur;
                self.prev_sigs = Some(cs);
                Push::Appended(dy)
            }
        }
    }

    pub fn finish(self) -> RgbaImage {
        let Some(a) = self.area else {
            return self.first;
        };
        let full_w = self.first.width();
        let (x0, x1) = if self.trim { (a.x0, a.x1) } else { (0, full_w) };
        let out_w = x1 - x0;
        let header = if self.trim { 0 } else { a.y0 };
        let footer = if self.trim {
            0
        } else {
            self.first.height() - a.y1
        };
        let out_h = header + a.h() + self.added + footer;
        let mut out = RgbaImage::new(out_w, out_h);
        let mut y = 0u32;
        let mut put = |src: &RgbaImage, sy0: u32, sy1: u32, y: &mut u32| {
            for sy in sy0..sy1 {
                let r = row(src, sy, x0, x1);
                let s = (*y as usize * out_w as usize) * 4;
                out.as_mut()[s..s + r.len()].copy_from_slice(r);
                *y += 1;
            }
        };
        put(&self.first, a.y0 - header, a.y1, &mut y);
        for s in &self.strips {
            put(s, 0, s.height(), &mut y);
        }
        put(&self.prev, a.y1, a.y1 + footer, &mut y);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic pseudo-random "page" with text-like blocks.
    fn make_page(w: u32, h: u32) -> RgbaImage {
        let mut img = RgbaImage::from_pixel(w, h, image::Rgba([250, 250, 250, 255]));
        let mut seed: u32 = 12345;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        let mut y = 10;
        while y < h - 20 {
            let lh = 8 + rnd() % 10;
            let mut x = 20 + rnd() % 40;
            while x < w - 60 {
                let ww = 4 + rnd() % 30;
                let c = (rnd() % 120) as u8;
                for yy in y..(y + lh).min(h) {
                    for xx in x..(x + ww).min(w) {
                        img.put_pixel(xx, yy, image::Rgba([c, c / 2, 200 - c, 255]));
                    }
                }
                x += ww + 3 + rnd() % 12;
            }
            y += lh + 4 + rnd() % 14;
        }
        img
    }

    /// Simulates a browser window: fixed toolbar on top, fixed sidebar on the left,
    /// a scrollbar on the right, and the page scrolled by `off`.
    fn frame(page: &RgbaImage, off: u32, fw: u32, fh: u32) -> RgbaImage {
        let mut f = RgbaImage::from_pixel(fw, fh, image::Rgba([40, 40, 48, 255]));
        let header = 60;
        let side = 80;
        let sb = 14;
        // toolbar with some "text"
        for x in (10..fw - 10).step_by(37) {
            for y in 20..40 {
                for xx in x..(x + 20).min(fw) {
                    f.put_pixel(xx, y, image::Rgba([200, 200, 210, 255]));
                }
            }
        }
        // sidebar
        for y in header..fh {
            for x in 0..side {
                let c = if (y / 23) % 2 == 0 { 70 } else { 90 };
                f.put_pixel(x, y, image::Rgba([c, c, c + 20, 255]));
            }
        }
        let vw = fw - side - sb;
        let vh = fh - header;
        for y in 0..vh {
            for x in 0..vw {
                f.put_pixel(side + x, header + y, *page.get_pixel(x, off + y));
            }
        }
        // scrollbar thumb
        let total = page.height();
        let ty = header + (off as u64 * vh as u64 / total as u64) as u32;
        let th = (vh as u64 * vh as u64 / total as u64) as u32;
        for y in header..fh {
            for x in fw - sb..fw {
                let inside = y >= ty && y < ty + th;
                let c = if inside { 160 } else { 230 };
                f.put_pixel(x, y, image::Rgba([c, c, c, 255]));
            }
        }
        f
    }

    #[test]
    fn stitches_scrolling_page_with_fixed_chrome() {
        let fw = 700;
        let fh = 500;
        let vw = fw - 80 - 14;
        let page = make_page(vw, 2600);
        let vh = fh - 60;
        let mut st = Stitcher::new(frame(&page, 0, fw, fh), true);
        let mut off = 0;
        let steps = [137u32, 260, 301, 199, 333, 280, 250, 290, 300, 310];
        for s in steps {
            off = (off + s).min(page.height() - vh);
            let r = st.push(frame(&page, off, fw, fh));
            assert!(
                matches!(r, Push::Appended(_)),
                "push failed at off={off}: {r:?}"
            );
            if off == page.height() - vh {
                break;
            }
        }
        // End of page -> Same
        assert_eq!(st.push(frame(&page, off, fw, fh)), Push::Same);
        let a = st.area().unwrap();
        let out = st.finish();
        // The detected area should be the page viewport (possibly including the scrollbar).
        assert_eq!(a.y0, 60);
        assert_eq!(a.x0, 80);
        assert_eq!(out.height(), page.height());
        for y in (0..page.height()).step_by(7) {
            for x in (0..vw).step_by(5) {
                assert_eq!(
                    out.get_pixel(x, y),
                    page.get_pixel(x, y),
                    "mismatch at {x},{y}"
                );
            }
        }
    }

    #[test]
    fn untrimmed_keeps_header() {
        let fw = 500;
        let fh = 400;
        let vw = fw - 80 - 14;
        let page = make_page(vw, 1200);
        let vh = fh - 60;
        let mut st = Stitcher::new(frame(&page, 0, fw, fh), false);
        let mut off = 0;
        loop {
            off = (off + 200).min(page.height() - vh);
            assert!(matches!(
                st.push(frame(&page, off, fw, fh)),
                Push::Appended(_)
            ));
            if off == page.height() - vh {
                break;
            }
        }
        let out = st.finish();
        assert_eq!(out.width(), fw);
        assert_eq!(out.height(), 60 + page.height());
    }

    #[test]
    fn nothing_scrolls() {
        let page = make_page(406, 300);
        let f = frame(&page, 0, 500, 360);
        let mut st = Stitcher::new(f.clone(), true);
        assert_eq!(st.push(f), Push::Same);
        assert_eq!(st.finish().height(), 360);
    }

    #[test]
    fn fuzzy_handles_noisy_frames() {
        let fw = 600;
        let fh = 420;
        let vw = fw - 80 - 14;
        let page = make_page(vw, 1500);
        let vh = fh - 60;
        let noisy = |off: u32, k: u32| {
            let mut f = frame(&page, off, fw, fh);
            for (i, p) in f.pixels_mut().enumerate() {
                let n = ((i as u32).wrapping_mul(2654435761).wrapping_add(k * 97) >> 29) as u8; // 0..7
                p.0[0] = p.0[0].saturating_add(n / 2);
            }
            f
        };
        let mut st = Stitcher::new(noisy(0, 0), true);
        let mut off = 0;
        let mut k = 1;
        loop {
            off = (off + 170).min(page.height() - vh);
            let r = st.push(noisy(off, k));
            k += 1;
            assert!(
                matches!(r, Push::Appended(_)),
                "push failed at off={off}: {r:?}"
            );
            if off == page.height() - vh {
                break;
            }
        }
        let out = st.finish();
        let d = out.height() as i64 - page.height() as i64;
        assert!(d.abs() <= 2, "height off by {d}");
    }
}
