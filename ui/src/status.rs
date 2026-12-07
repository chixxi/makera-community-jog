use crate::app::{Ctx, Swap};
use crate::env::*;
use crate::font::Face;
use crate::icons::*;
use crate::machine::{Link, State};
use crate::math::*;
use crate::orb::Palette;
use crate::raster::{Align, Painter};
use crate::settings::Settings;
use crate::theme::*;

pub struct Status {
    jobt: Spring,
    pct: Spring,
    ring: Spring,
    leg: Spring,
    legv: Spring,
    next: Swap,
    title: Swap,
    sub: Swap,
    chip: Swap,
    clock: [Swap; 4],
    link_c: Rgb,
    battery: crate::battery::Gauge,
    bat_vis: Spring,
}
impl Default for Status {
    fn default() -> Self {
        Self {
            jobt: Spring::new(0.0, 1.5, 0.85),
            pct: Spring::new(0.0, 0.9, 1.0),
            ring: Spring::new(0.0, 0.9, 1.0),
            leg: Spring::new(0.0, 0.9, 1.0),
            legv: Spring::new(0.0, 1.4, 0.85),
            next: Swap::default(),
            title: Swap::default(),
            sub: Swap::default(),
            chip: Swap::default(),
            clock: Default::default(),
            link_c: FAINT,
            battery: Default::default(),
            bat_vis: Spring::new(0.0, 1.2, 0.9),
        }
    }
}

const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

