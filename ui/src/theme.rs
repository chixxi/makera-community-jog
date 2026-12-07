use crate::math::Rgb;
use crate::orb::Palette;

pub const INK: Rgb = Rgb::hex(0xf4f7ff);
pub const MUTE: Rgb = Rgb::hex(0x9aa4bd);
pub const FAINT: Rgb = Rgb::hex(0x525b73);
pub const OK: Rgb = Rgb::hex(0x53e6a8);
pub const WARN: Rgb = Rgb::hex(0xffb84d);
pub const BAD: Rgb = Rgb::hex(0xff5468);
pub const PANEL: Rgb = Rgb::hex(0x10141f);

const fn pal(a: u32, b: u32, c: u32, rim: u32, accent: u32) -> Palette {
    Palette { a: Rgb::hex(a), b: Rgb::hex(b), c: Rgb::hex(c), rim: Rgb::hex(rim), accent: Rgb::hex(accent) }
}

/// Deep blue meeting amber: the resting state.
pub const IDLE: Palette = pal(0xff9a24, 0x1c34ff, 0xff3a78, 0xa8c8ff, 0x6ea4ff);
pub const RUN: Palette = pal(0x30ffc0, 0x0a50ff, 0x10b4e8, 0x9dffe8, 0x42f0c0);
pub const HOLD: Palette = pal(0xffd060, 0xff5a10, 0xff9a2a, 0xffe2a8, 0xffb84d);
pub const ALARM: Palette = pal(0xff5a5a, 0x8c0030, 0xff1e4a, 0xffa0a8, 0xff5468);
pub const OFFLINE: Palette = pal(0x6a5cff, 0x101c5a, 0x2c3a9c, 0x8fa0e0, 0x8291e0);
pub const SETTINGS: Palette = pal(0xe05cff, 0x2418d8, 0x6a38ff, 0xc8b0ff, 0xa48bff);

pub const AXIS: [Palette; 4] = [
    pal(0xff8a3c, 0xc8103c, 0xff4460, 0xffc0b0, 0xff6a5c), // X
    pal(0xc8ff50, 0x007a5c, 0x1ee08c, 0xc0ffd8, 0x4ce89a), // Y
    pal(0x58e6ff, 0x1030e0, 0x2c84ff, 0xb0dcff, 0x56a8ff), // Z
    pal(0xff7ae0, 0x4a10d0, 0xa044ff, 0xe4c0ff, 0xbd78ff), // A
];
pub const DISARMED: Palette = pal(0x4c64a0, 0x101a48, 0x24387c, 0x8fa0c8, 0x8fa2cc);

/// User-selectable look for the resting state.
pub const THEMES: [(&str, Palette); 4] = [
    ("Dusk", IDLE),
    ("Aurora", pal(0x50ffb0, 0x3a18ff, 0x18b0ff, 0xb0ffe8, 0x52e8d0)),
    ("Magma", pal(0xffc040, 0x9c0838, 0xff4a20, 0xffd0a0, 0xff8a4c)),
    ("Orchid", pal(0xff8ac8, 0x2c14d8, 0x9c40ff, 0xe8c8ff, 0xc48aff)),
];
