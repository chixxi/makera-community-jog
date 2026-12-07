use std::sync::OnceLock;

#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct Glyph {
    pub ch: u32,
    pub adv: f32,
    pub x: i16,
    pub y: i16,
    pub w: u16,
    pub h: u16,
    pub off: u32,
}

#[repr(C, align(4))]
struct Blob<const N: usize>([u8; N]);
macro_rules! blob {
    ($f:literal) => {{
        static B: Blob<{ include_bytes!(concat!(env!("OUT_DIR"), $f)).len() }> = Blob(*include_bytes!(concat!(env!("OUT_DIR"), $f)));
        Font::load(&B.0)
    }};
}

pub struct Font {
    pub size: f32,
    pub ascent: f32,
    pub spread: f32,
    n: usize,
    table: &'static [u8],
    pub data: &'static [u8],
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Face {
    /// 13 px medium, for captions
    Caption,
    /// 17 px
    Body,
    /// 21 px
    Title,
    /// 27 px light
    Head,
    /// Distance field, light
    Display,
    /// Distance field, extra light
    Thin,
}

static FONTS: OnceLock<[Font; 6]> = OnceLock::new();

pub fn font(f: Face) -> &'static Font {
    let all = FONTS.get_or_init(|| {
        [
            blob!("/t13.bin"),
            blob!("/t16.bin"),
            blob!("/t20.bin"),
            blob!("/t26.bin"),
            blob!("/sdf.bin"),
            blob!("/sdfthin.bin"),
        ]
    });
    &all[f as usize]
}

impl Font {
    fn load(b: &'static [u8]) -> Font {
        let f = |o: usize| f32::from_le_bytes(b[o..o + 4].try_into().unwrap());
        let u = |o: usize| u32::from_le_bytes(b[o..o + 4].try_into().unwrap());
        let n = u(12) as usize;
        Font { size: f(0), ascent: f(4), spread: f(8), n, table: &b[16..16 + n * 20], data: &b[16 + n * 20..] }
    }
    /// Glyph record, read in place from flash.
    #[inline]
    pub fn glyph(&self, i: u16) -> &'static Glyph {
        assert!((i as usize) < self.n);
        // SAFETY: the table holds `n` 20-byte records matching `Glyph`, written
        // by build.rs in little-endian, inside a 4-aligned blob.
        unsafe { &*(self.table.as_ptr() as *const Glyph).add(i as usize) }
    }

    pub fn find(&self, c: char) -> Option<u16> {
        let c = c as u32;
        // Printable ASCII is stored contiguously from the start.
        if (32..127).contains(&c) {
            return Some((c - 32) as u16);
        }
        let (mut lo, mut hi) = (0, self.n);
        while lo < hi {
            let m = (lo + hi) / 2;
            let g = self.glyph(m as u16);
            match g.ch.cmp(&c) {
                std::cmp::Ordering::Equal => return Some(m as u16),
                std::cmp::Ordering::Less => lo = m + 1,
                std::cmp::Ordering::Greater => hi = m,
            }
        }
        None
    }
    pub fn glyph_or_box(&self, c: char) -> u16 {
        self.find(c).or_else(|| self.find('?')).unwrap_or(0)
    }
    pub fn digit_adv(&self) -> f32 {
        "0123456789".chars().filter_map(|c| self.find(c)).map(|i| self.glyph(i).adv).fold(0.0, f32::max)
    }
    /// Width at native size. Digits are set tabular when `tab` is true.
    pub fn width(&self, s: &str, tab: bool, track: f32) -> f32 {
        let da = if tab { self.digit_adv() } else { 0.0 };
        let mut w = 0.0;
        for c in s.chars() {
            let g = self.glyph(self.glyph_or_box(c));
            let a = if tab && c.is_ascii_digit() { da } else { g.adv };
            w += a + track;
        }
        (w - track).max(0.0)
    }
}
