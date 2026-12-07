//! Immediate-mode display list plus a banded software rasteriser.
//!
//! The UI records commands into a `Painter` once per frame. The two CPU cores
//! then rasterise independent horizontal bands of that list in parallel, each
//! into its own internal-SRAM scratch buffer, and hand dithered RGB565 to DMA.

use crate::camera::Video;
use crate::font::{font, Face};
use crate::math::*;
use crate::orb::{self, Orb, Scene};
use std::sync::Arc;

pub const W: usize = 360;
pub const H: usize = 360;
pub const BAND: usize = 12;
pub const BANDS: usize = H / BAND;

#[derive(Clone, Copy, Debug)]
enum Op {
    Circle {
        cx: f32,
        cy: f32,
        r: f32,
    },
    /// Annular sector, clockwise from `a0`, optionally with a colour or alpha
    /// gradient along its length.
    Arc {
        cx: f32,
        cy: f32,
        r: f32,
        half: f32,
        a0: f32,
        len: f32,
        d0: (f32, f32),
        d1: (f32, f32),
        c1: u32,
        kind: Sector,
        fade: bool,
        x0: f32,
        x1: f32,
    },
    /// Half disc on the `n` side: a round arc cap.
    Cap {
        cx: f32,
        cy: f32,
        r: f32,
        n: (f32, f32),
    },
    /// Flat-ended stroke; distances are linear in x so it steps with two adds.
    Tick {
        mx: f32,
        my: f32,
        ux: f32,
        uy: f32,
        iu: f32,
        iv: f32,
        hl: f32,
        hw: f32,
    },
    Capsule {
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        r: f32,
    },
    RRect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
        stroke: f32,
    },
    Glow {
        cx: f32,
        cy: f32,
        r: f32,
    },
    Glyph {
        face: Face,
        g: u16,
        x: i32,
        y: i32,
    },
    Sdf {
        face: Face,
        g: u16,
        x: f32,
        y: f32,
        k: f32,
        lo: f32,
        inv: f32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Sector {
    Full,
    Narrow,
    Wide,
}

#[derive(Clone, Copy, Debug)]
struct Cmd {
    y0: i16,
    y1: i16,
    color: u32,
    alpha: u16,
    op: Op,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy)]
struct Xf {
    k: f32,
    tx: f32,
    ty: f32,
    a: f32,
}

pub struct Painter {
    cmds: Vec<Cmd>,
    xf: Xf,
    stack: Vec<Xf>,
    pub orb: Scene,
    /// Camera picture behind everything, if any
    pub video: Option<Shot>,
}

/// How to place the camera picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shot {
    pub alpha: f32,
    pub dx: f32,
    pub zoom: f32,
    /// Offset of the view from the picture's centre, in its pixels
    pub x: f32,
    pub y: f32,
}

/// A recorded frame ready to rasterise. Immutable while the workers read it, so
/// the next frame can be recorded into the `Painter` at the same time.
pub struct Frame {
    cmds: Vec<Cmd>,
    orb: Orb,
    source: Option<Arc<Video>>,
    shot: Option<(Shot, usize)>,
}
impl Default for Frame {
    fn default() -> Self {
        Self::new()
    }
}
impl Frame {
    pub fn new() -> Self {
        #[cfg(not(target_arch = "xtensa"))]
        init_tables();
        Self { cmds: Vec::with_capacity(200), orb: Orb::new(), source: None, shot: None }
    }
    pub fn set_video(&mut self, v: Arc<Video>) {
        self.source = Some(v);
    }
    /// Take over what `p` recorded and bake the orb tables for it.
    pub fn load(&mut self, p: &mut Painter) {
        std::mem::swap(&mut self.cmds, &mut p.cmds);
        self.orb.prepare(&p.orb);
        // Holding on to a buffer also keeps the decoder off it.
        self.shot = match (p.video, &self.source) {
            (Some(s), Some(v)) => v.acquire().map(|i| (s, i)),
            _ => None,
        };
    }
    pub fn len(&self) -> usize {
        self.cmds.len()
    }
    pub fn is_empty(&self) -> bool {
        self.cmds.is_empty()
    }
}

impl Default for Painter {
    fn default() -> Self {
        Self::new()
    }
}

impl Painter {
    pub fn new() -> Self {
        Self {
            cmds: Vec::with_capacity(200),
            xf: Xf {
                k: 1.0,
                tx: 0.0,
                ty: 0.0,
                a: 1.0,
            },
            stack: Vec::new(),
            orb: Scene::new(),
            video: None,
        }
    }
    pub fn begin(&mut self) {
        self.cmds.clear();
        self.stack.clear();
        self.xf = Xf {
            k: 1.0,
            tx: 0.0,
            ty: 0.0,
            a: 1.0,
        };
    }
    pub fn len(&self) -> usize {
        self.cmds.len()
    }
    pub fn is_empty(&self) -> bool {
        self.cmds.is_empty()
    }
    /// Scale about the screen centre, then offset, and multiply alpha.
    pub fn push(&mut self, dx: f32, dy: f32, k: f32, a: f32) {
        self.push_at(180.0, 180.0, dx, dy, k, a)
    }
    pub fn push_at(&mut self, cx: f32, cy: f32, dx: f32, dy: f32, k: f32, a: f32) {
        self.stack.push(self.xf);
        let p = self.xf;
        self.xf = Xf {
            k: p.k * k,
            tx: p.tx + p.k * (cx + dx - cx * k),
            ty: p.ty + p.k * (cy + dy - cy * k),
            a: p.a * clamp01(a),
        };
    }
    pub fn pop(&mut self) {
        if let Some(x) = self.stack.pop() {
            self.xf = x;
        }
    }
    fn p(&self, x: f32, y: f32) -> (f32, f32) {
        (x * self.xf.k + self.xf.tx, y * self.xf.k + self.xf.ty)
    }
    fn add(&mut self, y0: f32, y1: f32, color: Rgb, alpha: f32, op: Op) {
        let a = (clamp01(alpha * self.xf.a) * 256.0) as u16;
        if a < 2 || y1 < 0.0 || y0 >= H as f32 {
            return;
        }
        let c = Cmd {
            y0: floor(y0) as i16 - 1,
            y1: floor(y1) as i16 + 2,
            color: color.pack(),
            alpha: a,
            op,
        };
        self.cmds.push(c);
    }

