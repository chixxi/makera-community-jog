//! The tools of the job as beads on a thread: used, in the spindle, next.

use crate::app::{Ctx, Swap};
use crate::env::*;
use crate::font::Face;
use crate::icons::*;
use crate::job::{Index, Place};
use crate::machine::{State, View};
use crate::math::*;
use crate::raster::{Align, Painter};
use crate::theme::*;

/// Where the job stands, when both the file and the machine are known.
pub fn place(v: &View) -> Option<Place> {
    let ix = v.index.as_ref()?;
    let j = v.status.job?;
    // A file that does not fit what the machine reports is the wrong file.
    if ix.steps.is_empty() || j.lines.max(0) as u32 > ix.lines + 5 {
        return None;
    }
    let waiting = (v.status.state == State::Tool).then_some(v.status.target).filter(|t| *t >= 0);
    let p = ix.place(j.lines, waiting);
    if let Some(w) = waiting {
        if p.next.map(|n| ix.steps[n].tool) != Some(w) {
            return None;
        }
    }
    Some(p)
}

#[derive(Clone, Copy, PartialEq)]
enum St {
    Done,
    Now,
    Next,
    Later,
}

const R: f32 = 127.0;

pub struct Tools {
    scroll: Spring,
    sel: usize,
    /// Seconds since the user chose for themselves
    idle: f32,
    grow: Vec<Spring>,
    tool: Swap,
    name: Swap,
    dia: Swap,
    tag: Swap,
    foot: Swap,
    leg: Spring,
    spin: f32,
    key: String,
}
impl Default for Tools {
    fn default() -> Self {
        Self::new()
    }
}

impl Tools {
    pub fn new() -> Tools {
        Tools {
            scroll: Spring::new(0.0, 2.2, 0.82),
            sel: 0,
            idle: 99.0,
            grow: vec![],
            tool: Swap::default(),
            name: Swap::default(),
            dia: Swap::default(),
            tag: Swap::default(),
            foot: Swap::default(),
            leg: Spring::new(0.0, 0.8, 1.0),
            spin: 0.0,
            key: String::new(),
        }
    }
    fn pitch(n: usize) -> f32 {
        (1.0 / n.max(1) as f32).clamp(0.105, 0.135)
    }
    pub fn knob(&mut self, n: i32, c: &mut Ctx) {
        let cnt = c.env.machine.index.as_ref().map_or(0, |i| i.steps.len());
        let to = (self.sel as i32 + n).clamp(0, cnt.max(1) as i32 - 1) as usize;
        self.idle = 0.0;
        if to == self.sel {
            self.scroll.v += n as f32 * 1.5;
            c.haptic(Haptic::Reject);
        } else {
            self.sel = to;
            c.haptic(Haptic::Tick);
        }
    }
    pub fn tap(&mut self, x: f32, y: f32, c: &mut Ctx) {
        let Some(ix) = &c.env.machine.index else { return };
        let d = Self::pitch(ix.steps.len());
        let (dx, dy) = (x - 180.0, y - 180.0);
        if dx * dx + dy * dy < 85.0 * 85.0 {
            // Back to following the machine.
            self.idle = 99.0;
            c.haptic(Haptic::Click);
            return;
        }
        let t = turn(dx, dy);
        let t = if t > 0.5 { t - 1.0 } else { t };
        let i = (self.scroll.x + t / d).round();
        if i >= 0.0 && (i as usize) < ix.steps.len() && (t / d).abs() < 3.6 {
            self.sel = i as usize;
            self.idle = 0.0;
            c.haptic(Haptic::Click);
        }
    }