pub fn duration(s: i32) -> String {
    let s = s.max(0);
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

/// "16 min" once there is enough history to extrapolate from.
fn remaining(m: &crate::machine::View, secs: i32) -> Option<String> {
    let f = crate::tools::place(m)?.total;
    if f < 0.04 || f >= 0.999 || secs < 30 {
        return None;
    }
    let left = secs as f32 * (1.0 - f) / f;
    Some(match left as i32 {
        s if s < 60 => "<1 min".into(),
        s if s < 3600 => format!("{} min", s / 60),
        s => format!("{}:{:02} h", s / 3600, s / 60 % 60),
    })
}

impl Status {
    pub fn update(&mut self, dt: f32, c: &mut Ctx) {
        let m = &c.env.machine;
        let st = &m.status;
        let w = &c.env.wifi;
        let name = m.target.as_ref().map(|t| t.name.as_str()).filter(|n| !n.is_empty()).unwrap_or("Machine");
        self.battery.update(c.env.rail, dt);
        self.bat_vis.to = pick(self.battery.visible(c.s.battery), 1.0, 0.0);
        self.bat_vis.step(dt);
        let job = m.job_shown();
        let (title, sub): (String, String) = if c.s.nets.is_empty() {
            ("Welcome".into(), "Hold 5 seconds to set up".into())
        } else if w.state != WifiState::Up {
            ("No Wi-Fi".into(), if w.state == WifiState::Connecting { "Connecting…".into() } else { "Looking for your network".into() })
        } else {
            match m.link {
                Link::Unset => ("No machine".into(), "Hold 5 seconds to choose one".into()),
                Link::NoNetwork => ("Connecting".into(), "Waiting for network".into()),
                Link::Searching => ("Offline".into(), format!("Looking for {name}")),
                Link::Busy if !job => (st.state.label().into(), "Console in use elsewhere".into()),
                _ => {
                    let sub = match (st.state, st.job) {
                        (State::Alarm, _) if st.halt > 0 => format!("Check the machine · code {}", st.halt),
                        (State::Alarm, _) => "Check the machine".into(),
                        (State::Home, _) => "Finding its origin".into(),
                        (_, Some(j)) if job => {
                            let mut s = duration(j.secs);
                            if let Some(left) = remaining(m, j.secs) {
                                s += &format!(" · {left} left");
                            } else                            if st.spindle > 0.0 {
                                s += &format!(" · {:.0} rpm", st.spindle);
                            }
                            s
                        }
                        (State::Run, _) if m.own_motion => "Jogging".into(),
                        (State::Idle, _) => match st.tool {
                            0 => "Ready · probe loaded".into(),
                            t if t >= 1000 => format!("Ready · {}", crate::machine::tool_label(t)),
                            t if t > 0 => format!("Ready · tool {t}"),
                            _ => "Ready".into(),
                        },
                        (State::Other, _) => st.raw_state.clone(),
                        _ => String::new(),
                    };
                    let title = if st.state == State::Run && m.own_motion && !job { "Moving" } else { st.state.label() };
                    (title.into(), sub)
                }
            }
        };
        self.title.set(&title);
        self.sub.set(&sub);
        self.chip.set(match m.link {
            Link::Online | Link::Busy => name,
            Link::Searching => name,
            _ => "Not connected",
        });
        let lc = match m.link {
            Link::Online => OK,
            Link::Busy => WARN,
            Link::Searching => BAD,
            _ => FAINT,
        };
        self.link_c = self.link_c.mix(lc, 1.0 - exp(-dt * 5.0));
        self.jobt.to = pick(job, 1.0, 0.0);
        let pc = st.job.filter(|_| job).map_or(0.0, |j| j.percent as f32);
        let pl = crate::tools::place(m).filter(|_| job);
        // Lines are finer grained than the machine's whole percents.
        self.pct.to = pl.map_or(pc, |p| p.total * 100.0);
        self.ring.to = pl.map_or(pc / 100.0, |p| p.total);
        self.legv.to = pick(pl.is_some(), 1.0, 0.0);
        if let (Some(p), Some(ix)) = (pl, &m.index) {
            self.leg.to = p.leg;
            self.next.set(&p.next.map_or("TO THE END".into(), |n| format!("TO {}", crate::machine::tool_label(ix.steps[n].tool).to_uppercase())));
        }
        // A new leg starts from nothing instead of winding back.
        if self.leg.to + 0.5 < self.leg.x {
            self.leg.set(0.0);
        }
        self.leg.step(dt);
        self.legv.step(dt);
        for s in [&mut self.title, &mut self.sub, &mut self.chip, &mut self.next] {
            s.step(dt);
        }
        // Clock digits
        let d: [String; 4] = match c.env.time {
            Some(t) => {
                let mut h = t.h;
                if !c.s.h24 {
                    h %= 12;
                    if h == 0 {
                        h = 12;
                    }
                }
                let tens = if c.s.h24 || h >= 10 { (h / 10).to_string() } else { String::new() };
                [tens, (h % 10).to_string(), (t.m / 10).to_string(), (t.m % 10).to_string()]
            }
            None => ["–".into(), "–".into(), "–".into(), "–".into()].map(|_: String| "-".to_string()),
        };
        for (s, v) in self.clock.iter_mut().zip(d.iter()) {
            s.set(v);
            s.step(dt);
        }
        self.jobt.step(dt);
        self.pct.step(dt);
        self.ring.step(dt);
    }

    pub fn draw(&self, p: &mut Painter, env: &Env, s: &Settings, pal: &Palette, intro: f32, time: f32, pending: bool) {
        let m = &env.machine;
        let j = clamp01(self.jobt.x);
        let e = |a: f32, b: f32| out5(ramp(intro, a, b));

        // Edge: seconds comet, or job progress.
        let edge = e(0.05, 0.7);
        if let Some(t) = env.time {
            let a = t.s / 60.0;
            let k = (1.0 - j) * edge;
            if k > 0.01 {
                p.comet(180.0, 180.0, 166.0, 2.2, a - 0.16, 0.16, pal.accent, 0.9 * k);
                let (sn, cs) = (sin1(a), sin1(a + 0.25));
                p.glow(180.0 + sn * 166.0, 180.0 - cs * 166.0, 20.0, pal.accent, 0.8 * k);
                p.circle(180.0 + sn * 166.0, 180.0 - cs * 166.0, 2.8, INK, k);
            }
        }
        if j > 0.01 {
            let k = j * edge;
            let len = self.ring.x.clamp(0.0, 1.0);
            p.arc(180.0, 180.0, 172.5, 5.0, 0.0, len.max(0.002), pal.b, pal.accent, k);
            let (sn, cs) = (sin1(len), sin1(len + 0.25));
            let beat = 0.75 + 0.25 * sin1(time * 0.8);
            p.glow(180.0 + sn * 172.5, 180.0 - cs * 172.5, 22.0, pal.accent, beat * k);
            p.circle(180.0 + sn * 172.5, 180.0 - cs * 172.5, 4.0, INK, k);
            // Inner ring: this tool's leg, until the next change.
            let lv = clamp01(self.legv.x) * k;
            if lv > 0.01 {
                let len = self.leg.x.clamp(0.0, 1.0);
                let r = 165.5;
                p.arc(180.0, 180.0, r, 3.6, 0.0, len.max(0.002), Rgb::hex(0xff5a10), WARN, lv);
                let (sn, cs) = (sin1(len), sin1(len + 0.25));
                p.glow(180.0 + sn * r, 180.0 - cs * r, 15.0, WARN, 0.8 * lv);
                p.circle(180.0 + sn * r, 180.0 - cs * r, 3.0, INK, lv);
            }
        }

        // Connection chip
        let a = e(0.25, 0.75);
        let cy = 54.0 - 10.0 * (1.0 - a);
        let f = crate::font::font(Face::Caption);
        let w = f.width(&self.chip.cur, false, 0.0).min(150.0);
        let x0 = 180.0 - (w + 42.0) / 2.0;
        p.rrect(x0 - 12.0, cy - 15.0, w + 66.0, 30.0, 15.0, INK, 0.07 * a);
        p.rrect_line(x0 - 12.0, cy - 15.0, w + 66.0, 30.0, 15.0, 1.0, INK, 0.12 * a);
        if env.wifi.state == WifiState::Up {
            wifi_bars(p, x0 + 6.0, cy, 7.5, env.wifi.rssi, INK, 0.85 * a);
        } else {
            let k = if env.wifi.state == WifiState::Connecting { 0.5 + 0.5 * sin1(time * 1.2) } else { 0.35 };
            icon(p, Icon::Wifi, x0 + 6.0, cy, 7.5, INK, k * a);
        }
        self.chip.text(p, Face::Caption, x0 + 22.0 + w / 2.0, cy + 5.0, 150.0, INK, 0.85 * a);
        let dx = x0 + w + 36.0;
        let pulse = match m.link {
            Link::Online => 0.6 + 0.4 * sin1(time * 0.5),
            Link::Searching => 0.5 + 0.5 * sin1(time * 1.1),
            _ => 0.3,
        };
        p.glow(dx, cy, 15.0, self.link_c, pulse * a);
        p.circle(dx, cy, 4.0, self.link_c, a);

        // Battery, small, above the chip
        let bv = clamp01(self.bat_vis.x) * a;
        if bv > 0.01 {
            let b = &self.battery;
            let pc = b.percent.clamp(0.0, 100.0);
            let low = b.known() && pc < 15.0 && !b.charging();
            let col = if low { BAD } else if b.charging() { OK } else { INK };
            let t = if b.known() { format!("{}%", (pc + 0.5) as i32) } else { String::new() };
            let f = crate::font::font(Face::Caption);
            let tw = if t.is_empty() { 0.0 } else { f.width(&t, false, 0.0) + 5.0 };
            let (w, h) = (17.0, 8.5);
            let x0 = 180.0 - (w + 2.5 + tw) / 2.0;
            let y = cy - 30.0;
            p.rrect_line(x0, y - h / 2.0, w, h, 2.4, 1.1, INK, 0.55 * bv);
            p.rrect(x0 + w + 0.6, y - 1.8, 1.8, 3.6, 0.9, INK, 0.55 * bv);
            let fill = if b.known() { (pc / 100.0).max(0.06) } else { 0.0 };
            if fill > 0.0 {
                p.rrect(x0 + 1.8, y - h / 2.0 + 1.8, (w - 3.6) * fill, h - 3.6, 1.2, col, 0.9 * bv);
            }
            if b.charging() {
                // A small bolt over the cell
                p.line(x0 + w * 0.56, y - 3.2, x0 + w * 0.42, y + 0.4, 1.3, INK, bv);
                p.line(x0 + w * 0.42, y + 0.4, x0 + w * 0.6, y - 0.4, 1.3, INK, bv);
                p.line(x0 + w * 0.6, y - 0.4, x0 + w * 0.46, y + 3.2, 1.3, INK, bv);
            }
            if !t.is_empty() {
                p.text(Face::Caption, x0 + w + 5.0, y + 4.0, Align::Left, if low { BAD } else { MUTE }, bv, &t);
            }
        }

        // Clock morphs from hero to caption when a job takes over.
        let ck = e(0.1, 0.7);
        let size = lerp(90.0, 24.0, j);
        let lv = clamp01(self.legv.x);
        let y = lerp(178.0, lerp(106.0, 104.0, lv), j);
        let face = Face::Thin;
        let adv = crate::font::font(face).digit_adv() * size / 56.0 * 0.93;
        let gap = size * 0.26;
        let blink = match env.time {
            Some(t) => 0.55 + 0.45 * sin1(t.s + 0.25),
            None => 0.4,
        };
        let has_tens = !self.clock[0].cur.is_empty();
        let shift = if has_tens { 0.0 } else { -adv * 0.5 };
        let blur = 9.0 * (1.0 - ck);
        for (i, d) in self.clock.iter().enumerate() {
            let px = 180.0 + shift + match i {
                0 => -gap * 0.5 - adv * 1.5,
                1 => -gap * 0.5 - adv * 0.5,
                2 => gap * 0.5 + adv * 0.5,
                _ => gap * 0.5 + adv * 1.5,
            };
            if blur > 0.2 {
                p.big(face, px, y + 10.0 * (1.0 - ck), size, Align::Center, blur, INK, ck, &d.cur);
            } else {
                d.big(p, face, px, y, size, INK, 1.0);
            }
        }
        let dot = size * 0.034;
        for dy in [0.17, 0.48] {
            p.circle(180.0 + shift, y - size * dy, dot.max(1.2), INK, blink * ck);
        }
        if let (Some(t), false) = (env.time, s.h24) {
            let tag = if t.h < 12 { "AM" } else { "PM" };
            p.text(Face::Caption, 180.0 + shift + gap * 0.5 + adv * 2.0 + 5.0, y, Align::Left, MUTE, ck * (1.0 - j), tag);
        }
        let dk = e(0.3, 0.85) * (1.0 - clamp01(j * 2.0));
        if dk > 0.01 {
            let txt = match env.time {
                Some(t) => format!("{}, {} {}", DAYS[t.wday as usize % 7], t.day, MONTHS[t.mon as usize % 12]),
                None => "Time not set yet".into(),
            };
            p.text(Face::Body, 180.0, 208.0 + 8.0 * (1.0 - dk), Align::Center, MUTE, dk, &txt);
        }

        // Percent: one big number, or two of equal standing once the file is known
        if j > 0.02 {
            let k = clamp01(j * 1.4 - 0.4);
            let q = smooth(lv);
            let size = lerp(94.0, 66.0, q);
            let y = lerp(210.0, 188.0, q);
            let split = |p: &mut Painter, x: f32, size: f32, blur: f32, c: Rgb, a: f32, v: f32| {
                let n = format!("{}", v.round().clamp(0.0, 100.0) as i32);
                // Three digits get no more room than two.
                let size = size * pick(n.len() > 2 && x != 180.0, 0.82, 1.0);
                let f = crate::font::font(Face::Thin);
                let w = f.digit_adv() * size / f.size * n.len() as f32;
                let left = x - (w + size * 0.32) * 0.5;
                p.big(Face::Thin, left + w * 0.5, y, size, Align::Center, blur, INK, a, &n);
                p.big(Face::Display, left + w + size * 0.02, y, size * 0.34, Align::Left, blur, c, a, "%");
            };
            let acc = pal.accent;
            split(p, 180.0 - 73.0 * q, size, 8.0 * (1.0 - j), acc.mix(INK, 1.0 - q), k, self.pct.x);
            if q > 0.01 {
                let o = q * k;
                let leg = self.leg.x.clamp(0.0, 1.0);
                // It comes out of the light of the first one, and warms up as
                // the change draws near.
                let near = ramp(leg, 0.85, 1.0);
                let breath = 0.5 + 0.5 * sin1(time * 0.5);
                if near > 0.01 {
                    p.glow(253.0, y - 22.0, 62.0, WARN, 0.30 * near * breath * o);
                }
                split(p, 180.0 + 73.0 * q, size, 9.0 * (1.0 - q), WARN, o, leg * 100.0);
                crate::fans::hairline_at(p, y - 62.0, y + 32.0, o);
                // Which ring is which: a bead of its colour
                for (x, c, t) in [(107.0, acc, "JOB"), (253.0, WARN, "")] {
                    let f = crate::font::font(Face::Caption);
                    let w = if t.is_empty() { f.width(&self.next.cur, false, 0.0) } else { f.width(t, false, 0.0) };
                    let bx = x - w * 0.5 - 10.0;
                    p.glow(bx, y + 22.0, 9.0, c, 0.8 * o);
                    p.circle(bx, y + 22.0, 3.2, c.mix(INK, 0.35), o);
                    if t.is_empty() {
                        self.next.text(p, Face::Caption, x, y + 27.0, 110.0, INK, 0.85 * o);
                    } else {
                        p.text(Face::Caption, x, y + 27.0, Align::Center, INK, 0.85 * o, t);
                    }
                }
            }
        }

        // What the machine is doing
        let k = e(0.4, 1.0);
        self.title.big(p, Face::Display, 180.0, 266.0 + 10.0 * (1.0 - k), 33.0, INK, k);
        self.sub.text(p, Face::Body, 180.0, 292.0 + 10.0 * (1.0 - k), 222.0, INK, 0.72 * k);
        if pending {
            let b = 0.5 + 0.5 * sin1(time * 0.8);
            p.glow(180.0, 258.0, 100.0, WARN, 0.10 + 0.16 * b);
            p.text(Face::Caption, 180.0, 319.0, Align::Center, WARN, (0.6 + 0.4 * b) * k, "Tap for details");
        }
    }
}
