//! Home, change tool, calibrate, go to. Everything here moves the machine by itself,
//! so everything takes a deliberate hold.

use crate::app::{Ctx, Swap};
use crate::env::*;
use crate::font::Face;
use crate::icons::*;
use crate::machine::{is_3d_probe, probe_3d, tool_label, Cmd, Cont, Fw, Goto, Link, Op, State, View};
use crate::math::*;
use crate::orb::Palette;
use crate::raster::{Align, Painter};
use crate::theme::*;

const HOLD_SECS: f32 = 1.1;
const AT: [(f32, f32); 4] = [(118.0, 122.0), (242.0, 122.0), (118.0, 236.0), (242.0, 236.0)];
const R: f32 = 51.0;
const HOME: usize = 0;
const CHANGE: usize = 1;
const CALIBRATE: usize = 2;
const GOTO: usize = 3;
/// The picker's own button
const GO: usize = 4;
const NAMES: [&str; 4] = ["Home", "Change", "Calibrate", "Go to"];
const PALS: [Palette; 4] = [RUN, HOLD, AXIS[2], AXIS[1]];

/// Where Go to can go: what the Controller offers, for this machine.
fn places(v: &View) -> Vec<(Goto, &'static str, &'static str)> {
    let mut p = vec![(Goto::Clearance, "Clearance", "Up and out of the way"), (Goto::WorkOrigin, "Work origin", "X/Y zero of the work")];
    if let Some((x, y)) = v.index.as_ref().and_then(|i| i.origin) {
        p.push((Goto::PathOrigin(x, y), "Path origin", "Lower left of the job"));
    }
    p.push((Goto::Anchor1, "Anchor 1", "The first anchor"));
    if v.status.model == 1 {
        p.push((Goto::Anchor2, "Anchor 2", "The second anchor"));
    }
    p
}
/// Places on the picker's wheel: probe, 3D probe, T1 …
const LAST: i32 = 100;
fn tool_at(i: i32, fw: Option<Fw>) -> i32 {
    match i {
        0 => 0,
        1 => probe_3d(fw.unwrap_or(Fw::Community)),
        i => i - 1,
    }
}
fn place_of(t: i32) -> i32 {
    match t {
        t if t <= 0 => 0,
        t if is_3d_probe(t) => 1,
        t => (t + 1).min(LAST),
    }
}

pub struct Actions {
    press: Option<usize>,
    held: f32,
    last: usize,
    glow: [Spring; 4],
    /// Which picker is open: Change or Go to
    kind: usize,
    place: usize,
    pscroll: Spring,
    sent: Option<(u32, usize)>,
    sent_for: f32,
    fired: bool,
    /// What we started and the machine is now doing
    doing: Option<usize>,
    quiet: f32,
    note: &'static str,
    note_t: f32,
    foot: Swap,
    foot_warn: bool,
    shake: Spring,
    spin: f32,
    // Tool picker
    open: bool,
    vis: Spring,
    /// Place on the wheel, and the tool that is there
    sel: i32,
    tool: i32,
    scroll: Spring,
    idle: f32,
    name: Swap,
    accel: f32,
}
impl Default for Actions {
    fn default() -> Self {
        Self::new()
    }
}