    pub fn update(&mut self, dt: f32, c: &mut Ctx) {
        let v = &c.env.machine;
        self.spin += dt;
        self.idle += dt;
        let pl = place(v);
        let steps = v.index.as_ref().map_or(0, |i| i.steps.len());
        let key = v.index.as_ref().map_or(String::new(), |i| i.file.clone());
        if key != self.key {
            self.key = key;
            self.sel = 0;
            self.scroll.set(-1.5);
            self.idle = 99.0;
        }
        if self.idle > 8.0 {
            self.sel = match pl {
                Some(p) if v.status.state == State::Tool => p.next.unwrap_or(0),
                Some(p) => p.step.or(p.next).unwrap_or(0),
                None => 0,
            };
        }
        self.sel = self.sel.min(steps.saturating_sub(1));
        self.scroll.to = self.sel as f32;
        self.scroll.step(dt);
        self.leg.to = pl.map_or(0.0, |p| p.leg);
        self.leg.step(dt);
        self.grow.resize(steps, Spring::new(0.0, 2.6, 0.62));
        for (i, g) in self.grow.iter_mut().enumerate() {
            g.to = pick(i == self.sel, 1.0, 0.0);
            g.step(dt);
        }
        let running = v.status.job.is_some();
        match &v.index {
            Some(ix) if steps > 0 => {
                let n = ix.steps[self.sel].tool;
                self.tool.set(&label(n));
                let t = ix.tool(n);
                self.name.set(t.map(|t| t.name.as_str()).filter(|s| !s.is_empty()).unwrap_or(if n == 0 || crate::machine::is_3d_probe(n) { "Probe" } else { "" }));
                self.dia.set(&t.filter(|t| t.diameter > 0.0).map_or(String::new(), |t| format!("{} mm", crate::alerts::trim_num(t.diameter))));
                let tag = match (state(pl, self.sel), v.status.state == State::Tool) {
                    (St::Done, _) => "USED".into(),
                    (St::Now, _) => format!("IN USE · {:.0} %", self.leg.to * 100.0),
                    (St::Next, true) => "WAITING FOR YOU".into(),
                    (St::Next, _) => "NEXT".into(),
                    (St::Later, _) if pl.is_some() => "LATER".into(),
                    _ => format!("{} OF {}", self.sel + 1, steps),
                };
                self.tag.set(&tag);
                self.foot.set(&ix.file);
            }
            _ => {
                let t = v.status.tool;
                let online = v.status.has_pos;
                self.tool.set(&if online && t >= 0 { label(t) } else { "–".replace('–', "-") });
                self.name.set(if online && t >= 0 { "In the spindle" } else if online { "No tool" } else { "Not connected" });
                self.dia.set("");
                self.tag.set("");
                self.foot.set(&match v.reading {
                    Some(r) => format!("Reading the job · {:.0} %", r * 100.0),
                    None if running => "The list appears at the next pause".into(),
                    None if online => "No job found".into(),
                    None => String::new(),
                });
            }
        }
        for s in [&mut self.tool, &mut self.name, &mut self.dia, &mut self.tag, &mut self.foot] {
            s.step(dt);
        }
    }

    pub fn draw(&self, p: &mut Painter, env: &Env, accent: Rgb, intro: f32) {
        let v = &env.machine;
        let e = |a: f32, b: f32| out5(ramp(intro, a, b));
        let pl = place(v);
        if let Some(ix) = &v.index {
            self.draw_thread(p, ix, pl, v, accent, intro);
        } else if let Some(r) = v.reading {
            p.arc(180.0, 180.0, R, 3.0, self.spin * 0.4, 0.22, accent.mix(PANEL, 0.7), accent, 0.9 * e(0.0, 0.6));
            p.arc(180.0, 180.0, 171.0, 4.0, 0.0, r.max(0.003), accent.mix(PANEL, 0.4), accent, e(0.0, 0.6));
        } else {
            p.ring(180.0, 180.0, R, 1.6, accent, 0.18 * e(0.0, 0.6));
        }
        let k = e(0.2, 0.9);
        let now = pl.map_or(St::Later, |_| state(pl, self.sel));
        let tc = match now {
            St::Now => accent,
            St::Next => WARN,
            St::Done => MUTE,
            St::Later => MUTE,
        };
        let has_tag = !self.tag.cur.is_empty();
        self.tag.text(p, Face::Caption, 180.0, 132.0, 170.0, tc, k);
        self.tool.big(p, Face::Display, 180.0, pick(has_tag, 190.0, 186.0), 58.0, INK, k);
        self.name.text(p, Face::Body, 180.0, 217.0, 178.0, INK, 0.85 * k);
        self.dia.text(p, Face::Caption, 180.0, 238.0, 150.0, MUTE, k);
        self.foot.text(p, Face::Caption, 180.0, pick(v.index.is_some(), 262.0, 288.0), pick(v.index.is_some(), 150.0, 240.0), MUTE, 0.75 * e(0.4, 1.0));
    }

