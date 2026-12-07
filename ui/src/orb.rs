//! The liquid-light glass sphere that lives behind every screen.
//!
//! Shaded at half resolution and upscaled per band. All per-frame cost that can
//! be expressed as a 1-D function (wave profiles, colour ramps, falloffs, lens
//! and rim) is baked into small tables in `prepare`, so the inner loop is only
//! integer adds, multiplies and table reads.

use crate::fluid::{Waves, COLS};
use crate::math::*;
use crate::raster::{BAND, H, W};

const LW: usize = W / 2 + 4;
const LH: usize = BAND / 2 + 1;
// Crest falloff, indexed by signed distance in quarter units. Sized so that the
// clamped wave height plus any lensed position stays in range unchecked.
const TAIL: usize = 4352;
const TAIL0: i32 = 2176;
const UN: usize = 512;
const RN: usize = 1024;

pub struct LowBuf {
    pub px: Box<[u32]>,
    /// Band start whose first row is already in the last row of `px`
    pub next: usize,
    pub span: (usize, usize),
}
/// The vector kernels may read one quad past the last row.
pub const LOW_LEN: usize = LW * LH + 8;
impl LowBuf {
    pub fn new() -> Self {
        Self { px: vec![0; LOW_LEN].into_boxed_slice(), next: usize::MAX, span: (0, 0) }
    }
}
impl Default for LowBuf {
    fn default() -> Self {
        Self::new()
    }
}

/// Colours use two thirds of full scale and the falloff 7 bits, so three sheets
/// can be summed in 16-bit lanes without overflow.
#[derive(Clone, Copy, Default)]
#[repr(C)]
struct WaveCol {
    rb: u32,
    g: u16,
    /// TAIL0 - crest height
    k: u16,
}

