//! Fans and temperatures: two rotors, two arcs on the bezel, one glance.
//!
//! Tap a side, turn the knob. The machine regulates its fans by temperature, so
//! what is shown once a change has settled is what it reports, not what was asked.

use crate::app::{Ctx, Swap};
use crate::env::*;
use crate::font::Face;
use crate::machine::{fans_locked, Cmd, Link, View};
use crate::math::*;
use crate::orb::Palette;
use crate::raster::{Align, Painter};
use crate::theme::*;

const NAMES: [&str; 2] = ["SPINDLE", "POWER"];
const COL: [f32; 2] = [108.0, 252.0];
const COOL: Palette = AXIS[2];

pub struct Fans {
    sel: Option<usize>,
    /// Where the fade-out of a deselected fan takes its colours from
    was: usize,
    focus: Spring,
    glow: [Spring; 2],
    val: [Spring; 2],
    spin: [f32; 2],
    temp: [Spring; 2],
    heat: [f32; 2],
    /// What was asked for, until the machine has answered
    want: [Option<f32>; 2],
    age: [f32; 2],
    unsent: [bool; 2],
    sent_at: [Option<std::time::Instant>; 2],
    /// The machine chose differently
    auto: [f32; 2],
    idle: f32,
    accel: f32,
    shake: Spring,
    foot: Swap,
    foot_warn: bool,
    known: Spring,
    watching: bool,
    off_for: f32,
}
impl Default for Fans {
    fn default() -> Self {
        Self::new()
    }
}

/// Blue when cool, amber when warm, red when hot.
fn heat(t: f32) -> Rgb {
    let c = COOL.accent.mix(OK, ramp(t, 24.0, 36.0));
    c.mix(WARN, ramp(t, 40.0, 54.0)).mix(BAD, ramp(t, 58.0, 72.0))
}

impl Fans {
    pub fn new() -> Fans {
        Fans {
            sel: None,
            was: 0,
            focus: Spring::new(0.0, 1.5, 0.85),
            glow: [Spring::new(0.0, 2.4, 0.7); 2],
            val: [Spring::new(0.0, 1.5, 0.9); 2],
            spin: [0.0, 0.37],
            temp: [Spring::new(0.0, 0.8, 1.0); 2],
            heat: [0.0; 2],
            want: [None; 2],
            age: [0.0; 2],
            unsent: [false; 2],
            sent_at: [None; 2],
            auto: [0.0; 2],
            idle: 0.0,
            accel: 0.0,
            shake: Spring::new(0.0, 7.0, 0.22),
            foot: Swap::default(),
            foot_warn: false,
            known: Spring::new(0.0, 1.2, 0.9),
            watching: false,
            off_for: 99.0,
        }
    }
    pub fn focus(&self) -> f32 {
        clamp01(self.focus.x)
    }
    pub fn speed(&self) -> f32 {
        clamp01(self.val[self.was].x)
    }
    /// The liquid follows the fan being set.
    pub fn level(&self) -> f32 {
        lerp(134.0, 8.0, self.speed())
    }
    pub fn palette(&self) -> Palette {
        let t = self.heat[0].max(self.heat[1]);
        // Through violet, never through grey.
        COOL.mix(&ALARM, smooth(ramp(t, 36.0, 74.0)))
    }
    pub fn selected(&self) -> Option<usize> {
        self.sel
    }
    pub fn leave(&mut self) {
        self.sel = None;
    }

