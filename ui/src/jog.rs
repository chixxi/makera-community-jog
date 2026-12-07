//! Manual axis control.
//!
//! Nothing moves until an axis has been chosen on this screen. The selection is
//! dropped when leaving, when the display dims, or after a period of no use.

use crate::app::Ctx;
use crate::env::*;
use crate::font::Face;
use crate::icons::*;
use crate::machine::{self, Cmd, Lock, View};
use crate::math::*;
use crate::raster::{Align, Painter};
use crate::settings::Settings;
use crate::theme::*;
use std::time::{Duration, Instant};

pub const STEPS: [(f32, &str); 4] = [(0.01, "0.01"), (0.1, "0.1"), (1.0, "1"), (10.0, "10")];
const NAMES: [char; 4] = ['X', 'Y', 'Z', 'A'];
const ANG: [f32; 4] = [-0.156, -0.052, 0.052, 0.156];
const R: f32 = 119.0;
/// Motion the knob may queue ahead of the machine. Keeps the axis from
/// coasting on after the hand stops.
const AHEAD: Duration = Duration::from_millis(300);

#[derive(Clone, Copy)]
struct Roll {
    cur: char,
    old: char,
    t: f32,
    dir: f32,
}

pub struct Jog {
    pub axis: Option<usize>,
    pub step: usize,
    sel: [Spring; 4],
    stp: [Spring; 4],
    dial: Spring,
    energy: f32,
    shake: Spring,
    armed: Spring,
    lockv: Spring,
    lock_text: String,
    target: [Option<f32>; 4],
    delta: f32,
    idle: f32,
    busy_until: Option<Instant>,
    last_jog: Option<Instant>,
    limit: f32,
    digits: [Roll; 9],
    shown: f32,
    text: String,
    text_key: (i32, usize),
    live: bool,
    /// The jog screen is what the user is looking at, squarely
    pub active: bool,
}

impl Jog {
    pub fn new() -> Jog {
        let mut j = Jog {
            axis: None,
            step: 1,
            sel: [Spring::new(0.0, 2.8, 0.6); 4],
            stp: [Spring::new(0.0, 2.8, 0.65); 4],
            dial: Spring::new(0.0, 3.2, 0.6),
            energy: 0.0,
            shake: Spring::new(0.0, 7.0, 0.22),
            armed: Spring::new(0.0, 1.8, 0.85),
            lockv: Spring::new(0.0, 1.8, 0.9),
            lock_text: String::new(),
            target: [None; 4],
            delta: 0.0,
            idle: 0.0,
            busy_until: None,
            last_jog: None,
            limit: 0.0,
            digits: [Roll { cur: ' ', old: ' ', t: 1.0, dir: 1.0 }; 9],
            shown: 0.0,
            text: String::new(),
            text_key: (i32::MIN, 9),
            live: false,
            active: false,
        };
        j.stp[1].set(1.0);
        j
    }
    pub fn release(&mut self) {
        self.axis = None;
        self.target = [None; 4];
        self.delta = 0.0;
    }
    pub fn locked(&self, v: &View) -> bool {
        self.reason(v).is_some()
    }
    fn reason(&self, v: &View) -> Option<Lock> {
        v.lock(Instant::now())
    }

    fn select(&mut self, a: usize, c: &mut Ctx) {
        self.axis = if self.axis == Some(a) { None } else { Some(a) };
        self.target = [None; 4];
        self.delta = 0.0;
        self.idle = 0.0;
        self.busy_until = None;
        c.act(Action::Machine(Cmd::CancelJog));
        c.haptic(Haptic::Click);
    }

    pub fn tap(&mut self, x: f32, y: f32, c: &mut Ctx) {
        self.idle = 0.0;
        let hit = |a: f32| {
            let (dx, dy) = (x - (180.0 + R * sin1(a)), y - (180.0 - R * sin1(a + 0.25)));
            dx * dx + dy * dy
        };
        let best = |base: f32, flip: f32| {
            (0..4).map(|i| (hit(base + flip * ANG[i]), i)).min_by(|a, b| a.0.total_cmp(&b.0)).filter(|b| b.0 < 40.0 * 40.0)
        };
        if y < 150.0 {
            if let Some((_, i)) = best(0.0, 1.0) {
                if self.reason(&c.env.machine).is_some() {
                    self.refuse(c);
                } else {
                    self.select(i, c);
                }
            }
        } else if y > 210.0 {
            if let Some((_, i)) = best(0.5, -1.0) {
                self.step = i;
                c.s.jog_step = i as u8;
                c.save();
                c.haptic(Haptic::Click);
            }
        } else if (90.0..270.0).contains(&x) && self.axis.is_some() {
            // Tap the number: work <-> machine coordinates.
            c.s.work_coords = !c.s.work_coords;
            c.save();
            c.haptic(Haptic::Click);
        }
    }