impl Actions {
    pub fn new() -> Actions {
        Actions {
            press: None,
            held: 0.0,
            last: HOME,
            glow: [Spring::new(0.0, 2.6, 0.62); 4],
            kind: CHANGE,
            place: 0,
            pscroll: Spring::new(0.0, 2.6, 0.8),
            sent: None,
            sent_for: 0.0,
            fired: false,
            doing: None,
            quiet: 0.0,
            note: "",
            note_t: 0.0,
            foot: Swap::default(),
            foot_warn: false,
            shake: Spring::new(0.0, 7.0, 0.22),
            spin: 0.0,
            open: false,
            vis: Spring::new(0.0, 1.9, 0.82),
            sel: 2,
            tool: 1,
            scroll: Spring::new(1.0, 2.6, 0.8),
            idle: 0.0,
            name: Swap::default(),
            accel: 0.0,
        }
    }
    pub fn pressing(&self) -> bool {
        self.press.is_some()
    }
    /// A hold has just done its job: the finger has nothing more to say.
    pub fn take_fired(&mut self) -> bool {
        std::mem::take(&mut self.fired)
    }
    pub fn cancel_press(&mut self) {
        self.press = None;
    }
    pub fn leave(&mut self) {
        self.press = None;
        self.open = false;
    }
    pub fn picking(&self) -> Option<i32> {
        (self.open && self.kind == CHANGE).then_some(self.tool)
    }
    /// How far a hold has come; keeps the liquid up while work is under way.
    pub fn energy(&self) -> f32 {
        let busy = pick(self.doing.is_some() || self.sent.is_some(), 0.42 + 0.06 * sin1(self.spin * 0.5), 0.0);
        clamp01(self.held / HOLD_SECS).max(busy)
    }
    pub fn palette(&self) -> Palette {
        PALS[if self.open { self.kind } else { self.last }]
    }

