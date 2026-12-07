pub const TAU: f32 = std::f32::consts::TAU;
pub const PI: f32 = std::f32::consts::PI;

#[repr(align(4))]
struct Aligned<T: ?Sized>(T);
static SIN: &Aligned<[u8; 4100]> = &Aligned(*include_bytes!(concat!(env!("OUT_DIR"), "/sin.bin")));

/// Table sine, period 1.0. Far cheaper than libm on the LX7.
#[inline]
pub fn sin1(t: f32) -> f32 {
    let x = (t - floor(t)) * 1024.0;
    let i = (unsafe { x.to_int_unchecked::<i32>() } as usize).min(1023);
    let fr = x - i as f32;
    // SAFETY: 1025 little-endian f32 in a 4-aligned array; i + 1 <= 1024.
    unsafe {
        let p = SIN.0.as_ptr() as *const f32;
        let (a, b) = (*p.add(i), *p.add(i + 1));
        a + (b - a) * fr
    }
}
#[inline]
pub fn floor(v: f32) -> f32 {
    // SAFETY: callers pass finite values well inside i32.
    let i = unsafe { v.to_int_unchecked::<i32>() } as f32;
    if i > v { i - 1.0 } else { i }
}
/// exp() without newlib, whose float version runs on soft-float doubles.
#[inline]
pub fn exp(x: f32) -> f32 {
    let t = (x * std::f32::consts::LOG2_E).clamp(-60.0, 60.0);
    let i = floor(t);
    let f = t - i;
    // 2^f on [0,1), max error 1e-4
    let m = 1.0 + f * (0.695_556_0 + f * (0.226_173_5 + f * 0.078_270_5));
    f32::from_bits(((i as i32 + 127) as u32) << 23) * m
}
/// Select between constants arithmetically. A plain `if` on float literals can
/// become a constant-pool lookup that the Xtensa LLVM backend cannot select.
#[inline]
pub fn pick(c: bool, a: f32, b: f32) -> f32 {
    b + (a - b) * c as i32 as f32
}
#[inline]
pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}
#[inline]
pub fn clamp01(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}
#[inline]
pub fn smooth(t: f32) -> f32 {
    let t = clamp01(t);
    t * t * (3.0 - 2.0 * t)
}
/// Progress of `t` through the window [a, b].
#[inline]
pub fn ramp(t: f32, a: f32, b: f32) -> f32 {
    clamp01((t - a) / (b - a))
}
/// Quintic ease-out, the house curve for reveals.
#[inline]
pub fn out5(t: f32) -> f32 {
    let u = 1.0 - clamp01(t);
    1.0 - u * u * u * u * u
}
#[inline]
pub fn back(t: f32) -> f32 {
    let u = clamp01(t) - 1.0;
    1.0 + 2.4 * u * u * u + 1.4 * u * u
}
/// 1/x to about 1e-4 without the soft division routine. `x` > 0.
#[inline]
pub fn recip(x: f32) -> f32 {
    let y = f32::from_bits(0x7ef3_11c3u32.wrapping_sub(x.to_bits()));
    let y = y * (2.0 - x * y);
    y * (2.0 - x * y)
}
/// Fast atan2, result 0..1 turn, clockwise from 12 o'clock.
#[inline]
pub fn turn(dx: f32, dy: f32) -> f32 {
    let (ax, ay) = (dx.abs(), dy.abs());
    let (mx, mn) = if ax > ay { (ax, ay) } else { (ay, ax) };
    if mx < 1e-6 {
        return 0.0;
    }
    let a = mn * recip(mx);
    let s = a * a;
    let mut r = ((-0.046_496_47 * s + 0.159_314_22) * s - 0.327_622_76) * s * a + a;
    if ax < ay {
        r = PI / 2.0 - r;
    }
    // r = angle from +x axis in first octant pair
    let mut ang = r;
    if dx < 0.0 {
        ang = PI - ang;
    }
    if dy < 0.0 {
        ang = -ang;
    }
    let t = ang / TAU + 0.25;
    t - floor(t)
}

/// Damped spring. `freq` in Hz, `damp` 1.0 = critical.
#[derive(Clone, Copy, Debug)]
pub struct Spring {
    pub x: f32,
    pub v: f32,
    pub to: f32,
    pub freq: f32,
    pub damp: f32,
}

impl Spring {
    pub const fn new(x: f32, freq: f32, damp: f32) -> Self {
        Self { x, v: 0.0, to: x, freq, damp }
    }
    pub fn set(&mut self, x: f32) {
        self.x = x;
        self.to = x;
        self.v = 0.0;
    }
    pub fn step(&mut self, dt: f32) {
        let w = TAU * self.freq;
        let n = ((dt / 0.005) as i32 + 1).clamp(1, 12);
        let h = dt / n as f32;
        for _ in 0..n {
            let a = w * w * (self.to - self.x) - 2.0 * self.damp * w * self.v;
            self.v += a * h;
            self.x += self.v * h;
        }
        if (self.x - self.to).abs() < 1e-4 && self.v.abs() < 1e-3 {
            self.x = self.to;
            self.v = 0.0;
        }
    }
    pub fn still(&self) -> bool {
        self.v == 0.0 && self.x == self.to
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgb(pub f32, pub f32, pub f32);

impl Rgb {
    pub const WHITE: Rgb = Rgb(255.0, 255.0, 255.0);
    pub const fn hex(v: u32) -> Rgb {
        Rgb(((v >> 16) & 255) as f32, ((v >> 8) & 255) as f32, (v & 255) as f32)
    }
    pub fn mix(self, o: Rgb, t: f32) -> Rgb {
        Rgb(lerp(self.0, o.0, t), lerp(self.1, o.1, t), lerp(self.2, o.2, t))
    }
    pub fn mul(self, k: f32) -> Rgb {
        Rgb(self.0 * k, self.1 * k, self.2 * k)
    }
    pub fn pack(self) -> u32 {
        let c = |v: f32| v.clamp(0.0, 255.0) as u32;
        (c(self.0) << 16) | (c(self.1) << 8) | c(self.2)
    }
}
