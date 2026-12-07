//! Bakes Outfit into two kinds of atlases:
//!  * plain 8-bit coverage bitmaps for small text
//!  * a signed distance field for display text that is scaled, morphed and
//!    blur-revealed at runtime
use std::{env, fs, path::Path};

fn charset() -> Vec<char> {
    let mut v: Vec<char> = (0x20u32..0x7f).filter_map(char::from_u32).collect();
    v.extend((0xa0u32..0x180).filter_map(char::from_u32));
    v.extend("–—‘’“”•…−→←↑↓Δ".chars());
    v.sort();
    v.dedup();
    v
}

struct G { ch: u32, adv: f32, x: i16, y: i16, w: u16, h: u16, off: u32 }

fn write(out: &Path, name: &str, size: f32, ascent: f32, spread: f32, gs: &[G], data: &[u8]) {
    let mut b = Vec::new();
    for f in [size, ascent, spread] { b.extend(f.to_le_bytes()); }
    b.extend((gs.len() as u32).to_le_bytes());
    for g in gs {
        b.extend(g.ch.to_le_bytes());
        b.extend(g.adv.to_le_bytes());
        b.extend(g.x.to_le_bytes());
        b.extend(g.y.to_le_bytes());
        b.extend(g.w.to_le_bytes());
        b.extend(g.h.to_le_bytes());
        b.extend(g.off.to_le_bytes());
    }
    b.extend(data);
    fs::write(out.join(name), b).unwrap();
}

/// Squared euclidean distance transform, one dimension (Felzenszwalb).
fn edt1(f: &[f32], d: &mut [f32]) {
    let n = f.len();
    let (mut v, mut z) = (vec![0usize; n], vec![0f32; n + 1]);
    let mut k = 0;
    z[0] = f32::NEG_INFINITY;
    z[1] = f32::INFINITY;
    for q in 1..n {
        loop {
            let p = v[k];
            let s = ((f[q] + (q * q) as f32) - (f[p] + (p * p) as f32)) / (2.0 * (q as f32 - p as f32));
            if s <= z[k] && k > 0 { k -= 1; continue; }
            k += 1;
            v[k] = q;
            z[k] = s;
            z[k + 1] = f32::INFINITY;
            break;
        }
    }
    k = 0;
    for q in 0..n {
        while z[k + 1] < q as f32 { k += 1; }
        let p = v[k];
        d[q] = (q as f32 - p as f32).powi(2) + f[p];
    }
}

fn edt(mask: &[bool], w: usize, h: usize) -> Vec<f32> {
    let mut g: Vec<f32> = mask.iter().map(|&m| if m { 0.0 } else { 1e9 }).collect();
    let (mut col, mut dst) = (vec![0.0; h], vec![0.0; h]);
    for x in 0..w {
        for y in 0..h { col[y] = g[y * w + x]; }
        edt1(&col, &mut dst);
        for y in 0..h { g[y * w + x] = dst[y]; }
    }
    let mut row = vec![0.0; w];
    for y in 0..h {
        edt1(&g[y * w..(y + 1) * w], &mut row);
        g[y * w..(y + 1) * w].copy_from_slice(&row);
    }
    g.iter().map(|v| v.sqrt()).collect()
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=fonts");
    let out = env::var("OUT_DIR").unwrap();
    let out = Path::new(&out);
    let load = |n: &str| {
        let d = fs::read(format!("fonts/{n}")).unwrap();
        fontdue::Font::from_bytes(d, fontdue::FontSettings::default()).unwrap()
    };
    let (w300, w400, w500) = (load("Outfit-300.ttf"), load("Outfit-400.ttf"), load("Outfit-500.ttf"));

    for (name, font, size) in [
        ("t13.bin", &w500, 13.5f32),
        ("t16.bin", &w400, 17.0),
        ("t20.bin", &w400, 21.0),
        ("t26.bin", &w300, 27.0),
    ] {
        let (mut gs, mut data) = (vec![], vec![]);
        for ch in charset() {
            if ch != ' ' && font.lookup_glyph_index(ch) == 0 { continue; }
            let (m, bmp) = font.rasterize(ch, size);
            gs.push(G { ch: ch as u32, adv: m.advance_width, x: m.xmin as i16,
                y: -(m.ymin + m.height as i32) as i16, w: m.width as u16, h: m.height as u16, off: data.len() as u32 });
            data.extend(bmp);
        }
        let asc = font.horizontal_line_metrics(size).unwrap().ascent;
        write(out, name, size, asc, 0.0, &gs, &data);
    }

    // Distance field: rasterise at 8x, transform, downsample.
    let sin: Vec<u8> = (0..1025).flat_map(|i| ((i as f64 / 1024.0 * std::f64::consts::TAU).sin() as f32).to_le_bytes()).collect();
    fs::write(out.join("sin.bin"), sin).unwrap();

    const SS: usize = 8;
    let (size, spread) = (56.0f32, 6.0f32);
    let w200 = load("Outfit-200.ttf");
    for (name, font) in [("sdf.bin", &w300), ("sdfthin.bin", &w200)] {
        let (mut gs, mut data) = (vec![], vec![]);
        for cp in (0x20u32..0x7f).chain([0xb0, 0xb7, 0x2026, 0x2212]) {
            let ch = char::from_u32(cp).unwrap();
            if ch != ' ' && font.lookup_glyph_index(ch) == 0 { continue; }
            let (m, bmp) = font.rasterize(ch, size * SS as f32);
            let adv = m.advance_width / SS as f32;
            if m.width == 0 {
                gs.push(G { ch: cp, adv, x: 0, y: 0, w: 0, h: 0, off: data.len() as u32 });
                continue;
            }
            let pad = spread as usize + 1;
            // Align the supersampled bitmap to the low-res pixel grid.
            let left = m.xmin.div_euclid(SS as i32);
            let top = -(m.ymin + m.height as i32);
            let topc = top.div_euclid(SS as i32);
            let (ox, oy) = ((m.xmin - left * SS as i32) as usize, (top - topc * SS as i32) as usize);
            let w = (m.width + ox).div_ceil(SS) + pad * 2;
            let h = (m.height + oy).div_ceil(SS) + pad * 2;
            let (bw, bh) = (w * SS, h * SS);
            let mut ins = vec![false; bw * bh];
            for y in 0..m.height { for x in 0..m.width {
                ins[(y + oy + pad * SS) * bw + x + ox + pad * SS] = bmp[y * m.width + x] > 127;
            } }
            let outs: Vec<bool> = ins.iter().map(|v| !v).collect();
            let (din, dout) = (edt(&outs, bw, bh), edt(&ins, bw, bh));
            gs.push(G { ch: cp, adv, x: (left - pad as i32) as i16, y: (topc - pad as i32) as i16, w: w as u16, h: h as u16, off: data.len() as u32 });
            for y in 0..h { for x in 0..w {
                let mut s = 0.0;
                for (dx, dy) in [(3, 3), (4, 3), (3, 4), (4, 4)] {
                    let i = (y * SS + dy) * bw + x * SS + dx;
                    s += if ins[i] { din[i] - 0.5 } else { 0.5 - dout[i] };
                }
                let d = s / 4.0 / SS as f32;
                data.push((128.0 + d / spread * 127.0).round().clamp(0.0, 255.0) as u8);
            } }
        }
        let asc = font.horizontal_line_metrics(size).unwrap().ascent;
        write(out, name, size, asc, spread, &gs, &data);
    }
}
