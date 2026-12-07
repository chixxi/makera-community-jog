//! Real waves for the orb: three thin sheets of liquid in a round bowl.
//!
//! Each sheet is a row of columns coupled like a wave equation. Turning the knob
//! turns the bowl: the liquid is dragged along at the walls, piles up on one
//! side, and the crest runs back and forth until it has died down. The sheets
//! differ in speed and thickness, so they slide past one another.

use crate::math::*;

/// Columns, eight table entries apart
pub const COLS: usize = 65;
pub type Waves = [[f32; COLS]; 3];

// The bowl's walls; beyond them the surface continues level.
const A: usize = 6;
const B: usize = COLS - 7;
const STEP: f32 = 1.0 / 180.0;
/// Coupling (columns²/s²), drag per second, viscosity, how hard the bowl pulls
const SHEET: [(f32, f32, f32, f32); 3] = [(2900.0, 0.95, 46.0, 0.85), (3700.0, 0.80, 40.0, 1.00), (4700.0, 0.70, 34.0, 1.16)];
const LIMIT: f32 = 38.0;

pub struct Fluid {
    h: Box<Waves>,
    v: Box<Waves>,
    /// What the hand is doing, smoothed so the liquid is pushed, never struck
    pull: f32,
    due: f32,
    /// Sideways drift of the ripples
    pub flow: f32,
    flow_v: f32,
    /// How churned up it is, 0..1
    pub energy: f32,
    left: f32,
    /// Motion left in the sheets; at rest nothing needs computing
    awake: bool,
}

impl Default for Fluid {
    fn default() -> Self {
        Self::new()
    }
}
fn zeroed() -> Box<Waves> {
    vec![[0.0f32; COLS]; 3].into_boxed_slice().try_into().ok().unwrap()
}

impl Fluid {
    pub fn new() -> Fluid {
        Fluid { h: zeroed(), v: zeroed(), pull: 0.0, due: 0.0, flow: 0.0, flow_v: 0.0, energy: 0.0, left: 0.0, awake: false }
    }
    /// Turn the bowl. Positive is clockwise.
    pub fn stir(&mut self, n: f32) {
        self.awake = true;
        self.due = (self.due + n).clamp(-4.5, 4.5);
        self.energy = (self.energy + 0.10 * n.abs()).min(1.0);
    }
    /// A small splash in the middle, for arrivals and taps.
    pub fn drop(&mut self, k: f32) {
        self.awake = true;
        for (s, v) in self.v.iter_mut().enumerate() {
            for (i, v) in v.iter_mut().enumerate() {
                let d = (i as f32 - 32.0) * (1.0 / (4.0 + s as f32));
                *v += k * exp(-d * d);
            }
        }
        self.energy = (self.energy + 0.3).min(1.0);
    }
    pub fn waves(&self) -> &Waves {
        &self.h
    }
    /// Columns of the front sheet at the left and right wall, for tests.
    pub fn walls(&self) -> (f32, f32) {
        (self.h[2][A], self.h[2][B])
    }

    pub fn step(&mut self, dt: f32) {
        // The hand's impulse is let in over about a tenth of a second.
        let k = 1.0 - exp(-dt * 11.0);
        let take = self.due * k;
        self.due -= take;
        self.pull += (take / dt.max(0.001) - self.pull) * (1.0 - exp(-dt * 16.0));
        self.flow_v += take * 0.22;
        self.flow_v = self.flow_v.clamp(-1.6, 1.6) * exp(-dt * 1.25);
        self.flow += self.flow_v * dt;
        self.energy *= exp(-dt * 0.9);
        if !self.awake {
            return;
        }
        self.left = (self.left + dt).min(0.06);
        while self.left >= STEP {
            self.left -= STEP;
            self.substep();
        }
        if self.due.abs() < 0.001 && self.pull.abs() < 0.001 {
            // Sixteenth of a pixel: nobody will see it stop.
            let still = |w: &Waves, k: f32| w.iter().all(|r| r.iter().step_by(3).all(|x| x.abs() < k));
            if still(&self.h, 0.06) && still(&self.v, 0.5) {
                self.h.iter_mut().for_each(|r| r.fill(0.0));
                self.v.iter_mut().for_each(|r| r.fill(0.0));
                self.awake = false;
            }
        }
    }