    fn locked(v: &View) -> Option<&'static str> {
        match v.link {
            Link::Online => {}
            Link::Busy => return Some("Console in use elsewhere"),
            _ => return Some("Machine offline"),
        }
        if v.fans.is_none() {
            return Some("Reading the fans");
        }
        fans_locked(&v.status)
    }

    pub fn tap(&mut self, x: f32, y: f32, c: &mut Ctx) {
        if !(50.0..318.0).contains(&y) {
            return;
        }
        let i = usize::from(x > 180.0);
        self.idle = 0.0;
        if Self::locked(&c.env.machine).is_some() {
            self.shake.v += 60.0;
            c.haptic(Haptic::Reject);
            return;
        }
        self.sel = if self.sel == Some(i) { None } else { Some(i) };
        self.was = i;
        c.haptic(Haptic::Click);
    }

    pub fn knob(&mut self, n: i32, c: &mut Ctx) {
        self.idle = 0.0;
        let Some(i) = self.sel else {
            c.haptic(Haptic::Tick);
            return;
        };
        if Self::locked(&c.env.machine).is_some() {
            self.shake.v += 60.0;
            c.haptic(Haptic::Reject);
            return;
        }
        // The right-hand arc runs the other way round.
        let n = if i == 1 { -n } else { n };
        self.accel = (self.accel + n.abs() as f32).min(12.0);
        let step = pick(self.accel > 6.0, 10.0, 5.0);
        let now = self.want[i].unwrap_or_else(|| c.env.machine.fans.map_or(0.0, |f| f[i] as f32));
        let to = ((now / 5.0).round() * 5.0 + n as f32 * step).clamp(0.0, 100.0);
        if to == now {
            self.val[i].v += n as f32 * 0.3;
            c.haptic(Haptic::Reject);
            return;
        }
        self.want[i] = Some(to);
        self.age[i] = 0.0;
        self.unsent[i] = true;
        self.auto[i] = 0.0;
        c.haptic(Haptic::Tick);
    }

    pub fn update(&mut self, dt: f32, near: bool, c: &mut Ctx) {
        self.off_for = if near { 0.0 } else { self.off_for + dt };
        let watch = self.off_for < 1.0;
        if watch != self.watching {
            self.watching = watch;
            c.act(Action::Machine(Cmd::WatchFans(watch)));
        }
        let v = &c.env.machine;
        let lock = Self::locked(v);
        if lock.is_some() {
            self.sel = None;
        }
        self.idle += dt;
        if self.idle > 10.0 {
            self.sel = None;
        }
        self.accel *= exp(-dt * 5.0);
        for i in 0..2 {
            self.age[i] += dt;
            self.auto[i] = (self.auto[i] - dt).max(0.0);
            // One command once the hand rests, not one per click.
            if self.unsent[i] && (self.age[i] > 0.28 || self.sel != Some(i)) {
                self.unsent[i] = false;
                self.sent_at[i] = Some(std::time::Instant::now());
                if let Some(w) = self.want[i].filter(|_| lock.is_none()) {
                    c.act(Action::Machine(Cmd::Fan { fan: i, percent: w as u8 }));
                }
            }
            let told = v.fans.map(|f| f[i] as f32);
            if let (Some(w), Some(r), false) = (self.want[i], told, self.unsent[i]) {
                // Believe the machine once it has spoken after our command.
                let answered = v.fans_at > self.sent_at[i] && self.age[i] > 0.6;
                if (answered && (r - w).abs() < 2.0) || self.age[i] > 5.0 {
                    self.want[i] = None;
                    if (r - w).abs() >= 2.0 {
                        self.auto[i] = 5.0;
                    }
                }
            }
            if lock.is_some() {
                self.want[i] = None;
                self.unsent[i] = false;
            }
            let show = self.want[i].or(told).unwrap_or(0.0) / 100.0;
            self.val[i].to = show;
            self.val[i].step(dt);
            // Rotors have inertia too.
            let s = clamp01(self.val[i].x);
            self.spin[i] += dt * pick(s > 0.01, 0.25, 0.0) + dt * 2.6 * s;
            if self.spin[i] > 64.0 {
                self.spin[i] -= 64.0;
            }
            if let Some(t) = v.status.temps[i] {
                if self.temp[i].to == 0.0 {
                    self.temp[i].set(t * 0.6);
                }
                self.temp[i].to = t;
            }
            self.temp[i].step(dt);
            self.heat[i] = self.temp[i].x;
            self.glow[i].to = pick(self.sel == Some(i), 1.0, 0.0);
            self.glow[i].step(dt);
        }
        self.focus.to = pick(self.sel.is_some(), 1.0, 0.0);
        self.focus.step(dt);
        self.shake.step(dt);
        self.known.to = pick(v.fans.is_some() && v.link == Link::Online, 1.0, 0.0);
        self.known.step(dt);
        let auto = (0..2).find(|i| self.auto[*i] > 0.0);
        self.foot_warn = lock.is_some() || auto.is_some();
        self.foot.set(match (lock, auto, self.sel) {
            (Some(l), _, _) => l,
            (_, Some(0), _) => "Spindle fan: automatic",
            (_, Some(_), _) => "Power fan: automatic",
            (_, _, Some(_)) => "Turn to set",
            _ => "Tap a fan to set it",
        });
        self.foot.step(dt);
    }

    pub fn draw(&self, p: &mut Painter, env: &Env, intro: f32) {
        let e = |a: f32, b: f32| out5(ramp(intro, a, b));
        let online = matches!(env.machine.link, Link::Online | Link::Busy);
        let f = self.focus();
        let kn = clamp01(self.known.x);
        let sx = self.shake.x;
        p.push(sx, 0.0, 1.0, 1.0);
        for i in 0..2 {
            let side = pick(i == 0, -1.0, 1.0);
            let k = e(0.05 + 0.08 * i as f32, 0.75 + 0.08 * i as f32);
            let g = self.glow[i].x;
            let gc = clamp01(g);
            // The other one steps back while this one is being set.
            let back = 1.0 - 0.55 * f * (1.0 - gc);
            let v = clamp01(self.val[i].x);
            let hot = heat(self.heat[i]);
            let acc = COOL.accent.mix(Rgb::hex(0x8ff0ff), 0.4 * gc);

            gauge(p, i, v * k, g, COOL.b, acc, k, k * kn * back);

            // Column
            let x = COL[i] + side * -4.0 * g;
            let a = k * back;
            p.text_tr(Face::Caption, x, 92.0, Align::Center, 1.8, MUTE.mix(INK, 0.35 * gc), a, NAMES[i]);
            let t = self.temp[i].x;
            let y = 136.0 + 12.0 * (1.0 - k);
            if online && env.machine.status.temps[i].is_some() {
                p.glow(x, 122.0, 30.0, hot, 0.28 * a);
                let w = p.big(Face::Thin, x - 5.0, y, 44.0, Align::Center, 7.0 * (1.0 - k), INK, a, &whole(t));
                p.big(Face::Display, x - 4.0 + w / 2.0, y - 12.0, 22.0, Align::Left, 0.0, hot, a, "°");
            } else {
                p.big(Face::Thin, x, y, 44.0, Align::Center, 0.0, INK, 0.4 * a, "-");
            }
            self.rotor(p, x, 192.0, 34.0 + 5.0 * g, i, v * kn, acc, a * lerp(0.35, 1.0, kn));
            let pct = if kn > 0.5 { whole(v * 100.0) + "%" } else { "-".into() };
            p.big(Face::Display, x, 262.0 + 2.0 * g, 25.0 + 7.0 * g, Align::Center, 0.0, INK.mix(acc, 0.4 * gc), a * lerp(0.5, 1.0, kn), &pct);
        }
        p.pop();
        hairline(p, e(0.2, 0.9) * (1.0 - 0.6 * f));
        let k = e(0.4, 1.0);
        self.foot.text(p, Face::Caption, 180.0 + sx, 304.0, 190.0, if self.foot_warn { WARN } else { MUTE }, k);
    }

    /// Five blades with a swept edge. Blurs into a disc as it speeds up.
    #[allow(clippy::too_many_arguments)]
    fn rotor(&self, p: &mut Painter, x: f32, y: f32, r: f32, i: usize, v: f32, c: Rgb, a: f32) {
        let blur = smooth(ramp(v, 0.25, 0.9));
        // A disc of air, denser the faster it turns
        p.circle(x, y, r - 2.0, c, (0.06 + 0.10 * blur) * a);
        const N: usize = 5;
        for b in 0..N {
            let a0 = self.spin[i] + b as f32 / N as f32;
            // Three strokes per blade, each trailing a little.
            // The one being set gets a softer, swept edge.
            for (q, w, o) in [(0.0, 8.0, 0.95), (0.05, 5.5, 0.50)] {
                if q > 0.0 && a < 0.6 {
                    continue;
                }
                let lag = q * (1.0 + 1.2 * blur);
                let (s0, c0) = (sin1(a0), sin1(a0 + 0.25));
                let (s1, c1) = (sin1(a0 - 0.055 - lag), sin1(a0 + 0.195 - lag));
                let (r0, r1) = (r * 0.28, r * 0.74);
                p.tick_mark(x + s0 * r0, y - c0 * r0, x + s1 * r1, y - c1 * r1, w * r * 0.028, c.mix(INK, 0.35 - 0.2 * blur), o * a * (0.80 - 0.45 * blur + 0.2 * v));
            }
        }
        p.circle(x, y, r * 0.20, PANEL.mix(INK, 0.85), a);
        p.circle(x, y, r * 0.09, PANEL, a);
    }
}