    pub fn circle(&mut self, x: f32, y: f32, r: f32, c: Rgb, a: f32) {
        let (cx, cy) = self.p(x, y);
        let r = r * self.xf.k;
        if r > 0.1 {
            self.add(cy - r, cy + r, c, a, Op::Circle { cx, cy, r });
        }
    }
    pub fn glow(&mut self, x: f32, y: f32, r: f32, c: Rgb, a: f32) {
        let (cx, cy) = self.p(x, y);
        let r = r * self.xf.k;
        if r > 0.5 {
            self.add(cy - r, cy + r, c, a, Op::Glow { cx, cy, r });
        }
    }
    pub fn ring(&mut self, x: f32, y: f32, r: f32, th: f32, c: Rgb, a: f32) {
        self.arc(x, y, r, th, 0.0, 1.0, c, c, a)
    }
    /// Arc with round caps. Angles in turns, clockwise from 12 o'clock.
    #[allow(clippy::too_many_arguments)]
    pub fn arc(&mut self, x: f32, y: f32, r: f32, th: f32, a0: f32, len: f32, c0: Rgb, c1: Rgb, a: f32) {
        self.arc_impl(x, y, r, th, a0, len, c0, c1, a, false)
    }
    /// Arc whose opacity grows from nothing at its start: a comet tail.
    #[allow(clippy::too_many_arguments)]
    pub fn comet(&mut self, x: f32, y: f32, r: f32, th: f32, a0: f32, len: f32, c: Rgb, a: f32) {
        self.arc_impl(x, y, r, th, a0, len, c, c, a, true)
    }
    #[allow(clippy::too_many_arguments)]
    fn arc_impl(&mut self, x: f32, y: f32, r: f32, th: f32, a0: f32, len: f32, c0: Rgb, c1: Rgb, a: f32, fade: bool) {
        if len <= 0.0 || r <= 0.0 || a * self.xf.a < 0.008 {
            return;
        }
        let (cx, cy) = self.p(x, y);
        let (r, half) = (r * self.xf.k, th * self.xf.k * 0.5);
        let a0 = a0 - floor(a0);
        let len = len.min(1.0);
        let dir = |t: f32| (sin1(t), -sin1(t + 0.25));
        // Tight bounds: end points plus whichever compass points are crossed.
        let (mut bx0, mut bx1, mut by0, mut by1) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
        let mut pt = |d: (f32, f32)| {
            let (px, py) = (cx + r * d.0, cy + r * d.1);
            bx0 = bx0.min(px);
            bx1 = bx1.max(px);
            by0 = by0.min(py);
            by1 = by1.max(py);
        };
        pt(dir(a0));
        pt(dir(a0 + len));
        for q in 1..8 {
            let t = q as f32 * 0.25;
            if t > a0 && t < a0 + len {
                pt(dir(t));
            }
        }
        let m = half + 1.0;
        let kind = if len >= 1.0 {
            Sector::Full
        } else if len > 0.5 {
            Sector::Wide
        } else {
            Sector::Narrow
        };
        self.add(
            by0 - m,
            by1 + m,
            c0,
            a,
            Op::Arc { cx, cy, r, half, a0, len, d0: dir(a0), d1: dir(a0 + len), c1: c1.pack(), kind, fade, x0: bx0 - m, x1: bx1 + m },
        );
        if len < 1.0 && half > 0.4 {
            let (d0, d1) = (dir(a0), dir(a0 + len));
            // Tangents pointing out of the arc.
            let mut cap = |d: (f32, f32), n: (f32, f32), c: Rgb, a: f32| {
                let (px, py) = (cx + r * d.0, cy + r * d.1);
                self.add(
                    py - m,
                    py + m,
                    c,
                    a,
                    Op::Cap {
                        cx: px,
                        cy: py,
                        r: half,
                        n,
                    },
                );
            };
            if !fade {
                cap(d0, (d0.1, -d0.0), c0, a);
            }
            cap(d1, (-d1.1, d1.0), c1, a);
        }
    }
    /// Short radial mark with flat ends; much cheaper than `line`.
    #[allow(clippy::too_many_arguments)]
    pub fn tick_mark(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, th: f32, c: Rgb, a: f32) {
        if a * self.xf.a < 0.008 {
            return;
        }
        let (ax, ay) = self.p(x0, y0);
        let (bx, by) = self.p(x1, y1);
        let (dx, dy) = (bx - ax, by - ay);
        let l = fsqrt(dx * dx + dy * dy);
        if l < 0.2 {
            return;
        }
        let (ux, uy) = (dx / l, dy / l);
        let (mut hw, mut a) = (th * 0.5 * self.xf.k, a);
        if hw < 0.5 {
            a *= hw * 2.0;
            hw = 0.5;
        }
        let ext = uy.abs() * l * 0.5 + hw + 1.0;
        let my = (ay + by) * 0.5;
        self.add(
            my - ext,
            my + ext,
            c,
            a,
            Op::Tick {
                mx: (ax + bx) * 0.5,
                my,
                ux,
                uy,
                iu: if ux.abs() > 0.02 { 1.0 / ux } else { 0.0 },
                iv: if uy.abs() > 0.02 { 1.0 / uy } else { 0.0 },
                hl: l * 0.5,
                hw,
            },
        );
    }
    pub fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, th: f32, c: Rgb, a: f32) {
        let (ax, ay) = self.p(x0, y0);
        let (bx, by) = self.p(x1, y1);
        let mut r = th * 0.5 * self.xf.k;
        let mut a = a;
        if r < 0.5 {
            a *= r / 0.5;
            r = 0.5;
        }
        self.add(
            ay.min(by) - r,
            ay.max(by) + r,
            c,
            a,
            Op::Capsule {
                x0: ax,
                y0: ay,
                x1: bx,
                y1: by,
                r,
            },
        );
    }
    pub fn rrect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, c: Rgb, a: f32) {
        self.rr(x, y, w, h, r, 0.0, c, a)
    }
    #[allow(clippy::too_many_arguments)]
    pub fn rrect_line(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, th: f32, c: Rgb, a: f32) {
        self.rr(x, y, w, h, r, th, c, a)
    }
    #[allow(clippy::too_many_arguments)]
    fn rr(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, th: f32, c: Rgb, a: f32) {
        let (px, py) = self.p(x, y);
        let k = self.xf.k;
        let (w, h) = (w * k, h * k);
        let r = (r * k).min(w * 0.5).min(h * 0.5);
        self.add(
            py,
            py + h,
            c,
            a,
            Op::RRect {
                x: px,
                y: py,
                w,
                h,
                r,
                stroke: th * k,
            },
        );
    }

    /// Bitmap text. `y` is the baseline. Under a scaled transform the text is
    /// repositioned but keeps its native size so it stays crisp.
    #[allow(clippy::too_many_arguments)]
    pub fn text(&mut self, face: Face, x: f32, y: f32, al: Align, c: Rgb, a: f32, s: &str) -> f32 {
        self.text_tr(face, x, y, al, 0.0, c, a, s)
    }
    #[allow(clippy::too_many_arguments)]
    pub fn text_tr(&mut self, face: Face, x: f32, y: f32, al: Align, track: f32, c: Rgb, a: f32, s: &str) -> f32 {
        let f = font(face);
        let w = f.width(s, false, track);
        let (px, py) = self.p(x, y);
        let mut pen = match al {
            Align::Left => px,
            Align::Center => px - w * 0.5,
            Align::Right => px - w,
        };
        for ch in s.chars() {
            let gi = f.glyph_or_box(ch);
            let g = f.glyph(gi);
            if g.w > 0 {
                let gx = floor(pen + 0.5) as i32 + g.x as i32;
                let gy = floor(py + 0.5) as i32 + g.y as i32;
                self.add(gy as f32, (gy + g.h as i32) as f32, c, a, Op::Glyph { face, g: gi, x: gx, y: gy });
            }
            pen += g.adv + track;
        }
        w
    }
    /// Trims with an ellipsis to fit `max` pixels.
    #[allow(clippy::too_many_arguments)]
    pub fn text_fit(&mut self, face: Face, x: f32, y: f32, al: Align, max: f32, c: Rgb, a: f32, s: &str) {
        let f = font(face);
        if f.width(s, false, 0.0) <= max {
            self.text(face, x, y, al, c, a, s);
            return;
        }
        let mut t: String = s.into();
        while !t.is_empty() && f.width(&t, false, 0.0) + f.width("…", false, 0.0) > max {
            t.pop();
        }
        t.push('…');
        self.text(face, x, y, al, c, a, &t);
    }

    /// Distance-field text at any size. `blur` in output pixels softens the
    /// edge; animating it from ~12 to 0 gives the focus-pull reveal.
    #[allow(clippy::too_many_arguments)]
    pub fn big(&mut self, face: Face, x: f32, y: f32, size: f32, al: Align, blur: f32, c: Rgb, a: f32, s: &str) -> f32 {
        let f = font(face);
        let k0 = size / f.size;
        let da = f.digit_adv();
        let w = f.width(s, true, 0.0) * k0;
        let mut pen = match al {
            Align::Left => x,
            Align::Center => x - w * 0.5,
            Align::Right => x - w,
        };
        for ch in s.chars() {
            let gi = f.glyph_or_box(ch);
            let g = f.glyph(gi);
            let adv = if ch.is_ascii_digit() { da } else { g.adv };
            self.sdf_glyph(face, gi, pen + (adv - g.adv) * 0.5 * k0, y, size, blur, c, a);
            pen += adv * k0;
        }
        w
    }
    /// One character, centred on x. Used by the odometer digits.
    #[allow(clippy::too_many_arguments)]
    pub fn big_char(&mut self, face: Face, cx: f32, y: f32, size: f32, blur: f32, c: Rgb, a: f32, ch: char) {
        let f = font(face);
        let gi = f.glyph_or_box(ch);
        let adv = f.glyph(gi).adv;
        self.sdf_glyph(face, gi, cx - adv * 0.5 * size / f.size, y, size, blur, c, a);
    }
    #[allow(clippy::too_many_arguments)]
    fn sdf_glyph(&mut self, face: Face, gi: u16, x: f32, y: f32, size: f32, blur: f32, c: Rgb, a: f32) {
        let f = font(face);
        let g = f.glyph(gi);
        if g.w == 0 {
            return;
        }
        let k = size / f.size * self.xf.k;
        let (px, py) = self.p(x, y);
        let gx = px + g.x as f32 * k;
        let gy = py + g.y as f32 * k;
        // Edge ramp expressed in field units (127 = `spread` source px).
        let unit = 127.0 / f.spread;
        let soft = ((0.5 + blur * 0.7) / k).min(f.spread * 0.95) * unit;
        // Blurred strokes lose peak coverage; bias outward a little.
        let lo = 128.0 - soft - blur * 0.15 * unit / k.max(0.2);
        let lo = lo.max(6.0);
        let alpha = a / (1.0 + blur * 0.12);
        self.add(
            gy,
            gy + g.h as f32 * k,
            c,
            alpha,
            Op::Sdf {
                face,
                g: gi,
                x: gx,
                y: gy,
                k,
                lo,
                inv: 256.0 / (2.0 * soft),
            },
        );
    }
}