    fn op(&self, b: usize, v: &View) -> Op {
        match b {
            HOME => Op::Home,
            CALIBRATE => Op::Calibrate,
            GO if self.kind == GOTO => Op::Goto(places(v).get(self.place).map_or(Goto::Clearance, |p| p.0)),
            _ => Op::Change(self.tool),
        }
    }
    pub fn going(&self) -> bool {
        self.open && self.kind == GOTO
    }
    fn refused(&self, b: usize, v: &View) -> Option<&'static str> {
        match v.link {
            Link::Online => {}
            Link::Busy => return Some("Console in use elsewhere"),
            _ => return Some("Machine offline"),
        }
        if self.sent.is_some() {
            return Some("One thing at a time");
        }
        if b == CHANGE || (b == GO && self.kind == CHANGE && !self.open) {
            // Opening the picker: any tool but the present one will do.
            return Op::Change(if v.status.tool == 1 { 2 } else { 1 }).refused(&v.status);
        }
        if b == GO && self.kind == CHANGE && is_3d_probe(self.tool) && v.fw.is_none() {
            return Some("Identifying machine");
        }
        if b == GOTO {
            return Op::Goto(Goto::Clearance).refused(&v.status);
        }
        self.op(b, v).refused(&v.status)
    }
    fn say(&mut self, t: &'static str, c: &mut Ctx) {
        self.note = t;
        self.note_t = 3.2;
        self.shake.v += 60.0;
        c.haptic(Haptic::Reject);
    }
    fn hit(x: f32, y: f32) -> Option<usize> {
        AT.iter().position(|(bx, by)| (x - bx) * (x - bx) + (y - by) * (y - by) < 60.0 * 60.0)
    }

    pub fn touch_down(&mut self, x: f32, y: f32, c: &mut Ctx) {
        self.idle = 0.0;
        self.press = None;
        let b = if self.open {
            ((226.0..292.0).contains(&y) && (50.0..310.0).contains(&x)).then_some(GO)
        } else {
            Self::hit(x, y).filter(|b| *b != CHANGE && *b != GOTO)
        };
        let Some(b) = b else { return };
        self.note_t = 0.0;
        if let Some(t) = self.refused(b, &c.env.machine) {
            self.say(t, c);
            return;
        }
        self.press = Some(b);
        self.last = if b == GO { self.kind } else { b };
        c.haptic(Haptic::Tick);
    }

    pub fn tap(&mut self, x: f32, y: f32, c: &mut Ctx) {
        self.idle = 0.0;
        if self.open {
            if y > 294.0 && (100.0..260.0).contains(&x) {
                self.open = false;
                c.haptic(Haptic::Click);
            } else if (110.0..215.0).contains(&y) && (x - 180.0).abs() > 70.0 {
                // Tapping a neighbour brings it to the middle.
                self.turn(pick(x > 180.0, 1.0, -1.0) as i32, c);
            }
            return;
        }
        match Self::hit(x, y) {
            Some(CHANGE) => {
                if let Some(t) = self.refused(CHANGE, &c.env.machine) {
                    self.say(t, c);
                    return;
                }
                self.last = CHANGE;
                self.kind = CHANGE;
                self.open = true;
                self.note_t = 0.0;
                let st = &c.env.machine.status;
                let next = c.env.machine.index.as_ref().and_then(|i| i.steps.iter().map(|s| s.tool).find(|t| *t != st.tool && (0..LAST).contains(t)));
                let cur = if (0..LAST).contains(&st.tool) { st.tool } else { 0 };
                self.sel = place_of(next.unwrap_or(cur + 1));
                self.tool = tool_at(self.sel, c.env.machine.fw);
                self.scroll.set(self.sel as f32 - 1.4);
                c.haptic(Haptic::Click);
            }
            Some(GOTO) => {
                if let Some(t) = self.refused(GOTO, &c.env.machine) {
                    self.say(t, c);
                    return;
                }
                self.last = GOTO;
                self.kind = GOTO;
                self.open = true;
                self.note_t = 0.0;
                self.place = 0;
                self.pscroll.set(-1.2);
                c.haptic(Haptic::Click);
            }
            Some(_) if self.note_t <= 0.0 && self.sent.is_none() => {
                self.note = "Keep holding to start";
                self.note_t = 2.0;
            }
            _ => {}
        }
    }

    fn turn(&mut self, n: i32, c: &mut Ctx) {
        if self.kind == GOTO {
            let len = places(&c.env.machine).len() as i32;
            let to = (self.place as i32 + n).clamp(0, len - 1) as usize;
            if to == self.place {
                self.pscroll.v += n as f32 * 3.0;
                c.haptic(Haptic::Reject);
            } else {
                self.place = to;
                c.haptic(Haptic::Tick);
            }
            self.held = 0.0;
            self.note_t = 0.0;
            return;
        }
        let to = (self.sel + n).clamp(0, LAST);
        if to == self.sel {
            self.scroll.v += n as f32 * 3.0;
            c.haptic(Haptic::Reject);
        } else {
            self.sel = to;
            self.tool = tool_at(to, c.env.machine.fw);
            c.haptic(Haptic::Tick);
        }
        self.idle = 0.0;
        self.held = 0.0;
        self.note_t = 0.0;
    }
    pub fn knob(&mut self, n: i32, c: &mut Ctx) {
        // Turning while pressing means the hand is doing something else.
        self.press = None;
        if !self.open {
            c.haptic(Haptic::Tick);
            return;
        }
        self.accel = (self.accel + n.abs() as f32).min(14.0);
        let k = if self.accel > 9.0 { 3 } else { 1 };
        self.turn(n * k, c);
    }

    pub fn update(&mut self, dt: f32, showing: bool, c: &mut Ctx) {
        let v = &c.env.machine;
        self.spin += dt;
        self.idle += dt;
        self.note_t = (self.note_t - dt).max(0.0);
        self.accel *= exp(-dt * 5.0);
        if !showing {
            self.press = None;
        }
        if self.open && self.idle > 40.0 {
            self.open = false;
        }
        // Holding
        match self.press {
            Some(b) => {
                // Looked at again every frame: the machine may move on meanwhile.
                if let Some(t) = self.refused(b, v) {
                    self.press = None;
                    self.say(t, c);
                } else {
                    let was = self.held;
                    self.held += dt;
                    if (self.held / HOLD_SECS * 8.0) as i32 != (was / HOLD_SECS * 8.0) as i32 {
                        c.haptic(Haptic::Tick);
                    }
                    if self.held >= HOLD_SECS {
                        self.press = None;
                        self.fired = true;
                        self.sent = Some((v.op_seq.wrapping_add(1), self.last));
                        self.sent_for = 0.0;
                        c.act(Action::Machine(Cmd::Operate(self.op(b, v))));
                        c.haptic(Haptic::Confirm);
                    }
                }
            }
            None => self.held = (self.held - dt * 2.4).max(0.0),
        }
        let v = &c.env.machine;
        if let Some((seq, b)) = self.sent {
            self.sent_for += dt;
            let mine = v.op_seq == seq;
            let fail = match v.op {
                Cont::Sent if mine => {
                    self.sent = None;
                    self.doing = Some(b);
                    self.quiet = 0.0;
                    self.open = false;
                    None
                }
                Cont::Console if mine => Some("Console in use elsewhere"),
                Cont::Gone if mine => Some("Not possible right now"),
                Cont::NoAnswer if mine => Some("No answer from the machine"),
                _ if self.sent_for > 9.0 => Some("No answer from the machine"),
                _ => None,
            };
            if let Some(t) = fail {
                self.sent = None;
                self.say(t, c);
            }
        }
        let v = &c.env.machine;
        if self.doing.is_some() {
            // Finished when it has been resting for a moment.
            let rest = v.link != Link::Online || matches!(v.status.state, State::Idle | State::Alarm);
            self.quiet = if rest { self.quiet + dt } else { 0.0 };
            if self.quiet > 3.0 {
                self.doing = None;
            }
        }
        let live = self.sent.map(|s| s.1).or(self.doing);
        for (i, g) in self.glow.iter_mut().enumerate() {
            g.to = pick(self.press.is_some_and(|b| b == i) || live == Some(i), 1.0, 0.0);
            g.step(dt);
        }
        let lock = self.refused(if self.open { GO } else { HOME }, v);
        let (t, warn) = if self.note_t > 0.0 {
            (self.note, true)
        } else {
            match (live, lock) {
                (Some(HOME), _) => ("Homing…", false),
                (Some(CHANGE), _) if v.status.state == State::Tool => ("Waiting for you", true),
                (Some(CHANGE), _) => ("Changing tool…", false),
                (Some(GOTO), _) => ("On its way…", false),
                (Some(_), _) => ("Measuring the tool…", false),
                (None, Some(l)) => (l, true),
                _ => ("Hold to start", false),
            }
        };
        self.foot_warn = warn;
        self.foot.set(t);
        self.foot.step(dt);
        self.vis.to = pick(self.open, 1.0, 0.0);
        self.vis.step(dt);
        self.scroll.to = self.sel as f32;
        self.scroll.step(dt);
        self.place = self.place.min(places(v).len().saturating_sub(1));
        self.pscroll.to = self.place as f32;
        self.pscroll.step(dt);
        self.shake.step(dt);
        let info = v.index.as_ref().and_then(|i| i.tool(self.tool)).map(|t| {
            let d = if t.diameter > 0.0 { format!("{} mm", crate::alerts::trim_num(t.diameter)) } else { String::new() };
            [t.name.as_str(), &d].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ")
        });
        let name = match info {
            _ if self.tool == v.status.tool => "In the spindle".into(),
            _ if self.tool == 0 => "Makera's own probe".into(),
            _ if is_3d_probe(self.tool) => "Three-axis touch probe".into(),
            Some(s) if !s.is_empty() => s,
            _ => "Turn to choose".into(),
        };
        self.name.set(&name);
        self.name.step(dt);
    }

    pub fn draw(&self, p: &mut Painter, env: &Env, intro: f32, time: f32) {
        let k = clamp01(self.vis.x);
        if k < 0.99 {
            let q = 1.0 - k;
            p.push(0.0, 0.0, 1.0 - 0.14 * k, q * q);
            self.draw_buttons(p, env, intro, time);
            p.pop();
        }
        if k > 0.01 {
            p.push(0.0, 0.0, 0.84 + 0.16 * self.vis.x, k * k);
            if self.kind == GOTO {
                self.draw_goto(p, env, time);
            } else {
                self.draw_picker(p, env);
            }
            p.pop();
        }
    }

    fn draw_buttons(&self, p: &mut Painter, env: &Env, intro: f32, time: f32) {
        let h = clamp01(self.held / HOLD_SECS);
        let live = self.sent.map(|s| s.1).or(self.doing);
        for i in 0..4 {
            let pop = back(ramp(intro, 0.10 + 0.10 * i as f32, 0.65 + 0.10 * i as f32)).max(0.0);
            let a = pop.min(1.0);
            let pal = &PALS[i];
            let g = self.glow[i].x;
            let gc = clamp01(g);
            let off = self.refused(i, &env.machine).is_some() && live != Some(i);
            let on = pick(off, 0.38, 1.0);
            let mine = pick(self.press == Some(i) || (self.held > 0.0 && self.last == i), h, 0.0);
            let (bx, by) = AT[i];
            // Held, it is drawn in; let go, it springs back.
            let (x, y) = (bx + self.shake.x * pick(self.last == i, 0.6, 0.0), by + 10.0 * (1.0 - a));
            let r = (R - 3.0 * g + 1.2 * sin1(time * 0.22 + i as f32 * 0.33)) * pop;
            // Light only where something happens
            let lit = 0.55 * gc + 0.2 * mine;
            if lit > 0.02 {
                p.glow(x, y, r * 1.45, pal.accent, (0.10 + lit) * a * on);
            }
            p.circle(x, y, r, PANEL.mix(pal.b, 0.20 + 0.22 * gc), 0.84 * a);
            // Filling up from below
            if mine > 0.01 {
                p.circle(x, y, r * smooth(mine), pal.accent.mix(pal.b, 0.35), 0.75 * a);
            }
            p.ring(x, y, r, 1.4, pal.accent, (0.28 + 0.4 * gc) * a * on);
            p.arc(x, y, r, 2.0, 0.86, 0.22, pal.rim, pal.accent, 0.55 * a * on);
            if mine > 0.01 {
                p.arc(x, y, r + 5.0, 4.0, 0.0, mine, pal.b, pal.accent, a);
                let (sn, cs) = (sin1(mine), sin1(mine + 0.25));
                p.glow(x + (r + 5.0) * sn, y - (r + 5.0) * cs, 14.0, pal.accent, 0.9 * a);
                p.circle(x + (r + 5.0) * sn, y - (r + 5.0) * cs, 3.4, INK, a);
            }
            if live == Some(i) {
                p.comet(x, y, r + 5.0, 3.2, self.spin * 0.8, 0.45, pal.accent, 0.95 * a);
                let q = (self.spin * 0.5).rem_euclid(1.0);
                p.ring(x, y, r + 4.0 + 16.0 * q, 1.6, pal.accent, (1.0 - q) * 0.5 * a);
            }
            let ink = INK;
            self.glyph(p, i, x, y - 10.0 * pop, 18.0 * pop, ink, pal.accent, a * on, time, live == Some(i) || mine > 0.0);
            p.text(Face::Body, x, y + 29.0, Align::Center, ink, a * on, NAMES[i]);
        }
        let a = out5(ramp(intro, 0.5, 1.1));
        self.foot.text(p, Face::Caption, 180.0 + self.shake.x, 315.0, 190.0, if self.foot_warn { WARN } else { MUTE }, a);
        if h > 0.01 {
            let pal = &PALS[self.last];
            p.arc(180.0, 180.0, 173.0, 4.0, 0.0, h, pal.b, pal.accent, 1.0);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn glyph(&self, p: &mut Painter, i: usize, x: f32, y: f32, s: f32, c: Rgb, acc: Rgb, a: f32, time: f32, lively: bool) {
        let rate = pick(lively, 0.9, 0.22);
        match i {
            HOME => {
                // Arrow settling into its corner
                let q = (time * rate).rem_euclid(1.0);
                let m = 0.30 * (1.0 - out5(ramp(q, 0.0, 0.55)));
                icon(p, Icon::Home, x, y + m * 6.0, s, c, a);
                p.circle(x, y + 0.30 * s, 0.15 * s, acc, a * (0.55 + 0.45 * sin1(time * rate)));
            }
            CHANGE => {
                let t = self.spin * pick(lively, 0.5, 0.06);
                for q in 0..2 {
                    let o = t + q as f32 * 0.5;
                    p.arc(x, y, 0.92 * s, 2.6, o, 0.34, c, acc, a);
                    let e = o + 0.34;
                    let (hx, hy) = (x + 0.92 * s * sin1(e), y - 0.92 * s * sin1(e + 0.25));
                    for d in [-0.10, 0.15] {
                        let b = e + 0.5 + d;
                        p.line(hx, hy, hx + 0.42 * s * sin1(b + 0.25 + 0.02), hy - 0.42 * s * sin1(b + 0.5 + 0.02), 2.6, acc, a);
                    }
                }
                p.rrect(x - 2.5, y - 0.48 * s, 5.0, 0.55 * s, 2.0, c, a);
                p.rrect(x - 1.5, y + 0.05 * s, 3.0, 0.42 * s, 1.5, c, a);
            }
            GOTO => {
                // A marker, and a dot gliding onto it
                let q = (time * pick(lively, 0.6, 0.2)).rem_euclid(1.0);
                let k = smooth(ramp(q, 0.0, 0.6));
                p.ring(x + 0.25 * s, y + 0.1 * s, 0.42 * s, 1.8, acc, a);
                p.ring(x + 0.25 * s, y + 0.1 * s, 0.14 * s, 1.6, acc, a);
                let (dx, dy) = (x - 0.7 * s, y - 0.6 * s);
                let (px, py) = (lerp(dx, x + 0.25 * s, k), lerp(dy, y + 0.1 * s, k));
                p.tick_mark(dx, dy, px, py, 1.4, c, 0.35 * a);
                p.glow(px, py, 10.0, acc, 0.6 * a);
                p.circle(px, py, 3.4, c, a);
            }
            _ => {
                // Down until it touches, then the plate lights up
                let q = (time * pick(lively, 0.7, 0.30)).rem_euclid(1.0);
                let down = smooth(ramp(q, 0.05, 0.42)) * (1.0 - smooth(ramp(q, 0.58, 0.95)));
                let dy = (-0.42 + 0.42 * down) * s;
                p.rrect(x - 4.0, y - 0.82 * s + dy, 8.0, 0.80 * s, 3.5, c, a);
                p.rrect(x - 2.0, y - 0.10 * s + dy, 4.0, 0.68 * s, 2.0, c, a);
                let hit = ramp(q, 0.36, 0.42) * (1.0 - ramp(q, 0.58, 0.8));
                p.glow(x, y + 0.72 * s, 15.0, acc, hit * a);
                p.rrect(x - 0.82 * s, y + 0.72 * s, 1.64 * s, 3.0, 1.5, MUTE.mix(acc, hit), a);
                if hit > 0.02 {
                    p.arc(x, y + 0.80 * s, 0.55 * s + 0.4 * s * hit, 1.6, 0.80, 0.4, acc, acc, 0.6 * hit * a);
                }
            }
        }
    }

    /// Tool numbers on a wheel, the middle one large.
    fn draw_picker(&self, p: &mut Painter, env: &Env) {
        let pal = &HOLD;
        let sx = self.shake.x;
        p.text_tr(Face::Caption, 180.0, 62.0, Align::Center, 2.8, pal.accent, 1.0, "CHANGE TO");
        let cur = env.machine.status.tool;
        let t = match cur {
            -1 => "Spindle empty".to_string(),
            n => format!("Now: {}", tool_label(n)),
        };
        p.text(Face::Caption, 180.0, 84.0, Align::Center, MUTE, 1.0, &t);
        p.glow(180.0, 140.0, 78.0, pal.accent, 0.22);
        let first = (self.scroll.x - 2.6).floor() as i32;
        for n in first..=first + 6 {
            if !(0..=LAST).contains(&n) {
                continue;
            }
            let d = n as f32 - self.scroll.x;
            let ad = d.abs();
            if ad > 2.2 {
                continue;
            }
            let near = smooth(1.0 - ad);
            let size = lerp(27.0, 70.0, near);
            // On a wheel: neighbours sit closer together towards the edge.
            let x = 180.0 + sx + d * (92.0 - 12.0 * ad);
            // Long names need elbow room.
            let room = 24.0 * clamp01(1.0 - (self.scroll.x - 1.0).abs()) + 8.0 * clamp01(1.0 - self.scroll.x.abs());
            let x = x + d.clamp(-1.0, 1.0) * room;
            let y = 141.0 + size * 0.34 - 3.0 * near;
            let a = (1.0 - 0.40 * ad).clamp(0.0, 1.0);
            let c = INK.mix(pal.accent, 0.25 * near);
            let tool = tool_at(n, env.machine.fw);
            let t = match n {
                0 | 1 if near > 0.5 => tool_label(tool),
                0 => "P".into(),
                1 => "3D".into(),
                _ if near > 0.5 => tool_label(tool),
                _ => tool.to_string(),
            };
            let size = match n {
                0 => lerp(27.0, 40.0, near),
                1 => lerp(24.0, 34.0, near),
                _ => size,
            };
            p.big(Face::Display, x, y, size, Align::Center, 1.5 * ad, c, a * pick(tool == cur, 0.55, 1.0), &t);
        }
        self.name.text(p, Face::Body, 180.0, 206.0, 250.0, INK, 0.8);
        // Hold to change
        let h = clamp01(self.held / HOLD_SECS);
        let busy = self.sent.is_some();
        let off = self.refused(GO, &env.machine).is_some() && !busy;
        let sq = pick(self.press.is_some(), 2.0, 0.0);
        let (x, w) = (62.0 + sq + sx, 236.0 - 2.0 * sq);
        let on = pick(off, 0.4, 1.0);
        p.rrect(x, 232.0 + sq * 0.5, w, 54.0 - sq, 27.0, pal.accent.mix(PANEL, 0.72), 0.92 * on);
        if h > 0.01 && !busy {
            p.rrect(x, 232.0 + sq * 0.5, 54.0 + (w - 54.0) * smooth(h), 54.0 - sq, 27.0, pal.accent, 1.0);
        }
        p.rrect_line(x, 232.0 + sq * 0.5, w, 54.0 - sq, 27.0, 1.4, pal.accent, 0.55 * on);
        if busy {
            p.arc(90.0, 259.0, 9.0, 2.4, self.spin * 1.1, 0.28, pal.b, INK, 1.0);
        }
        let label = if busy { "Starting…" } else if h > 0.02 { "Hands clear…" } else { "Hold to change" };
        p.text(Face::Title, 180.0 + sx, 266.0, Align::Center, INK.mix(Rgb::hex(0x120a04), pick(busy, 0.0, smooth(h * 1.6 - 0.3))), pick(off, 0.5, 1.0), label);
        let warn = self.note_t > 0.0;
        p.text(Face::Body, 180.0, 316.0, Align::Center, if warn { WARN } else { INK }, pick(warn, 1.0, 0.6), if warn { self.note } else { "Cancel" });
        if h > 0.01 {
            p.arc(180.0, 180.0, 173.0, 4.0, 0.0, h, pal.b, pal.accent, 1.0);
        }
    }

    /// Places on a wheel, like the tools, each with its sign.
    fn draw_goto(&self, p: &mut Painter, env: &Env, time: f32) {
        let pal = &AXIS[1];
        let sx = self.shake.x;
        let ps = places(&env.machine);
        p.text_tr(Face::Caption, 180.0, 62.0, Align::Center, 2.8, pal.accent, 1.0, "GO TO");
        p.text(Face::Caption, 180.0, 84.0, Align::Center, MUTE, 1.0, "At clearance height");
        p.glow(180.0, 142.0, 78.0, pal.accent, 0.2);
        for (i, (_, name, _)) in ps.iter().enumerate() {
            let d = i as f32 - self.pscroll.x;
            let ad = d.abs();
            if ad > 1.8 {
                continue;
            }
            let near = smooth(1.0 - ad.min(1.0));
            let x = 180.0 + sx + d * 128.0;
            let a = (1.0 - 0.55 * ad).clamp(0.0, 1.0);
            // A sign for each place
            let (gx, gy) = (x, 128.0);
            let s = lerp(9.0, 18.0, near);
            match i {
                0 => {
                    for k in 0..3 {
                        let q = (time * 0.5 + k as f32 / 3.0).rem_euclid(1.0);
                        p.tick_mark(gx, gy + s * (0.9 - 1.6 * q), gx, gy + s * (0.4 - 1.6 * q), 2.4, pal.accent, a * (1.0 - q));
                    }
                    p.line(gx - s, gy + s, gx + s, gy + s, 2.0, INK, 0.6 * a);
                }
                1 => {
                    p.line(gx - s, gy, gx + s, gy, 1.6, RED_X, a);
                    p.line(gx, gy - s, gx, gy + s, 1.6, GREEN_Y, a);
                    p.circle(gx, gy, 3.2, WARN, a);
                }
                _ => {
                    p.ring(gx, gy, s * 0.8, 1.8, pal.accent, a);
                    p.circle(gx, gy, 2.8 + near, INK, a);
                }
            }
            p.text_fit(if near > 0.5 { Face::Title } else { Face::Caption }, x, 182.0, Align::Center, 120.0, INK, a, name);
        }
        let sub = ps.get(self.place).map_or("", |p| p.2);
        p.text(Face::Body, 180.0, 208.0, Align::Center, MUTE, 0.9, sub);
        let h = clamp01(self.held / HOLD_SECS);
        let busy = self.sent.is_some();
        let off = self.refused(GO, &env.machine).is_some() && !busy;
        let sq = pick(self.press.is_some(), 2.0, 0.0);
        let (x, w) = (62.0 + sq + sx, 236.0 - 2.0 * sq);
        let on = pick(off, 0.4, 1.0);
        p.rrect(x, 232.0 + sq * 0.5, w, 54.0 - sq, 27.0, pal.accent.mix(PANEL, 0.72), 0.92 * on);
        if h > 0.01 && !busy {
            p.rrect(x, 232.0 + sq * 0.5, 54.0 + (w - 54.0) * smooth(h), 54.0 - sq, 27.0, pal.accent, 1.0);
        }
        p.rrect_line(x, 232.0 + sq * 0.5, w, 54.0 - sq, 27.0, 1.4, pal.accent, 0.55 * on);
        let label = if busy { "Starting…" } else if h > 0.02 { "Hands clear…" } else { "Hold to go" };
        p.text(Face::Title, 180.0 + sx, 266.0, Align::Center, INK, pick(off, 0.5, 1.0), label);
        let warn = self.note_t > 0.0;
        p.text(Face::Body, 180.0, 316.0, Align::Center, if warn { WARN } else { INK }, pick(warn, 1.0, 0.6), if warn { self.note } else { "Cancel" });
        if h > 0.01 {
            p.arc(180.0, 180.0, 173.0, 4.0, 0.0, h, pal.b, pal.accent, 1.0);
        }
    }
}

const RED_X: Rgb = Rgb::hex(0xff5f6a);
const GREEN_Y: Rgb = Rgb::hex(0x53e6a8);