    fn refuse(&mut self, c: &mut Ctx) {
        self.shake.v += 60.0;
        c.haptic(Haptic::Reject);
    }

    pub fn knob(&mut self, n: i32, c: &mut Ctx) {
        if !self.active {
            return;
        }
        self.idle = 0.0;
        self.dial.to += n as f32;
        self.energy = (self.energy + 0.12 * n.unsigned_abs() as f32).min(1.0);
        if self.reason(&c.env.machine).is_some() {
            self.dial.to -= n as f32;
            self.dial.v += n as f32 * 8.0;
            self.refuse(c);
            return;
        }
        let Some(a) = self.axis else {
            c.haptic(Haptic::Tick);
            return;
        };
        let feed = c.s.feed(a);
        let st = STEPS[self.step].0;
        let each = Duration::from_secs_f32(st / machine::jog_speed(a, feed, c.env.machine.rates) * 60.0);
        let mut sent = 0;
        for _ in 0..n.unsigned_abs() {
            let start = self.busy_until.filter(|b| *b > c.now).unwrap_or(c.now);
            if start.saturating_duration_since(c.now) > AHEAD {
                self.limit = 1.0;
                break;
            }
            self.busy_until = Some(start + each);
            sent += 1;
        }
        if sent == 0 {
            return;
        }
        let dir = pick(c.s.axis_invert[a], -1.0, 1.0);
        let dist = sent as f32 * st * n.signum() as f32 * dir;
        self.target[a] = Some(self.target[a].unwrap_or(self.position(a, c.env, c.s)) + dist);
        self.delta += dist;
        self.last_jog = Some(c.now);
        c.act(Action::Machine(Cmd::Jog { axis: NAMES[a], dist, feed, at: c.now }));
        c.haptic(Haptic::Tick);
    }

    fn position(&self, a: usize, env: &Env, s: &Settings) -> f32 {
        let st = &env.machine.status;
        if s.work_coords { st.wpos[a] } else { st.mpos[a] }
    }

    pub fn update(&mut self, dt: f32, visible: bool, c: &mut Ctx) {
        if self.active && !visible {
            // Whatever was turned but not yet sent belongs to a screen that is
            // no longer showing.
            c.act(Action::Machine(Cmd::CancelJog));
        }
        self.active = visible;
        let v = &c.env.machine;
        let lock = self.reason(v);
        if let Some(l) = lock {
            self.lock_text = l.text().into();
            if l != Lock::Stale && self.axis.is_some() {
                self.release();
                c.act(Action::Machine(Cmd::CancelJog));
                c.haptic(Haptic::Reject);
            }
        }
        if self.axis.is_some() {
            self.idle += dt;
            if c.s.disarm > 0 && self.idle > c.s.disarm as f32 {
                self.release();
            }
        }
        // Hold a fast session only while an axis is armed.
        let live = visible && self.axis.is_some();
        if live != self.live {
            self.live = live;
            c.act(Action::Machine(Cmd::Live(live)));
        }
        let settled = self.last_jog.map_or(true, |t| c.now.saturating_duration_since(t) > Duration::from_millis(700));
        if settled && !v.own_motion {
            self.target = [None; 4];
        }
        for i in 0..4 {
            self.sel[i].to = pick(self.axis == Some(i) && lock.is_none(), 1.0, 0.0);
            self.stp[i].to = pick(self.step == i, 1.0, 0.0);
            self.sel[i].step(dt);
            self.stp[i].step(dt);
        }
        self.armed.to = pick(self.axis.is_some(), 1.0, 0.0);
        self.lockv.to = pick(lock.is_some_and(|l| l != Lock::Stale || self.axis.is_none()), 1.0, 0.0);
        self.armed.step(dt);
        self.lockv.step(dt);
        self.dial.step(dt);
        self.shake.step(dt);
        self.energy *= exp(-dt * 2.4);
        self.limit *= exp(-dt * 5.0);

        // Odometer
        let a = self.axis.unwrap_or(0);
        let goal = self.target[a].unwrap_or(self.position(a, c.env, c.s));
        let dir = pick(goal >= self.shown, 1.0, -1.0);
        self.shown = goal;
        let r = (self.shown * 1000.0).round() / 1000.0;
        // Formatting floats is slow here; do it when the number changes.
        let key = ((r * 1000.0) as i32, a);
        if self.text_key != key {
            self.text_key = key;
            self.text = format!("{:>9.3}", if r == 0.0 { 0.0 } else { r });
        }
        for (d, ch) in self.digits.iter_mut().zip(self.text.chars()) {
            if d.cur != ch {
                // Digits that change faster than they can roll just flip.
                d.t = pick(d.t < 0.9, 0.7, 0.0);
                d.old = d.cur;
                d.cur = ch;
                d.dir = dir;
            }
            d.t = (d.t + dt / 0.16).min(1.0);
        }
    }

