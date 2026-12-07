//! Feed and spindle scaling: how much of the programmed speed is really used.

use crate::app::{Ctx, Swap};
use crate::env::*;
use crate::fans::{gauge, hairline, whole};
use crate::font::Face;
use crate::machine::{fans_locked, Cmd, Fw, Link, View};
use crate::math::*;
use crate::orb::Palette;
use crate::raster::{Align, Painter};
use crate::theme::*;

const NAMES: [&str; 2] = ["FEED", "SPINDLE"];
const COL: [f32; 2] = [106.0, 254.0];
const MAX: f32 = 200.0;
const PALS: [Palette; 2] = [AXIS[1], AXIS[3]];

pub struct Scaling {
    sel: Option<usize>,
    was: usize,
    focus: Spring,
    glow: [Spring; 2],
    val: [Spring; 2],
    run: [f32; 2],
    rate: [Spring; 2],
    want: [Option<f32>; 2],
    age: [f32; 2],
    unsent: [bool; 2],
    note: f32,
    /// Seconds spent at 100 %: going past it takes a second push
    at_full: f32,
    idle: f32,
    accel: f32,
    shake: Spring,
    foot: Swap,
    foot_warn: bool,
    known: Spring,
    watching: bool,
    off_for: f32,
}
impl Default for Scaling {
    fn default() -> Self {
        Self::new()
    }
}

/// What the machine itself will not go below.
pub fn floor_of(fw: Option<Fw>, i: usize) -> f32 {
    pick(i == 1 && fw == Some(Fw::Stock), 50.0, 10.0)
}

