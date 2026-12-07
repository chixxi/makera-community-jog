//! Full-screen notifications.
//!
//! One alert at a time, the most urgent wins. Alerts that ask for something
//! close by themselves when the machine moves on; results wait to be dismissed.

use crate::app::Ctx;
use crate::env::*;
use crate::font::Face;
use crate::icons::*;
use crate::machine::{Cmd, Cont, Link, Resume, State, View};
use crate::math::*;
use crate::orb::Palette;
use crate::raster::{Align, Painter};
use crate::status::duration;
use crate::theme::*;

const HOLD: f32 = 1.1;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Tool { from: i32, to: i32 },
    Paused,
    Alarm { code: i32 },
    Done { secs: i32 },
    Stopped { percent: i32 },
    Lost,
}
impl Kind {
    /// Can the knob tell the machine to go on?
    fn resume(self) -> Option<Resume> {
        // (Alarms have their own two buttons.)
        match self {
            Kind::Tool { to, .. } => Some(Resume::Tool(to)),
            Kind::Paused => Some(Resume::Paused),
            _ => None,
        }
    }
    /// Alarms the machine lets us clear; the rest need a reset or power cycle.
    fn unlockable(self) -> bool {
        matches!(self, Kind::Alarm { code } if (0..=20).contains(&code))
    }
    /// Raising Z needs a machine that knows where it is.
    fn liftable(self) -> bool {
        self.unlockable() && !matches!(self, Kind::Alarm { code: 2 | 15 })
    }
    pub fn palette(self) -> Palette {
        match self {
            Kind::Tool { .. } | Kind::Paused => HOLD_P,
            Kind::Alarm { .. } | Kind::Lost => ALARM,
            Kind::Done { .. } => RUN,
            Kind::Stopped { .. } => OFFLINE,
        }
    }
    fn haptic(self) -> Haptic {
        match self {
            Kind::Alarm { .. } | Kind::Lost => Haptic::Alarm,
            _ => Haptic::Notify,
        }
    }
}
use crate::theme::HOLD as HOLD_P;