    pub fn draw(&self, p: &mut Painter, env: &Env, s: &Settings, intro: f32, time: f32) {
        let e = |a: f32, b: f32| out5(ramp(intro, a, b));
        let lk = clamp01(self.lockv.x);
        let arm = clamp01(self.armed.x) * (1.0 - lk);
        let pal = self.axis.map_or(DISARMED, |a| AXIS[a]);
        let acc = DISARMED.accent.mix(pal.accent, arm);

        // Dial: bright where it passes under the pointer.
        const N: usize = 60;
        let k = e(0.0, 0.8);
        let off = self.dial.x / N as f32;
        for i in 0..N {
            let a = i as f32 / N as f32 + off;
            let rel = a - floor(a + 0.5);
            let near = if rel.abs() < 0.25 { exp(-(rel * rel) * 130.0) } else { 0.0 };
            let major = i % 5 == 0;
            let mj = major as i32 as f32;
            let len = 6.0 + 5.0 * mj + 5.0 * near * (0.4 + self.energy);
            let al = (0.10 + 0.16 * mj + 0.75 * near * (0.35 + 0.65 * arm) + 0.2 * self.energy * arm) * k * (1.0 - 0.5 * lk);
            let c = acc.mix(INK, near * 0.6);
            let (sn, cs) = (sin1(a), sin1(a + 0.25));
            let r1 = 171.0;
            p.tick_mark(180.0 + sn * (r1 - len), 180.0 - cs * (r1 - len), 180.0 + sn * r1, 180.0 - cs * r1, 1.4 + 0.6 * mj, c, al);
        }
        p.glow(180.0, 11.0, 24.0, acc, (0.35 + 0.65 * self.energy) * arm * k);
        p.line(180.0, 6.0, 180.0, 17.0, 3.6, INK.mix(acc, 0.3), (0.35 + 0.65 * arm) * k);
        if self.limit > 0.02 {
            p.ring(180.0, 180.0, 164.0, 2.5, WARN, self.limit * 0.8);
        }

        // Axis selector
        for i in 0..4 {
            let k = back(ramp(intro, 0.15 + 0.06 * i as f32, 0.6 + 0.06 * i as f32));
            let on = self.sel[i].x;
            let (x, y) = (180.0 + R * sin1(ANG[i]), 180.0 - R * sin1(ANG[i] + 0.25));
            let c = AXIS[i].accent;
            let r = (23.0 + 3.5 * on) * k.max(0.0);
            let a = k.clamp(0.0, 1.0) * (1.0 - 0.55 * lk);
            if on > 0.02 {
                p.glow(x, y, r * 1.45, c, 0.95 * on * a);
            }
            p.circle(x, y, r, PANEL.mix(c, 0.20 + 0.78 * on.clamp(0.0, 1.0)), a);
            let t = [ "X", "Y", "Z", "A" ][i];
            p.big(Face::Display, x, y + 7.6, 21.0 + 2.0 * on, Align::Center, 0.0, INK.mix(Rgb::hex(0x0a0c14), on.clamp(0.0, 1.0)), a, t);
        }

        // Steps
        for i in 0..4 {
            let k = e(0.3 + 0.05 * i as f32, 0.8 + 0.05 * i as f32);
            let on = clamp01(self.stp[i].x);
            let ang = 0.5 - ANG[i];
            let (x, y) = (180.0 + R * sin1(ang), 180.0 - R * sin1(ang + 0.25) + 14.0 * (1.0 - k));
            let a = k * (1.0 - 0.55 * lk);
            let (w, h) = (50.0 + 4.0 * on, 34.0);
            p.rrect(x - w / 2.0, y - h / 2.0, w, h, 17.0, PANEL.mix(INK, 0.11 + 0.82 * on), a * (0.78 + 0.16 * on));
            p.text(Face::Body, x, y + 6.0, Align::Center, INK.mix(Rgb::hex(0x0a0c14), on), a, STEPS[i].1);
        }

        let sx = self.shake.x;
        // Number
        let show = arm;
        if show > 0.02 {
            let blur = 8.0 * (1.0 - show);
            let size = 58.0;
            let f = crate::font::font(Face::Thin);
            let adv = f.digit_adv() * size / f.size * 0.92;
            let dot_w = adv * 0.46;
            // Centre what is visible.
            let lead = self.digits.iter().take_while(|d| d.cur == ' ').count();
            let total: f32 = self.digits.iter().skip(lead).map(|d| if d.cur == '.' { dot_w } else { adv }).sum();
            let mut x = 180.0 + total / 2.0 + sx;
            for d in self.digits.iter().rev() {
                let w = if d.cur == '.' { dot_w } else { adv };
                x -= w;
                let cx = x + w / 2.0;
                let t = out5(d.t);
                let face = Face::Thin;
                if d.t < 1.0 && d.old != ' ' {
                    p.big_char(face, cx, 200.0 + 20.0 * t * d.dir, size, blur + 3.0 * t, INK, show * (1.0 - t), if d.old == '-' { '−' } else { d.old });
                }
                if d.cur != ' ' {
                    let ch = if d.cur == '-' { '−' } else { d.cur };
                    p.big_char(face, cx, 200.0 - 20.0 * (1.0 - t) * d.dir, size, blur + 3.0 * (1.0 - t), INK, show * t, ch);
                }
            }
            let a = self.axis.unwrap_or(0);
            let unit = if a == 3 { "deg" } else { "mm" };
            let frame = if s.work_coords { "WORK" } else { "MACHINE" };
            p.text_tr(Face::Caption, 180.0, 226.0, Align::Center, 1.2, MUTE, show, &format!("{frame} · {unit}"));
            if self.delta.abs() > 0.0005 {
                p.text(Face::Caption, 180.0, 146.0, Align::Center, acc, show, &format!("{:+.2}", self.delta));
            } else {
                p.text(Face::Caption, 180.0, 146.0, Align::Center, MUTE, show * 0.8, if env.machine.live { "Turn to move" } else { "Connecting…" });
            }
        }
        // Prompt / lock
        let ask = (1.0 - clamp01(self.armed.x * 2.0)) * (1.0 - lk);
        if ask > 0.02 {
            let b = 8.0 * (1.0 - ask);
            p.big(Face::Display, 180.0 + sx, 184.0, 29.0, Align::Center, b, INK, ask * e(0.4, 0.9), "Select an axis");
            let breathe = 0.6 + 0.3 * sin1(time * 0.35);
            p.text(Face::Body, 180.0, 211.0, Align::Center, MUTE, ask * e(0.5, 1.0) * breathe + 0.1 * ask, "then turn the knob");
        }
        if lk > 0.02 {
            let b = 8.0 * (1.0 - lk);
            icon(p, Icon::Lock, 180.0 + sx, 160.0, 11.0, INK, lk * 0.9);
            p.big(Face::Display, 180.0 + sx, 200.0, 24.0, Align::Center, b, INK, lk, &self.lock_text);
            p.text(Face::Caption, 180.0, 222.0, Align::Center, MUTE, lk, "Jogging is locked");
        }
    }
}
impl Default for Jog {
    fn default() -> Self {
        Self::new()
    }
}
