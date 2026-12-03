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

/// The part of the frame that really changed between two frames.
///
/// Rather than a raw bounding box (which a blinking cursor, a playing-song animation or a
/// progress bar would blow up to the whole window), this keeps only rows and columns where a
/// meaningful number of pixels changed, and takes the biggest connected block of them.
pub fn diff_area(a: &RgbaImage, b: &RgbaImage) -> Option<Area> {
    let (w, h) = a.dimensions();
    let mut rows = vec![0u32; h as usize];
    let mut cols = vec![0u32; w as usize];
    for y in 0..h {
        let ra = row(a, y, 0, w);
        let rb = row(b, y, 0, w);
        if ra == rb {
            continue;
        }
        for x in 0..w as usize {
            if pdiff(&ra[x * 4..x * 4 + 4], &rb[x * 4..x * 4 + 4]) > PIXEL_DIFF {
                rows[y as usize] += 1;
                cols[x] += 1;
            }
        }
    }
    // Blank lines / margins inside the page don't change either, so allow generous gaps.
    let (y0, y1) = best_run(&rows, (w / 60).max(3), (h as usize / 6).max(24))?;
    let (x0, x1) = best_run(&cols, (h / 50).max(3), (w as usize / 10).max(24))?;
    Some(Area { x0, x1, y0, y1 })
}