    fn substep(&mut self) {
        let mid = (A + B) as f32 * 0.5;
        let span = 2.0 / (B - A) as f32;
        for s in 0..3 {
            let (c2, drag, visc, grip) = SHEET[s];
            let (h, v) = (&mut self.h[s], &mut self.v[s]);
            let damp = 1.0 - drag * STEP;
            // Clockwise, the wall at the bottom runs left: the liquid climbs
            // the left side and falls away on the right.
            let force = self.pull * grip * 66.0;
            // Spun liquid hollows out in the middle.
            let bowl = -force.abs() * 0.85;
            let (mut ph, mut pv) = (h[A], v[A]);
            let mut sum = 0.0;
            let soft = 4.0 * STEP / (LIMIT * LIMIT);
            let (h0, v0) = (&h[A..=B], &mut v[A..=B]);
            let n = h0.len().min(v0.len());
            let mut x = (A as f32 - mid) * span;
            for i in 0..n {
                let (nh, nv) = if i + 1 < n { (h0[i + 1], v0[i + 1]) } else { (h0[i], v0[i]) };
                let (ch, cv) = (h0[i], v0[i]);
                let x2 = x * x;
                // Grip is strongest near the wall.
                let f = force * x * (0.35 + 0.65 * x2) + bowl * (x2 - 0.333);
                let a = c2 * (ph + nh - 2.0 * ch) + visc * (pv + nv - 2.0 * cv) - 4.5 * ch + f;
                // Tall crests meet more resistance, so it never blows up.
                v0[i] = (cv + a * STEP) * (damp - soft * ch * ch);
                ph = ch;
                pv = cv;
                sum += ch;
                x += span;
            }
            // Same amount of liquid, always.
            let lift = sum * (0.02 / (B - A + 1) as f32);
            for (h, v) in h[A..=B].iter_mut().zip(&v[A..=B]) {
                let n = *h + *v * STEP - lift;
                *h = if n.abs() > LIMIT * 1.4 { n.signum() * (LIMIT * 1.4) } else { n };
            }
            let (l, r) = (h[A], h[B]);
            h[..A].fill(l);
            h[B + 1..].fill(r);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(f: &mut Fluid, secs: f32) {
        for _ in 0..(secs * 60.0) as i32 {
            f.step(1.0 / 60.0);
        }
    }

    #[test]
    fn clockwise_climbs_left_and_swings_back() {
        let mut f = Fluid::new();
        f.stir(3.0);
        run(&mut f, 0.25);
        let (l, r) = f.walls();
        // Negative is up.
        assert!(l < -2.0 && r > 2.0, "{l} {r}");
        let mut swung = false;
        for _ in 0..120 {
            run(&mut f, 1.0 / 60.0);
            swung |= f.walls().0 > 1.0;
        }
        assert!(swung);
        run(&mut f, 20.0);
        assert!(!f.awake && f.waves().iter().flatten().all(|h| *h == 0.0), "{:?}", f.walls());
    }

    #[test]
    fn mirrored_and_bounded_under_abuse() {
        let (mut a, mut b) = (Fluid::new(), Fluid::new());
        for i in 0..2000 {
            let n = if i % 37 < 18 { 5.0 } else { -4.0 };
            a.stir(n);
            b.stir(-n);
            a.step(1.0 / 60.0);
            b.step(if i % 100 == 0 { 0.09 } else { 1.0 / 60.0 });
            assert!(a.waves().iter().flatten().all(|h| h.is_finite() && h.abs() <= LIMIT * 1.4));
            assert!(b.waves().iter().flatten().all(|h| h.is_finite() && h.abs() <= LIMIT * 1.4));
        }
        let mut c = Fluid::new();
        let mut d = Fluid::new();
        c.stir(2.0);
        d.stir(-2.0);
        run(&mut c, 0.3);
        run(&mut d, 0.3);
        assert!((c.walls().0 - d.walls().1).abs() < 0.05);
    }
}
