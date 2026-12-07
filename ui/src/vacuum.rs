//! Vacuum and light. The vacuum is the machine's external output: off, automatic
//! (on with the spindle, at the firmware's vacuum power) or a power set by hand.
//! The light only switches.
//!
//! Left: tap to choose the vacuum, turn. From the bottom: off, one click to
//! automatic, further on sets the power by hand. Whatever the mode, the arc and
//! the number show what the output really does. Right: tap to switch the light.

use crate::app::{Ctx, Swap};
use crate::env::*;
use crate::fans::{gauge, hairline, whole};
use crate::font::Face;
use crate::machine::{fans_locked, vac_auto, vac_auto_supported, Cmd, Link, Vac, View};
use crate::math::*;
use crate::orb::Palette;
use crate::raster::{Align, Painter};
use crate::theme::*;

const COL: [f32; 2] = [108.0, 252.0];
const PAL: Palette = AXIS[1];
const LAMP: Rgb = Rgb::hex(0xffd27a);
/// Off, automatic, then 10..100 % in steps of 5
const TOP: i32 = 20;

fn pos_of(v: Vac) -> i32 {
    match v {
        Vac::Off => 0,
        Vac::Auto => 1,
        Vac::Level(0) => 0,
        Vac::Level(p) => 2 + (p.clamp(10, 100) as i32 - 10) / 5,
    }
}
fn vac_at(pos: i32) -> Vac {
    match pos {
        ..=0 => Vac::Off,
        1 => Vac::Auto,
        p => Vac::Level((10 + 5 * (p.min(TOP) - 2)) as u8),
    }
}

pub struct Vacuum {
    sel: bool,
    focus: Spring,
    glow: [Spring; 2],
    /// Power the output runs at, 0..1
    val: Spring,
    /// Automatic mode, shown
    auto: Spring,
    /// The light, shown
    lit: Spring,
    spin: f32,
    t: f32,
    want: Option<Vac>,
    age: f32,
    unsent: bool,
    sent_at: Option<std::time::Instant>,
    want_light: Option<bool>,
    light_age: f32,
    light_at: Option<std::time::Instant>,
    idle: f32,
    accel: f32,
    shake: Spring,
    known: Spring,
    big: [Swap; 2],
    pill: Swap,
    foot: Swap,
    foot_warn: bool,
    watching: bool,
    off_for: f32,
}
impl Default for Vacuum {
    fn default() -> Self {
        Self::new()
    }
}

impl Vacuum {
    pub fn new() -> Vacuum {
        Vacuum {
            sel: false,
            focus: Spring::new(0.0, 1.5, 0.85),
            glow: [Spring::new(0.0, 2.4, 0.7); 2],
            val: Spring::new(0.0, 1.5, 0.9),
            auto: Spring::new(0.0, 1.6, 0.85),
            lit: Spring::new(0.0, 1.3, 0.8),
            spin: 0.0,
            t: 0.0,
            want: None,
            age: 0.0,
            unsent: false,
            sent_at: None,
            want_light: None,
            light_age: 0.0,
            light_at: None,
            idle: 0.0,
            accel: 0.0,
            shake: Spring::new(0.0, 7.0, 0.22),
            known: Spring::new(0.0, 1.2, 0.9),
            big: [Swap::default(), Swap::default()],
            pill: Swap::default(),
            foot: Swap::default(),
            foot_warn: false,
            watching: false,
            off_for: 99.0,
        }
    }
    pub fn focus(&self) -> f32 {
        clamp01(self.focus.x)
    }
    pub fn power(&self) -> f32 {
        clamp01(self.val.x)
    }
    /// The liquid rises with the vacuum while it is being set.
    pub fn level(&self) -> f32 {
        lerp(134.0, 8.0, self.power())
    }
    /// Green for air, warming as the light comes on.
    pub fn palette(&self) -> Palette {
        PAL.mix(&HOLD, 0.35 * smooth(clamp01(self.lit.x)))
    }
    pub fn selected(&self) -> bool {
        self.sel
    }
    pub fn leave(&mut self) {
        self.sel = false;
    }