#[inline(always)]
fn blend(d: &mut u32, c: u32, a: u32) {
    if a >= 255 {
        *d = c;
        return;
    }
    let p = *d;
    let rb = p & 0xff00ff;
    let g = p & 0x00ff00;
    let ia = 256 - a;
    let rb = ((rb * ia + (c & 0xff00ff) * a) >> 8) & 0xff00ff;
    let g = ((g * ia + (c & 0x00ff00) * a) >> 8) & 0x00ff00;
    *d = rb | g;
}
/// Constant-colour, constant-alpha span.
fn fill(row: &mut [u32], c: u32, a: u32) {
    if a >= 255 {
        row.fill(c);
        return;
    }
    #[cfg(target_arch = "xtensa")]
    let row = {
        // Vector middle, scalar ends.
        let head = row.as_ptr().align_offset(16).min(row.len());
        let (h, rest) = row.split_at_mut(head);
        let n = rest.len() / 4;
        let (mid, tail) = rest.split_at_mut(n * 4);
        if n > 0 && a > 0 {
            let add = (((c & 0xff00ff) * a >> 8) & 0xff00ff) | (((c & 0xff00) * a >> 8) & 0xff00);
            let k = [add, 0x0101_0101 * (256 - a)];
            // SAFETY: `mid` is 16-byte aligned and n quads long.
            unsafe { crate::simd::knob_fill(mid.as_mut_ptr(), n as u32, k.as_ptr()) };
        }
        for d in h {
            blend(d, c, a);
        }
        tail
    };
    for d in row {
        blend(d, c, a);
    }
}

#[inline(always)]
fn inv_sqrt(v: f32) -> f32 {
    let i = 0x5f37_5a86u32.wrapping_sub(v.to_bits() >> 1);
    let y = f32::from_bits(i);
    let y = y * (1.5 - 0.5 * v * y * y);
    y * (1.5 - 0.5 * v * y * y)
}
#[inline(always)]
pub(crate) fn fsqrt(v: f32) -> f32 {
    if v < 1e-9 {
        0.0
    } else {
        v * inv_sqrt(v)
    }
}
/// Truncating conversion without the saturating/NaN code `as` generates.
#[inline(always)]
fn ti(v: f32) -> i32 {
    debug_assert!(v.abs() < 2e9);
    // SAFETY: rasteriser coordinates are finite and far inside i32.
    unsafe { v.to_int_unchecked() }
}
#[inline(always)]
fn cov(d: f32) -> u32 {
    // d: signed distance, negative inside
    let v = 0.5 - d;
    if v <= 0.0 {
        0
    } else if v >= 1.0 {
        256
    } else {
        ti(v * 256.0) as u32
    }
}

