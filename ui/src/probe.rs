//! Probing, as in the Community Controller: Z height (3D or wired probe), then
//! with the 3D probe corners, edges, bores, bosses, angles, probe tip,
//! calibration and the 4th axis.
//!
//! Three levels: what to probe (a wheel), which way (the part from above, the
//! probe acting it out), and the numbers. Every cycle starts with a hold.

use crate::app::{Ctx, Swap};
use crate::env::*;
use crate::font::Face;
use crate::icons::*;
use crate::machine::{is_3d_probe, num3, probe_3d, Cmd, Cont, Fw, Link, Op, State, Status, View};
use crate::math::*;
use crate::orb::Palette;
use crate::raster::{Align, Painter};
use crate::theme::*;

const HOLD_SECS: f32 = 1.1;
const PITCH: f32 = 46.0;
const RX: Rgb = Rgb::hex(0xff5f6a);
const RY: Rgb = Rgb::hex(0x53e6a8);
const RZ: Rgb = Rgb::hex(0x56a8ff);
const PAL: Palette = AXIS[2];

#[derive(Clone, Copy)]
enum K {
    /// Millimetres
    Dist(f32, f32, f32),
    /// Any other number: min, max, step, decimals shown
    Num(f32, f32, f32),
    Toggle,
    Choice(&'static [(&'static str, f32)]),
}
#[derive(Clone, Copy)]
struct P {
    code: char,
    label: &'static str,
    kind: K,
    /// What the firmware does when it is left out
    hint: &'static str,
    /// Sent even when not set, as the Controller does
    default: Option<f32>,
}
const fn p(code: char, label: &'static str, kind: K, hint: &'static str) -> P {
    P { code, label, kind, hint, default: None }
}
const fn pd(code: char, label: &'static str, kind: K, default: f32) -> P {
    P { code, label, kind, hint: "", default: Some(default) }
}
#[derive(Clone, Copy)]
struct V {
    name: &'static str,
    sub: &'static str,
    cmd: &'static str,
    /// Must be set
    req: &'static [char],
    /// Not part of this one
    drop: &'static [char],
    /// Sent with the sign turned around
    neg: &'static [char],
    /// Only on the original Carvera, which has a second anchor
    carvera: bool,
}
const fn v(name: &'static str, sub: &'static str, cmd: &'static str, req: &'static [char], drop: &'static [char], neg: &'static [char]) -> V {
    V { name, sub, cmd, req, drop, neg, carvera: false }
}
struct Cat {
    /// Where its values are kept; stays put when categories are added
    id: u8,
    name: &'static str,
    sub: &'static str,
    params: &'static [P],
    vars: &'static [V],
}

const DIST: K = K::Dist(0.0, 400.0, 0.5);
const SMALL: K = K::Dist(0.0, 50.0, 0.1);
const FEED: K = K::Num(10.0, 3000.0, 10.0);
const RAPID: K = K::Num(50.0, 5000.0, 50.0);
const COUNT: K = K::Num(0.0, 10.0, 1.0);
const ANGLE: K = K::Num(-180.0, 180.0, 1.0);
const TIP: K = K::Num(0.1, 10.0, 0.001);
const ZERO3: K = K::Choice(&[("Off", 0.0), ("X/Y", 1.0), ("X/Y/Z", 2.0)]);
const ZERO1: K = K::Choice(&[("Off", 0.0), ("Zero it", 2.0)]);

const D: P = p('D', "Tip diameter", TIP, "config");
const H: P = p('H', "Pocket depth", SMALL, "0");
const F: P = p('F', "Feed", FEED, "300");
const KR: P = p('K', "Rapid", RAPID, "800");
const L: P = p('L', "Repeat", COUNT, "1");
const R: P = p('R', "Edge retract", SMALL, "1.5");
const C: P = p('C', "Bottom retract", SMALL, "2");
const Q: P = p('Q', "Angle", ANGLE, "0");
const I: P = P { code: 'I', label: "Normally closed", kind: K::Toggle, hint: "No", default: None };
const X: P = p('X', "X distance", DIST, "");
const Y: P = p('Y', "Y distance", DIST, "");