    fn locked(v: &View) -> Option<&'static str> {
        match v.link {
            Link::Online => {}
            Link::Busy => return Some("Console in use elsewhere"),
            _ => return Some("Machine offline"),
        }
        if v.extras.is_none() || v.fw.is_none() {
            return Some("Reading the machine");
        }
        fans_locked(&v.status)
    }
    /// What the machine says the vacuum is set to.
    fn told(v: &View) -> Option<Vac> {
        let fw = v.fw?;
        if vac_auto(fw, &v.status) == Some(true) {
            return Some(Vac::Auto);
        }
        match v.extras?.vac? {
            0 => Some(Vac::Off),
            p => Some(Vac::Level(p)),
        }
    }
    fn auto_ok(v: &View) -> bool {
        v.fw.is_some_and(|fw| vac_auto_supported(fw, &v.version))
    }
    fn light_now(&self, v: &View) -> bool {
        self.want_light.or(v.extras.map(|x| x.light)).unwrap_or(false)
    }

    pub fn tap(&mut self, x: f32, y: f32, c: &mut Ctx) {
        if !(50.0..318.0).contains(&y) {
            return;
        }
        self.idle = 0.0;
        if Self::locked(&c.env.machine).is_some() {
            self.shake.v += 60.0;
            c.haptic(Haptic::Reject);
            return;
        }
        if x < 180.0 {
            self.sel = !self.sel;
            c.haptic(Haptic::Click);
            return;
        }
        // The light: one tap, on or off.
        self.sel = false;
        let on = !self.light_now(&c.env.machine);
        self.want_light = Some(on);
        self.light_age = 0.0;
        self.light_at = Some(std::time::Instant::now());
        c.act(Action::Machine(Cmd::Light(on)));
        c.haptic(Haptic::Confirm);
    }

    pub fn knob(&mut self, n: i32, c: &mut Ctx) {
        self.idle = 0.0;
        if !self.sel {
            c.haptic(Haptic::Tick);
            return;
        }
        let v = &c.env.machine;
        if Self::locked(v).is_some() {
            self.shake.v += 60.0;
            c.haptic(Haptic::Reject);
            return;
        }
        self.accel = (self.accel + n.abs() as f32).min(12.0);
        let step = pick(self.accel > 6.0, 2.0, 1.0) as i32;
        let from = pos_of(self.want.or(Self::told(v)).unwrap_or(Vac::Off));
        let mut to = (from + n * step).clamp(0, TOP);
        if to == 1 && !Self::auto_ok(v) {
            to = pick(n > 0, 2.0, 0.0) as i32;
        }
        if to == from {
            self.val.v += n as f32 * 0.3;
            c.haptic(Haptic::Reject);
            return;
        }
        // Off and automatic are places to stop at: they click harder.
        c.haptic(if to <= 1 { Haptic::Click } else { Haptic::Tick });
        self.want = Some(vac_at(to));
        self.age = 0.0;
        self.unsent = true;
    }

    pub fn update(&mut self, dt: f32, near: bool, c: &mut Ctx) {
        self.t += dt;
        self.off_for = if near { 0.0 } else { self.off_for + dt };
        let watch = self.off_for < 1.0;
        if watch != self.watching {
            self.watching = watch;
            c.act(Action::Machine(Cmd::WatchExtras(watch)));
        }
        let v = &c.env.machine;
        let lock = Self::locked(v);
        if lock.is_some() {
            self.sel = false;
        }
        self.idle += dt;
        if self.idle > 10.0 {
            self.sel = false;
        }
        self.accel *= exp(-dt * 5.0);

        // Vacuum: one command once the hand rests.
        self.age += dt;
        if self.unsent && (self.age > 0.35 || !self.sel) {
            self.unsent = false;
            self.sent_at = Some(std::time::Instant::now());
            if let Some(w) = self.want.filter(|_| lock.is_none()) {
                c.act(Action::Machine(Cmd::Vacuum(w)));
            }
        }
        let told = Self::told(v);
        if let (Some(w), false) = (self.want, self.unsent) {
            let answered = v.fans_at > self.sent_at && self.age > 0.6;
            let same = match (w, told) {
                (Vac::Level(a), Some(Vac::Level(b))) => (a as i32 - b as i32).abs() < 2,
                (a, Some(b)) => a == b,
                _ => false,
            };
            if (answered && same) || self.age > 5.0 {
                self.want = None;
            }
        }
        if lock.is_some() {
            self.want = None;
            self.unsent = false;
        }
        // Light
        self.light_age += dt;
        if let Some(w) = self.want_light {
            let answered = v.fans_at > self.light_at && self.light_age > 0.6;
            if (answered && v.extras.is_some_and(|x| x.light == w)) || self.light_age > 5.0 {
                self.want_light = None;
            }
        }

        // What runs: the asked-for power by hand, else what the machine reports.
        let real = v.extras.and_then(|x| x.vac).unwrap_or(0) as f32 / 100.0;
        let shown = match self.want {
            Some(Vac::Level(p)) => p as f32 / 100.0,
            Some(Vac::Off) => 0.0,
            _ => real,
        };
        self.val.to = shown;
        self.val.step(dt);
        let mode = self.want.or(told);
        self.auto.to = pick(mode == Some(Vac::Auto), 1.0, 0.0);
        self.auto.step(dt);
        self.lit.to = pick(self.light_now(v), 1.0, 0.0);
        self.lit.step(dt);
        let s = clamp01(self.val.x);
        self.spin += dt * (0.06 + 1.6 * s);
        if self.spin > 64.0 {
            self.spin -= 64.0;
        }
        self.glow[0].to = pick(self.sel, 1.0, 0.0);
        self.glow[1].to = 0.0;
        for g in &mut self.glow {
            g.step(dt);
        }
        self.focus.to = pick(self.sel, 1.0, 0.0);
        self.focus.step(dt);
        self.shake.step(dt);
        self.known.to = pick(v.extras.is_some() && v.link == Link::Online, 1.0, 0.0);
        self.known.step(dt);

        let pct = (shown * 100.0 + 0.5) as i32;
        self.big[0].set(&if pct > 0 { format!("{pct}") } else { "Off".into() });
        self.big[1].set(if self.light_now(v) { "On" } else { "Off" });
        self.pill.set(match mode {
            Some(Vac::Auto) => "Auto",
            Some(Vac::Level(_)) => "Manual",
            Some(Vac::Off) => "Off",
            None => "",
        });
        let auto_idle = mode == Some(Vac::Auto) && pct == 0;
        self.foot_warn = lock.is_some();
        self.foot.set(match lock {
            Some(l) => l,
            None if self.sel && Self::auto_ok(v) => "Turn: off · auto · power",
            None if self.sel => "Turn to set the power",
            None if auto_idle => "Vacuum starts with the spindle",
            None => "Tap the vacuum or the light",
        });
        let [b0, b1] = &mut self.big;
        for s in [b0, b1, &mut self.pill, &mut self.foot] {
            s.step(dt);
        }
    }

    pub fn draw(&self, p: &mut Painter, env: &Env, intro: f32) {
        let e = |a: f32, b: f32| out5(ramp(intro, a, b));
        let f = self.focus();
        let kn = clamp01(self.known.x);
        let sx = self.shake.x;
        let online = matches!(env.machine.link, Link::Online | Link::Busy);
        p.push(sx, 0.0, 1.0, 1.0);

        // --- Vacuum, left ---
        let k = e(0.05, 0.75);
        let g = self.glow[0].x;
        let gc = clamp01(g);
        let v = self.power();
        let au = clamp01(self.auto.x);
        let acc = PAL.accent.mix(Rgb::hex(0xc8ffe0), 0.35 * gc);
        gauge(p, 0, v * k, g, PAL.b, acc, k, k * kn);
        // Automatic: a slow light running round the empty part of the arc.
        if au > 0.02 && kn > 0.1 {
            let base = 0.5 + 0.075;
            let q = (self.t * 0.22).rem_euclid(1.0);
            p.comet(180.0, 180.0, 160.0, 2.4, base + 0.35 * q, 0.09, acc, 0.55 * au * k);
        }
        let x = COL[0] - 4.0 * g;
        p.text_tr(Face::Caption, x, 92.0, Align::Center, 1.8, MUTE.mix(INK, 0.35 * gc), k, "VACUUM");
        let y = 136.0 + 12.0 * (1.0 - k);
        if online && kn > 0.3 {
            let pct = self.big[0].cur != "Off";
            if pct {
                p.glow(x, 122.0, 30.0, acc, (0.12 + 0.25 * v) * k);
                let w = p.big(Face::Thin, x - 8.0, y, 44.0, Align::Center, 7.0 * (1.0 - k), INK, k, &whole(v * 100.0));
                p.big(Face::Display, x - 6.0 + w / 2.0, y - 12.0, 20.0, Align::Left, 0.0, acc, k, "%");
            } else {
                self.big[0].big(p, Face::Display, x, y - 4.0, 32.0, INK.mix(MUTE, 0.3), k);
            }
        } else {
            p.big(Face::Thin, x, y, 44.0, Align::Center, 0.0, INK, 0.4 * k, "-");
        }
        self.vortex(p, x, 192.0, 34.0 + 5.0 * g, v * kn, au, acc, k * lerp(0.35, 1.0, kn));
        self.mode_pill(p, x, 262.0 + 2.0 * g, au, gc, acc, k * kn);

        // --- Light, right ---
        let k2 = e(0.13, 0.83);
        let back = 1.0 - 0.55 * f;
        let l = clamp01(self.lit.x);
        let x2 = COL[1];
        p.text_tr(Face::Caption, x2, 92.0, Align::Center, 1.8, MUTE, k2 * back, "LIGHT");
        if online && kn > 0.3 {
            self.big[1].big(p, Face::Display, x2, y - 4.0, 32.0, INK.mix(LAMP, 0.35 * l), k2 * back);
        } else {
            p.big(Face::Thin, x2, y, 44.0, Align::Center, 0.0, INK, 0.4 * k2, "-");
        }
        self.lamp(p, x2, 192.0, l, k2 * back * lerp(0.35, 1.0, kn));
        p.text(Face::Caption, x2, 266.0, Align::Center, MUTE, 0.8 * k2 * back * kn, "Tap to switch");
        p.pop();

        hairline(p, e(0.2, 0.9) * (1.0 - 0.6 * f));
        self.foot.text(p, Face::Caption, 180.0 + sx, 304.0, 190.0, if self.foot_warn { WARN } else { MUTE }, e(0.4, 1.0));
    }

    /// Air drawn in: rings of light spiralling into the middle, faster with power.
    #[allow(clippy::too_many_arguments)]
    fn vortex(&self, p: &mut Painter, x: f32, y: f32, r: f32, v: f32, auto: f32, c: Rgb, a: f32) {
        p.circle(x, y, r - 2.0, c, (0.05 + 0.08 * v) * a);
        p.ring(x, y, r - 2.0, 1.0, c, (0.18 + 0.2 * auto) * a);
        for (i, (rr, w, len)) in [(0.86, 2.4, 0.22), (0.64, 2.0, 0.18), (0.42, 1.6, 0.14)].into_iter().enumerate() {
            // Inner rings turn faster: air speeds up towards the nozzle.
            let sp = self.spin * (1.0 + 0.6 * i as f32);
            let a0 = sp + i as f32 * 0.37;
            p.comet(x, y, r * rr, w, a0, len * (0.6 + 1.0 * v), c.mix(INK, 0.25 * i as f32), (0.25 + 0.65 * v) * a);
        }
        // Dust, pulled in along a spiral
        if v > 0.02 {
            for d in 0..6 {
                let q = (self.spin * 0.7 + d as f32 / 6.0).rem_euclid(1.0);
                let rr = r * (0.95 - 0.8 * q);
                let ang = d as f32 / 6.0 + q * 0.9;
                p.circle(x + rr * sin1(ang), y - rr * sin1(ang + 0.25), 1.6, INK, (1.0 - q) * v * 0.8 * a);
            }
        }
        p.circle(x, y, r * 0.18, PANEL.mix(INK, 0.85), a);
        p.circle(x, y, r * 0.09, PANEL, a);
    }

    /// Off, Auto or Manual, in a capsule; Auto breathes.
    #[allow(clippy::too_many_arguments)]
    fn mode_pill(&self, p: &mut Painter, x: f32, y: f32, auto: f32, g: f32, c: Rgb, a: f32) {
        if self.pill.cur.is_empty() || a < 0.02 {
            return;
        }
        let w = 78.0 + 6.0 * g;
        let breathe = 0.5 + 0.5 * sin1(self.t * 0.5);
        p.rrect(x - w / 2.0, y - 15.0, w, 30.0, 15.0, c.mix(PANEL, 0.75 - 0.25 * auto), (0.6 + 0.3 * auto) * a);
        p.rrect_line(x - w / 2.0, y - 15.0, w, 30.0, 15.0, 1.2, c, (0.25 + 0.35 * auto * breathe + 0.3 * g) * a);
        if auto > 0.02 {
            p.glow(x, y, 34.0, c, 0.22 * auto * breathe * a);
        }
        self.pill.text(p, Face::Body, x, y + 5.0, w - 12.0, INK.mix(c, 0.2 * auto), a);
    }

    /// A lamp from below: a lens that blooms, with rays when on.
    fn lamp(&self, p: &mut Painter, x: f32, y: f32, l: f32, a: f32) {
        if l > 0.01 {
            p.glow(x, y, 34.0 + 10.0 * l, LAMP, 0.5 * l * a);
            let n = 12;
            for i in 0..n {
                let ang = i as f32 / n as f32 + self.t * 0.015;
                let (r0, r1) = (26.0, 26.0 + 8.0 * l + 3.0 * sin1(self.t * 0.4 + i as f32 * 0.37));
                let (s, c) = (sin1(ang), sin1(ang + 0.25));
                p.tick_mark(x + s * r0, y - c * r0, x + s * r1, y - c * r1, 1.6, LAMP, 0.7 * l * a);
            }
        }
        p.circle(x, y, 20.0, PANEL.mix(LAMP, 0.15 + 0.75 * l), a);
        p.ring(x, y, 20.0, 1.4, LAMP.mix(INK, 0.3), (0.3 + 0.5 * l) * a);
        p.circle(x - 6.0, y - 6.0, 5.0, INK, (0.15 + 0.6 * l) * a);
    }
}