/// Largest block (by total count) of entries >= `min`, allowing gaps up to `gap` long.
fn best_run(v: &[u32], min: u32, gap: usize) -> Option<(u32, u32)> {
    let mut best: Option<(usize, usize, u64)> = None;
    let mut cur: Option<(usize, usize, u64)> = None;
    for (i, &c) in v.iter().enumerate() {
        if c < min {
            continue;
        }
        cur = match cur {
            Some((s, e, t)) if i - e <= gap + 1 => Some((s, i, t + c as u64)),
            _ => {
                if let Some(c0) = cur {
                    if best.is_none_or(|b| c0.2 > b.2) {
                        best = Some(c0);
                    }
                }
                Some((i, i, c as u64))
            }
        };
    }
    if let Some(c0) = cur {
        if best.is_none_or(|b| c0.2 > b.2) {
            best = Some(c0);
        }
    }
    best.map(|(s, e, _)| (s as u32, e as u32 + 1))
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

const EDGE_BUCKETS: usize = 32;

struct Sigs {
    rows: Vec<RowSig>,
    /// Horizontal edge energy per column bucket. Edges (text, icons, borders) move with the
    /// content, while smooth backgrounds, gradients and noise don't produce any, so this
    /// still lines up pages drawn over a fixed gradient or with slight rendering noise.
    edges: Vec<[u16; EDGE_BUCKETS]>,
}

fn signatures(img: &RgbaImage, a: &Area, x1: u32) -> Sigs {
    let x1 = x1.max(a.x0 + 2);
    let n = (x1 - a.x0) as usize;
    let mut rows = Vec::with_capacity(a.h() as usize);
    let mut edges = Vec::with_capacity(a.h() as usize);
    for y in a.y0..a.y1 {
        let r = row(img, y, a.x0, x1);
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let mut flat = true;
        let first = &r[0..4];
        let mut e = [0u16; EDGE_BUCKETS];
        let mut prev_l = 0i32;
        for (i, p) in r.chunks_exact(4).enumerate() {
            let v = u32::from_le_bytes([p[0], p[1], p[2], 0]);
            h = (h ^ v as u64).wrapping_mul(0x0100_0000_01b3);
            h ^= h >> 29;
            if flat && p != first {
                flat = false;
            }
            let l = (p[0] as i32 * 3 + p[1] as i32 * 6 + p[2] as i32) / 10;
            if i > 0 {
                let d = (l - prev_l).abs();
                if d >= 8 {
                    let b = i * EDGE_BUCKETS / n;
                    e[b] = e[b].saturating_add(d.min(96) as u16);
                }
            }
            prev_l = l;
        }
        rows.push(RowSig { hash: h, flat });
        edges.push(e);
    }
    Sigs { rows, edges }
}

/// Relative difference of two rows' edge profiles (0 = same, ~1 = unrelated); None if both empty.
#[inline]
fn row_err(a: &[u16; EDGE_BUCKETS], b: &[u16; EDGE_BUCKETS]) -> Option<f32> {
    let mut sa = 0u32;
    let mut sb = 0u32;
    let mut d = 0u32;
    for k in 0..EDGE_BUCKETS {
        sa += a[k] as u32;
        sb += b[k] as u32;
        d += (a[k] as i32 - b[k] as i32).unsigned_abs();
    }
    if sa + sb < 60 {
        None
    } else {
        Some(d as f32 / (sa + sb + 60) as f32)
    }
}

/// Mean error of the best-matching 85% of rows when `cur` is `prev` moved up by `dy`.
/// Ignoring the worst rows makes it tolerate sticky bars, hover highlights and animations.
fn trimmed_err(prev: &Sigs, cur: &Sigs, dy: usize, buf: &mut Vec<f32>) -> Option<f32> {
    trimmed_err_k(prev, cur, dy, buf, 85)
}

fn trimmed_err_k(
    prev: &Sigs,
    cur: &Sigs,
    dy: usize,
    buf: &mut Vec<f32>,
    keep_pct: usize,
) -> Option<f32> {
    let n = prev.edges.len();
    if dy >= n {
        return None;
    }
    buf.clear();
    for j in 0..n - dy {
        if let Some(e) = row_err(&prev.edges[j + dy], &cur.edges[j]) {
            buf.push(e);
        }
    }
    if buf.len() < 12 {
        return None;
    }
    let k = (buf.len() * keep_pct / 100).max(1);
    buf.select_nth_unstable_by(k - 1, |a, b| a.total_cmp(b));
    Some(buf[..k].iter().sum::<f32>() / k as f32)
}

/// How far did `cur` scroll relative to `prev`? (`cur[j] == prev[j + dy]`)
fn find_shift(prev: &Sigs, cur: &Sigs, hint: Option<u32>) -> Shift {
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

    // 1. Exact row-hash voting (pixel-perfect scrolling, the common case).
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
                continue;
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

    // 2. Robust edge matching.
    edge_shift(prev, cur, hint)
}

fn edge_shift(prev: &Sigs, cur: &Sigs, hint: Option<u32>) -> Shift {
    match edge_shift_coarse(prev, cur, hint) {
        Shift::By(dy) => {
            // Trimming hides 1-row misalignments; settle the exact offset with every row.
            let n = prev.edges.len();
            let mut buf = Vec::new();
            let lo = dy.saturating_sub(3).max(1) as usize;
            let hi = (dy as usize + 3).min(n - MIN_OVERLAP as usize);
            let best = (lo..=hi)
                .filter_map(|d| trimmed_err_k(prev, cur, d, &mut buf, 98).map(|e| (d, e)))
                .min_by(|a, b| a.1.total_cmp(&b.1));
            Shift::By(best.map(|b| b.0 as u32).unwrap_or(dy))
        }
        other => other,
    }
}

fn edge_shift_coarse(prev: &Sigs, cur: &Sigs, hint: Option<u32>) -> Shift {
    let n = prev.edges.len();
    if (n as u32) < MIN_OVERLAP * 2 {
        return Shift::Unknown;
    }
    let mut buf = Vec::with_capacity(n);
    let e0 = trimmed_err(prev, cur, 0, &mut buf).unwrap_or(1.0);
    if e0 < 0.03 {
        return Shift::Same;
    }
    let max_dy = n - MIN_OVERLAP as usize;
    let mut errs: Vec<(usize, f32)> = Vec::with_capacity(max_dy);
    for dy in 1..=max_dy {
        if let Some(e) = trimmed_err(prev, cur, dy, &mut buf) {
            errs.push((dy, e));
        }
    }
    let Some(&(bdy, be)) = errs.iter().min_by(|a, b| a.1.total_cmp(&b.1)) else {
        return Shift::Unknown;
    };
    if std::env::var("GLIMPSE_STITCH_DEBUG").is_ok() {
        let second = errs
            .iter()
            .filter(|(dy, _)| (*dy as i64 - bdy as i64).abs() > 3)
            .map(|x| x.1)
            .fold(f32::MAX, f32::min);
        eprintln!(
            "edge_shift: e0={e0:.3} best dy={bdy} err={be:.3} second={second:.3} hint={hint:?}"
        );
    }
    if be > 0.22 || be > e0 * 0.7 {
        return Shift::Unknown;
    }
    let second = errs
        .iter()
        .filter(|(dy, _)| (*dy as i64 - bdy as i64).abs() > 3)
        .map(|x| x.1)
        .fold(f32::MAX, f32::min);
    if second > be * 1.25 + 0.02 {
        return Shift::By(bdy as u32);
    }
    // Ambiguous (e.g. a list of near-identical rows): pick the good candidate closest to the
    // expected distance, if we have one.
    if let Some(h) = hint {
        let ok = be * 1.25 + 0.02;
        if let Some(&(dy, _)) = errs
            .iter()
            .filter(|(_, e)| *e <= ok)
            .min_by_key(|(dy, _)| (*dy as i64 - h as i64).abs())
        {
            let rel = (dy as f32 - h as f32).abs() / h.max(1) as f32;
            if rel < 0.45 {
                return Shift::By(dy as u32);
            }
        }
    }
    Shift::Unknown
}

/// After the first successful match, drop rows at the top / bottom of the area that don't
/// move with the content (sticky headers that fade in, sticky footers, player bars…).
fn sticky_trim(prev: &Sigs, cur: &Sigs, dy: usize) -> (u32, u32) {
    let n = prev.rows.len();
    if dy >= n {
        return (0, 0);
    }
    let good = |i_prev: usize, j_cur: usize| -> bool {
        prev.rows[i_prev].hash == cur.rows[j_cur].hash
            || row_err(&prev.edges[i_prev], &cur.edges[j_cur]).is_none_or(|e| e < 0.2)
    };
    let run = 6;
    let limit = n / 3;
    let mut top = 0;
    'top: for j in 0..(n - dy).saturating_sub(run).min(limit) {
        for k in 0..run {
            if !good(j + k + dy, j + k) {
                continue 'top;
            }
        }
        top = j;
        break;
    }
    let mut bottom = 0;
    'bot: for t in 0..(n - dy).saturating_sub(run).min(limit) {
        let i = n - 1 - t; // prev row, matching cur row i - dy
        for k in 0..run {
            if !good(i - k, i - k - dy) {
                continue 'bot;
            }
        }
        bottom = t;
        break;
    }
    (top as u32, bottom as u32)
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

    #[allow(dead_code)]
    pub fn push(&mut self, cur: RgbaImage) -> Push {
        self.push_with_hint(cur, None)
    }

    /// `hint`: roughly how far we expect the page to have moved (helps with repetitive lists).
    pub fn push_with_hint(&mut self, cur: RgbaImage, hint: Option<u32>) -> Push {
        if cur.dimensions() != self.first.dimensions() {
            return Push::Lost;
        }
        let first_push = self.area.is_none();
        if first_push {
            let Some(bb) = diff_area(&self.prev, &cur) else {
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
        let mut a = self.area.unwrap();
        let mut cs = signatures(&cur, &a, self.sig_x1);
        let shift = find_shift(self.prev_sigs.as_ref().unwrap(), &cs, hint);
        if first_push && shift == Shift::Unknown {
            // Couldn't make sense of the first scroll; try again from scratch next time.
            self.area = None;
            self.prev_sigs = None;
            return Push::Lost;
        }
        match shift {
            Shift::Same => Push::Same,
            Shift::Unknown => Push::Lost,
            Shift::By(dy) => {
                if first_push {
                    let (t, b) = sticky_trim(self.prev_sigs.as_ref().unwrap(), &cs, dy as usize);
                    if std::env::var("GLIMPSE_STITCH_DEBUG").is_ok() {
                        eprintln!("first push: area={a:?} dy={dy} sticky trim top={t} bottom={b}");
                    }
                    if t + b > 0 && a.h() > t + b + dy + MIN_OVERLAP {
                        a.y0 += t;
                        a.y1 -= b;
                        self.area = Some(a);
                        cs = signatures(&cur, &a, self.sig_x1);
                    }
                }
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

    /// Spotify-like playlist: content scrolls over a *fixed* gradient, a top bar fades in as
    /// you scroll, the row under the mouse is highlighted, a sidebar icon animates and the
    /// player's progress bar moves. Rows all have the same layout.
    #[test]
    fn handles_spotify_like_playlist() {
        let (fw, fh) = (900u32, 640u32);
        let (side, header, player) = (220u32, 0u32, 80u32);
        let vw = fw - side - 12;
        let vh = fh - header - player;
        let rows = 60u32;
        let row_h = 56u32;
        let banner = 280u32;
        let page_h = banner + rows * row_h + 40;
        // page content as (alpha mask, colour) – None = transparent (shows the gradient)
        let mut seed: u32 = 99;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        let mut page: Vec<Option<[u8; 3]>> = vec![None; (vw * page_h) as usize];
        let mut fill =
            |page: &mut Vec<Option<[u8; 3]>>, x0: u32, y0: u32, w: u32, h: u32, c: [u8; 3]| {
                for y in y0..(y0 + h).min(page_h) {
                    for x in x0..(x0 + w).min(vw) {
                        page[(y * vw + x) as usize] = Some(c);
                    }
                }
            };
        fill(&mut page, 30, 40, 200, 200, [180, 60, 90]); // playlist cover
        fill(&mut page, 260, 150, 300, 40, [240, 240, 240]); // title
        for r in 0..rows {
            let y = banner + r * row_h;
            let c = (rnd() % 200) as u8;
            fill(&mut page, 20, y + 8, 40, 40, [c, 200 - c, 120]);
            let tw = 80 + rnd() % 220;
            fill(&mut page, 75, y + 12, tw, 12, [235, 235, 235]);
            let aw = 50 + rnd() % 150;
            fill(&mut page, 75, y + 32, aw, 9, [160, 160, 160]);
            let lw = 60 + rnd() % 120;
            fill(&mut page, 380, y + 20, lw, 10, [160, 160, 160]);
            fill(&mut page, vw - 60, y + 20, 30, 10, [160, 160, 160]);
        }
        let mouse_y = 300u32;
        let frame = |off: u32, t: u32| -> RgbaImage {
            let mut f = RgbaImage::new(fw, fh);
            for y in 0..fh {
                for x in 0..fw {
                    let px = if x < side {
                        // sidebar with an animated "now playing" icon
                        let anim = x > 20 && x < 30 && y > 100 && y < 100 + 5 + (t * 7) % 20;
                        if anim {
                            [30, 215, 96]
                        } else {
                            [18, 18, 18]
                        }
                    } else if y >= fh - player {
                        let prog = x < side + 100 + t * 13 && y == fh - 20;
                        if prog {
                            [255, 255, 255]
                        } else {
                            [24, 24, 24]
                        }
                    } else if x >= fw - 12 {
                        let thumb = (y as u64) * page_h as u64 / vh as u64;
                        let near = thumb.abs_diff(off as u64 + 100) < 60;
                        if near {
                            [120, 120, 120]
                        } else {
                            [30, 30, 30]
                        }
                    } else {
                        let vx = x - side;
                        let vy = y - header;
                        // fixed vertical gradient behind the scrolling content
                        let g = 90u32.saturating_sub(vy * 70 / vh) as u8;
                        let mut c = [g / 2 + 10, g / 3 + 10, g + 10];
                        if let Some(pc) = page[((off + vy) * vw + vx) as usize] {
                            c = pc;
                        }
                        // hover highlight on the row under the mouse
                        if vy.abs_diff(mouse_y) < 28
                            && page[((off + vy) * vw + vx) as usize].is_none()
                        {
                            c = [c[0] + 25, c[1] + 25, c[2] + 25];
                        }
                        // top bar fading in with scroll
                        if vy < 64 {
                            let a = (off.min(300) * 255 / 300) as u32;
                            for k in 0..3 {
                                c[k] = ((c[k] as u32 * (255 - a) + 40 * a) / 255) as u8;
                            }
                        }
                        c
                    };
                    f.put_pixel(x, y, image::Rgba([px[0], px[1], px[2], 255]));
                }
            }
            f
        };
        let mut st = Stitcher::new(frame(0, 0), true);
        let mut off = 0;
        let mut t = 1;
        let mut hint = None;
        let end = page_h - vh;
        let mut steps = 0;
        while off < end && steps < 40 {
            let step = 230;
            off = (off + step).min(end);
            let r = st.push_with_hint(frame(off, t), hint);
            t += 1;
            steps += 1;
            match r {
                Push::Appended(dy) => {
                    assert!(dy.abs_diff(step) <= 1 || off == end, "dy {dy} at off {off}");
                    hint = Some(dy);
                }
                other => panic!("push failed at off={off}: {other:?}"),
            }
        }
        let a = st.area().unwrap();
        let out = st.finish();
        // Content from the scroll area: page height minus anything trimmed as sticky.
        let expected = page_h - (a.y0 - header) - (header + vh - a.y1);
        let d = out.height() as i64 - expected as i64;
        assert!(
            d.abs() <= 3,
            "height {} vs {expected} (area {a:?})",
            out.height()
        );
        assert!(a.x0 >= side - 2, "sidebar should be excluded: {a:?}");
        assert!(
            a.y1 <= fh - player + 2,
            "player bar should be excluded: {a:?}"
        );
    }
}