pub const CATS: usize = 11;
/// Z height: the firmware's own Z probe, which the wired probe can do too
const ZH: usize = 0;
const MEASURE: usize = 10;
static CAT: [Cat; CATS] = [
    Cat {
        id: 10,
        name: "Z height",
        sub: "Z zero on the top of the part",
        params: &[],
        vars: &[
            v("Here", "Straight down, where the probe is", "M495", &[], &[], &[]),
            v("Work origin", "Down at X0 Y0 of the work", "M495", &[], &[], &[]),
        ],
    },
    Cat {
        id: 0,
        name: "Outside corner",
        sub: "A corner, from outside the part",
        params: &[X, Y, p('E', "Probe depth", SMALL, "0"), D, H, F, KR, L, R, C, Q, pd('S', "Zero", ZERO3, 1.0), I],
        vars: &[
            v("Back left", "Probes X+ and Y−", "M464", &['X', 'Y'], &[], &['Y']),
            v("Back right", "Probes X− and Y−", "M464", &['X', 'Y'], &[], &['X', 'Y']),
            v("Front right", "Probes X− and Y+", "M464", &['X', 'Y'], &[], &['X']),
            v("Front left", "Probes X+ and Y+", "M464", &['X', 'Y'], &[], &[]),
        ],
    },
    Cat {
        id: 1,
        name: "Inside corner",
        sub: "A corner of a pocket, from inside",
        params: &[X, Y, D, H, F, KR, L, R, C, Q, pd('S', "Zero", ZERO3, 1.0), I],
        vars: &[
            v("Back left", "Into the back left corner", "M463", &['X', 'Y'], &[], &['Y']),
            v("Back right", "Into the back right corner", "M463", &['X', 'Y'], &[], &['X', 'Y']),
            v("Front right", "Into the front right corner", "M463", &['X', 'Y'], &[], &['X']),
            v("Front left", "Into the front left corner", "M463", &['X', 'Y'], &[], &[]),
        ],
    },
    Cat {
        id: 2,
        name: "Single axis",
        sub: "One edge, or the top surface",
        params: &[
            p('X', "Distance", DIST, ""),
            p('Y', "Distance", DIST, ""),
            p('Z', "Distance", DIST, ""),
            D,
            F,
            L,
            R,
            Q,
            pd('S', "Zero", ZERO1, 2.0),
            I,
        ],
        vars: &[
            v("Back edge", "Probes towards you, Y−", "M466", &['Y'], &['X', 'Z'], &['Y']),
            v("Left edge", "Probes to the right, X+", "M466", &['X'], &['Y', 'Z'], &[]),
            v("Top surface", "Probes down, Z−", "M466", &['Z'], &['X', 'Y'], &['Z']),
            v("Right edge", "Probes to the left, X−", "M466", &['X'], &['Y', 'Z'], &['X']),
            v("Front edge", "Probes away from you, Y+", "M466", &['Y'], &['X', 'Z'], &[]),
        ],
    },
    Cat {
        id: 3,
        name: "Bore / pocket",
        sub: "The middle of a hole or pocket",
        params: &[X, Y, D, H, F, KR, L, R, C, Q, pd('S', "Zero X/Y", K::Toggle, 1.0), I],
        vars: &[
            v("Centre in X", "Touches left and right walls", "M461", &['X'], &['Y'], &[]),
            v("Centre in Y", "Touches back and front walls", "M461", &['Y'], &['X'], &[]),
            v("Round bore", "Four touches, centre of the hole", "M461", &['X', 'Y'], &[], &[]),
            v("Pocket", "Four touches, centre of the pocket", "M461", &['X', 'Y'], &[], &[]),
        ],
    },
    Cat {
        id: 4,
        name: "Boss / block",
        sub: "The middle of a pin or block",
        params: &[
            X,
            Y,
            p('J', "Extra distance", SMALL, "4"),
            p('E', "Probe depth", SMALL, ""),
            D,
            H,
            F,
            KR,
            L,
            R,
            C,
            Q,
            pd('S', "Zero", ZERO3, 1.0),
            I,
        ],
        vars: &[
            v("Centre in X", "Over the part, down both sides", "M462", &['X'], &['Y'], &[]),
            v("Centre in Y", "Over the part, down front and back", "M462", &['Y'], &['X'], &[]),
            v("Round boss", "All four sides of a pin", "M462", &['X', 'Y'], &[], &[]),
            v("Block", "All four sides of a block", "M462", &['X', 'Y'], &[], &[]),
        ],
    },
    Cat {
        id: 5,
        name: "Angle",
        sub: "How far a part is turned",
        params: &[
            X,
            Y,
            pd('E', "Probe depth", SMALL, 2.0),
            D,
            H,
            F,
            KR,
            L,
            R,
            C,
            Q,
            p('V', "Visualise", K::Num(0.0, 100.0, 1.0), "0"),
            pd('S', "Set WCS rotation", K::Toggle, 1.0),
            I,
        ],
        vars: &[
            v("Back edge", "Two touches along X, from behind", "M465", &['X'], &['Y'], &['E']),
            v("Left side", "Two touches along Y, from the left", "M465", &['Y'], &['X'], &[]),
            v("Front edge", "Two touches along X, from the front", "M465", &['X'], &['Y'], &[]),
            v("Right side", "Two touches along Y, from the right", "M465", &['Y'], &['X'], &['E']),
        ],
    },
    Cat {
        id: 6,
        name: "Probe tip",
        sub: "Measures the ball against a known size",
        params: &[
            X,
            Y,
            p('J', "Extra distance", SMALL, "4"),
            p('E', "Probe depth", SMALL, ""),
            H,
            F,
            KR,
            L,
            R,
            C,
            p('Q', "Q", ANGLE, "0"),
            I,
        ],
        vars: &[
            v("Ring gauge", "Inside a ring of known size", "M460.1", &['X'], &['Y'], &[]),
            v("Pin, in X", "Around a pin, along X", "M460.2", &['X'], &['Y'], &[]),
            v("Pin, in Y", "Around a pin, along Y", "M460.2", &['Y'], &['X'], &[]),
            V { name: "Anchor 2", sub: "Against the second anchor", cmd: "M460.3", req: &[], drop: &[], neg: &[], carvera: true },
        ],
    },
    Cat {
        id: 7,
        name: "Calibration",
        sub: "4th axis and anchor positions",
        params: &[
            p('X', "X", DIST, "config"),
            p('Y', "Y", DIST, "config"),
            D,
            p('C', "Y clearance", SMALL, "5"),
            p('H', "Pocket depth", SMALL, "config"),
            p('R', "Pin diameter", SMALL, ""),
            p('E', "4th axis Y depth", SMALL, "config"),
            I,
        ],
        vars: &[
            v("4th axis, Y", "Finds the axis in Y", "M469.6", &[], &['X', 'H', 'E'], &[]),
            v("4th axis, Z", "Finds the axis height on a pin", "M469.5", &['R'], &['Y', 'E'], &[]),
            v("Anchor 1", "Re-measures the first anchor", "M469.1", &[], &['X', 'Y', 'R', 'H', 'E', 'C'], &[]),
            V { name: "Anchor 2", sub: "Re-measures the second anchor", cmd: "M469.2", req: &[], drop: &['X', 'Y', 'R', 'H', 'E', 'C'], neg: &[], carvera: true },
        ],
    },
    Cat {
        id: 8,
        name: "4th axis",
        sub: "Levels the stock on the A axis",
        params: &[
            p('Y', "Y distance", DIST, ""),
            p('H', "Probe height", SMALL, ""),
            F,
            KR,
            L,
            p('R', "Retract", SMALL, "1.5"),
            pd('V', "Level A after", K::Toggle, 1.0),
            pd('S', "Save A to WCS", K::Toggle, 1.0),
        ],
        vars: &[v("Level", "Two touches, then A turns level", "M465.1", &['Y', 'H'], &[], &[])],
    },
    Cat {
        id: 9,
        name: "Probe length",
        sub: "Measures the 3D probe on the tool sensor",
        params: &[],
        vars: &[v("Measure", "Down onto the tool sensor", "M491", &[], &[], &[])],
    },
];

fn key(cat: usize, code: char) -> String {
    format!("{}{code}", CAT[cat].id)
}
fn fmt(k: K, v: f32) -> String {
    match k {
        K::Toggle => (if v != 0.0 { "On" } else { "Off" }).into(),
        K::Choice(c) => c.iter().find(|o| o.1 == v).map_or("?", |o| o.0).into(),
        _ => num3(v),
    }
}

/// The line the Controller would send for this, or what is missing. For Z
/// height, `x` and `y` are where the machine is now, in work coordinates.
pub fn gcode(cat: usize, var: usize, vals: &dyn Fn(char) -> Option<f32>) -> Result<String, &'static str> {
    let c = &CAT[cat];
    let v = &c.vars[var];
    if cat == MEASURE {
        return Ok("M491".into());
    }
    if cat == ZH {
        // Lifts to clearance, goes to X/Y, probes down twice, sets Z0 there.
        let (x, y) = match var {
            0 => (vals('x').ok_or("Position")?, vals('y').ok_or("Position")?),
            _ => (0.0, 0.0),
        };
        return Ok(format!("M495 X{} Y{} O0 F0", num3(x), num3(y)));
    }
    let mut out = v.cmd.to_string();
    for p in c.params {
        if v.drop.contains(&p.code) {
            continue;
        }
        let Some(mut x) = vals(p.code).or(p.default) else {
            if v.req.contains(&p.code) {
                return Err(p.label);
            }
            continue;
        };
        if matches!(p.kind, K::Toggle) && p.default.is_none() && x == 0.0 {
            continue;
        }
        if v.neg.contains(&p.code) {
            x = -x;
        }
        out.push(' ');
        out.push(p.code);
        out.push_str(&num3(x));
    }
    Ok(out)
}

/// What would be sent: the stored values, and for Z height where we are.
fn line(cat: usize, var: usize, s: &crate::settings::Settings, st: &Status) -> Result<String, &'static str> {
    gcode(cat, var, &|code| match code {
        'x' if st.has_pos => Some(st.wpos[0]),
        'y' if st.has_pos => Some(st.wpos[1]),
        'x' | 'y' => None,
        _ => s.probe_value(&key(cat, code)),
    })
}

pub struct Probing {
    level: usize,
    lv: Spring,
    cat: usize,
    var: [usize; CATS],
    row: usize,
    edit: bool,
    cscroll: Spring,
    vscroll: Spring,
    rscroll: Spring,
    press: bool,
    held: f32,
    fired: bool,
    sent: Option<(u32, bool)>,
    sent_for: f32,
    doing: bool,
    quiet: f32,
    note: &'static str,
    note_t: f32,
    shake: Spring,
    t: f32,
    accel: f32,
    title: Swap,
    sub: Swap,
    foot: Swap,
    foot_warn: bool,
    gate: Spring,
}
impl Default for Probing {
    fn default() -> Self {
        Self::new()
    }
}

/// Why the probing screen cannot be used, if it cannot.
fn blocked(v: &View) -> Option<(&'static str, &'static str)> {
    match v.link {
        Link::Online => {}
        Link::Busy => return Some(("Console busy", "Another controller has it")),
        _ => return Some(("Offline", "No machine to probe with")),
    }
    if v.job_shown() {
        return Some(("Job running", "Probing waits until it is done"));
    }
    if v.fw == Some(Fw::Stock) {
        return Some(("Not available", "Probing needs the Community firmware"));
    }
    None
}

