//! The running job: pause, feed hold, stop. Stopping and anything that sets
//! the machine moving again takes a hold; pausing is a tap.

use crate::app::{Ctx, Swap};
use crate::env::*;
use crate::font::Face;
use crate::icons::*;
use crate::machine::{Cmd, Cont, JobAct, Link, Op, State, View};
use crate::math::*;
use crate::orb::Palette;
use crate::raster::{Align, Painter};
use crate::status::duration;
use crate::theme::*;

const MAIN: (f32, f32, f32) = (180.0, 176.0, 62.0);
const SIDE: [(f32, f32); 2] = [(84.0, 258.0), (276.0, 258.0)];
const SR: f32 = 31.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum B {
    Main,
    Hold,
    Stop,
}

pub struct Jobs {
    press: Option<B>,
    held: f32,
    sent: Option<(u32, B)>,
    sent_for: f32,
    fired: bool,
    paused_here: bool,
    note: &'static str,
    note_t: f32,
    glow: [Spring; 3],
    vis: Spring,
    ring: Spring,
    spin: f32,
    shake: Spring,
    file: Swap,
    time: Swap,
    label: Swap,
}
impl Default for Jobs {
    fn default() -> Self {
        Self::new()
    }
}

/// What the big button does right now.
fn main_act(v: &View) -> Option<JobAct> {
    match v.status.state {
        State::Pause => Some(JobAct::Resume),
        State::Hold => Some(JobAct::Release),
        State::Run => Some(JobAct::Pause),
        _ => None,
    }
}
fn hold_secs(a: JobAct) -> f32 {
    match a {
        // A tap: nothing starts moving.
        JobAct::Pause | JobAct::Hold => 0.0,
        JobAct::Stop => 1.5,
        _ => 1.1,
    }
}

impl Jobs {
    pub fn new() -> Jobs {
        Jobs {
            press: None,
            held: 0.0,
            sent: None,
            sent_for: 0.0,
            fired: false,
            paused_here: false,
            note: "",
            note_t: 0.0,
            glow: [Spring::new(0.0, 2.6, 0.62); 3],
            vis: Spring::new(0.0, 1.4, 0.9),
            ring: Spring::new(0.0, 0.9, 1.0),
            spin: 0.0,
            shake: Spring::new(0.0, 7.0, 0.22),
            file: Swap::default(),
            time: Swap::default(),
            label: Swap::default(),
        }
    }
    pub fn pressing(&self) -> bool {
        self.press.is_some()
    }
    pub fn take_fired(&mut self) -> bool {
        std::mem::take(&mut self.fired)
    }
    /// The pause was asked for here: no need for a pop-up about it.
    pub fn take_paused(&mut self) -> bool {
        std::mem::take(&mut self.paused_here)
    }
    pub fn cancel_press(&mut self) {
        self.press = None;
    }
    pub fn leave(&mut self) {
        self.press = None;
    }
    /// For the liquid: rises with a hold, red while stopping.
    pub fn energy(&self) -> f32 {
        let h = self.press.map_or(0.0, |b| clamp01(self.held / self.need(b).max(0.1)));
        h.max(pick(self.sent.is_some(), 0.4, 0.0))
    }
    pub fn stopping(&self) -> bool {
        self.press == Some(B::Stop)
    }
    pub fn palette(&self, v: &View) -> Palette {
        match (self.press, v.status.state) {
            (Some(B::Stop), _) => ALARM,
            (_, State::Pause | State::Hold) => HOLD,
            _ => RUN,
        }
    }