#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub a: Rgb,
    pub b: Rgb,
    pub c: Rgb,
    pub rim: Rgb,
    pub accent: Rgb,
}
impl Palette {
    pub fn mix(&self, o: &Palette, t: f32) -> Palette {
        Palette {
            a: self.a.mix(o.a, t),
            b: self.b.mix(o.b, t),
            c: self.c.mix(o.c, t),
            rim: self.rim.mix(o.rim, t),
            accent: self.accent.mix(o.accent, t),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Uniforms {
    pub cx: f32,
    pub cy: f32,
    pub radius: f32,
    /// Crest height in sphere units, +180 bottom … -180 top
    pub level: f32,
    /// Tilt in turns
    pub tilt: f32,
    pub amp: f32,
    /// Distance between the three sheets
    pub spread: f32,
    pub power: f32,
    pub rim: f32,
    pub glow: f32,
    pub dim: f32,
    pub pal: Palette,
}

/// What the UI sets each frame.
#[derive(Clone, Copy, Debug)]
pub struct Scene {
    pub u: Uniforms,
    pub phase: f32,
    /// Height added to each sheet, and how far its ripples have drifted
    pub waves: Waves,
    pub flow: f32,
}
impl Default for Scene {
    fn default() -> Self {
        Self::new()
    }
}
impl Scene {
    pub const fn new() -> Self {
        Self {
            u: Uniforms {
                cx: 180.0,
                cy: 180.0,
                radius: 176.0,
                level: 60.0,
                tilt: 0.0,
                amp: 18.0,
                spread: 22.0,
                power: 1.0,
                rim: 1.0,
                glow: 0.5,
                dim: 1.0,
                pal: crate::theme::IDLE,
            },
            phase: 0.0,
            waves: [[0.0; COLS]; 3],
            flow: 0.0,
        }
    }
}

pub struct Orb {
    u: Uniforms,
    phase: f32,
    /// The three sheets side by side, so one pointer serves them all
    waves: Box<[[WaveCol; 3]; UN]>,
    tail: Box<[u8; TAIL]>,
    /// lens << 19 | mask*3 << 9 | rim
    rad: Box<[u32; RN]>,
    tone0: Box<[u8; 1024]>,
    tone: Box<[u8; 1024]>,
    rad_key: (i32, i32, i32),
    tone_key: i32,
    ca: [i32; 3],
    cb: [i32; 3],
    /// Rows whose liquid coordinate stays above this are unlit inside
    dark_v: f32,
    /// Radius (sphere units) below which the rim contributes nothing
    rim_r: f32,
}

impl Default for Orb {
    fn default() -> Self {
        Self::new()
    }
}

/// Heap array without a stack temporary; threads here have small stacks.
fn boxed<T: Clone, const N: usize>(v: T) -> Box<[T; N]> {
    vec![v; N].into_boxed_slice().try_into().ok().unwrap()
}

impl Orb {
    pub fn new() -> Self {
        let mut tail = boxed::<u8, TAIL>(0);
        for (i, t) in tail.iter_mut().enumerate() {
            let d = (i as i32 - TAIL0) as f32 / 4.0;
            let v = if d < 0.0 {
                0.80 * exp(d / 2.4) + 0.20 * exp(d / 26.0)
            } else {
                0.52 * exp(-d / 9.0) + 0.34 * exp(-d / 46.0) + 0.14 * exp(-d / 150.0)
            };
            *t = (v * 127.0) as u8;
        }
        let mut tone0 = boxed::<u8, 1024>(0);
        for (i, t) in tone0.iter_mut().enumerate() {
            *t = (255.0 * (1.0 - exp(-(i as f32) / 185.0))) as u8;
        }
        Self {
            u: Scene::new().u,
            phase: 0.0,
            waves: boxed([WaveCol::default(); 3]),
            tail,
            rad: boxed(0),
            tone: tone0.clone(),
            tone0,
            rad_key: (-1, 0, 0),
            tone_key: 255,
            ca: [0; 3],
            cb: [0; 3],
            dark_v: -1e9,
            rim_r: 0.0,
        }
    }

    /// Bake this frame's tables. Call once per frame before any band.
    pub fn prepare(&mut self, s: &Scene) {
        self.u = s.u;
        self.phase = s.phase;
        let t0 = crate::raster::tick();
        self.prepare_inner(&s.waves, s.flow);
        crate::raster::prof(13, t0);
    }
    fn prepare_inner(&mut self, waves: &Waves, flow: f32) {
        let u = self.u;
        let key = ((u.radius * 3.0) as i32, (u.rim * 24.0) as i32, (u.glow * 16.0) as i32);
        if key != self.rad_key {
            self.rad_key = key;
            let ik = u.radius.max(16.0) / 180.0;
            let mut rim_from = RN;
            for (i, r) in self.rad.iter_mut().enumerate() {
                let rn = crate::raster::fsqrt((i as f32 + 0.5) * 64.0);
                let q = rn * (1.0 / 180.0);
                let z = crate::raster::fsqrt((1.0 - q * q).max(0.0));
                let edge = (180.0 - rn) * ik; // px inside the rim
                let inside = clamp01(edge * 0.625);
                // Refraction: the liquid bends toward the limb.
                let lens = ((0.80 + 0.42 * (1.0 - z)) * 256.0) as u32;
                // Darken slightly towards the limb so the rim light pops.
                let shade = 0.55 + 0.45 * z;
                let mask = (inside * shade * 768.0) as u32;
                let e = edge - 1.6;
                let e2 = e * e;
                let fres = if edge > 0.0 && q > 0.8 {
                    let q2 = q * q;
                    let q8 = q2 * q2 * q2 * q2;
                    q8 * q8 * q8 * q2 * 0.40
                } else {
                    0.0
                };
                let line = if e2 < 400.0 { exp(-e2 * (1.0 / 2.6)) * 0.95 + exp(-e2 * (1.0 / 60.0)) * 0.20 } else { 0.0 };
                let halo = if edge < 0.0 && rn < 250.0 { exp(edge * 0.0625) * 0.30 * u.glow * smooth((250.0 - rn) / 70.0) } else { 0.0 };
                let mut rim = (((fres + line) * u.rim + halo) * 256.0).min(400.0) as u32;
                if rim < 6 {
                    rim = 0;
                } else {
                    rim_from = rim_from.min(i);
                }
                *r = lens << 19 | mask.min(768) << 9 | rim;
            }
            self.rim_r = (rim_from as f32 * 64.0).sqrt() - 1.0;
            // Guarantee the last entry is black so space stays black.
            self.rad[RN - 1] = 0;
        }
        let dk = (u.dim.clamp(0.0, 1.0) * 256.0) as i32;
        if dk != self.tone_key {
            self.tone_key = dk;
            for (t, s) in self.tone.iter_mut().zip(self.tone0.iter()) {
                *t = ((*s as i32 * dk) >> 8) as u8;
            }
        }
        let ph = self.phase;
        let p = &u.pal;
        // Per sheet: frequencies (periods over 512 px), speeds, colours.
        let spec: [(f32, f32, f32, f32, f32, f32, Rgb, Rgb, f32); 3] = [
            (1.15, 0.11, 2.3, -0.17, 0.00, -1.0, p.b, p.c, 0.62),
            (0.95, -0.13, 1.9, 0.21, 0.37, 0.15, p.c, p.a, 0.80),
            (1.30, 0.17, 2.7, -0.12, 0.71, 1.0, p.a, p.b, 1.0),
        ];
        let mut top = 1e9f32;
        for (k, (f1, s1, f2, s2, off, sp, c0, c1, gain)) in spec.into_iter().enumerate() {
            let tab = &mut self.waves;
            let g = gain * u.power * (2.0 / 3.0);
            let base = u.level + sp * u.spread;
            let (kf, off2, off3) = (k as f32, off * 2.0, off * 3.0);
            let (h0, sh0) = (ph * (0.08 + 0.03 * kf), ph * 0.19 * (1.0 - 0.6 * kf));
            // Front sheets are carried along further than the ones behind.
            let drift = flow * (0.55 + 0.30 * kf);
            let (p1, p2) = (ph * s1 + off - drift * f1 * 0.5, ph * s2 + off2 - drift * f2 * 0.5);
            let wv = &waves[k];
            let height = |i: usize| {
                let t = i as f32 * (1.0 / UN as f32);
                let w = sin1(t * f1 + p1) * 0.68 + sin1(t * f2 + p2) * 0.32;
                (base + w * u.amp + wv[(i / 8).min(COLS - 1)]) * 4.0
            };
            let mut fa = height(0);
            top = top.min(fa);
            for i in (0..UN).step_by(8) {
                let t = i as f32 * (1.0 / UN as f32);
                let hue = 0.5 + 0.5 * sin1(t * 1.1 - h0 + off);
                let shimmer = 0.72 + 0.28 * sin1(t * 1.7 + sh0 + off3);
                let c = c0.mix(c1, hue).mul(g * shimmer);
                let fb = height(i + 8);
                top = top.min(fb);
                // Fixed point from here; float-to-int conversions are slow.
                let (f8, df8) = ((fa.clamp(-1200.0, 1200.0) * 256.0) as i32, ((fb.clamp(-1200.0, 1200.0) - fa.clamp(-1200.0, 1200.0)) * 32.0) as i32);
                let (cr, cg, cb) = ((c.0 * 256.0) as u32, (c.1 * 256.0) as u32, (c.2 * 256.0) as u32);
                // Ordered offsets hide the reduced colour resolution.
                const O: [u32; 8] = [15, 143, 79, 207, 49, 177, 113, 241];
                for (j, o) in O.iter().enumerate() {
                    let q = |v: u32| ((v + o) >> 8).min(172);
                    let f = (f8 + df8 * j as i32) >> 8;
                    tab[i + j][k] = WaveCol { rb: q(cr) << 16 | q(cb), g: q(cg) as u16, k: (TAIL0 - f) as u16 };
                }
                fa = fb;
            }
        }
        // Above the highest crest the glow has decayed to nothing after this far.
        self.dark_v = top * 0.25 - 92.0;
        let ra = p.rim;
        let rb = p.b.mix(p.rim, 0.35);
        self.ca = [ra.0 as i32, ra.1 as i32, ra.2 as i32];
        self.cb = [rb.0 as i32, rb.1 as i32, rb.2 as i32];
    }

    /// Shade the rows of a band into `px` (full-resolution, 8-bit channels).
    pub fn shade_band(&self, by: usize, bx0: usize, bx1: usize, low: &mut LowBuf, px: &mut [u32]) {
        debug_assert!(by + BAND <= H);
        let i0 = bx0 / 2;
        let i1 = (bx1 / 2 + 1).min(LW);
        let t0 = crate::raster::tick();
        // The last row of the previous band is the first row of this one.
        let mut from = 0;
        if low.next == by {
            // Bands narrow or widen: only reuse what was actually shaded.
            if low.span.0 <= i0 && low.span.1 >= i1 {
                low.px.copy_within((LH - 1) * LW + i0..(LH - 1) * LW + i1, i0);
                from = 1;
            }
        }
        low.next = by + BAND;
        low.span = (i0, i1);
        for j in from..LH {
            let y = (by + j * 2) as f32;
            self.shade_row(y, i0, i1, &mut low.px[j * LW..(j + 1) * LW]);
        }
        crate::raster::prof(0, t0);
        let t0 = crate::raster::tick();
        // 2x bilinear, SWAR on packed channels.
        let n = i1.min(W / 2) - i0;
        for row in 0..BAND {
            let l = row / 2;
            let a = &low.px[l * LW + i0..];
            let dst = &mut px[row * W + i0 * 2..][..n * 2];
            let b = &low.px[((l + 1) * LW + i0).min(LOW_LEN - 8)..];
            up(dst, a, (row & 1 == 1).then_some(b), n);
        }
        crate::raster::prof(1, t0);
    }

    #[inline(never)]
    #[cfg_attr(target_arch = "xtensa", link_section = ".iram1.orb")]
    fn shade_row(&self, y: f32, i0: usize, i1: usize, out: &mut [u32]) {
        let u = &self.u;
        let k = 180.0 / u.radius.max(16.0); // sphere units per px
        let yf = (y - u.cy) * k;
        let i1 = i1.min(LW);
        // Only the part of the row that can be lit.
        let h2 = 254.0 * 254.0 - yf * yf;
        if h2 <= 0.0 {
            out[i0..i1].fill(0);
            return;
        }
        let half = h2.sqrt() / k;
        let a = (((u.cx - half) * 0.5).ceil().max(i0 as f32) as usize).min(i1);
        let e = (((u.cx + half) * 0.5).floor().max(0.0) as usize + 1).clamp(a, i1);
        out[i0..a].fill(0);
        out[e..i1].fill(0);

        let (c, s) = (sin1(u.tilt + 0.25), sin1(u.tilt));
        let xf = (a as f32 * 2.0 - u.cx) * k;
        let step = 2.0 * k;
        // Q12 sphere units, stepped per pixel.
        let mut x = (xf * 4096.0) as i32;
        let dx = (step * 4096.0) as i32;
        let mut uu = ((xf * c - yf * s) * 4096.0) as i32;
        let du = (step * c * 4096.0) as i32;
        let mut vv = ((xf * s + yf * c) * 4096.0) as i32;
        let dv = (step * s * 4096.0) as i32;
        let yq = (yf * 16.0) as i32;
        let yy = yq * yq;
        let lit_y = yq * 181;

        // Split the row: limb (rim light, full density) | interior | limb.
        let inner2 = self.rim_r * self.rim_r - yf * yf;
        let (ia, ib) = if inner2 > 400.0 {
            let h = inner2.sqrt() / k;
            let ia = (((u.cx - h) * 0.5).ceil().max(a as f32) as usize).min(e);
            let ib = (((u.cx + h) * 0.5).floor().max(0.0) as usize).clamp(ia, e);
            // The interior works on pairs.
            (ia, ia + (ib - ia & !1))
        } else {
            (e, e)
        };
        // Is the interior of this row entirely above the liquid?
        let vhi = {
            let x1 = xf + (e - a) as f32 * step;
            let (va, vb) = (xf * s + yf * c, x1 * s + yf * c);
            va.max(vb)
        };
        let dark = if vhi > 0.0 { vhi * 1.22 } else { vhi * 0.80 } < self.dark_v;

        let px = Px {
            yy,
            lit_y,
            dark,
            ca: self.ca,
            cb: self.cb,
            w: self.waves.as_ptr(),
            tail: self.tail.as_ptr(),
            tone: self.tone.as_ptr(),
            rad: self.rad.as_ptr(),
            _o: std::marker::PhantomData,
        };
        // Near the poles the limb varies along y only: half density is enough.
        if yf * yf > 0.62 * 180.0 * 180.0 {
            let mut p = sample(&px, x, uu, vv);
            for o in out[a..e].chunks_mut(2) {
                x += dx * 2;
                uu += du * 2;
                vv += dv * 2;
                let q = sample(&px, x, uu, vv);
                o[0] = p;
                if let Some(o) = o.get_mut(1) {
                    *o = avg(p, q);
                }
                p = q;
            }
            return;
        }
        macro_rules! limb {
            ($range:expr) => {
                for o in &mut out[$range] {
                    *o = sample(&px, x, uu, vv);
                    x += dx;
                    uu += du;
                    vv += dv;
                }
            };
        }
        limb!(a..ia);
        if ib > ia {
            let n = (ib - ia) as i32;
            if dark {
                out[ia..ib].fill(0);
                x += dx * n;
                uu += du * n;
                vv += dv * n;
            } else {
                run(&px, &mut out[ia..=ib], n as usize / 2, [x, uu, vv], [dx * 2, du * 2, dv * 2]);
                x += dx * n;
                uu += du * n;
                vv += dv * n;
            }
        }
        limb!(ib..e);
    }
}

struct Px<'a> {
    yy: i32,
    lit_y: i32,
    dark: bool,
    ca: [i32; 3],
    cb: [i32; 3],
    w: *const [WaveCol; 3],
    tail: *const u8,
    tone: *const u8,
    rad: *const u32,
    _o: std::marker::PhantomData<&'a Orb>,
}

#[inline(always)]
unsafe fn sheets(w: *const [WaveCol; 3], tail: *const u8, vq: i32) -> (u32, u32) {
    let t = tail.offset(vq as isize);
    let w = w as *const WaveCol;
    let a = *t.add((*w).k as usize) as u32;
    let b = *t.add((*w.add(1)).k as usize) as u32;
    let c = *t.add((*w.add(2)).k as usize) as u32;
    (
        (*w).rb * a + (*w.add(1)).rb * b + (*w.add(2)).rb * c,
        (*w).g as u32 * a + (*w.add(1)).g as u32 * b + (*w.add(2)).g as u32 * c,
    )
}

/// `n` pairs well inside the limb: no rim, no mask test, no clamps needed. Every
/// other pixel is shaded, the rest interpolated. `out` holds 2n + 1 pixels.
#[cfg(target_arch = "xtensa")]
#[inline(always)]
fn run(p: &Px, out: &mut [u32], n: usize, s: [i32; 3], d: [i32; 3]) {
    use crate::simd::*;
    let o = OrbRun {
        x: s[0],
        uu: s[1],
        vv: s[2],
        dx: d[0],
        du: d[1],
        dv: d[2],
        yy: p.yy,
        rad: p.rad,
        tail: p.tail,
        w: p.w as *const u8,
        tone: p.tone,
        centre: 256 << 14,
    };
    // SAFETY: 2n + 1 words available; table bounds as documented on `sample`,
    // and r < rim_r < 180 keeps the radial index in range.
    unsafe {
        knob_orb_run(out.as_mut_ptr(), n as u32, &o);
        let mut q = out.as_mut_ptr();
        let end = q.add(n * 2);
        while q != end {
            *q.add(1) = avg(*q, *q.add(2));
            q = q.add(2);
        }
    }
}
#[cfg(not(target_arch = "xtensa"))]
fn run(p: &Px, out: &mut [u32], n: usize, s: [i32; 3], d: [i32; 3]) {
    for i in 0..=n {
        let k = i as i32;
        out[i * 2] = interior(p, s[0] + d[0] * k, s[1] + d[1] * k, s[2] + d[2] * k);
    }
    for i in 0..n {
        out[i * 2 + 1] = avg(out[i * 2], out[i * 2 + 2]);
    }
}

/// Sample well inside the limb: no rim, no mask test, no clamps needed.
#[cfg(not(target_arch = "xtensa"))]
#[inline(always)]
fn interior(p: &Px, x: i32, uu: i32, vv: i32) -> u32 {
    let xq = x >> 8;
    // SAFETY: as in `sample`; additionally r < rim_r < 180 keeps `ri` in range
    // and three 16-bit lanes times mask <= 768 stay below the 1024-entry table.
    unsafe {
        let rd = *p.rad.add(((xq * xq + p.yy) as u32 >> 14) as usize);
        let lens = (rd >> 19) as i32;
        let mask = (rd >> 9) & 0x3ff;
        let ui = (((uu >> 6) * lens + (256 << 14)) as u32 >> 14) as usize;
        let (rb, gg) = sheets(p.w.add(ui), p.tail, ((vv >> 6) * lens) >> 12);
        let r = *p.tone.add((((rb >> 16) * mask) >> 16) as usize) as u32;
        let g = *p.tone.add(((gg * mask) >> 16) as usize) as u32;
        let b = *p.tone.add((((rb & 0xffff) * mask) >> 16) as usize) as u32;
        r << 16 | g << 8 | b
    }
}

/// One half-resolution sample at the limb, with the rim light.
#[inline(always)]
fn sample(p: &Px, x: i32, uu: i32, vv: i32) -> u32 {
    let Px { yy, lit_y, dark, ca, cb, tail, tone, rad, w, .. } = *p;
    let xq = x >> 8;
    // SAFETY: `ri` and tone indices are clamped. Inside the mask the
    // position is within 180 sphere units, lens <= 1.22, so |u| <= 220
    // (table 512, centred on 256) and |v| <= 880 quarter units; stored
    // crest offsets lie in 976..=3376, keeping tail indices in range.
    unsafe {
        let ri = (((xq * xq + yy) as u32) >> 14).min(RN as u32 - 1) as usize;
        let rd = *rad.add(ri);
        let mask = (rd >> 9) & 0x3ff;
        let (mut r, mut g, mut b) = (0u32, 0u32, 0u32);
        if mask > 0 && !dark {
            let lens = (rd >> 19) as i32;
            // Centre the table before the shift; folding a +2048 byte
            // offset into the address is an Xtensa LLVM selection bug.
            let ui = (((uu >> 6) * lens + (256 << 14)) as u32 >> 14) as usize;
            let vq = ((vv >> 6) * lens) >> 12;
            debug_assert!(ui < UN);
            let (rb, gg) = sheets(w.add(ui), tail, vq);
            r = ((rb >> 16) * mask) >> 16;
            g = (gg * mask) >> 16;
            b = ((rb & 0xffff) * mask) >> 16;
        }
        let rim = (rd & 0x1ff) as i32;
        if rim > 0 {
            // -256..256 toward the key light
            let l = (((-(xq * 181) - lit_y) >> 12) * 364) >> 8;
            let ka = (rim * (l + 90).clamp(0, 300)) >> 8;
            let kb = (rim * (40 - l).clamp(0, 300)) * 3 >> 10;
            r += ((ka * ca[0] + kb * cb[0]) >> 8) as u32;
            g += ((ka * ca[1] + kb * cb[1]) >> 8) as u32;
            b += ((ka * ca[2] + kb * cb[2]) >> 8) as u32;
        }
        let r = *tone.add(r.min(1023) as usize) as u32;
        let g = *tone.add(g.min(1023) as usize) as u32;
        let b = *tone.add(b.min(1023) as usize) as u32;
        r << 16 | g << 8 | b
    }
}

#[cfg(target_arch = "xtensa")]
#[inline(always)]
fn up(dst: &mut [u32], a: &[u32], b: Option<&[u32]>, n: usize) {
    use crate::simd::*;
    // SAFETY: windows are multiples of 8 output pixels and 16-byte aligned; the
    // low buffer is padded for the trailing quad read.
    unsafe {
        match b {
            None => knob_up_even(dst.as_mut_ptr(), a.as_ptr(), n as u32 / 4, &HALF),
            Some(b) => knob_up_odd(dst.as_mut_ptr(), a.as_ptr(), b.as_ptr(), n as u32 / 4, &HALF),
        }
    }
}
#[cfg(not(target_arch = "xtensa"))]
fn up(dst: &mut [u32], a: &[u32], b: Option<&[u32]>, n: usize) {
    let at = |i: usize| match b {
        None => a[i],
        Some(b) => avg(a[i], b[i]),
    };
    for i in 0..n {
        dst[i * 2] = at(i);
        dst[i * 2 + 1] = avg(at(i), at(i + 1));
    }
}

#[inline(always)]
fn avg(a: u32, b: u32) -> u32 {
    (a & b) + (((a ^ b) & 0x00fe_fefe) >> 1)
}