/// Back to front, in place: half a turn of a band. The length must be a multiple
/// of 8 and the slice word aligned.
pub fn reverse(px: &mut [u16]) {
    assert!(px.len() % 8 == 0 && px.as_ptr() as usize % 4 == 0);
    #[cfg(target_arch = "xtensa")]
    unsafe {
        let p = px.as_mut_ptr() as *mut u32;
        crate::simd::knob_reverse(p, p.add(px.len() / 2), px.len() as u32 / 8);
    }
    #[cfg(not(target_arch = "xtensa"))]
    px.reverse();
}

/// Columns of the round panel that are visible on row `y`.
pub fn row_span(y: usize) -> (usize, usize) {
    let dy = y as f32 - 179.5;
    let half = (181.0f32 * 181.0 - dy * dy).max(0.0).sqrt();
    (((179.5 - half).floor().max(0.0)) as usize, ((180.5 + half).ceil() as usize).min(W))
}
/// Column window (8-pixel aligned for the vector kernels) covering a whole band.
pub fn band_span(b: usize) -> (usize, usize) {
    let (y0, y1) = (b * BAND, b * BAND + BAND - 1);
    let y = if y1 < 180 {
        y1
    } else if y0 >= 180 {
        y0
    } else {
        180
    };
    let (a, e) = row_span(y);
    (a & !7, (e + 7) & !7)
}

pub struct Scratch {
    pub px: Box<[u32]>,
    pub low: orb::LowBuf,
}
impl Scratch {
    pub fn new() -> Self {
        Self {
            px: vec![0; W * BAND].into_boxed_slice(),
            low: orb::LowBuf::new(),
        }
    }
    /// Use caller-provided memory (internal SRAM on the device).
    pub fn with(px: Box<[u32]>, low: Box<[u32]>) -> Self {
        assert!(px.len() == W * BAND && low.len() == orb::LOW_LEN);
        Self {
            px,
            low: orb::LowBuf { px: low, next: usize::MAX, span: (0, 0) },
        }
    }
}
impl Default for Scratch {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(not(target_arch = "xtensa"))]
mod outtab {
    /// Per dither level: 8-bit channel -> its share of a byte-swapped RGB565 word.
    #[derive(Clone, Copy)]
    #[repr(C)]
    pub struct Out {
        pub r: u16,
        pub g: u16,
        pub b: u16,
        pub _p: u16,
    }
    pub struct OutTab(pub std::cell::UnsafeCell<[[Out; 256]; 8]>);
    // SAFETY: written once by `init_tables` before any worker reads it.
    unsafe impl Sync for OutTab {}
    // Zero-initialised statics land in internal RAM, unlike large heap blocks.
    pub static OUT: OutTab = OutTab(std::cell::UnsafeCell::new([[Out { r: 0, g: 0, b: 0, _p: 0 }; 256]; 8]));
    static OUT_INIT: std::sync::Once = std::sync::Once::new();

    pub fn init_tables() {
        OUT_INIT.call_once(|| {
            let t = unsafe { &mut *OUT.0.get() };
            for (d, row) in t.iter_mut().enumerate() {
                for (v, o) in row.iter_mut().enumerate() {
                    let five = ((v - (v >> 5) + d) >> 3) as u16;
                    let six = ((v - (v >> 6) + d / 2) >> 2) as u16;
                    *o = Out {
                        r: (five << 11).swap_bytes(),
                        g: (six << 5).swap_bytes(),
                        b: five.swap_bytes(),
                        _p: 0,
                    };
                }
            }
        });
    }
}
#[cfg(not(target_arch = "xtensa"))]
use outtab::*;

const BAYER4: [[u8; 4]; 4] = [[0, 4, 1, 5], [6, 2, 7, 3], [1, 5, 0, 4], [7, 3, 6, 2]];

/// Cycle counters per stage (devtools): orb shade, upscale, commands, output.
pub static PROF: [std::sync::atomic::AtomicU32; 16] = [const { std::sync::atomic::AtomicU32::new(0) }; 16];
/// Set to a cycle counter to enable profiling.
pub static mut CLOCK: Option<fn() -> u32> = None;
#[inline]
pub(crate) fn tick() -> u32 {
    unsafe { CLOCK.map_or(0, |f| f()) }
}
pub(crate) fn prof(i: usize, t0: u32) {
    if unsafe { CLOCK }.is_some() {
        PROF[i].fetch_add(tick().wrapping_sub(t0), std::sync::atomic::Ordering::Relaxed);
    }
}

/// Rasterise band `b` into big-endian RGB565. Returns the pixels written, laid
/// out as BAND rows of the `band_span` window.
pub fn render_band(p: &Frame, b: usize, s: &mut Scratch, out: &mut [u16]) -> usize {
    let by = (b * BAND) as i32;
    let (bx0, bx1) = band_span(b);
    let cover = p.shot.map_or(0, |(s, _)| (s.alpha * 256.0) as u32);
    if cover < 250 {
        p.orb.shade_band(by as usize, bx0, bx1, &mut s.low, &mut s.px);
    } else {
        s.low.next = usize::MAX;
        s.px.fill(0);
    }
    if let (Some((shot, i)), Some(v)) = (p.shot, &p.source) {
        // SAFETY: `i` was acquired by `load` for this frame.
        let t0 = tick();
        picture(unsafe { v.pixels(i) }, v.w, v.h, &shot, by as usize, cover, &mut s.px);
        prof(0, t0);
    }
    let t0 = tick();
    for c in &p.cmds {
        if (c.y1 as i32) < by || (c.y0 as i32) >= by + BAND as i32 {
            continue;
        }
        let t1 = tick();
        draw(c, by, bx0 as i32, bx1 as i32, &mut s.px);
        let kind = match c.op {
            Op::Circle { .. } => 4,
            Op::Arc { .. } => 5,
            Op::Cap { .. } => 6,
            Op::Tick { .. } => 7,
            Op::Capsule { .. } => 8,
            Op::RRect { .. } => 9,
            Op::Glow { .. } => 10,
            Op::Glyph { .. } => 11,
            Op::Sdf { .. } => 12,
        };
        prof(kind, t1);
    }
    prof(2, t0);
    let t0 = tick();
    let w = bx1 - bx0;
    convert(&mut s.px, out, by as usize, bx0, w);
    prof(3, t0);
    w * BAND
}