    fn act(&self, b: B, v: &View) -> Option<JobAct> {
        match b {
            B::Main => main_act(v),
            B::Hold => Some(JobAct::Hold),
            B::Stop => Some(JobAct::Stop),
        }
    }
    fn need(&self, b: B) -> f32 {
        match b {
            B::Main => 1.1,
            B::Hold => 0.0,
            B::Stop => 1.5,
        }
    }
    fn refused(&self, b: B, v: &View) -> Option<&'static str> {
        match v.link {
            Link::Online => {}
            Link::Busy => return Some("Console in use elsewhere"),
            _ => return Some("Machine offline"),
        }
        if self.sent.is_some() {
            return Some("One thing at a time");
        }
        match self.act(b, v) {
            Some(a) => Op::Job(a).refused(&v.status),
            None if v.status.state == State::Tool => Some("Finish the tool change first"),
            None => Some("Not running"),
        }
    }
    fn say(&mut self, t: &'static str, c: &mut Ctx) {
        self.note = t;
        self.note_t = 3.0;
        self.shake.v += 60.0;
        c.haptic(Haptic::Reject);
    }
    fn hit(x: f32, y: f32) -> Option<B> {
        let d = |a: f32, b: f32| (x - a) * (x - a) + (y - b) * (y - b);
        if d(MAIN.0, MAIN.1) < (MAIN.2 + 8.0) * (MAIN.2 + 8.0) {
            Some(B::Main)
        } else if d(SIDE[0].0, SIDE[0].1) < 42.0 * 42.0 {
            Some(B::Hold)
        } else if d(SIDE[1].0, SIDE[1].1) < 42.0 * 42.0 {
            Some(B::Stop)
        } else {
            None
        }
    }
    fn send(&mut self, b: B, c: &mut Ctx) {
        let env = c.env;
        let Some(a) = self.act(b, &env.machine) else { return };
        self.sent = Some((env.machine.op_seq.wrapping_add(1), b));
        self.sent_for = 0.0;
        self.paused_here |= a == JobAct::Pause;
        c.act(Action::Machine(Cmd::Operate(Op::Job(a))));
        c.haptic(Haptic::Confirm);
    }

    pub fn touch_down(&mut self, x: f32, y: f32, c: &mut Ctx) {
        self.press = None;
        let Some(b) = Self::hit(x, y) else { return };
        if !matches!(c.env.machine.link, Link::Online | Link::Busy) || !c.env.machine.job_shown() {
            return;
        }
        if let Some(t) = self.refused(b, &c.env.machine) {
            self.say(t, c);
            return;
        }
        if self.act(b, &c.env.machine).is_some_and(|a| hold_secs(a) > 0.0) {
            self.press = Some(b);
            self.held = 0.0;
            c.haptic(Haptic::Tick);
        }
    }
    pub fn tap(&mut self, x: f32, y: f32, c: &mut Ctx) {
        let Some(b) = Self::hit(x, y) else { return };
        if !c.env.machine.job_shown() {
            return;
        }
        match self.act(b, &c.env.machine) {
            Some(a) if hold_secs(a) == 0.0 => {
                if let Some(t) = self.refused(b, &c.env.machine) {
                    self.say(t, c);
                } else {
                    self.send(b, c);
                }
            }
            Some(JobAct::Stop) if self.note_t <= 0.0 => {
                self.note = "Hold to stop the job";
                self.note_t = 2.0;
            }
            Some(_) if self.note_t <= 0.0 => {
                self.note = "Hold to go on";
                self.note_t = 2.0;
            }
            _ => {}
        }
    }

    pub fn update(&mut self, dt: f32, showing: bool, c: &mut Ctx) {
        let v = &c.env.machine;
        self.spin += dt;
        self.note_t = (self.note_t - dt).max(0.0);
        if !showing {
            self.press = None;
        }
        match self.press {
            Some(b) => {
                if let Some(t) = self.refused(b, v) {
                    self.press = None;
                    self.say(t, c);
                } else {
                    let was = self.held;
                    self.held += dt;
                    let need = self.need(b);
                    if (self.held / need * 8.0) as i32 != (was / need * 8.0) as i32 {
                        c.haptic(Haptic::Tick);
                    }
                    if self.held >= need {
                        self.press = None;
                        self.fired = true;
                        self.send(b, c);
                    }
                }
            }
            None => self.held = (self.held - dt * 2.4).max(0.0),
        }
        let v = &c.env.machine;
        if let Some((seq, _)) = self.sent {
            self.sent_for += dt;
            let mine = v.op_seq == seq;
            let fail = match v.op {
                Cont::Sent if mine => {
                    self.sent = None;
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
        let job = v.job_shown();
        self.vis.to = pick(job, 1.0, 0.0);
        self.vis.step(dt);
        let pc = v.status.job.map_or(0.0, |j| j.percent as f32 / 100.0);
        self.ring.to = crate::tools::place(v).map_or(pc, |p| p.total);
        self.ring.step(dt);
        self.shake.step(dt);
        let pressed = self.press;
        for (i, b) in [B::Main, B::Hold, B::Stop].into_iter().enumerate() {
            self.glow[i].to = pick(pressed == Some(b) || self.sent.is_some_and(|s| s.1 == b), 1.0, 0.0);
            self.glow[i].step(dt);
        }
        if job {
            let name = v.file.as_deref().map(|f| f.rsplit('/').next().unwrap_or(f).to_string()).or_else(|| v.index.as_ref().map(|i| i.file.clone()));
            self.file.set(&name.unwrap_or_else(|| "Job".into()));
            let secs = v.status.job.map_or(0, |j| j.secs);
            let pct = (self.ring.to * 100.0 + 0.5) as i32;
            self.time.set(&format!("{} · {pct} %", duration(secs)));
        }
        self.label.set(match main_act(v) {
            Some(JobAct::Pause) => "Pause",
            Some(JobAct::Resume) => "Resume",
            Some(JobAct::Release) => "Release",
            _ if v.status.state == State::Tool => "Tool change",
            _ => "",
        });
        for s in [&mut self.file, &mut self.time, &mut self.label] {
            s.step(dt);
        }
    }

    pub fn draw(&self, p: &mut Painter, env: &Env, intro: f32, time: f32) {
        let k = clamp01(self.vis.x);
        let e = |a: f32, b: f32| out5(ramp(intro, a, b));
        if k < 0.99 {
            let a = (1.0 - k) * e(0.1, 0.8);
            // Nothing to steer: a quiet, empty dial.
            p.ring(180.0, 170.0, 70.0, 1.6, INK, 0.14 * a);
            p.comet(180.0, 170.0, 70.0, 2.4, time * 0.12, 0.30, MUTE, 0.7 * a);
            icon(p, Icon::Stop, 180.0, 170.0, 13.0, MUTE, 0.55 * a);
            p.big(Face::Display, 180.0, 274.0, 28.0, Align::Center, 7.0 * (1.0 - a), INK, a, "No job running");
            let online = matches!(env.machine.link, Link::Online | Link::Busy);
            p.text(Face::Body, 180.0, 300.0, Align::Center, MUTE, a, if online { "Start one from the Controller" } else { "Machine not connected" });
        }
        if k < 0.01 {
            return;
        }
        let v = &env.machine;
        p.push(self.shake.x, 12.0 * (1.0 - k), 1.0, k);
        let a = e(0.1, 0.9);
        self.file.text(p, Face::Caption, 180.0, 60.0, 200.0, MUTE, a);
        self.time.text(p, Face::Body, 180.0, 84.0, 220.0, INK, 0.85 * a);

        // The big button, ringed by the job
        let act = main_act(v);
        let (x, y, r) = MAIN;
        let pal = match act {
            Some(JobAct::Pause) | None => RUN,
            _ => HOLD,
        };
        let g = clamp01(self.glow[0].x);
        let prog = self.ring.x.clamp(0.0, 1.0);
        p.ring(x, y, r + 12.0, 3.0, INK, 0.10 * a);
        p.arc(x, y, r + 12.0, 4.0, 0.0, prog.max(0.002), pal.b, pal.accent, a);
        let (sn, cs) = (sin1(prog), sin1(prog + 0.25));
        p.glow(x + (r + 12.0) * sn, y - (r + 12.0) * cs, 16.0, pal.accent, 0.8 * a);
        p.circle(x + (r + 12.0) * sn, y - (r + 12.0) * cs, 3.4, INK, a);
        let busy = v.status.state == State::Run;
        if busy {
            // A slow breath while it cuts
            let q = (time * 0.35).rem_euclid(1.0);
            p.ring(x, y, r + 2.0 + 10.0 * q, 1.4, pal.accent, (1.0 - q) * 0.35 * a);
        }
        let h = match self.press {
            Some(B::Main) => clamp01(self.held / 1.1),
            _ => 0.0,
        };
        if g > 0.02 || h > 0.0 {
            p.glow(x, y, r * 1.5, pal.accent, (0.2 + 0.4 * g) * a);
        }
        p.circle(x, y, r - 2.0 * g, PANEL.mix(pal.b, 0.24 + 0.2 * g), 0.9 * a);
        if h > 0.0 {
            p.circle(x, y, (r - 2.0) * smooth(h), pal.accent.mix(pal.b, 0.35), 0.75 * a);
            p.arc(x, y, r + 4.0, 4.0, 0.0, h, pal.b, pal.accent, a);
        }
        p.ring(x, y, r, 1.4, pal.accent, (0.35 + 0.4 * g) * a);
        let on = pick(act.is_some(), 1.0, 0.4);
        match act {
            Some(JobAct::Pause) => icon(p, Icon::Pause, x, y - 10.0, 17.0, INK, a),
            Some(_) => play(p, x + 3.0, y - 10.0, 17.0, INK, a),
            None => icon(p, Icon::Mill, x, y - 10.0, 15.0, INK, 0.6 * a),
        }
        self.label.text(p, Face::Body, x, y + 30.0, 110.0, INK, on * a);

        // Feed hold and stop
        for (i, (sx, sy)) in SIDE.into_iter().enumerate() {
            let b = if i == 0 { B::Hold } else { B::Stop };
            let off = self.refused(b, v).is_some() && self.sent.is_none_or(|s| s.1 != b);
            let c = if i == 0 { WARN } else { BAD };
            let gg = clamp01(self.glow[i + 1].x);
            let hh = if self.press == Some(b) { clamp01(self.held / self.need(b).max(0.1)) } else { 0.0 };
            let o = pick(off, 0.35, 1.0) * a;
            if gg > 0.02 {
                p.glow(sx, sy, SR * 1.7, c, 0.5 * gg * o);
            }
            p.circle(sx, sy, SR, PANEL.mix(c, 0.16 + 0.2 * gg), 0.9 * a);
            if hh > 0.0 {
                p.circle(sx, sy, SR * smooth(hh), c.mix(PANEL, 0.3), 0.8 * a);
                p.arc(sx, sy, SR + 4.0, 3.5, 0.0, hh, c, c, a);
            }
            p.ring(sx, sy, SR, 1.3, c, 0.45 * o);
            if i == 0 {
                // Feed hold: two bars that close in
                let w = 4.0 + 2.0 * sin1(time * 0.4);
                p.rrect(sx - w - 4.0, sy - 10.0, 4.0, 20.0, 2.0, c.mix(INK, 0.4), o);
                p.rrect(sx + w, sy - 10.0, 4.0, 20.0, 2.0, c.mix(INK, 0.4), o);
            } else {
                icon(p, Icon::Stop, sx, sy, 10.0, c.mix(INK, 0.3), o);
            }
            p.text(Face::Caption, sx, sy + SR + 17.0, Align::Center, MUTE, o, if i == 0 { "Feed hold" } else { "Stop" });
        }
        let warn = self.note_t > 0.0;
        let foot = if warn {
            self.note
        } else if self.press == Some(B::Stop) {
            "Stopping the job…"
        } else {
            ""
        };
        if !foot.is_empty() {
            p.text_fit(Face::Caption, 180.0, 300.0, Align::Center, 130.0, if warn { WARN } else { BAD }, a, foot);
        }
        if self.press == Some(B::Stop) {
            let h = clamp01(self.held / 1.5);
            p.arc(180.0, 180.0, 173.0, 4.0, 0.0, h, ALARM.b, BAD, 1.0);
        }
        p.pop();
    }
}

/// A play triangle, filled with upright strokes.
pub fn play(p: &mut Painter, x: f32, y: f32, s: f32, c: Rgb, a: f32) {
    let n = 9;
    for i in 0..=n {
        let f = i as f32 / n as f32;
        let xx = x - 0.62 * s + 1.3 * s * f;
        let h = s * (1.0 - f) * 0.95;
        if h > 0.5 {
            p.tick_mark(xx, y - h, xx, y + h, 1.3 * s / n as f32 + 1.2, c, a);
        }
    }
}