    fn draw_thread(&self, p: &mut Painter, ix: &Index, pl: Option<Place>, v: &View, accent: Rgb, intro: f32) {
        let n = ix.steps.len();
        let d = Self::pitch(n);
        let ang = |i: f32| (i - self.scroll.x) * d;
        let fade = |a: f32| 1.0 - smooth((a.abs() - 0.26) / 0.16);
        // Thread
        for i in 0..n.saturating_sub(1) {
            let (a0, a1) = (ang(i as f32), ang(i as f32 + 1.0));
            let f = fade((a0 + a1) * 0.5) * out5(ramp(intro, 0.05, 0.7));
            if f < 0.02 {
                continue;
            }
            let gap = 0.030;
            let (s, l) = (a0 + gap, (a1 - a0 - 2.0 * gap).max(0.001));
            p.arc(180.0, 180.0, R, 2.4, s, l, INK, INK, 0.16 * f);
            let fill = match pl.and_then(|p| p.step) {
                Some(c) if i < c => 1.0,
                Some(c) if i == c => self.leg.x.clamp(0.0, 1.0),
                _ => 0.0,
            };
            if fill > 0.005 {
                let now = pl.and_then(|p| p.step) == Some(i);
                p.arc(180.0, 180.0, R, pick(now, 4.0, 2.8), s, l * fill, accent.mix(PANEL, 0.45), accent, f * pick(now, 1.0, 0.6));
                if now {
                    let h = s + l * fill;
                    p.glow(180.0 + R * sin1(h), 180.0 - R * sin1(h + 0.25), 18.0, accent, 0.9 * f);
                    p.circle(180.0 + R * sin1(h), 180.0 - R * sin1(h + 0.25), 3.0, INK, f);
                }
            }
        }
        // Beads
        for i in 0..n {
            let a = ang(i as f32);
            let f = fade(a);
            if f < 0.02 {
                continue;
            }
            let pop = back(ramp(intro, 0.10 + 0.04 * (i.min(8)) as f32, 0.6 + 0.04 * (i.min(8)) as f32)).max(0.0);
            let (x, y) = (180.0 + R * sin1(a), 180.0 - R * sin1(a + 0.25));
            let g = self.grow.get(i).map_or(0.0, |g| g.x);
            let r = (19.0 + 6.0 * g) * pop;
            let st = state(pl, i);
            let col = match st {
                St::Done => accent.mix(PANEL, 0.72),
                St::Now => accent,
                St::Next => WARN.mix(PANEL, pick(v.status.state == State::Tool, 0.0, 0.62)),
                St::Later => PANEL.mix(INK, 0.16),
            };
            let pulse = 0.5 + 0.5 * sin1(self.spin * pick(st == St::Now, 0.6, 0.9));
            match st {
                St::Now => {
                    p.glow(x, y, r * 2.1, accent, (0.35 + 0.35 * pulse) * f);
                    // Ripples of work
                    let q = (self.spin * 0.45).rem_euclid(1.0);
                    p.ring(x, y, r + 13.0 * q, 1.6, accent, (1.0 - q) * 0.6 * f);
                }
                St::Next => p.ring(x, y, r + 4.0 + 2.5 * pulse, 1.8, WARN, (0.35 + 0.55 * pulse) * f),
                _ => {}
            }
            if g > 0.02 && st != St::Now {
                p.glow(x, y, r * 1.8, col.mix(INK, 0.4), 0.30 * g * f);
            }
            p.circle(x, y, r, col, f);
            let solid = st == St::Now || (st == St::Next && v.status.state == State::Tool);
            let ink = if solid { Rgb::hex(0x06100e) } else { INK };
            let num = ix.steps[i].tool;
            let t = if num == 0 { "P".to_string() } else if crate::machine::is_3d_probe(num) { "3D".to_string() } else { num.to_string() };
            p.text(if g > 0.5 { Face::Title } else { Face::Body }, x, y + pick(g > 0.5, 7.0, 6.0), Align::Center, ink, f * pick(st == St::Done, 0.65, 1.0), &t);
            if st == St::Done {
                p.circle(x + r * 0.72, y + r * 0.72, 7.5 * pop, OK.mix(PANEL, 0.1), f);
                icon(p, Icon::Check, x + r * 0.72, y + r * 0.72, 4.2 * pop, Rgb::hex(0x04140d), f);
            }
        }
    }
}

fn label(n: i32) -> String {
    crate::machine::tool_label(n)
}

fn state(pl: Option<Place>, i: usize) -> St {
    let Some(p) = pl else { return St::Later };
    match p.step {
        Some(c) if i < c => St::Done,
        Some(c) if i == c => St::Now,
        _ if p.next == Some(i) => St::Next,
        _ => St::Later,
    }
}