/// Bilinear RGB565 sampling straight into the band, 5-bit weights, SWAR.
#[inline(never)]
#[cfg_attr(target_arch = "xtensa", link_section = ".iram1.picture")]
fn picture(src: &[u16], w: usize, h: usize, s: &Shot, by: usize, cover: u32, px: &mut [u32]) {
    // Source pixels per screen pixel; the view is as tall as the picture.
    let k = h as f32 / H as f32 / s.zoom.max(0.2);
    let (vx, vy) = (s.x * w as f32 / 640.0, s.y * h as f32 / 480.0);
    // Unscaled, every screen pixel is exactly one source pixel.
    let exact = (k - 1.0).abs() < 0.004;
    let (k, vx, vy) = if exact { (1.0, vx.round(), vy.round()) } else { (k, vx, vy) };
    let step = (k * 65536.0) as i32;
    let x_org = w as f32 * 0.5 + vx - 180.0 * k;
    for row in 0..BAND {
        let y = by + row;
        let sy = ((h as f32 * 0.5 + vy + (y as f32 - 180.0) * k) * 65536.0) as i32;
        let iy = sy >> 16;
        if iy < 0 || iy as usize >= h - !exact as usize {
            continue;
        }
        let fy = ((sy >> 11) & 31) as u32;
        let r0 = &src[iy as usize * w..][..w];
        let r1 = &src[(iy as usize + 1).min(h - 1) * w..][..w];
        // Visible part of the row: inside the glass, inside the picture.
        let (a, b) = row_span(y);
        let shift = s.dx;
        let (mut a, mut b) = (a as f32, b as f32);
        a = a.max(shift - x_org / k + 1.0);
        b = b.min(shift + (w as f32 - 2.0 - x_org) / k);
        if b <= a {
            continue;
        }
        let (a, b) = (a.max(0.0) as usize, (b.max(0.0) as usize).min(W));
        if b <= a {
            continue;
        }
        let sx = ((x_org + (a as f32 - shift) * k) * 65536.0) as i32;
        let dst = &mut px[row * W + a..row * W + b];
        if cover >= 250 {
            if exact {
                let from = ((sx >> 16).max(0) as usize).min(w - 1);
                let n = dst.len().min(w - from);
                copy565(&mut dst[..n], &r0[from..from + n]);
            } else {
                bilinear(dst, r0, r1, fy, sx, step);
            }
        } else {
            let mut sx = sx;
            for d in dst.iter_mut() {
                let ix = ((sx >> 16).max(0) as usize).min(w - 2);
                let c = r0[ix] as u32;
                blend(d, (c & 0xf800) << 8 | (c & 0x7e0) << 5 | (c & 0x1f) << 3, cover);
                sx += step;
            }
        }
        // Darken the last few pixels towards the glass edge.
        let ry = (y as f32 - 179.5) * (y as f32 - 179.5);
        let inner = 162.0 * 162.0 - ry;
        let half = if inner > 0.0 { fsqrt(inner) } else { -1.0 };
        let (m0, m1) = if half > 0.0 { (((179.5 - half) as usize).clamp(a, b), ((181.5 + half) as usize).clamp(a, b)) } else { (b, b) };
        for x in (a..m0).chain(m1..b) {
            let qx = x as f32 - 179.5;
            let k = ti((180.0 * 180.0 - qx * qx - ry) * (256.0 / (180.0 * 180.0 - 162.0 * 162.0))).clamp(40, 256) as u32;
            let d = &mut px[row * W + x];
            *d = (((*d & 0xff00ff) * k >> 8) & 0xff00ff) | (((*d & 0xff00) * k >> 8) & 0xff00);
        }
    }
}

#[inline(always)]
fn copy565(dst: &mut [u32], src: &[u16]) {
    for (d, c) in dst.iter_mut().zip(src) {
        let c = *c as u32;
        *d = (c & 0xf800) << 8 | (c & 0x7e0) << 5 | (c & 0x1f) << 3;
    }
}

/// `sx`/`step` are 16.16 source positions; `dst` must map inside the rows.
#[inline(always)]
fn bilinear(dst: &mut [u32], r0: &[u16], r1: &[u16], fy: u32, sx: i32, step: i32) {
    const M: u32 = 0x07e0_f81f;
    #[inline(always)]
    fn ex(c: u16) -> u32 {
        let c = c as u32;
        (c | c << 16) & M
    }
    #[inline(always)]
    fn mix(a: u32, b: u32, f: u32) -> u32 {
        (a.wrapping_add((b.wrapping_sub(a).wrapping_mul(f)) >> 5)) & M
    }
    let last = r0.len() - 2;
    let mut sx = sx.max(0);
    let mut at = u32::MAX;
    let (mut l, mut r) = (0, 0);
    for d in dst {
        let ix = sx as u32 >> 16;
        if ix != at {
            let i = (ix as usize).min(last);
            // SAFETY: i + 1 < len of both rows.
            unsafe {
                l = if at.wrapping_add(1) == ix { r } else { mix(ex(*r0.get_unchecked(i)), ex(*r1.get_unchecked(i)), fy) };
                r = mix(ex(*r0.get_unchecked(i + 1)), ex(*r1.get_unchecked(i + 1)), fy);
            }
            at = ix;
        }
        let c = mix(l, r, (sx >> 11) as u32 & 31);
        *d = (c & 0xf800) << 8 | (c >> 11) & 0xfc00 | (c & 0x1f) << 3;
        sx += step;
    }
}

#[cfg(target_arch = "xtensa")]
fn convert(px: &mut [u32], out: &mut [u16], by: usize, bx0: usize, w: usize) {
    use crate::simd::*;
    static D: Dither = {
        let mut t = [[0u32; 4]; 4];
        let mut y = 0;
        while y < 4 {
            let mut x = 0;
            while x < 4 {
                let d = BAYER4[y][x] as u32;
                t[y][x] = d << 16 | (d >> 1) << 8 | d;
                x += 1;
            }
            y += 1;
        }
        Dither(t)
    };
    assert!(w % 8 == 0 && px.len() >= W * BAND && out.len() >= w * BAND);
    for row in 0..BAND {
        // SAFETY: bounds asserted above; alignment guaranteed by the allocator
        // and the 8-pixel window alignment.
        unsafe {
            knob_pack(
                out.as_mut_ptr().add(row * w),
                px.as_mut_ptr().add(row * W + bx0),
                w as u32 / 8,
                &PACK,
                D.0[(row + by) & 3].as_ptr(),
            );
        }
    }
}