impl Probing {
    pub fn new() -> Probing {
        Probing {
            level: 0,
            lv: Spring::new(0.0, 1.8, 0.86),
            cat: 0,
            var: [0; CATS],
            row: 0,
            edit: false,
            cscroll: Spring::new(0.0, 2.2, 0.82),
            vscroll: Spring::new(0.0, 2.2, 0.82),
            rscroll: Spring::new(0.0, 2.4, 0.85),
            press: false,
            held: 0.0,
            fired: false,
            sent: None,
            sent_for: 0.0,
            doing: false,
            quiet: 0.0,
            note: "",
            note_t: 0.0,
            shake: Spring::new(0.0, 7.0, 0.22),
            t: 0.0,
            accel: 0.0,
            title: Swap::default(),
            sub: Swap::default(),
            foot: Swap::default(),
            foot_warn: false,
            gate: Spring::new(0.0, 1.4, 0.9),
        }
    }
    pub fn pressing(&self) -> bool {
        self.press
    }
    pub fn take_fired(&mut self) -> bool {
        std::mem::take(&mut self.fired)
    }
    pub fn cancel_press(&mut self) {
        self.press = false;
    }
    pub fn leave(&mut self) {
        self.press = false;
        self.edit = false;
    }
    pub fn level(&self) -> usize {
        self.level
    }
    pub fn energy(&self) -> f32 {
        clamp01(self.held / HOLD_SECS).max(pick(self.doing || self.sent.is_some(), 0.42, 0.0))
    }
    pub fn palette(&self) -> Palette {
        PAL
    }