/// A rounded number, without the slow float formatter.
pub fn whole(v: f32) -> String {
    ((v.max(0.0) + 0.5) as i32).to_string()
}

/// A line of light dividing left from right, dissolving at both ends.
pub fn hairline(p: &mut Painter, k: f32) {
    hairline_at(p, 118.0, 246.0, k);
}
pub fn hairline_at(p: &mut Painter, y0: f32, y1: f32, k: f32) {
    let q = (y1 - y0) * 0.25;
    for (a, b, o) in [(y0, y0 + q, 0.10), (y0 + q, y1 - q, 0.20), (y1 - q, y1, 0.10)] {
        p.tick_mark(180.0, a, 180.0, b, 1.2, INK, o * k);
    }
}

/// One half of the bezel as a dial, filling upwards from the bottom.
/// `i` 0 is the left half; `g` grows with being selected.
#[allow(clippy::too_many_arguments)]
pub fn gauge(p: &mut Painter, i: usize, v: f32, g: f32, c0: Rgb, c1: Rgb, k: f32, a: f32) {
    let side = pick(i == 0, -1.0, 1.0);
    let gc = clamp01(g);
    let (span, r, th) = (0.35, 160.0, 6.0 + 4.0 * g);
    let base = 0.5 - side * 0.075;
    // Graduations for what is still empty
    for q in 0..=8 {
        let f = q as f32 * (1.0 / 8.0);
        let o = 1.0 - ramp(v, f - 0.03, f + 0.02);
        if o < 0.02 {
            continue;
        }
        let t = base - side * span * f;
        let (sn, cs) = (sin1(t), sin1(t + 0.25));
        let l = pick(q % 4 == 0, 5.5, 3.0) + g;
        p.tick_mark(180.0 + sn * (r - l), 180.0 - cs * (r - l), 180.0 + sn * (r + l), 180.0 - cs * (r + l), 1.5, INK, (0.16 + 0.16 * gc) * o * k);
    }
    let l = span * v;
    let a0 = if i == 0 { base } else { base - l };
    if v > 0.004 {
        let (q0, q1) = if i == 0 { (c0, c1) } else { (c1, c0) };
        p.arc(180.0, 180.0, r, th, a0, l.max(0.001), q0, q1, a);
    }
    let tip = if i == 0 { a0 + l } else { a0 };
    let (tx, ty) = (180.0 + r * sin1(tip), 180.0 - r * sin1(tip + 0.25));
    p.glow(tx, ty, 20.0 + 16.0 * g, c1, (0.35 + 0.55 * gc) * a);
    p.circle(tx, ty, 4.2 + 4.6 * g, INK, a);
}