#[cfg(not(target_arch = "xtensa"))]
fn convert(px: &mut [u32], out: &mut [u16], by: usize, bx0: usize, w: usize) {
    let bx1 = bx0 + w;
    // Pixels per band row are a multiple of two; handle four at a time.
    let tabs = unsafe { &*OUT.0.get() };
    for row in 0..BAND {
        let src = &px[row * W + bx0..row * W + bx1];
        let dst = &mut out[row * w..(row + 1) * w];
        let lv = BAYER4[(row + by) & 3];
        let t: [&[Out; 256]; 4] = [
            &tabs[lv[0] as usize],
            &tabs[lv[1] as usize],
            &tabs[lv[2] as usize],
            &tabs[lv[3] as usize],
        ];
        #[inline(always)]
        fn px1(p: u32, t: &[Out; 256]) -> u16 {
            t[((p >> 16) & 255) as usize].r | t[((p >> 8) & 255) as usize].g | t[(p & 255) as usize].b
        }
        let mut sc = src.chunks_exact(4);
        let mut dc = dst.chunks_exact_mut(4);
        for (q, d) in (&mut sc).zip(&mut dc) {
            if q[0] | q[1] | q[2] | q[3] == 0 {
                d.fill(0);
                continue;
            }
            d[0] = px1(q[0], t[0]);
            d[1] = px1(q[1], t[1]);
            d[2] = px1(q[2], t[2]);
            d[3] = px1(q[3], t[3]);
        }
        for (i, (d, q)) in dc.into_remainder().iter_mut().zip(sc.remainder()).enumerate() {
            *d = px1(*q, t[i]);
        }
    }
}

/// (1 - x)^3 falloff over 64 steps of squared radius.
static GLOW: [u8; 64] = {
    let mut t = [0u8; 64];
    let mut i = 0;
    while i < 64 {
        let f = 63 - i as u32;
        t[i] = (f * f * f * 255 / (63 * 63 * 63)) as u8;
        i += 1;
    }
    t
};