impl Scaling {
    pub fn new() -> Scaling {
        Scaling {
            sel: None,
            was: 0,
            focus: Spring::new(0.0, 1.5, 0.85),
            glow: [Spring::new(0.0, 2.4, 0.7); 2],
            val: [Spring::new(0.0, 1.5, 0.9); 2],
            run: [0.0; 2],
            rate: [Spring::new(0.0, 0.9, 1.0); 2],
            want: [None; 2],
            age: [0.0; 2],
            unsent: [false; 2],
            note: 0.0,
            at_full: 0.0,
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
    /// The liquid follows the one being set.
    pub fn level(&self) -> f32 {
        lerp(134.0, 8.0, clamp01(self.val[self.was].x))
    }
    pub fn palette(&self) -> Palette {
        PALS[self.was].mix(&HOLD, smooth(ramp(self.val[self.was].x, 1.0, 1.3)))
    }
    pub fn selected(&self) -> Option<usize> {
        self.sel
    }
    pub fn leave(&mut self) {
        self.sel = None;
    }
    fn told(v: &View) -> Option<[f32; 2]> {
        let s = &v.status;
        (s.feed_ovr > 0.0 && s.spindle_ovr > 0.0).then_some([s.feed_ovr, s.spindle_ovr])
    }
    fn locked(v: &View) -> Option<&'static str> {
        match v.link {
            Link::Online => {}
            Link::Busy => return Some("Console in use elsewhere"),
            _ => return Some("Machine offline"),
        }
        if Self::told(v).is_none() {
            return Some("Not reported by the machine");
        }
        if v.fw.is_none() {
            return Some("Identifying machine");
        }
        fans_locked(&v.status)
    }
    fn refuse(&mut self, c: &mut Ctx) {
        self.shake.v += 60.0;
        c.haptic(Haptic::Reject);
    }

    pub fn tap(&mut self, x: f32, y: f32, c: &mut Ctx) {
        if !(50.0..318.0).contains(&y) {
            return;
        }
        let i = usize::from(x > 180.0);
        self.idle = 0.0;
        if Self::locked(&c.env.machine).is_some() {
            self.refuse(c);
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
        // The right-hand arc runs the other way round.
        let n = if i == 1 { -n } else { n };
        let v = &c.env.machine;
        let (Some(told), None) = (Self::told(v), Self::locked(v)) else {
            self.refuse(c);
            return;
        };
        self.accel = (self.accel + n.abs() as f32).min(12.0);
        let step = pick(self.accel > 6.0, 10.0, 5.0);
        let now = self.want[i].unwrap_or(told[i]);
        let lo = floor_of(v.fw, i);
        // A stop at 100 %, both ways. It gives way once the hand has rested there.
        let raw = (now / 5.0).round() * 5.0 + n as f32 * step;
        let full = (now - 100.0).abs() < 0.5;
        let hi = if now < 99.5 || (full && self.at_full < 0.6) { 100.0 } else { now.max(MAX) };
        let lo_now = if now > 100.5 { 100.0 } else { lo };
        self.at_full = 0.0;
        // From beyond the limit (set elsewhere) only downwards.
        let hi = if n > 0 && now >= MAX { now } else { hi };
        let to = raw.clamp(lo_now.min(hi), hi);
        if (to - now).abs() < 0.5 {
            if full && n > 0 {
                self.note = 1.6;
            } else if n < 0 {
                self.note = 2.5;
            }
            self.val[i].v += n as f32 * 0.3;
            c.haptic(Haptic::Reject);
            return;
        }
        self.want[i] = Some(to);
        self.age[i] = 0.0;
        self.unsent[i] = true;
        c.haptic(if to == 100.0 { Haptic::Click } else { Haptic::Tick });
    }

    pub fn update(&mut self, dt: f32, near: bool, c: &mut Ctx) {
        self.off_for = if near { 0.0 } else { self.off_for + dt };
        let watch = self.off_for < 1.0;
        if watch != self.watching {
            self.watching = watch;
            c.act(Action::Machine(Cmd::Brisk(watch)));
        }
        let v = &c.env.machine;
        let lock = Self::locked(v);
        let told = Self::told(v);
        self.idle += dt;
        if lock.is_some() || self.idle > 10.0 {
            self.sel = None;
        }
        self.accel *= exp(-dt * 5.0);
        self.note = (self.note - dt).max(0.0);
        self.at_full += dt;
        let speed = [v.status.feed, v.status.spindle];
        for i in 0..2 {
            self.age[i] += dt;
            if lock.is_some() {
                self.want[i] = None;
                self.unsent[i] = false;
            }
            if self.unsent[i] && (self.age[i] > 0.28 || self.sel != Some(i)) {
                self.unsent[i] = false;
                if let Some(w) = self.want[i] {
                    c.act(Action::Machine(Cmd::Scale { spindle: i == 1, percent: w as u8 }));
                }
            }
            if let (Some(w), Some(t), false) = (self.want[i], told, self.unsent[i]) {
                if (t[i] - w).abs() < 1.5 || self.age[i] > 4.5 {
                    self.want[i] = None;
                }
            }
            self.val[i].to = self.want[i].or(told.map(|t| t[i])).unwrap_or(0.0) / 100.0;
            self.val[i].step(dt);
            self.rate[i].to = speed[i].max(0.0);
            self.rate[i].step(dt);
            // Moves at the pace of the real thing, or idles by.
            let busy = smooth(self.rate[i].x / pick(i == 0, 1500.0, 12000.0));
            self.run[i] += dt * (0.10 + 1.5 * busy);
            if self.run[i] > 64.0 {
                self.run[i] -= 64.0;
            }
            self.glow[i].to = pick(self.sel == Some(i), 1.0, 0.0);
            self.glow[i].step(dt);
        }
        self.focus.to = pick(self.sel.is_some(), 1.0, 0.0);
        self.focus.step(dt);
        self.shake.step(dt);
        self.known.to = pick(told.is_some() && matches!(v.link, Link::Online | Link::Busy), 1.0, 0.0);
        self.known.step(dt);
        self.foot_warn = lock.is_some() || self.note > 0.0;
        self.foot.set(match (lock, self.sel) {
            (Some(l), _) => l,
            (_, Some(i)) if self.note > 0.0 && self.val[i].to > 0.99 => "Pause, then turn on past 100 %",
            _ if self.note > 0.0 && floor_of(v.fw, self.was) > 20.0 => "50 % is the machine's minimum",
            _ if self.note > 0.0 => "10 % is the machine's minimum",
            (_, Some(_)) => "Turn to set",
            _ => "Tap a side to set it",
        });
        self.foot.step(dt);
    }

    pub fn draw(&self, p: &mut Painter, env: &Env, intro: f32) {
        let e = |a: f32, b: f32| out5(ramp(intro, a, b));
        let f = self.focus();
        let kn = clamp01(self.known.x);
        let sx = self.shake.x;
        p.push(sx, 0.0, 1.0, 1.0);
        for i in 0..2 {
            let side = pick(i == 0, -1.0, 1.0);
            let k = e(0.05 + 0.08 * i as f32, 0.75 + 0.08 * i as f32);
            let g = self.glow[i].x;
            let gc = clamp01(g);
            let a = k * (1.0 - 0.55 * f * (1.0 - gc));
            let v = self.val[i].x.max(0.0);
            let pal = &PALS[i];
            let over = smooth(ramp(v, 1.0, 1.04));
            let acc = pal.accent.mix(WARN, over);
            gauge(p, i, clamp01(v) * k, g * (1.0 - over), pal.b, pal.accent, k, (1.0 - 0.5 * over) * k * kn * (1.0 - 0.55 * f * (1.0 - gc)));

            if over > 0.01 {
                // Past 100 %: a second lap, in amber
                gauge(p, i, clamp01(v - 1.0) * k, g, Rgb::hex(0xff5a10), WARN, 0.0, k * kn * over * (1.0 - 0.55 * f * (1.0 - gc)));
            }
            let x = COL[i] + side * -4.0 * g;
            p.text_tr(Face::Caption, x, 96.0, Align::Center, 1.8, MUTE.mix(INK, 0.35 * gc), a, NAMES[i]);
            // Percent
            let size = 52.0 + 7.0 * g;
            let y = 152.0 + 3.0 * g + 12.0 * (1.0 - k);
            if kn > 0.5 {
                let t = whole(v * 100.0);
                let f = crate::font::font(Face::Thin);
                let w = f.digit_adv() * size / f.size * t.len() as f32;
                let left = x - (w + size * 0.30) * 0.5;
                p.big(Face::Thin, left + w * 0.5, y, size, Align::Center, 7.0 * (1.0 - k), INK, a, &t);
                p.big(Face::Display, left + w + 1.0, y, size * 0.36, Align::Left, 0.0, acc, a, "%");
            } else {
                p.big(Face::Thin, x, y, size, Align::Center, 0.0, INK, 0.4 * a, "-");
            }
            if i == 0 { self.stream(p, x, 196.0, pal.accent, a) } else { self.mill(p, x, 196.0, pal.accent, a) }
            // What that comes to, right now
            let r = self.rate[i].x;
            let online = matches!(env.machine.link, Link::Online | Link::Busy);
            let t = if online { whole(r) } else { "-".into() };
            p.big(Face::Display, x, 250.0, 21.0, Align::Center, 0.0, INK, 0.9 * a, &t);
            p.text(Face::Caption, x, 268.0, Align::Center, MUTE, a, if i == 0 { if env.machine.status.inch { "in/min" } else { "mm/min" } } else { "rpm" });
        }
        p.pop();
        hairline(p, e(0.2, 0.9) * (1.0 - 0.6 * f));
        self.foot.text(p, Face::Caption, 180.0 + sx, 304.0, 190.0, if self.foot_warn { WARN } else { MUTE }, e(0.4, 1.0));
    }

    /// A cutter's path: beads of light running along a wave.
    fn stream(&self, p: &mut Painter, x: f32, y: f32, c: Rgb, a: f32) {
        const N: usize = 11;
        for i in 0..N {
            let q = (i as f32 / N as f32 + self.run[0] * 0.35).rem_euclid(1.0);
            let w = (q - 0.5) * 2.0;
            let edge = 1.0 - w * w;
            let yy = y + 9.0 * sin1(q * 1.5);
            let head = i == 0;
            p.circle(x + w * 46.0, yy, 1.4 + 2.6 * edge * pick(head, 1.5, 0.7), c.mix(INK, pick(head, 0.8, 0.25)), a * edge * pick(head, 1.0, 0.75));
            if head {
                p.glow(x + w * 46.0, yy, 15.0, c, 0.8 * a * edge);
            }
        }
    }

    /// An end mill, its flutes winding past as it turns.
    fn mill(&self, p: &mut Painter, x: f32, y: f32, c: Rgb, a: f32) {
        p.rrect(x - 8.0, y - 24.0, 16.0, 17.0, 3.5, INK, 0.75 * a);
        p.rrect(x - 8.0, y - 8.0, 16.0, 33.0, 3.0, c.mix(PANEL, 0.55), a);
        let t = self.run[1] * 1.6;
        for i in 0..4 {
            let q = (i as f32 * 0.25 + t).rem_euclid(1.0);
            let yy = y - 8.0 + 33.0 * q;
            // Rising across the visible half, brightest in the middle
            let o = smooth(q * 5.0) * smooth((1.0 - q) * 5.0);
            p.tick_mark(x - 7.0, yy + 4.5, x + 7.0, yy - 4.5, 3.2, c.mix(INK, 0.35), a * o);
        }
        p.rrect(x - 4.0, y - 8.0, 2.4, 33.0, 1.0, INK, 0.30 * a);
        p.glow(x, y + 25.0, 13.0, c, (0.25 + 0.6 * smooth(self.rate[1].x / 8000.0)) * a);
    }
}