    /// A probe of some kind is in: the 3D probe, or the wired one (tool 0).
    fn installed(v: &View) -> bool {
        is_3d_probe(v.status.tool) || v.status.tool == 0
    }
    /// This category needs the 3D probe, and the wired one is in.
    fn wrong_probe(cat: usize, v: &View) -> bool {
        cat != ZH && !is_3d_probe(v.status.tool)
    }
    /// Variants this machine has.
    fn vars(&self, v: &View, cat: usize) -> Vec<usize> {
        let carvera = v.status.model == 1;
        CAT[cat].vars.iter().enumerate().filter(|(_, x)| carvera || !x.carvera).map(|(i, _)| i).collect()
    }
    fn var(&self, v: &View) -> usize {
        let vs = self.vars(v, self.cat);
        vs[self.var[self.cat].min(vs.len() - 1)]
    }
    fn rows(&self, v: &View) -> Vec<P> {
        let var = &CAT[self.cat].vars[self.var(v)];
        CAT[self.cat].params.iter().filter(|p| !var.drop.contains(&p.code)).copied().collect()
    }
    fn line(&self, c: &Ctx) -> Result<String, &'static str> {
        line(self.cat, self.var(&c.env.machine), c.s, &c.env.machine.status)
    }
    fn refused(&self, c: &Ctx) -> Option<&'static str> {
        let v = &c.env.machine;
        if let Some((t, _)) = blocked(v) {
            return Some(t);
        }
        if self.sent.is_some() {
            return Some("One thing at a time");
        }
        if !Self::installed(v) {
            return Some("3D probe not in the spindle");
        }
        if Self::wrong_probe(self.cat, v) {
            return Some("Needs the 3D probe");
        }
        if v.fw.is_none() {
            return Some("Identifying machine");
        }
        match self.line(c) {
            Err(_) => Some("Set the required values first"),
            Ok(l) if self.cat == MEASURE => Op::Calibrate.refused(&v.status).filter(|_| !l.is_empty()),
            Ok(l) => Op::Probe(l).refused(&v.status),
        }
    }
    fn say(&mut self, t: &'static str, c: &mut Ctx) {
        self.note = t;
        self.note_t = 3.0;
        self.shake.v += 60.0;
        c.haptic(Haptic::Reject);
    }
    /// The gate's one button: put the 3D probe in, which also measures it.
    fn install_refused(&self, v: &View) -> Option<&'static str> {
        if let Some((t, _)) = blocked(v) {
            return Some(t);
        }
        if self.sent.is_some() {
            return Some("One thing at a time");
        }
        let Some(fw) = v.fw else { return Some("Identifying machine") };
        Op::Change(probe_3d(fw)).refused(&v.status)
    }

    pub fn touch_down(&mut self, x: f32, y: f32, c: &mut Ctx) {
        self.press = false;
        if !(226.0..292.0).contains(&y) || !(50.0..310.0).contains(&x) {
            return;
        }
        let v = &c.env.machine;
        let gate = !Self::installed(v);
        if gate || self.level == 2 {
            let why = if gate { self.install_refused(v) } else { self.refused(c) };
            if let Some(t) = why {
                if blocked(v).is_none() {
                    self.say(t, c);
                }
                return;
            }
            self.press = true;
            self.held = 0.0;
            c.haptic(Haptic::Tick);
        }
    }

    pub fn tap(&mut self, x: f32, y: f32, c: &mut Ctx) {
        let v = &c.env.machine;
        if blocked(v).is_some() || !Self::installed(v) {
            return;
        }
        // Back, from anywhere at the top
        if y < 78.0 && self.level > 0 {
            self.back(c);
            return;
        }
        match self.level {
            0 => {
                if (x - 180.0).abs() > 120.0 && (90.0..230.0).contains(&y) {
                    self.turn(pick(x > 180.0, 1.0, -1.0) as i32, c);
                } else if (80.0..300.0).contains(&y) {
                    self.level = 1;
                    c.haptic(Haptic::Click);
                }
            }
            1 => {
                if (x - 180.0).abs() > 120.0 && (90.0..230.0).contains(&y) {
                    self.turn(pick(x > 180.0, 1.0, -1.0) as i32, c);
                } else if (80.0..310.0).contains(&y) {
                    self.level = 2;
                    self.row = 0;
                    self.rscroll.set(-0.6);
                    self.rscroll.to = 0.0;
                    self.edit = false;
                    c.haptic(Haptic::Click);
                }
            }
            _ => {
                if (226.0..292.0).contains(&y) {
                    if self.note_t <= 0.0 {
                        self.note = "Keep holding to probe";
                        self.note_t = 2.0;
                    }
                    return;
                }
                let rows = self.rows(v);
                if rows.is_empty() || !(84.0..224.0).contains(&y) {
                    return;
                }
                let i = (self.rscroll.x + (y - 150.0) / PITCH).round();
                if i < 0.0 || i as usize >= rows.len() {
                    return;
                }
                let i = i as usize;
                if i != self.row {
                    self.row = i;
                    self.edit = false;
                    c.haptic(Haptic::Tick);
                    return;
                }
                let p = rows[i];
                match p.kind {
                    K::Toggle | K::Choice(_) => {
                        self.step_value(p, 1, c);
                    }
                    _ => {
                        self.edit = !self.edit;
                        c.haptic(Haptic::Click);
                    }
                }
            }
        }
    }

    fn back(&mut self, c: &mut Ctx) {
        self.edit = false;
        self.press = false;
        self.level = self.level.saturating_sub(1);
        c.haptic(Haptic::Click);
    }

    fn turn(&mut self, n: i32, c: &mut Ctx) {
        let v = &c.env.machine;
        let (sel, len) = match self.level {
            0 => (&mut self.cat, CATS),
            _ => {
                let len = self.vars(v, self.cat).len();
                (&mut self.var[self.cat], len)
            }
        };
        let to = (*sel as i32 + n).clamp(0, len as i32 - 1) as usize;
        if to == *sel {
            c.haptic(Haptic::Reject);
            if self.level == 0 { self.cscroll.v += n as f32 * 2.0 } else { self.vscroll.v += n as f32 * 2.0 }
        } else {
            *sel = to;
            c.haptic(Haptic::Tick);
        }
    }

    /// Turn a value. Below its lowest, an optional value goes back to automatic.
    fn step_value(&mut self, p: P, n: i32, c: &mut Ctx) {
        let k = key(self.cat, p.code);
        let cur = c.s.probe_value(&k);
        let req = CAT[self.cat].vars[self.var(&c.env.machine)].req.contains(&p.code);
        let next = match p.kind {
            K::Toggle => Some(pick(cur.or(p.default).unwrap_or(0.0) == 0.0, 1.0, 0.0)),
            K::Choice(o) => {
                let i = o.iter().position(|x| Some(x.1) == cur.or(p.default)).unwrap_or(0);
                Some(o[(i as i32 + n).rem_euclid(o.len() as i32) as usize].1)
            }
            K::Dist(lo, hi, st) | K::Num(lo, hi, st) => {
                let boost = if self.accel > 10.0 { 10.0 } else if self.accel > 5.0 { 4.0 } else { 1.0 };
                let st = st * boost;
                match cur {
                    None if n < 0 => None,
                    None => Some(p.hint.parse::<f32>().ok().filter(|h| *h > lo).unwrap_or(lo + st.max(1.0)).clamp(lo, hi)),
                    Some(x) => {
                        // Past the bottom an optional value hands back to the firmware.
                        if n < 0 && x <= lo + 1e-4 && !req {
                            None
                        } else {
                            Some(((x / st).round() * st + n as f32 * st).clamp(lo, hi))
                        }
                    }
                }
            }
        };
        if next == cur {
            c.haptic(Haptic::Reject);
            return;
        }
        c.s.set_probe_value(k, next);
        c.save();
        c.haptic(Haptic::Tick);
    }

    pub fn knob(&mut self, n: i32, c: &mut Ctx) {
        self.press = false;
        let v = &c.env.machine;
        if blocked(v).is_some() || !Self::installed(v) {
            c.haptic(Haptic::Tick);
            return;
        }
        self.accel = (self.accel + n.abs() as f32).min(14.0);
        match self.level {
            0 | 1 => self.turn(n, c),
            _ => {
                let rows = self.rows(v);
                if rows.is_empty() {
                    c.haptic(Haptic::Tick);
                    return;
                }
                if self.edit {
                    let p = rows[self.row.min(rows.len() - 1)];
                    self.step_value(p, n, c);
                } else {
                    let to = (self.row as i32 + n).clamp(0, rows.len() as i32 - 1) as usize;
                    if to == self.row {
                        self.rscroll.v += n as f32 * 2.0;
                        c.haptic(Haptic::Reject);
                    } else {
                        self.row = to;
                        c.haptic(Haptic::Tick);
                    }
                }
            }
        }
    }

    pub fn update(&mut self, dt: f32, showing: bool, c: &mut Ctx) {
        self.t += dt;
        self.note_t = (self.note_t - dt).max(0.0);
        self.accel *= exp(-dt * 5.0);
        if !showing {
            self.press = false;
        }
        let gate = !Self::installed(&c.env.machine) || blocked(&c.env.machine).is_some();
        if self.press {
            let why = if gate { self.install_refused(&c.env.machine) } else { self.refused(c) };
            if let Some(t) = why {
                self.press = false;
                self.say(t, c);
            } else {
                let was = self.held;
                self.held += dt;
                if (self.held / HOLD_SECS * 8.0) as i32 != (was / HOLD_SECS * 8.0) as i32 {
                    c.haptic(Haptic::Tick);
                }
                if self.held >= HOLD_SECS {
                    self.press = false;
                    self.fired = true;
                    let env = c.env;
                    let op = if gate {
                        Op::Change(probe_3d(env.machine.fw.unwrap_or(Fw::Community)))
                    } else if self.cat == MEASURE {
                        Op::Calibrate
                    } else {
                        match self.line(c) {
                            Ok(l) => Op::Probe(l),
                            Err(_) => return,
                        }
                    };
                    self.sent = Some((env.machine.op_seq.wrapping_add(1), gate));
                    self.sent_for = 0.0;
                    c.act(Action::Machine(Cmd::Operate(op)));
                    c.haptic(Haptic::Confirm);
                }
            }
        } else {
            self.held = (self.held - dt * 2.4).max(0.0);
        }
        let v = &c.env.machine;
        if let Some((seq, _)) = self.sent {
            self.sent_for += dt;
            let mine = v.op_seq == seq;
            let fail = match v.op {
                Cont::Sent if mine => {
                    self.sent = None;
                    self.doing = true;
                    self.quiet = 0.0;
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
        if self.doing {
            let rest = v.link != Link::Online || matches!(v.status.state, State::Idle | State::Alarm);
            self.quiet = if rest { self.quiet + dt } else { 0.0 };
            if self.quiet > 2.5 {
                self.doing = false;
            }
        }
        let nv = self.vars(v, self.cat).len();
        self.var[self.cat] = self.var[self.cat].min(nv - 1);
        let nrows = self.rows(v).len();
        self.row = self.row.min(nrows.saturating_sub(1));
        if self.edit && nrows == 0 {
            self.edit = false;
        }
        self.lv.to = self.level as f32;
        self.lv.step(dt);
        self.cscroll.to = self.cat as f32;
        self.cscroll.step(dt);
        self.vscroll.to = self.var[self.cat] as f32;
        self.vscroll.step(dt);
        self.rscroll.to = self.row as f32;
        self.rscroll.step(dt);
        self.shake.step(dt);
        self.gate.to = pick(gate, 1.0, 0.0);
        self.gate.step(dt);

        let cat = &CAT[self.cat];
        let var = &cat.vars[self.var(v)];
        let (t, s) = match self.level {
            0 => (cat.name, cat.sub),
            _ => (var.name, var.sub),
        };
        self.title.set(t);
        self.sub.set(s);
        let missing = self.line(c).err();
        let lock = self.refused(c);
        let (f, warn) = if self.note_t > 0.0 {
            (self.note, true)
        } else if self.doing {
            ("Probing…", false)
        } else {
            match self.level {
                _ if Self::wrong_probe(self.cat, v) => ("Needs the 3D probe", true),
                0 => ("Turn to choose, tap to open", false),
                1 => ("Turn to choose, tap for values", false),
                _ if self.edit => ("Turn to change, tap when done", false),
                _ => match (missing, lock) {
                    (Some(_), _) => ("Set the values marked in amber", true),
                    (_, Some(l)) => (l, true),
                    _ if self.cat == ZH && self.var(v) == 0 => ("Lifts, probes down, sets Z0", false),
                    _ if self.cat == ZH => ("Lifts, goes to X0 Y0, sets Z0", false),
                    _ if self.cat == MEASURE => ("Down onto the tool sensor", false),
                    _ => ("Tap a value to change it", false),
                },
            }
        };
        self.foot_warn = warn;
        self.foot.set(f);
        for s in [&mut self.title, &mut self.sub, &mut self.foot] {
            s.step(dt);
        }
    }

    pub fn draw(&self, p: &mut Painter, env: &Env, s: &crate::settings::Settings, intro: f32) {
        let v = &env.machine;
        let e = |a: f32, b: f32| out5(ramp(intro, a, b));
        let g = clamp01(self.gate.x);
        if g > 0.01 {
            p.push(0.0, 0.0, 0.92 + 0.08 * g, g * g * e(0.0, 0.8));
            self.draw_gate(p, v);
            p.pop();
        }
        let k = 1.0 - g;
        if k < 0.01 {
            return;
        }
        p.push(self.shake.x, 0.0, 1.0, k * k * e(0.0, 0.8));
        // Levels slide over one another, the deeper one from the right.
        for lvl in 0..3 {
            let d = lvl as f32 - self.lv.x;
            if d.abs() >= 0.98 {
                continue;
            }
            let a = 1.0 - smooth(d.abs() * 1.3);
            p.push(d * 120.0, 0.0, 1.0 - 0.1 * d.abs(), a);
            match lvl {
                0 => self.draw_cats(p),
                1 => self.draw_vars(p, v),
                _ => self.draw_params(p, v, s),
            }
            p.pop();
        }
        self.foot.text(p, Face::Caption, 180.0, 312.0, 200.0, if self.foot_warn { WARN } else { MUTE }, 1.0);
        let h = clamp01(self.held / HOLD_SECS);
        if h > 0.01 {
            p.arc(180.0, 180.0, 173.0, 4.0, 0.0, h, PAL.b, PAL.accent, 1.0);
        }
        p.pop();
    }

    fn dots(&self, p: &mut Painter, n: usize, at: f32) {
        // Along the top of the bezel
        let span = 0.016 * (n.max(2) - 1) as f32;
        for i in 0..n {
            let a = -span / 2.0 + span * i as f32 / (n.max(2) - 1) as f32;
            let on = clamp01(1.0 - (i as f32 - at).abs());
            let (x, y) = (180.0 + 160.0 * sin1(a), 180.0 - 160.0 * sin1(a + 0.25));
            if on > 0.05 {
                p.glow(x, y, 10.0, PAL.accent, 0.7 * on);
            }
            p.circle(x, y, 2.4 + 1.6 * on, INK, 0.3 + 0.7 * on);
        }
    }

    fn draw_cats(&self, p: &mut Painter) {
        self.dots(p, CATS, self.cscroll.x);
        // Neighbours left and right, the chosen one big in the middle
        for i in 0..CATS {
            let d = i as f32 - self.cscroll.x;
            if d.abs() > 1.6 {
                continue;
            }
            let near = smooth(1.0 - d.abs().min(1.0));
            let s = lerp(30.0, 92.0, near);
            let x = 180.0 + d * 150.0;
            let a = (1.0 - 0.55 * d.abs()).clamp(0.0, 1.0);
            scene(p, i, 0, self.t, x, 146.0, s, a, near > 0.5);
        }
        self.title.big(p, Face::Display, 180.0, 262.0, 27.0, INK, 1.0);
        self.sub.text(p, Face::Caption, 180.0, 284.0, 240.0, MUTE, 1.0);
    }

    fn draw_vars(&self, p: &mut Painter, v: &View) {
        let vs = self.vars(v, self.cat);
        self.dots(p, vs.len(), self.vscroll.x);
        back_chip(p, CAT[self.cat].name);
        for (i, var) in vs.iter().enumerate() {
            let d = i as f32 - self.vscroll.x;
            if d.abs() > 1.6 {
                continue;
            }
            let near = smooth(1.0 - d.abs().min(1.0));
            let s = lerp(30.0, 96.0, near);
            let x = 180.0 + d * 155.0;
            let a = (1.0 - 0.6 * d.abs()).clamp(0.0, 1.0);
            scene(p, self.cat, *var, self.t, x, 152.0, s, a, near > 0.5);
        }
        self.title.big(p, Face::Display, 180.0, 266.0, 26.0, INK, 1.0);
        self.sub.text(p, Face::Caption, 180.0, 288.0, 240.0, MUTE, 1.0);
    }

    fn draw_params(&self, p: &mut Painter, v: &View, s: &crate::settings::Settings) {
        let var = self.var(v);
        back_chip(p, CAT[self.cat].vars[var].name);
        let rows = self.rows(v);
        let req = CAT[self.cat].vars[var].req;
        if rows.is_empty() {
            scene(p, self.cat, var, self.t, 180.0, 150.0, 56.0, 1.0, true);
        } else {
            // Focus lens
            let lens = if self.edit { PAL.accent } else { INK };
            p.rrect(34.0, 127.0, 292.0, 46.0, 23.0, lens, pick(self.edit, 0.22, 0.09));
            p.rrect_line(34.0, 127.0, 292.0, 46.0, 23.0, 1.2, lens, pick(self.edit, 0.7, 0.16));
            let first = (self.rscroll.x - 2.0).floor().max(0.0) as usize;
            for (i, r) in rows.iter().enumerate().skip(first).take(5) {
                let d = i as f32 - self.rscroll.x;
                if d.abs() > 1.9 {
                    continue;
                }
                let y = 150.0 + d * PITCH;
                let a = (1.0 - 0.45 * d.abs()).clamp(0.0, 1.0) * (1.0 - ramp(y, 205.0, 222.0)) * ramp(y, 78.0, 96.0);
                if a < 0.02 {
                    continue;
                }
                let foc = clamp01(1.0 - d.abs());
                let stored = s.probe_value(&key(self.cat, r.code));
                let shown = stored.or(r.default);
                let missing = shown.is_none() && req.contains(&r.code);
                // Letter, as the Controller calls it
                let col = match r.code {
                    'X' => RX,
                    'Y' => RY,
                    'Z' | 'E' | 'H' => RZ,
                    _ => PAL.accent,
                };
                p.circle(62.0, y, 12.0, PANEL.mix(col, 0.25 + 0.5 * foc), a);
                p.text(Face::Caption, 62.0, y + 4.5, Align::Center, INK, a, &r.code.to_string());
                let face = if foc > 0.5 { Face::Title } else { Face::Body };
                p.text_fit(face, 84.0, y + 6.0, Align::Left, 156.0, INK, a, r.label);
                let (t, c, al) = match shown {
                    Some(x) => (fmt(r.kind, x), INK, 1.0),
                    None if missing => ("Set".to_string(), WARN, 1.0),
                    None if r.hint.is_empty() => ("Auto".to_string(), MUTE, 0.8),
                    None => (r.hint.to_string(), MUTE, 0.8),
                };
                let unit = match (shown, r.kind) {
                    (Some(_), K::Dist(..)) => " mm",
                    _ => "",
                };
                let vx = 306.0;
                if self.edit && i == self.row {
                    p.glow(vx - 26.0, y, 26.0, PAL.accent, 0.45);
                }
                let w = p.text(face, vx, y + 6.0, Align::Right, c, a * al, &format!("{t}{unit}"));
                if shown.is_none() && !missing && !r.hint.is_empty() {
                    p.text(Face::Caption, vx - w - 6.0, y + 5.0, Align::Right, FAINT.mix(INK, 0.3), a, "auto");
                }
            }
        }
        // Hold to probe
        let h = clamp01(self.held / HOLD_SECS);
        let busy = self.sent.is_some();
        let off = !busy && self.press_refused(v, s).is_some();
        let sq = pick(self.press, 2.0, 0.0);
        let (x, w) = (62.0 + sq, 236.0 - 2.0 * sq);
        let on = pick(off, 0.4, 1.0);
        p.rrect(x, 232.0 + sq * 0.5, w, 54.0 - sq, 27.0, PAL.accent.mix(PANEL, 0.72), 0.92 * on);
        if h > 0.01 && !busy {
            p.rrect(x, 232.0 + sq * 0.5, 54.0 + (w - 54.0) * smooth(h), 54.0 - sq, 27.0, PAL.accent, 1.0);
        }
        p.rrect_line(x, 232.0 + sq * 0.5, w, 54.0 - sq, 27.0, 1.4, PAL.accent, 0.55 * on);
        let label = if busy || self.doing {
            "Probing…"
        } else if h > 0.02 {
            "Hands clear…"
        } else if self.cat == MEASURE {
            "Hold to measure"
        } else {
            "Hold to probe"
        };
        p.text(Face::Title, 180.0, 266.0, Align::Center, INK.mix(Rgb::hex(0x04101c), pick(busy, 0.0, smooth(h * 1.6 - 0.3))), on, label);
    }

    /// The same test as `refused`, from what drawing has to hand.
    fn press_refused(&self, v: &View, s: &crate::settings::Settings) -> Option<()> {
        let cat = self.cat;
        let line = line(cat, self.var(v), s, &v.status).ok()?;
        let r = if cat == MEASURE { Op::Calibrate.refused(&v.status) } else { Op::Probe(line).refused(&v.status) };
        (r.is_some() || blocked(v).is_some() || Self::wrong_probe(cat, v)).then_some(())
    }

    fn draw_gate(&self, p: &mut Painter, v: &View) {
        let t = self.t;
        if let Some((title, sub)) = blocked(v) {
            p.glow(180.0, 140.0, 70.0, MUTE, 0.15);
            stylus(p, 180.0, 128.0, 1.0, MUTE, 0.6, 0.0);
            icon(p, Icon::Lock, 180.0, 206.0, 10.0, INK, 0.8);
            p.big(Face::Display, 180.0, 256.0, 28.0, Align::Center, 0.0, INK, 1.0, title);
            p.text_fit(Face::Body, 180.0, 282.0, Align::Center, 250.0, MUTE, 1.0, sub);
            return;
        }
        // The probe rises into a waiting spindle, over and over.
        let q = (t * 0.35).rem_euclid(1.0);
        let up = smooth(ramp(q, 0.15, 0.6)) * (1.0 - ramp(q, 0.85, 1.0));
        p.glow(180.0, 112.0, 80.0, PAL.accent, 0.20 + 0.15 * up);
        p.rrect(160.0, 46.0, 40.0, 22.0, 7.0, INK, 0.22);
        p.rrect(167.0, 66.0, 26.0, 10.0, 4.0, INK, 0.34);
        stylus(p, 180.0, 132.0 - 44.0 * up, 1.0, PAL.accent, 0.9, t);
        p.big(Face::Display, 180.0, 202.0, 26.0, Align::Center, 0.0, INK, 1.0, "No probe");
        p.text(Face::Caption, 180.0, 222.0, Align::Center, MUTE, 1.0, "3D probe, or the wired one for Z");
        let h = clamp01(self.held / HOLD_SECS);
        let busy = self.sent.is_some();
        let off = !busy && self.install_refused(v).is_some();
        let sq = pick(self.press, 2.0, 0.0);
        let (x, w) = (62.0 + sq, 236.0 - 2.0 * sq);
        let on = pick(off, 0.4, 1.0);
        p.rrect(x, 232.0 + sq * 0.5, w, 54.0 - sq, 27.0, PAL.accent.mix(PANEL, 0.72), 0.92 * on);
        if h > 0.01 && !busy {
            p.rrect(x, 232.0 + sq * 0.5, 54.0 + (w - 54.0) * smooth(h), 54.0 - sq, 27.0, PAL.accent, 1.0);
        }
        p.rrect_line(x, 232.0 + sq * 0.5, w, 54.0 - sq, 27.0, 1.4, PAL.accent, 0.55 * on);
        let label = if busy || self.doing { "Changing…" } else if h > 0.02 { "Hands clear…" } else { "Hold to put it in" };
        p.text(Face::Title, 180.0, 266.0, Align::Center, INK, on, label);
        let warn = self.note_t > 0.0;
        if warn {
            p.text(Face::Caption, 180.0, 312.0, Align::Center, WARN, 1.0, self.note);
        }
        if h > 0.01 {
            p.arc(180.0, 180.0, 173.0, 4.0, 0.0, h, PAL.b, PAL.accent, 1.0);
        }
    }
}

fn back_chip(p: &mut Painter, t: &str) {
    let f = crate::font::font(Face::Caption);
    let w = f.width(t, false, 0.0).min(160.0) + 34.0;
    p.rrect(180.0 - w / 2.0, 34.0, w, 26.0, 13.0, INK, 0.08);
    p.line(180.0 - w / 2.0 + 15.0, 47.0, 180.0 - w / 2.0 + 19.0, 43.0, 1.8, INK, 0.7);
    p.line(180.0 - w / 2.0 + 15.0, 47.0, 180.0 - w / 2.0 + 19.0, 51.0, 1.8, INK, 0.7);
    p.text_fit(Face::Caption, 180.0 + 8.0, 52.0, Align::Center, 160.0, INK, 0.85, t);
}

/// A 3D probe: body, stylus, ruby ball. `y` is the ball.
fn stylus(p: &mut Painter, x: f32, y: f32, k: f32, c: Rgb, a: f32, t: f32) {
    p.rrect(x - 11.0 * k, y - 50.0 * k, 22.0 * k, 26.0 * k, 6.0 * k, INK.mix(c, 0.2), 0.8 * a);
    p.rrect(x - 7.0 * k, y - 26.0 * k, 14.0 * k, 6.0 * k, 2.0 * k, c, 0.9 * a);
    p.rrect(x - 1.6 * k, y - 22.0 * k, 3.2 * k, 18.0 * k, 1.5 * k, INK, 0.85 * a);
    p.glow(x, y, 12.0 * k, BAD, (0.5 + 0.2 * sin1(t * 0.7)) * a);
    p.circle(x, y, 5.0 * k, Rgb::hex(0xff3a4a), a);
    p.circle(x - 1.5 * k, y - 1.5 * k, 1.6 * k, INK, 0.8 * a);
}

/// One probing move: from where, to where it touches, along which axis.
#[derive(Clone, Copy)]
struct Tap {
    from: (f32, f32),
    to: (f32, f32),
    c: Rgb,
    /// Down onto a surface rather than sideways
    down: bool,
}
const fn tx(fx: f32, fy: f32, x: f32, y: f32) -> Tap {
    Tap { from: (fx, fy), to: (x, y), c: RX, down: false }
}
const fn ty(fx: f32, fy: f32, x: f32, y: f32) -> Tap {
    Tap { from: (fx, fy), to: (x, y), c: RY, down: false }
}
const fn tz(x: f32, y: f32) -> Tap {
    Tap { from: (x, y), to: (x, y), c: RZ, down: true }
}

#[derive(Clone, Copy, PartialEq)]
enum Shape {
    Block,
    Pocket,
    Bore,
    Boss,
    /// A block turned a little
    Turned,
    Ring,
    Pin,
    /// Corner of an anchor plate
    Anchor,
    /// A pin in the chuck, seen from the side
    Chuck,
    Stock,
    Sensor,
    /// A part's top face, seen from above
    Top,
}

/// What to draw and how the probe moves, in part units (-1..1, Y up).
fn plan(cat: usize, var: usize) -> (Shape, Vec<Tap>, Option<(f32, f32)>) {
    const PR: f32 = 0.08;
    let cat = CAT[cat].id as usize;
    let corner = |sx: f32, sy: f32| (sx, sy);
    let c4 = [corner(-1.0, 1.0), corner(1.0, 1.0), corner(1.0, -1.0), corner(-1.0, -1.0)];
    match cat {
        0 => {
            let (sx, sy) = c4[var.min(3)];
            let (w, h) = (0.55, 0.42);
            (
                Shape::Block,
                vec![tx(sx * 0.85, sy * 0.2, sx * (w + PR), sy * 0.2), ty(sx * 0.3, sy * 0.75, sx * 0.3, sy * (h + PR))],
                Some((sx * w, sy * h)),
            )
        }
        1 => {
            let (sx, sy) = c4[var.min(3)];
            let (w, h) = (0.55, 0.42);
            (
                Shape::Pocket,
                vec![tx(sx * 0.25, sy * 0.15, sx * (w - PR), sy * 0.15), ty(sx * 0.3, sy * 0.12, sx * 0.3, sy * (h - PR))],
                Some((sx * w, sy * h)),
            )
        }
        2 => {
            let (w, h) = (0.5, 0.38);
            let t = match var {
                0 => ty(0.0, 0.82, 0.0, h + PR),
                1 => tx(-0.9, 0.0, -w - PR, 0.0),
                2 => tz(0.0, 0.0),
                3 => tx(0.9, 0.0, w + PR, 0.0),
                _ => ty(0.0, -0.82, 0.0, -h - PR),
            };
            let z = match var {
                0 => (0.0, h),
                1 => (-w, 0.0),
                2 => (0.0, 0.0),
                3 => (w, 0.0),
                _ => (0.0, -h),
            };
            (Shape::Block, vec![t], Some(z))
        }
        3 => {
            let r = 0.5 - PR;
            let xs = [tx(0.0, 0.0, r, 0.0), tx(0.0, 0.0, -r, 0.0)];
            let ys = [ty(0.0, 0.0, 0.0, r * 0.8), ty(0.0, 0.0, 0.0, -r * 0.8)];
            let taps = match var {
                0 => xs.to_vec(),
                1 => ys.to_vec(),
                _ => [xs, ys].concat(),
            };
            (if var == 2 { Shape::Bore } else { Shape::Pocket }, taps, Some((0.0, 0.0)))
        }
        4 => {
            let r = 0.42;
            let xs = [tx(0.85, 0.0, r + PR, 0.0), tx(-0.85, 0.0, -r - PR, 0.0)];
            let ys = [ty(0.0, 0.8, 0.0, r * 0.85 + PR), ty(0.0, -0.8, 0.0, -r * 0.85 - PR)];
            let taps = match var {
                0 => xs.to_vec(),
                1 => ys.to_vec(),
                _ => [xs, ys].concat(),
            };
            (if var == 2 { Shape::Boss } else { Shape::Block }, taps, Some((0.0, 0.0)))
        }
        5 => {
            // A part turned by about 7°: two touches along one edge.
            let k = 0.12;
            let taps = match var {
                0 => vec![ty(-0.3, 0.85, -0.3, 0.42 - 0.3 * k + PR), ty(0.3, 0.85, 0.3, 0.42 + 0.3 * k + PR)],
                1 => vec![tx(-0.95, -0.22, -0.55 + 0.22 * k - PR, -0.22), tx(-0.95, 0.22, -0.55 - 0.22 * k - PR, 0.22)],
                2 => vec![ty(-0.3, -0.85, -0.3, -0.42 - 0.3 * k - PR), ty(0.3, -0.85, 0.3, -0.42 + 0.3 * k - PR)],
                _ => vec![tx(0.95, -0.22, 0.55 + 0.22 * k + PR, -0.22), tx(0.95, 0.22, 0.55 - 0.22 * k + PR, 0.22)],
            };
            (Shape::Turned, taps, None)
        }
        6 => match var {
            0 => (Shape::Ring, vec![tx(0.0, 0.0, 0.45 - PR, 0.0), tx(0.0, 0.0, -0.45 + PR, 0.0)], Some((0.0, 0.0))),
            1 => (Shape::Pin, vec![tx(0.75, 0.0, 0.25 + PR, 0.0), tx(-0.75, 0.0, -0.25 - PR, 0.0)], Some((0.0, 0.0))),
            2 => (Shape::Pin, vec![ty(0.0, 0.75, 0.0, 0.25 + PR), ty(0.0, -0.75, 0.0, -0.25 - PR)], Some((0.0, 0.0))),
            _ => (Shape::Anchor, vec![tx(0.1, 0.1, -0.25 + PR, 0.1), ty(0.1, 0.1, 0.1, -0.25 + PR)], Some((-0.25, -0.25))),
        },
        7 => match var {
            0 => (Shape::Chuck, vec![ty(0.35, 0.6, 0.35, 0.18 + PR), ty(0.35, -0.6, 0.35, -0.18 - PR)], None),
            1 => (Shape::Chuck, vec![tz(0.35, 0.0)], None),
            _ => (Shape::Anchor, vec![tx(0.1, 0.1, -0.25 + PR, 0.1), ty(0.1, 0.1, 0.1, -0.25 + PR)], Some((-0.25, -0.25))),
        },
        8 => (Shape::Stock, vec![tz(0.2, 0.25), tz(0.2, -0.25)], None),
        // Z height: here, or at the work origin (front left, as most set it)
        10 => {
            let at = if var == 0 { (0.12, 0.08) } else { (-0.42, -0.3) };
            (Shape::Top, vec![tz(at.0, at.1)], Some(at))
        }
        _ => (Shape::Sensor, vec![tz(0.0, 0.0)], None),
    }
}

/// The part from above, and the probe acting out the cycle in a loop.
#[allow(clippy::too_many_arguments)]
fn scene(p: &mut Painter, cat: usize, var: usize, t: f32, cx: f32, cy: f32, s: f32, a: f32, live: bool) {
    let (shape, taps, zero) = plan(cat, var);
    let cat = CAT[cat].id as usize;
    let at = |u: f32, v: f32| (cx + u * s, cy - v * s);
    let body = PANEL.mix(INK, 0.18);
    let rim = INK;
    match shape {
        Shape::Block | Shape::Pocket | Shape::Bore => {
            let (w, h) = if shape == Shape::Block { (0.55, 0.42) } else { (0.78, 0.62) };
            let (w, h) = if cat == 2 { (0.5, 0.38) } else { (w, h) };
            let (x0, y0) = at(-w, h);
            p.rrect(x0, y0, 2.0 * w * s, 2.0 * h * s, 0.06 * s, body, 0.9 * a);
            p.rrect_line(x0, y0, 2.0 * w * s, 2.0 * h * s, 0.06 * s, 1.2, rim, 0.35 * a);
            p.line(x0 + 0.1 * s, y0 + 1.5, x0 + 2.0 * w * s - 0.1 * s, y0 + 1.5, 1.2, INK, 0.25 * a);
            if shape == Shape::Pocket {
                let (iw, ih) = if cat == 1 { (0.55, 0.42) } else { (0.5, 0.4) };
                let (x1, y1) = at(-iw, ih);
                p.rrect(x1, y1, 2.0 * iw * s, 2.0 * ih * s, 0.04 * s, Rgb::hex(0x05070c), 0.85 * a);
                p.rrect_line(x1, y1, 2.0 * iw * s, 2.0 * ih * s, 0.04 * s, 1.0, rim, 0.25 * a);
            }
            if shape == Shape::Bore {
                p.circle(cx, cy, 0.5 * s, Rgb::hex(0x05070c), 0.85 * a);
                p.ring(cx, cy, 0.5 * s, 1.0, rim, 0.3 * a);
            }
        }
        Shape::Boss | Shape::Pin => {
            let r = if shape == Shape::Boss { 0.42 } else { 0.25 };
            p.circle(cx, cy, r * s, body, 0.9 * a);
            p.ring(cx, cy, r * s, 1.2, rim, 0.35 * a);
            p.arc(cx, cy, r * s - 2.0, 1.4, 0.85, 0.25, INK, INK, 0.3 * a);
            if shape == Shape::Pin {
                p.ring(cx, cy, 0.25 * s + 5.0, 1.0, WARN, 0.4 * a);
            }
        }
        Shape::Ring => {
            p.ring(cx, cy, 0.6 * s, 0.3 * s, body, 0.9 * a);
            p.ring(cx, cy, 0.45 * s, 1.0, WARN, 0.5 * a);
            p.ring(cx, cy, 0.75 * s, 1.0, rim, 0.3 * a);
        }
        Shape::Turned => {
            // Outline of a block turned by a few degrees, hatched for body.
            let k = 0.12;
            let pt = |u: f32, v: f32| at(u - v * k, v + u * k);
            let q = [pt(-0.55, 0.42), pt(0.55, 0.42), pt(0.55, -0.42), pt(-0.55, -0.42)];
            for i in 0..8 {
                let f = -0.42 + 0.84 * (i as f32 + 0.5) / 8.0;
                let (a0, a1) = (pt(-0.5, f), pt(0.5, f));
                p.line(a0.0, a0.1, a1.0, a1.1, 0.09 * s, body, 0.9 * a);
            }
            for i in 0..4 {
                let (u, w) = (q[i], q[(i + 1) % 4]);
                p.line(u.0, u.1, w.0, w.1, 1.6, rim, 0.45 * a);
            }
            // The angle it is off by
            let o = pt(-0.55, -0.42);
            p.line(o.0, o.1, o.0 + 0.9 * s, o.1, 1.0, WARN, 0.45 * a);
            p.text(Face::Caption, o.0 + 0.95 * s, o.1 - 2.0, Align::Left, WARN, 0.8 * a, "°");
        }
        Shape::Anchor => {
            let (x0, y0) = at(-0.6, 0.6);
            p.rrect(x0, y0, 0.35 * s, 1.2 * s, 0.05 * s, body, 0.9 * a);
            let (x1, y1) = at(-0.6, -0.25);
            p.rrect(x1, y1, 1.2 * s, 0.35 * s, 0.05 * s, body, 0.9 * a);
            p.rrect_line(x0, y0, 0.35 * s, 1.2 * s, 0.05 * s, 1.0, rim, 0.3 * a);
            p.rrect_line(x1, y1, 1.2 * s, 0.35 * s, 0.05 * s, 1.0, rim, 0.3 * a);
        }
        Shape::Chuck => {
            // From above: the chuck on the left, a pin sticking out to the right
            let (x0, y0) = at(-0.85, 0.5);
            p.rrect(x0, y0, 0.45 * s, 1.0 * s, 0.1 * s, body, 0.9 * a);
            for i in 0..4 {
                let yy = y0 + (0.15 + 0.23 * i as f32) * s;
                p.line(x0 + 0.06 * s, yy, x0 + 0.39 * s, yy, 1.0, INK, 0.15 * a);
            }
            let (x1, y1) = at(-0.4, 0.18);
            p.rrect(x1, y1, 1.1 * s, 0.36 * s, 0.17 * s, PANEL.mix(INK, 0.28), 0.95 * a);
            p.line(x1 + 0.1 * s, y1 + 3.0, x1 + 1.0 * s, y1 + 3.0, 1.2, INK, 0.3 * a);
        }
        Shape::Stock => {
            let (x0, y0) = at(-0.85, 0.42);
            p.rrect(x0, y0, 0.4 * s, 0.84 * s, 0.1 * s, body, 0.9 * a);
            let (x1, y1) = at(-0.45, 0.33);
            p.rrect(x1, y1, 1.3 * s, 0.66 * s, 0.05 * s, PANEL.mix(INK, 0.26), 0.95 * a);
            p.rrect_line(x1, y1, 1.3 * s, 0.66 * s, 0.05 * s, 1.0, rim, 0.3 * a);
            // A turns until it is level
            let q = (t * 0.25).rem_euclid(1.0);
            p.comet(cx + 0.85 * s, cy, 0.3 * s, 2.0, 0.6 + 0.5 * q, 0.35, RZ, 0.7 * a);
        }
        Shape::Top => {
            // Wood-like top face with grain, and the work axes from origin
            let (w, h) = (0.62, 0.46);
            let (x0, y0) = at(-w, h);
            p.rrect(x0, y0, 2.0 * w * s, 2.0 * h * s, 0.06 * s, body, 0.9 * a);
            for i in 0..5 {
                let (g0, g1) = (at(-w + 0.06, h - 0.14 - 0.17 * i as f32), at(w - 0.06, h - 0.1 - 0.17 * i as f32));
                p.line(g0.0, g0.1, g1.0, g1.1, 1.0, INK, 0.07 * a);
            }
            p.rrect_line(x0, y0, 2.0 * w * s, 2.0 * h * s, 0.06 * s, 1.2, rim, 0.35 * a);
            let o = at(-0.42, -0.3);
            p.tick_mark(o.0, o.1, o.0 + 0.3 * s, o.1, 1.4, RX, 0.55 * a);
            p.tick_mark(o.0, o.1, o.0, o.1 - 0.3 * s, 1.4, RY, 0.55 * a);
        }
        Shape::Sensor => {
            let (x0, y0) = at(-0.3, 0.3);
            p.rrect(x0, y0, 0.6 * s, 0.6 * s, 0.12 * s, body, 0.9 * a);
            p.circle(cx, cy, 0.18 * s, WARN.mix(PANEL, 0.4), 0.9 * a);
            p.ring(cx, cy, 0.18 * s, 1.2, WARN, 0.6 * a);
        }
    }
    // Arrows for every move; the one under way bright
    let n = taps.len().max(1) as f32;
    let cyc = (t * 0.45 / n.sqrt()).rem_euclid(1.0) * n;
    let cur = (cyc as usize).min(taps.len().saturating_sub(1));
    let ph = cyc - cur as f32;
    for (i, tp) in taps.iter().enumerate() {
        let on = if i == cur { 1.0 } else { 0.35 };
        let (f, e) = (at(tp.from.0, tp.from.1), at(tp.to.0, tp.to.1));
        if tp.down {
            p.ring(e.0, e.1, 0.16 * s, 1.4, tp.c, 0.5 * on * a);
            p.tick_mark(e.0, e.1 - 0.12 * s, e.0, e.1 + 0.02 * s, 2.0, tp.c, on * a);
            continue;
        }
        p.tick_mark(f.0, f.1, e.0, e.1, 1.6, tp.c, 0.55 * on * a);
        // Head
        let (dx, dy) = (e.0 - f.0, e.1 - f.1);
        let l = (dx * dx + dy * dy).sqrt().max(1.0);
        let (ux, uy) = (dx / l, dy / l);
        let hs = 0.09 * s;
        for sgn in [-1.0, 1.0] {
            p.tick_mark(e.0, e.1, e.0 - ux * hs - uy * hs * 0.6 * sgn, e.1 - uy * hs + ux * hs * 0.6 * sgn, 1.6, tp.c, on * a);
        }
    }
    // The probe itself
    if let Some(tp) = taps.get(cur) {
        let (f, e) = (at(tp.from.0, tp.from.1), at(tp.to.0, tp.to.1));
        let go = smooth(ramp(ph, 0.05, 0.45));
        let back = smooth(ramp(ph, 0.6, 0.95));
        let k = go * (1.0 - back);
        let (x, y) = (lerp(f.0, e.0, k), lerp(f.1, e.1, k));
        let touch = ramp(ph, 0.43, 0.47) * (1.0 - ramp(ph, 0.5, 0.75));
        let lift = if tp.down { 1.0 - k } else { 0.0 };
        if touch > 0.01 && live {
            let q = ramp(ph, 0.45, 0.8);
            p.ring(e.0, e.1, 4.0 + 18.0 * q, 1.4, tp.c, (1.0 - q) * a);
        }
        let r = 0.07 * s + 3.0 * lift;
        p.glow(x, y, r * 3.2, tp.c.mix(INK, 0.3), (0.35 + 0.5 * touch) * a);
        p.circle(x, y, r, Rgb::hex(0xff3a4a), a);
        p.circle(x - r * 0.3, y - r * 0.3, r * 0.35, INK, 0.8 * a);
    }
    // Where zero ends up
    if let Some((u, v)) = zero {
        let (x, y) = at(u, v);
        let pulse = 0.5 + 0.5 * sin1(t * 0.6);
        p.ring(x, y, 0.07 * s + 2.0, 1.4, WARN, (0.6 + 0.4 * pulse) * a);
        p.circle(x, y, 2.0, WARN, a);
    }
}