/// What happened and what to do, for every documented halt reason.
pub fn halt(code: i32) -> (&'static str, &'static str) {
    match code {
        1 => ("Stopped", "Halted by hand"),
        2 => ("Homing failed", "Check the axes, then home again"),
        3 => ("Probe failed", "Check the probe and its cable"),
        4 => ("Calibration failed", "Check the tool and the sensor"),
        5 => ("Tool changer", "Homing the changer failed"),
        6 => ("Invalid tool", "The job asks for a missing tool"),
        7 => ("No tool", "A tool was expected but not found"),
        8 => ("Tool in the way", "A tool was found unexpectedly"),
        9 => ("Spindle hot", "Let the spindle cool down"),
        10 => ("Soft limit", "The move would leave the work area"),
        11 => ("Cover open", "Close the cover"),
        12 => ("Probe not ready", "Charge or set the probe"),
        13 => ("Emergency stop", "Release the button when safe"),
        14 => ("Power unit hot", "Let the machine cool down"),
        15 => ("Not homed", "Home the machine first"),
        16 => ("Crash detected", "Check tool and workpiece"),
        21 => ("Hard limit", "An axis hit its limit switch"),
        22 => ("X motor error", "Reset the machine"),
        23 => ("Y motor error", "Reset the machine"),
        24 => ("Z motor error", "Reset the machine"),
        25 => ("Spindle stalled", "Check tool and material, then reset"),
        26 => ("SD card error", "Check the card, then reset"),
        41 => ("Spindle alarm", "Switch the machine off and on"),
        _ => ("Alarm", "Check the machine"),
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Btn {
    /// Continue or resume, by holding
    Go,
    /// Unlock only: nothing moves, a tap will do
    Stay,
    /// Unlock and raise Z, by holding
    Move,
}

pub struct Alerts {
    pub active: Option<Kind>,
    /// Still true, but the user has waved it away
    muted: Option<Kind>,
    /// Asked for on the knob itself: no pop-up when it comes
    expect: Option<(Kind, f32)>,
    /// Kept for the closing animation
    shown: Kind,
    vis: Spring,
    t: f32,
    age: f32,
    press: Option<Btn>,
    held: f32,
    sent_seq: Option<u32>,
    sent_for: f32,
    note: &'static str,
    spin: f32,
    knob: Spring,
    // Edge detection
    was_job: bool,
    job_pct: i32,
    job_secs: i32,
    lost_for: f32,
    prev_tool: i32,
}

impl Default for Alerts {
    fn default() -> Self {
        Self::new()
    }
}
impl Alerts {
    pub fn new() -> Alerts {
        Alerts {
            active: None,
            muted: None,
            expect: None,
            shown: Kind::Paused,
            vis: Spring::new(0.0, 1.7, 0.80),
            t: 0.0,
            age: 0.0,
            press: None,
            held: 0.0,
            sent_seq: None,
            sent_for: 0.0,
            note: "",
            spin: 0.0,
            knob: Spring::new(0.0, 3.0, 0.4),
            was_job: false,
            job_pct: 0,
            job_secs: 0,
            lost_for: 0.0,
            prev_tool: -1,
        }
    }
    /// 0..1, how much of the screen belongs to the alert.
    pub fn cover(&self) -> f32 {
        clamp01(self.vis.x)
    }
    pub fn palette(&self) -> Palette {
        self.shown.palette()
    }
    /// The liquid: rises on arrival, then follows the confirming hold.
    pub fn level(&self) -> f32 {
        match self.shown {
            Kind::Done { .. } => lerp(120.0, -60.0, out5(self.t / 1.6)),
            Kind::Alarm { .. } | Kind::Lost => 40.0,
            _ => lerp(96.0, -150.0, smooth(self.held / HOLD)),
        }
    }
    pub fn energy(&self) -> f32 {
        match self.shown {
            Kind::Alarm { .. } | Kind::Lost => 1.0,
            _ => 0.25 + 1.4 * clamp01(self.held / HOLD),
        }
    }
    /// Newly arrived alerts light the display; after a while it may dim again.
    pub fn fresh(&self) -> bool {
        self.active.is_some() && self.age < 600.0
    }
    /// Something is still waiting although its alert was dismissed.
    /// The user just asked for this on another screen.
    pub fn expect(&mut self, k: Kind) {
        self.expect = Some((k, 0.0));
    }
    pub fn pending(&self) -> bool {
        self.active.is_none() && self.muted.is_some()
    }
    pub fn reopen(&mut self, c: &mut Ctx) {
        if let Some(k) = self.muted.take() {
            self.raise(k, c);
        }
    }

    fn raise(&mut self, k: Kind, c: &mut Ctx) {
        self.active = Some(k);
        self.shown = k;
        self.t = 0.0;
        self.age = 0.0;
        self.held = 0.0;
        self.press = None;
        self.sent_seq = None;
        self.note = "";
        c.haptic(k.haptic());
    }
    fn send(&mut self, r: Resume, c: &mut Ctx) {
        self.sent_seq = Some(c.env.machine.cont_seq.wrapping_add(1));
        self.sent_for = 0.0;
        self.note = "";
        c.act(Action::Machine(Cmd::Continue(r)));
        c.haptic(Haptic::Confirm);
    }
    fn dismiss(&mut self, c: &mut Ctx) {
        if let Some(k) = self.active.take() {
            // Conditions stay remembered; results are simply done with.
            if !matches!(k, Kind::Done { .. } | Kind::Stopped { .. }) {
                self.muted = Some(k);
            }
        }
        self.press = None;
        c.haptic(Haptic::Click);
    }

    /// What is wrong right now, if anything.
    fn condition(v: &View, prev_tool: i32) -> Option<Kind> {
        if !matches!(v.link, Link::Online | Link::Busy) {
            return None;
        }
        let s = &v.status;
        match s.state {
            State::Alarm => Some(Kind::Alarm { code: s.halt }),
            State::Tool => Some(Kind::Tool { from: prev_tool, to: s.target }),
            State::Pause if s.job.is_some() || v.link == Link::Busy => Some(Kind::Paused),
            _ => None,
        }
    }

    pub fn update(&mut self, dt: f32, c: &mut Ctx) {
        let v = &c.env.machine;
        self.t += dt;
        self.spin += dt;
        self.age += dt;
        let cond = Self::condition(v, self.prev_tool);

        // The tool in the spindle just before a change reads -1 during it.
        if v.link == Link::Online && v.status.state != State::Tool && v.status.tool >= 0 {
            self.prev_tool = v.status.tool;
        }
        // Job edges
        // Merely being busy (spindle, homing, calibration) is not a job.
        let job = v.job_shown();
        if job {
            if let Some(j) = v.status.job {
                self.job_pct = j.percent;
                self.job_secs = j.secs;
            }
            self.lost_for = 0.0;
        }
        let mut event = None;
        if self.was_job && !job {
            match v.link {
                Link::Online | Link::Busy => {
                    self.was_job = false;
                    if v.status.state != State::Alarm {
                        // The last percent or two go by between polls.
                        event = Some(if self.job_pct >= 98 { Kind::Done { secs: self.job_secs } } else { Kind::Stopped { percent: self.job_pct } });
                    }
                }
                _ => {
                    self.lost_for += dt;
                    if self.lost_for > 6.0 {
                        self.was_job = false;
                        event = Some(Kind::Lost);
                    }
                }
            }
        } else {
            self.was_job = job;
        }

        // Conditions that ended take their alert with them.
        let same = |a: Kind, b: Kind| match (a, b) {
            (Kind::Tool { to: x, .. }, Kind::Tool { to: y, .. }) => x == y,
            (a, b) => a == b,
        };
        if let Some(m) = self.muted {
            let over = match m {
                Kind::Lost => matches!(v.link, Link::Online | Link::Busy),
                _ => matches!(v.link, Link::Online | Link::Busy) && !cond.is_some_and(|k| same(k, m)),
            };
            if over {
                self.muted = None;
            }
        }
        if let Some(a) = self.active {
            let over = match a {
                Kind::Tool { .. } | Kind::Paused | Kind::Alarm { .. } => matches!(v.link, Link::Online | Link::Busy) && !cond.is_some_and(|k| same(k, a)),
                Kind::Lost => matches!(v.link, Link::Online | Link::Busy),
                _ => false,
            };
            if over {
                self.active = None;
                self.press = None;
                if self.sent_seq.is_some() {
                    c.haptic(Haptic::Confirm);
                }
            }
        }
        if let Some(k) = cond.or(event) {
            let shown = self.active.is_some_and(|a| same(a, k));
            let quiet = self.muted.is_some_and(|m| same(m, k));
            let asked = self.expect.is_some_and(|(e, _)| same(e, k));
            if asked {
                self.expect = None;
                self.muted = Some(k);
            } else if !shown && !quiet {
                self.raise(k, c);
            }
        }
        if let Some((_, t)) = &mut self.expect {
            *t += dt;
            if *t > 8.0 {
                self.expect = None;
            }
        }

        // Confirming
        if self.active.is_some() {
            let k = match self.press {
                Some(Btn::Move) => Some(Resume::Unlock { lift: true }),
                Some(Btn::Go) => self.active.and_then(Kind::resume),
                _ => None,
            };
            if let Some(k) = k {
                if self.sent_seq.is_none() {
                    let was = self.held;
                    self.held += dt;
                    if (self.held / HOLD * 8.0) as i32 != (was / HOLD * 8.0) as i32 {
                        c.haptic(Haptic::Tick);
                    }
                    if self.held >= HOLD {
                        self.press = None;
                        self.send(k, c);
                    }
                }
            }
            if let Some(q) = self.sent_seq {
                self.sent_for += dt;
                let mine = c.env.machine.cont_seq == q;
                let fail = match c.env.machine.cont {
                    Cont::Console if mine => Some("Console in use elsewhere"),
                    Cont::Gone if mine => Some("No longer waiting"),
                    Cont::StillLocked if mine => Some("Still locked by the machine"),
                    Cont::NoAnswer if mine => Some("No answer from the machine"),
                    _ if self.sent_for > 9.0 => Some("Still waiting"),
                    _ => None,
                };
                if let Some(f) = fail {
                    self.note = f;
                    self.sent_seq = None;
                    c.haptic(Haptic::Reject);
                }
            }
            // Keep tapping the operator on the shoulder for a while.
            let urgent = matches!(self.active, Some(Kind::Alarm { .. } | Kind::Lost | Kind::Tool { .. }));
            let n = (self.age / 4.0) as i32;
            if urgent && n != ((self.age - dt) / 4.0) as i32 && n <= 5 && self.press.is_none() && self.sent_seq.is_none() {
                c.haptic(self.shown.haptic());
            }
        }
        if self.press.is_none() && self.sent_seq.is_none() {
            self.held = (self.held - dt * 2.2).max(0.0);
        }
        self.vis.to = pick(self.active.is_some(), 1.0, 0.0);
        self.vis.step(dt);
        self.knob.step(dt);
    }

    // ---- input ----

    pub fn touch_down(&mut self, x: f32, y: f32) {
        let Some(k) = self.active else { return };
        if self.sent_seq.is_some() || !(40.0..320.0).contains(&x) {
            return;
        }
        self.press = if k.unlockable() {
            match y {
                y if (200.0..249.0).contains(&y) => Some(Btn::Stay),
                y if (249.0..302.0).contains(&y) && k.liftable() => Some(Btn::Move),
                _ => None,
            }
        } else if k.resume().is_some() && (226.0..292.0).contains(&y) {
            Some(Btn::Go)
        } else {
            None
        };
        if self.press.is_some() {
            self.note = "";
        }
    }
    pub fn touch_up(&mut self, x: f32, y: f32, moved: bool, c: &mut Ctx) {
        let press = self.press.take();
        if moved {
            return;
        }
        match press {
            Some(Btn::Stay) if self.t > 0.5 && self.sent_seq.is_none() => {
                self.send(Resume::Unlock { lift: false }, c);
                return;
            }
            Some(_) => return,
            None => {}
        }
        let k = self.active;
        let low = (90.0..270.0).contains(&x);
        let hit = match k {
            Some(k) if k.unlockable() => (302.0..352.0).contains(&y) && low,
            Some(k) if k.resume().is_some() => (294.0..350.0).contains(&y) && low,
            _ => (226.0..350.0).contains(&y),
        };
        if hit && self.t > 0.5 {
            self.dismiss(c);
        }
    }
    pub fn cancel_press(&mut self) {
        self.press = None;
    }
    pub fn knob(&mut self, n: i32) {
        // Nothing to turn here: a soft nudge says so.
        self.knob.v += n as f32 * 14.0;
    }

    // ---- drawing ----

    pub fn draw(&self, p: &mut Painter, env: &Env) {
        let k = self.cover();
        if k < 0.004 {
            return;
        }
        let pal = self.shown.palette();
        let e = |a: f32, b: f32| out5(ramp(self.t, a, b)) * k;
        let nx = self.knob.x;
        // Arrival shockwaves
        for d in [0.0, 0.18] {
            let w = ramp(self.t, d, d + 1.2);
            if w > 0.0 && w < 1.0 {
                p.ring(180.0, 112.0, 20.0 + 230.0 * out5(w), 0.8 + 4.0 * (1.0 - w), pal.rim, (1.0 - w) * 0.7 * k);
            }
        }
        if matches!(self.shown, Kind::Alarm { .. } | Kind::Lost) {
            let b = 0.5 + 0.5 * sin1(self.spin * 0.8);
            p.ring(180.0, 180.0, 174.0, 2.2 + 1.6 * b, pal.accent, (0.25 + 0.55 * b) * k);
        }
        p.push(nx, 0.0, 0.90 + 0.10 * self.vis.x, k);
        match self.shown {
            Kind::Tool { from, to } => self.draw_tool(p, env, from, to),
            other => {
                let (ic, cap, title, sub): (Icon, &str, &str, String) = match other {
                    Kind::Paused => (Icon::Pause, "PAUSED", "Job paused", "Resume when you are ready".into()),
                    Kind::Alarm { code } => {
                        let (a, b) = halt(code);
                        (Icon::Alert, "ALARM", a, b.into())
                    }
                    Kind::Done { secs } => (Icon::Check, "FINISHED", "Job complete", format!("in {}", duration(secs))),
                    Kind::Stopped { percent } => (Icon::Stop, "STOPPED", "Job stopped", format!("at {percent} %")),
                    _ => (Icon::Wifi, "CONNECTION", "Lost the machine", "The job was still running".into()),
                };
                // Two buttons need room: everything else moves up a little.
                let up = if self.shown.unlockable() { 22.0 } else { 0.0 };
                p.push(0.0, -up, 1.0, 1.0);
                self.draw_badge(p, ic, &pal);
                let a = e(0.15, 0.8);
                p.text_tr(Face::Caption, 180.0, 48.0 + up * 0.75, Align::Center, 2.8, pal.accent, a, cap);
                let a = e(0.25, 0.95);
                let f = crate::font::font(Face::Display);
                let size = (34.0f32).min(34.0 * 300.0 / (f.width(title, true, 0.0) * 34.0 / f.size).max(300.0));
                p.big(Face::Display, 180.0, 186.0 + 12.0 * (1.0 - a), size, Align::Center, 9.0 * (1.0 - a), INK, a, title);
                let a = e(0.4, 1.05);
                p.text_fit(Face::Body, 180.0, 213.0 + 8.0 * (1.0 - a), Align::Center, 290.0, INK, 0.75 * a, &sub);
                p.pop();
            }
        }
        self.draw_buttons(p, &pal, e(0.5, 1.15));
        p.pop();
    }

    fn draw_badge(&self, p: &mut Painter, ic: Icon, pal: &Palette) {
        let pop = back(ramp(self.t, 0.05, 0.6)).max(0.0);
        let breathe = 0.5 + 0.5 * sin1(self.spin * 0.55);
        p.glow(180.0, 112.0, 66.0 * pop, pal.accent, 0.35 + 0.25 * breathe);
        if let Kind::Done { .. } = self.shown {
            // A quiet burst of sparks.
            for i in 0..18 {
                let d = (i * 37 % 11) as f32 / 11.0;
                let q = ramp(self.t, 0.35 + 0.25 * d, 1.5 + 0.4 * d);
                if q > 0.0 && q < 1.0 {
                    let a = i as f32 / 18.0 + 0.03 * d;
                    let r = 40.0 + (58.0 + 40.0 * d) * out5(q);
                    let c = if i % 2 == 0 { pal.a } else { pal.rim };
                    p.circle(180.0 + r * sin1(a), 112.0 - r * sin1(a + 0.25) + 18.0 * q * q, 2.6 * (1.0 - q) + 0.6, c, 1.0 - q * q);
                }
            }
        }
        p.circle(180.0, 112.0, 36.0 * pop, pal.accent.mix(PANEL, 0.82), 0.9);
        let sweep = out5(ramp(self.t, 0.15, 1.1));
        p.arc(180.0, 112.0, 36.0 * pop, 2.6, 0.0, sweep, pal.b, pal.accent, 1.0);
        icon(p, ic, 180.0, 112.0, 17.0 * back(ramp(self.t, 0.25, 0.8)).max(0.0), INK, ramp(self.t, 0.25, 0.5));
    }

    /// The old tool drops away, the new one rises into the spindle, on a loop.
    fn draw_tool(&self, p: &mut Painter, env: &Env, from: i32, to: i32) {
        let pal = HOLD_P;
        let a = out5(ramp(self.t, 0.1, 0.7));
        p.text_tr(Face::Caption, 180.0, 48.0, Align::Center, 2.8, pal.accent, a, "TOOL CHANGE");
        let cyc = (self.spin * 0.30).rem_euclid(1.0);
        let out = smooth(ramp(cyc, 0.06, 0.34));
        let inn = out5(ramp(cyc, 0.34, 0.72));
        let end = ramp(cyc, 0.92, 1.0);
        let same = from < 0;
        p.glow(180.0, 108.0, 70.0, pal.accent, 0.22 + 0.30 * inn * (1.0 - end));
        // Spindle nose
        let s = out5(ramp(self.t, 0.1, 0.8));
        p.rrect(158.0, 62.0 - 14.0 * (1.0 - s), 44.0, 20.0, 7.0, INK, 0.20 * s);
        p.rrect(165.0, 80.0 - 14.0 * (1.0 - s), 30.0, 11.0, 4.0, INK, 0.34 * s);
        let grip = 1.0 - ramp(cyc, 0.02, 0.08) + ramp(cyc, 0.66, 0.74);
        p.line(168.0, 88.0, 192.0, 88.0, 2.4, pal.accent, 0.9 * grip.min(1.0) * s);
        if !same {
            bit(p, 180.0 - 66.0 * out, 92.0 + 34.0 * out, 1.0 - 0.15 * out, -0.07 * out, INK, (1.0 - out) * s, from);
        }
        bit(p, 180.0 + 70.0 * (1.0 - inn), 92.0 + 38.0 * (1.0 - inn), 0.86 + 0.14 * inn, 0.06 * (1.0 - inn), pal.accent, inn * (1.0 - end) * s, to);

        // What to load
        let a = out5(ramp(self.t, 0.3, 1.0));
        let name = if to >= 0 { crate::machine::tool_label(to) } else { "Change tool".into() };
        p.big(Face::Display, 180.0, 186.0 + 12.0 * (1.0 - a), pick(to > 0 && to < 1000, 46.0, 34.0), Align::Center, 9.0 * (1.0 - a), INK, a, &name);
        let info = env.machine.index.as_ref().and_then(|i| i.tool(to)).map(|t| {
            let d = if t.diameter > 0.0 { format!("{} mm", trim_num(t.diameter)) } else { String::new() };
            [t.name.as_str(), &d].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ")
        });
        let sub = match info {
            Some(s) if !s.is_empty() => s,
            _ if to == 0 || crate::machine::is_3d_probe(to) => "Install the probe".into(),
            _ => "Install the tool, hands clear".into(),
        };
        let a = out5(ramp(self.t, 0.45, 1.1));
        p.text_fit(Face::Body, 180.0, 213.0 + 8.0 * (1.0 - a), Align::Center, 300.0, INK, 0.78 * a, &sub);
    }

    fn draw_unlock(&self, p: &mut Painter, pal: &Palette, a: f32, y: f32) {
        let h = clamp01(self.held / HOLD);
        let busy = self.sent_seq.is_some();
        let dark = Rgb::hex(0x140306);
        let sq = |b: Btn| pick(self.press == Some(b), 2.0, 0.0);
        let s = sq(Btn::Stay);
        p.rrect(66.0 + s, 206.0 + y + s * 0.5, 228.0 - 2.0 * s, 42.0 - s, 21.0, INK, pick(self.press == Some(Btn::Stay), 0.92, 0.80) * a * pick(busy, 0.35, 1.0));
        p.text(Face::Body, 180.0, 233.0 + y, Align::Center, dark, a * pick(busy, 0.5, 1.0), "Unlock & Stay");
        let lift = self.shown.liftable();
        if lift {
            let s = sq(Btn::Move);
            let (x, w) = (66.0 + s, 228.0 - 2.0 * s);
            p.rrect(x, 254.0 + y + s * 0.5, w, 42.0 - s, 21.0, pal.accent.mix(PANEL, 0.70), 0.92 * a);
            if h > 0.01 && !busy {
                p.rrect(x, 254.0 + y + s * 0.5, 42.0 + (w - 42.0) * smooth(h), 42.0 - s, 21.0, pal.accent, a);
            }
            p.rrect_line(x, 254.0 + y + s * 0.5, w, 42.0 - s, 21.0, 1.3, pal.accent, 0.6 * a);
            p.text(Face::Body, 180.0, 281.0 + y, Align::Center, INK, a * pick(busy, 0.5, 1.0), if h > 0.02 && !busy { "Z moves up…" } else { "Hold: Unlock & Move" });
        }
        if busy {
            p.arc(180.0, if lift { 275.0 } else { 227.0 } + y, 11.0, 2.6, self.spin * 1.1, 0.28, pal.b, INK, a);
        }
        let warn = !self.note.is_empty();
        p.text(Face::Body, 180.0, 325.0 + y, Align::Center, if warn { WARN } else { INK }, a * pick(warn, 1.0, 0.6), if warn { self.note } else { "Dismiss" });
        if h > 0.01 {
            p.arc(180.0, 180.0, 173.0, 4.0, 0.0, h, pal.b, pal.accent, a);
        }
    }

    fn draw_buttons(&self, p: &mut Painter, pal: &Palette, a: f32) {
        let y = 14.0 * (1.0 - a);
        let dark = Rgb::hex(0x120a04);
        if self.shown.unlockable() {
            self.draw_unlock(p, pal, a, y);
            return;
        }
        if let Some(k) = self.shown.resume() {
            let h = clamp01(self.held / HOLD);
            let busy = self.sent_seq.is_some();
            let sq = pick(self.press.is_some(), 2.0, 0.0);
            let (x, w) = (62.0 + sq, 236.0 - 2.0 * sq);
            p.rrect(x, 232.0 + y + sq * 0.5, w, 54.0 - sq, 27.0, pal.accent.mix(PANEL, 0.72), 0.92 * a);
            if h > 0.01 && !busy {
                p.rrect(x, 232.0 + y + sq * 0.5, 54.0 + (w - 54.0) * smooth(h), 54.0 - sq, 27.0, pal.accent, a);
            }
            p.rrect_line(x, 232.0 + y + sq * 0.5, w, 54.0 - sq, 27.0, 1.4, pal.accent, 0.55 * a);
            let label = match (busy, k) {
                (true, _) => "Continuing…",
                (_, Resume::Tool(_)) if h > 0.02 => "Hands clear…",
                (_, Resume::Tool(_)) => "Hold to continue",
                _ => "Hold to resume",
            };
            if busy {
                p.arc(90.0, 259.0 + y, 9.0, 2.4, self.spin * 1.1, 0.28, pal.b, INK, a);
            }
            p.text(Face::Title, 180.0, 266.0 + y, Align::Center, if busy { INK } else { INK.mix(dark, smooth(h * 1.6 - 0.3)) }, a, label);
            let sub = if !self.note.is_empty() { self.note } else { "Dismiss" };
            let warn = !self.note.is_empty();
            p.text(Face::Body, 180.0, 318.0 + y, Align::Center, if warn { WARN } else { INK }, a * pick(warn, 1.0, 0.6), sub);
            if h > 0.01 {
                p.arc(180.0, 180.0, 173.0, 4.0, 0.0, h, pal.b, pal.accent, a);
            }
        } else {
            p.rrect(104.0, 240.0 + y, 152.0, 52.0, 26.0, PANEL.mix(INK, 0.16), 0.92 * a);
            p.rrect_line(104.0, 240.0 + y, 152.0, 52.0, 26.0, 1.2, INK, 0.2 * a);
            p.text(Face::Title, 180.0, 273.0 + y, Align::Center, INK, a, "Dismiss");
        }
    }
}

pub fn trim_num(v: f32) -> String {
    let s = format!("{v:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// A little end mill with its number.
#[allow(clippy::too_many_arguments)]
fn bit(p: &mut Painter, x: f32, y: f32, k: f32, lean: f32, c: Rgb, a: f32, n: i32) {
    if a < 0.01 {
        return;
    }
    let l = lean * 50.0 * k;
    p.line(x, y, x + l * 0.5, y + 20.0 * k, 11.0 * k, c.mix(PANEL, 0.35), a);
    p.line(x + l * 0.5, y + 20.0 * k, x + l, y + 42.0 * k, 8.0 * k, c, a);
    for i in 0..3 {
        let yy = y + (24.0 + 7.0 * i as f32) * k;
        p.line(x + l * 0.6 - 4.0 * k, yy + 4.0 * k, x + l * 0.6 + 4.0 * k, yy - 1.0 * k, 1.6, PANEL, 0.7 * a);
    }
    if n >= 0 && n < 1000 {
        p.text(Face::Caption, x + l * 0.3 + 17.0, y + 22.0 * k, Align::Left, c, a, &format!("T{n}"));
    }
}