fn draw(c: &Cmd, by: i32, bx0: i32, bx1: i32, px: &mut [u32]) {
    let y0 = (c.y0 as i32).max(by);
    let y1 = (c.y1 as i32 + 1).min(by + BAND as i32);
    let al = c.alpha as u32;
    let clip = |a: f32, b: f32| -> (usize, usize) {
        let a = ti(a).clamp(bx0, bx1);
        let b = ti(b).clamp(a, bx1);
        (a as usize, b as usize)
    };
    match c.op {
        Op::Circle { cx, cy, r } => {
            for y in y0..y1 {
                let base = (y - by) as usize * W;
                let fy = y as f32 + 0.5;
                let row = &mut px[base..base + W];
                let dy = fy - cy;
                let ro = r + 0.6;
                let t = ro * ro - dy * dy;
                if t <= 0.0 {
                    continue;
                }
                let half = fsqrt(t);
                let (a, b) = clip(cx - half - 0.5, cx + half + 1.5);
                let ri = (r - 0.7).max(0.0);
                let ti = ri * ri - dy * dy;
                let (m0, m1) = if ti > 1.0 {
                    let h = fsqrt(ti);
                    clip(cx - h + 0.5, cx + h - 0.5)
                } else {
                    (a, a)
                };
                let (m0, m1) = if m1 > m0 { (m0.max(a), m1.min(b)) } else { (a, a) };
                fill(&mut row[m0..m1], c.color, al);
                // Distance linearised at the rim: no square root per pixel.
                let (r2, k2) = (r * r, 0.5 / r.max(0.5));
                for (s, e) in [(a, m0), (m1.max(a), b)] {
                    for (x, d) in row.iter_mut().enumerate().take(e).skip(s) {
                        let dx = x as f32 + 0.5 - cx;
                        let k = cov((dx * dx + dy * dy - r2) * k2);
                        if k > 0 {
                            blend(d, c.color, (k * al) >> 8);
                        }
                    }
                }
            }
        }
        Op::Cap { cx, cy, r, n } => {
            for y in y0..y1 {
                let base = (y - by) as usize * W;
                let fy = y as f32 + 0.5;
                let row = &mut px[base..base + W];
                let dy = fy - cy;
                let ro = r + 0.8;
                let t = ro * ro - dy * dy;
                if t <= 0.0 {
                    continue;
                }
                let half = fsqrt(t);
                let (a, b) = clip(cx - half - 0.5, cx + half + 1.5);
                let (r2, k2) = (r * r, 0.5 / r.max(0.5));
                for (x, d) in row.iter_mut().enumerate().take(b).skip(a) {
                    let dx = x as f32 + 0.5 - cx;
                    if dx * n.0 + dy * n.1 <= 0.0 {
                        continue;
                    }
                    let k = cov((dx * dx + dy * dy - r2) * k2);
                    if k > 0 {
                        blend(d, c.color, (k * al) >> 8);
                    }
                }
            }
        }
        Op::Tick {
            mx,
            my,
            ux,
            uy,
            iu,
            iv,
            hl,
            hw,
        } => {
            for y in y0..y1 {
                let base = (y - by) as usize * W;
                let fy = y as f32 + 0.5;
                let row = &mut px[base..base + W];
                let dy = fy - my;
                // along = dx*ux + dy*uy, perp = dx*uy - dy*ux, both linear in x.
                let (la, lp) = (hl + 0.5, hw + 0.5);
                let (mut x0, mut x1) = (-1e4f32, 1e4f32);
                for (ik, o, lim) in [(iu, dy * uy, la), (iv, -dy * ux, lp)] {
                    if ik != 0.0 {
                        let (p, q) = ((-lim - o) * ik, (lim - o) * ik);
                        x0 = x0.max(p.min(q));
                        x1 = x1.min(p.max(q));
                    } else if o.abs() > lim {
                        x1 = -1e5;
                    }
                }
                if x1 <= x0 {
                    continue;
                }
                let (a, b) = clip((mx + x0 - 0.5).max(-1.0), (mx + x1 + 1.5).min(400.0));
                let dx = a as f32 + 0.5 - mx;
                let (mut al_, mut pe) = (dx * ux + dy * uy, dx * uy - dy * ux);
                for d in &mut row[a..b] {
                    let k = cov((al_.abs() - hl).max(pe.abs() - hw));
                    if k > 0 {
                        blend(d, c.color, (k * al) >> 8);
                    }
                    al_ += ux;
                    pe += uy;
                }
            }
        }
        Op::Glow { cx, cy, r } => {
            // Everything fainter than one step of the brightest channel is dark.
            let top = (c.color >> 16 & 255).max(c.color >> 8 & 255).max(c.color & 255);
            let mut n = 64usize;
            while n > 0 && (GLOW[n - 1] as u32 * al >> 8) * top >> 8 == 0 {
                n -= 1;
            }
            if n == 0 {
                return;
            }
            let lim = r * r * (n as f32 * (1.0 / 63.0)).min(1.0);
            let inv = 63.0 * 1024.0 / (r * r);
            for y in y0..y1 {
                let base = (y - by) as usize * W;
                let dy = y as f32 + 0.5 - cy;
                let t = lim - dy * dy;
                if t <= 1.0 {
                    continue;
                }
                let half = fsqrt(t);
                let (a, b) = clip(cx - half, cx + half + 1.0);
                // Quadratic in x: one evaluation per pair, with integer adds.
                let dx = a as f32 + 1.0 - cx;
                let mut q = ti((dx * dx + dy * dy) * inv);
                let mut dq = ti((4.0 * dx + 4.0) * inv);
                let ddq = ti(8.0 * inv);
                let mut last = (64usize, 0u32);
                for pair in px[base + a..base + b].chunks_mut(2) {
                    let i = (q >> 10).clamp(0, 63) as usize;
                    if i != last.0 {
                        let m = GLOW[i] as u32 * al >> 8;
                        last = (i, (((c.color & 0xff00ff) * m >> 8) & 0xff00ff) | (((c.color & 0xff00) * m >> 8) & 0xff00));
                    }
                    let add = last.1;
                    for d in pair {
                        let p = *d;
                        *d = if (p | add) & 0x808080 == 0 {
                            p + add
                        } else {
                            // Saturating
                            let rb = (p & 0xff00ff) + (add & 0xff00ff);
                            let g = (p & 0x00ff00) + (add & 0x00ff00);
                            let rb = (rb | (((rb >> 8) & 0x010001) * 0xff)) & 0xff00ff;
                            let g = (g | (((g >> 8) & 0x000100) * 0xff)) & 0x00ff00;
                            rb | g
                        };
                    }
                    q += dq;
                    dq += ddq;
                }
            }
        }
        Op::Arc { cx, cy, r, half, a0, len, d0, d1, c1, kind, fade, x0: ax0, x1: ax1 } => {
            let (re, rn) = (r + half, (r - half).max(0.0));
            let (ro, ri) = (re + 0.6, (rn - 0.6).max(0.0));
            // Coverage is linear in squared distance near each edge; 16.16.
            let q8 = |v: f32| ti(v * v * 256.0);
            let (re2, ke) = (q8(re), ti(32768.0 / re.max(0.5)));
            let (rn2, kn) = (q8(rn), if rn > 0.5 { ti(32768.0 / rn) } else { 0 });
            let (fi, fo) = (q8(rn + 0.6), if re > rn + 1.2 { q8(re - 0.6) } else { -1 });
            let grad = c1 != c.color && kind != Sector::Full;
            let ilen = 1.0 / len;
            // Angular half-width of a chunk, with margin, in turns.
            const CHUNK: usize = 8;
            let slack = (CHUNK as f32 * 0.5 + half + 2.0) / (TAU * r.max(1.0));
            let (cxl, cxr) = (ax0.max(bx0 as f32 - 1.0), ax1.min(bx1 as f32 + 1.0));
            for y in y0..y1 {
                let dy = y as f32 + 0.5 - cy;
                let t = ro * ro - dy * dy;
                if t <= 0.0 {
                    continue;
                }
                let row = &mut px[(y - by) as usize * W..][..W];
                let xo = fsqrt(t);
                let ti_ = ri * ri - dy * dy;
                let xi = if ti_ > 0.0 { fsqrt(ti_) } else { -1.0 };
                let side = |a: f32, b: f32| if a < cxr && b > cxl { clip(a.max(cxl), b.min(cxr)) } else { (0, 0) };
                let spans = if xi > 0.0 {
                    let (a, b) = side(cx - xo - 0.5, cx - xi + 1.5);
                    let (e, f) = side(cx + xi - 0.5, cx + xo + 1.5);
                    [(a, if f > e { b.min(e.max(a)) } else { b }), (e, f)]
                } else {
                    [side(cx - xo - 0.5, cx + xo + 1.5), (0, 0)]
                };
                let (o0, o1) = (dy * d0.0, dy * d1.0);
                let dyy = dy * dy;
                for (s, e) in spans {
                    let mut p = s;
                    while p < e {
                        let q = (p + CHUNK).min(e);
                        let (mut col, mut al, mut test) = (c.color, al, false);
                        if kind != Sector::Full {
                            let t = turn((p + q) as f32 * 0.5 - cx, dy);
                            let mut rel = t - a0;
                            if rel < 0.0 {
                                rel += 1.0;
                            }
                            // Outside, inside, or close enough to an end to test pixels.
                            let over = rel - len;
                            if over > slack && 1.0 - rel > slack {
                                p = q;
                                continue;
                            }
                            test = over > -slack || rel < slack || 1.0 - rel < slack;
                            if rel > len {
                                rel = if over < 1.0 - rel { len } else { 0.0 };
                            }
                            let k = rel * ilen;
                            if grad {
                                blend(&mut col, c1, ti(k * 255.0) as u32);
                            }
                            if fade {
                                al = ti(al as f32 * k * k) as u32;
                            }
                        }
                        // Squared distance in 1/256 px^2, stepped with two adds.
                        let mut dx = p as f32 + 0.5 - cx;
                        let mut d2 = ti((dx * dx + dyy) * 256.0);
                        let mut dd2 = ti(dx * 512.0) + 256;
                        if !test {
                            for d in &mut row[p..q] {
                                let k = if d2 > fi && d2 < fo {
                                    256
                                } else {
                                    (128 - (((d2 - re2) * ke).max((rn2 - d2) * kn) >> 16)).clamp(0, 256)
                                };
                                if k > 0 {
                                    blend(d, col, (k as u32 * al) >> 8);
                                }
                                d2 += dd2;
                                dd2 += 512;
                            }
                        } else {
                            for d in &mut row[p..q] {
                                // Clockwise of d0, and not yet clockwise of d1.
                                let (m, n) = (o0 - dx * d0.1 >= 0.0, o1 - dx * d1.1 < 0.0);
                                if if kind == Sector::Narrow { m && n } else { m || n } {
                                    let k = (128 - (((d2 - re2) * ke).max((rn2 - d2) * kn) >> 16)).clamp(0, 256);
                                    if k > 0 {
                                        blend(d, col, (k as u32 * al) >> 8);
                                    }
                                }
                                dx += 1.0;
                                d2 += dd2;
                                dd2 += 512;
                            }
                        }
                        p = q;
                    }
                }
            }
        }
        Op::Capsule { x0, y0: py0, x1, y1: py1, r } => {
            for y in y0..y1 {
                let base = (y - by) as usize * W;
                let fy = y as f32 + 0.5;
                let row = &mut px[base..base + W];
                let (dx, dy) = (x1 - x0, py1 - py0);
                let l2 = dx * dx + dy * dy;
                let il = if l2 > 1e-6 { 1.0 / l2 } else { 0.0 };
                // Narrow the span on steep lines.
                let ro = r + 1.0;
                let (mut xa, mut xb) = (x0.min(x1) - ro, x0.max(x1) + ro);
                if dy.abs() > 1e-3 && l2 > 64.0 {
                    let xm = x0 + dx * (fy - py0) / dy;
                    let ext = ro * fsqrt(l2) / dy.abs() + 1.0;
                    xa = xa.max(xm - ext);
                    xb = xb.min(xm + ext);
                }
                let (a, b) = clip(xa, xb + 1.0);
                for (x, d) in row.iter_mut().enumerate().take(b).skip(a) {
                    let px_ = x as f32 + 0.5 - x0;
                    let py_ = fy - py0;
                    let t = ((px_ * dx + py_ * dy) * il).clamp(0.0, 1.0);
                    let (ex, ey) = (px_ - dx * t, py_ - dy * t);
                    let k = cov(fsqrt(ex * ex + ey * ey) - r);
                    if k > 0 {
                        blend(d, c.color, (k * al) >> 8);
                    }
                }
            }
        }
        Op::RRect {
            x: rx,
            y: ry,
            w,
            h,
            r,
            stroke,
        } => {
            for y in y0..y1 {
                let base = (y - by) as usize * W;
                let fy = y as f32 + 0.5;
                let row = &mut px[base..base + W];
                let (hx, hy) = (w * 0.5, h * 0.5);
                let (cx, cy) = (rx + hx, ry + hy);
                let qy = (fy - cy).abs() - (hy - r);
                let sdy = qy - r;
                if sdy > 0.5 {
                    continue;
                }
                // Inset of a circle of radius `rr` on this row.
                let inset = |rr: f32| -> f32 {
                    if qy <= 0.0 {
                        return r - rr;
                    }
                    let t = rr * rr - qy * qy;
                    if t > 0.0 {
                        r - fsqrt(t)
                    } else {
                        1e5
                    }
                };
                let i0 = inset(r + 0.6).min(r);
                // Where the edge treatment ends: solid fill, or hollow stroke.
                let i1 = inset(r - stroke - 0.6).min(hx);
                let (a, b) = clip(rx + i0 - 0.5, rx + w - i0 + 1.5);
                let (m0, m1) = if i1 < hx - 1.0 && sdy < -0.5 - stroke {
                    clip(rx + i1 + 1.0, rx + w - i1)
                } else {
                    (a, a)
                };
                let (m0, m1) = if m1 > m0 { (m0.clamp(a, b), m1.clamp(a, b)) } else { (a, a) };
                if stroke == 0.0 {
                    fill(&mut row[m0..m1], c.color, al);
                }
                let k2 = 0.5 / r.max(0.5);
                let rf = r * r;
                for (s, e) in [(a, m0), (m1.max(a), b)] {
                    for (x, d) in row.iter_mut().enumerate().take(e).skip(s) {
                        let ax = (x as f32 + 0.5 - cx).abs();
                        let qx = ax - (hx - r);
                        let mut sd = if qx <= 0.0 || qy <= 0.0 {
                            sdy.max(ax - hx)
                        } else {
                            (qx * qx + qy * qy - rf) * k2
                        };
                        if stroke > 0.0 {
                            sd = (sd + stroke * 0.5).abs() - stroke * 0.5;
                        }
                        let k = cov(sd);
                        if k > 0 {
                            blend(d, c.color, (k * al) >> 8);
                        }
                    }
                }
            }
        }
        Op::Glyph { face, g, x, y: gy } => {
            for y in y0..y1 {
                let base = (y - by) as usize * W;
                let fy = y as f32 + 0.5;
                let row = &mut px[base..base + W];
                let f = font(face);
                let g = f.glyph(g);
                let _ = fy;
                let sy = y - gy;
                if sy < 0 || sy >= g.h as i32 {
                    continue;
                }
                let src = &f.data[g.off as usize + sy as usize * g.w as usize..][..g.w as usize];
                let a = x.max(bx0);
                let b = (x + g.w as i32).min(bx1);
                for xx in a..b {
                    let k = src[(xx - x) as usize] as u32;
                    if k > 0 {
                        blend(&mut row[xx as usize], c.color, ((k + (k >> 7)) * al) >> 8);
                    }
                }
            }
        }
        Op::Sdf {
            face,
            g,
            x: gx,
            y: gy,
            k,
            lo,
            inv,
        } => {
            for y in y0..y1 {
                let base = (y - by) as usize * W;
                let fy = y as f32 + 0.5;
                let row = &mut px[base..base + W];
                let f = font(face);
                let g = f.glyph(g);
                let (gw, gh) = (g.w as i32, g.h as i32);
                let data = &f.data[g.off as usize..][..(gw * gh) as usize];
                let ik = 1.0 / k;
                let sy = (fy - gy) * ik - 0.5;
                let iy = floor(sy) as i32;
                if iy < 0 || iy >= gh - 1 {
                    continue;
                }
                let fyq = ((sy - iy as f32) * 256.0) as i32;
                let r0 = &data[(iy * gw) as usize..][..gw as usize];
                let r1 = &data[((iy + 1) * gw) as usize..][..gw as usize];
                let (a, b) = clip(gx.max(0.0), gx + gw as f32 * k + 1.0);
                let step = (ik * 65536.0) as i32;
                let mut sx = (((a as f32 + 0.5 - gx) * ik - 0.5) * 65536.0) as i32;
                let lo_i = (lo * 256.0) as i32;
                let inv_i = (inv * 256.0) as i32;
                // Where the field is far below the edge, its slope bound says
                // how many output pixels can be skipped outright.
                let floor_v = lo as i32 - 32;
                let skip_k = (k * f.spread * (256.0 / 127.0)) as i32;
                let mut xo = a;
                while xo < b {
                    let ix = sx >> 16;
                    if ix < 0 || ix >= gw - 1 {
                        if ix >= gw - 1 {
                            break;
                        }
                        xo += 1;
                        sx += step;
                        continue;
                    }
                    let i = ix as usize;
                    let t0 = r0[i] as i32;
                    if t0 < floor_v {
                        let n = (((floor_v - t0) * skip_k) >> 8) + 1;
                        xo += n as usize;
                        sx += step * n;
                        continue;
                    }
                    let fx = (sx >> 8) & 255;
                    let t = t0 * (256 - fx) + r0[i + 1] as i32 * fx;
                    let u = r1[i] as i32 * (256 - fx) + r1[i + 1] as i32 * fx;
                    let e = ((t * (256 - fyq) + u * fyq) >> 8) - lo_i; // 8.8 field
                    if e > 0 {
                        let cv = ((e >> 2) * inv_i >> 14).min(256);
                        // Smoothstep the ramp.
                        let cv = (cv * cv * (768 - 2 * cv)) >> 16;
                        if cv > 0 {
                            blend(&mut row[xo], c.color, (cv as u32 * al) >> 8);
                        }
                    }
                    xo += 1;
                    sx += step;
                }
            }
        }
    }
}
