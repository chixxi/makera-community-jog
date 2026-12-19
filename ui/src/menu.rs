//! Settings: a stack of screens driven equally well by knob, tap and swipe.

use crate::app::{Ctx, Drag};
use crate::env::*;
use crate::font::Face;
use crate::icons::*;
use crate::keyboard::Keyboard;
use crate::machine::{Cmd, Target, DEFAULT_PORT};
use crate::math::*;
use crate::raster::{Align, Painter};
use crate::settings::{Settings, ACTIONS, CAMERA, FANS, JOBS, JOG, PAGES, PAGE_NAMES, PROBE, SCALING, STATUS, TOOLS, VACUUM};
use crate::theme::*;
use crate::tz;

const PITCH: f32 = 60.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Confirm {
    Restart,
    Factory,
    ForgetNet,
    ForgetMachine,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dial {
    Brightness,
    FeedXy,
    FeedZ,
    FeedA,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Screen {
    Root,
    Wifi,
    WifiKey,
    Joining,
    Machine,
    Ip,
    Time,
    Zones,
    Display,
    Jog,
    Screens,
    About,
    Dial(Dial),
    Confirm(Confirm),
}
impl Screen {
    fn title(self) -> &'static str {
        match self {
            Screen::Root => "SETTINGS",
            Screen::Wifi => "WI-FI",
            Screen::WifiKey | Screen::Joining => "",
            Screen::Machine => "MACHINE",
            Screen::Ip => "IP ADDRESS",
            Screen::Time => "TIME",
            Screen::Zones => "TIME ZONE",
            Screen::Display => "DISPLAY",
            Screen::Jog => "JOG",
            Screen::Screens => "SCREENS",
            Screen::About => "ABOUT",
            Screen::Dial(Dial::Brightness) => "BRIGHTNESS",
            Screen::Dial(Dial::FeedXy) => "X / Y SPEED",
            Screen::Dial(Dial::FeedZ) => "Z SPEED",
            Screen::Dial(Dial::FeedA) => "A SPEED",
            Screen::Confirm(_) => "",
        }
    }
    fn is_list(self) -> bool {
        matches!(self, Screen::Root | Screen::Wifi | Screen::Machine | Screen::Time | Screen::Zones | Screen::Display | Screen::Jog | Screen::Screens | Screen::About)
    }
}

enum Tail {
    None,
    Chevron,
    Check(bool),
    Toggle,
    Bars(i8, bool),
    Spin,
}
struct Row {
    icon: Icon,
    title: String,
    sub: String,
    tail: Tail,
    color: Rgb,
}
impl Row {
    fn new(icon: Icon, title: impl Into<String>, sub: impl Into<String>, tail: Tail) -> Row {
        Row { icon, title: title.into(), sub: sub.into(), tail, color: SETTINGS.accent }
    }
    fn tint(mut self, c: Rgb) -> Row {
        self.color = c;
        self
    }
}

struct Level {
    screen: Screen,
    scroll: Spring,
    sel: f32,
}

pub struct Menu {
    stack: Vec<Level>,
    ghost: Option<(Screen, f32)>,
    trans: f32,
    forward: bool,
    closing: bool,
    press: Option<f32>,
    pub kb: Keyboard,
    ssid: String,
    secure: bool,
    naming: bool,
    /// The keyboard is editing the machine's name
    renaming: bool,
    ip: [u8; 4],
    ip_sel: usize,
    ip_glow: [Spring; 4],
    dial_vis: Spring,
    spin: f32,
    accel: f32,
    toggles: [Spring; TOGGLES],
    /// The screen in hand while sorting
    grab: Option<u8>,
    grab_vis: Spring,
    edit_flash: f32,
    joined_for: f32,
    drag_y: f32,
}
impl Default for Menu {
    fn default() -> Self {
        Self::new()
    }
}

const TOGGLES: usize = 7 + PAGES;
/// Which switch a row carries, if any.
fn toggle_at(sc: Screen, i: usize, s: &Settings) -> Option<usize> {
    match (sc, i) {
        (Screen::Time, 1) => Some(0),
        (Screen::Jog, 4) => Some(1),
        (Screen::Jog, 5..=8) => Some(3 + i - 5),
        (Screen::Jog, 9) => Some(2),
        (Screen::Screens, i) => s.order.get(i).map(|p| 7 + (*p as usize).min(PAGES - 1)),
        _ => None,
    }
}
fn toggle_on(t: usize, s: &Settings) -> bool {
    match t {
        0 => s.h24,
        1 => s.knob_invert,
        2 => s.haptics,
        3..=6 => s.axis_invert[t - 3],
        _ => s.shown(t - 7),
    }
}
fn page_look(p: usize) -> (Icon, Rgb) {
    match p {
        STATUS => (Icon::Pulse, OK),
        JOG => (Icon::Move, AXIS[0].accent),
        TOOLS => (Icon::Tool, WARN),
        FANS => (Icon::Fan, AXIS[2].accent),
        ACTIONS => (Icon::Home, AXIS[1].accent),
        SCALING => (Icon::Gauge, AXIS[3].accent),
        JOBS => (Icon::Pause, OK),
        PROBE => (Icon::Probe, AXIS[2].accent),
        VACUUM => (Icon::Air, AXIS[1].accent),
        _ => (Icon::Camera, AXIS[3].accent),
    }
}

/// Scan results other than the network already shown on top.
fn visible(env: &Env) -> impl Iterator<Item = &ScanNet> {
    env.wifi.nets.iter().filter(|n| n.ssid != env.wifi.ssid).take(24)
}

fn dim_label(s: u16) -> String {
    match s {
        0 => "Never".into(),
        s if s < 60 => format!("{s} seconds"),
        60 => "1 minute".into(),
        3600 => "1 hour".into(),
        s if s > 3600 && s % 3600 == 0 => format!("{} hours", s / 3600),
        s => format!("{} minutes", s / 60),
    }
}

impl Menu {
    pub fn new() -> Menu {
        Menu {
            stack: vec![],
            ghost: None,
            trans: 1.0,
            forward: true,
            closing: false,
            press: None,
            kb: Keyboard::new(),
            ssid: String::new(),
            secure: true,
            naming: false,
            renaming: false,
            ip: [192, 168, 1, 100],
            ip_sel: 0,
            ip_glow: [Spring::new(0.0, 3.0, 0.8); 4],
            dial_vis: Spring::new(0.0, 2.6, 0.9),
            spin: 0.0,
            accel: 0.0,
            toggles: [Spring::new(0.0, 3.0, 0.7); TOGGLES],
            grab: None,
            grab_vis: Spring::new(0.0, 2.8, 0.65),
            edit_flash: 0.0,
            joined_for: 0.0,
            drag_y: 0.0,
        }
    }
    pub fn open(&mut self) {
        self.stack.clear();
        self.grab = None;
        self.ghost = None;
        self.closing = false;
        self.stack.push(Level { screen: Screen::Root, scroll: Spring::new(-1.2, 2.4, 0.85), sel: 0.0 });
        self.stack[0].scroll.to = 0.0;
        self.trans = 1.0;
    }
    pub fn want_close(&self) -> bool {
        self.closing
    }
    pub fn screen(&self) -> Screen {
        self.stack.last().map_or(Screen::Root, |l| l.screen)
    }
    pub fn orb_level(&self) -> f32 {
        pick(self.screen() == Screen::WifiKey, 150.0, 118.0)
    }

    pub fn push(&mut self, s: Screen, c: &mut Ctx) {
        let from = self.screen();
        let at = match s {
            Screen::Zones => tz::index(&c.s.city) as f32,
            _ => 0.0,
        };
        self.ghost = Some((from, self.stack.last().map_or(0.0, |l| l.scroll.x)));
        self.stack.push(Level { screen: s, scroll: Spring::new(at - 0.6, 2.4, 0.85), sel: at });
        self.stack.last_mut().unwrap().scroll.to = at;
        self.trans = 0.0;
        self.forward = true;
        match s {
            Screen::Wifi => c.act(Action::WifiScan),
            Screen::Dial(d) => self.dial_vis.x = self.dial_frac(d, c.s) * 0.3,
            Screen::Ip => {
                if let Some(t) = &c.s.machine {
                    if let Ok(a) = t.ip.parse::<std::net::Ipv4Addr>() {
                        self.ip = a.octets();
                    }
                } else if let Ok(a) = c.env.wifi.ip.parse::<std::net::Ipv4Addr>() {
                    // Start in our own subnet: usually only one field to dial.
                    self.ip = a.octets();
                    self.ip_sel = 3;
                }
            }
            _ => {}
        }
        c.haptic(Haptic::Click);
    }
    pub fn pop(&mut self, c: &mut Ctx) {
        self.grab = None;
        c.haptic(Haptic::Click);
        if self.stack.len() <= 1 {
            self.closing = true;
            return;
        }
        let l = self.stack.pop().unwrap();
        self.ghost = Some((l.screen, l.scroll.x));
        self.trans = 0.0;
        self.forward = false;
    }
    fn pop_to(&mut self, s: Screen, c: &mut Ctx) {
        while self.stack.len() > 1 && self.stack.last().is_some_and(|l| l.screen != s) {
            if self.stack.len() > 2 && self.stack[self.stack.len() - 2].screen != s {
                self.stack.remove(self.stack.len() - 2);
                continue;
            }
            self.pop(c);
        }
    }

    // ---- list content -------------------------------------------------------

    fn count(&self, sc: Screen, env: &Env, s: &Settings) -> usize {
        match sc {
            Screen::Root => 7,
            Screen::Wifi => visible(env).count() + 2 + usize::from(!env.wifi.ssid.is_empty()),
            Screen::Machine => env.machine.found.len().max(1) + 1 + 2 * usize::from(s.machine.is_some()),
            Screen::Time => 2,
            Screen::Zones => tz::ZONES.len(),
            Screen::Display => 6,
            Screen::Jog => 10,
            Screen::Screens => PAGES,
            Screen::About => 8,
            _ => 0,
        }
    }

    fn row(&self, sc: Screen, i: usize, env: &Env, s: &Settings) -> Row {
        use Icon as I;
        match (sc, i) {
            (Screen::Root, 0) => {
                let sub = match env.wifi.state {
                    WifiState::Up => env.wifi.ssid.clone(),
                    WifiState::Connecting => "Connecting…".into(),
                    WifiState::Retry => "Not in range".into(),
                    WifiState::Idle => "Not set up".into(),
                };
                Row::new(I::Wifi, "Wi-Fi", sub, Tail::Chevron).tint(Rgb::hex(0x5aa2ff))
            }
            (Screen::Root, 1) => Row::new(I::Mill, "Machine", s.machine.as_ref().map_or("None selected".into(), |m| m.name.clone()), Tail::Chevron).tint(OK),
            (Screen::Root, 2) => Row::new(I::Clock, "Time", s.city.clone(), Tail::Chevron).tint(WARN),
            (Screen::Root, 3) => Row::new(I::Sun, "Display", format!("{} %", s.brightness), Tail::Chevron).tint(Rgb::hex(0xffe066)),
            (Screen::Root, 4) => Row::new(I::Move, "Jog", "Speeds and feel", Tail::Chevron).tint(AXIS[0].accent),
            (Screen::Root, 5) => Row::new(I::Layers, "Screens", format!("{} of {PAGES} shown", s.slots().all().len()), Tail::Chevron).tint(AXIS[1].accent),
            (Screen::Root, _) => Row::new(I::Info, "About", format!("v{}", env!("CARGO_PKG_VERSION")), Tail::Chevron).tint(SETTINGS.accent),

            (Screen::Wifi, i) => {
                let cur = usize::from(!env.wifi.ssid.is_empty());
                let n = visible(env).count();
                if i < cur {
                    let sub = match env.wifi.state {
                        WifiState::Up => env.wifi.ip.clone(),
                        WifiState::Connecting => "Connecting…".into(),
                        _ => "Not in range".into(),
                    };
                    return Row::new(I::Wifi, env.wifi.ssid.clone(), sub, Tail::Check(env.wifi.state == WifiState::Up)).tint(OK);
                }
                let k = i - cur;
                if k < n {
                    let w = visible(env).nth(k).unwrap();
                    let sub = if s.pass_for(&w.ssid).is_some() { "Saved" } else if w.secure { "Secured" } else { "Open" };
                    return Row::new(I::None, w.ssid.clone(), sub, Tail::Bars(w.rssi, w.secure));
                }
                if k == n {
                    return Row::new(I::Refresh, if env.wifi.scanning { "Scanning…" } else { "Scan again" }, format!("{n} found"), if env.wifi.scanning { Tail::Spin } else { Tail::None });
                }
                Row::new(I::Plus, "Other network", "Type the name", Tail::Chevron)
            }

            (Screen::Machine, i) => {
                let n = env.machine.found.len();
                if n == 0 && i == 0 {
                    let up = env.wifi.state == WifiState::Up;
                    return Row::new(I::Mill, if up { "Searching…" } else { "No Wi-Fi" }, if up { "Turn the machine on" } else { "Join a network first" }, if up { Tail::Spin } else { Tail::None });
                }
                if i < n {
                    let b = &env.machine.found[i];
                    let on = s.machine.as_ref().is_some_and(|m| m.ip == b.ip);
                    return Row::new(I::Mill, b.name.clone(), b.ip.clone(), Tail::Check(on)).tint(OK);
                }
                if i == n.max(1) {
                    return Row::new(I::Knob, "Enter address", s.machine.as_ref().map_or(String::new(), |m| m.ip.clone()), Tail::Chevron);
                }
                if i == n.max(1) + 1 {
                    return Row::new(I::Info, "Name", s.machine.as_ref().map_or(String::new(), |m| m.name.clone()), Tail::Chevron);
                }
                Row::new(I::Trash, "Forget machine", s.machine.as_ref().map_or(String::new(), |m| m.name.clone()), Tail::None).tint(BAD)
            }

            (Screen::Time, 0) => Row::new(I::Globe, "Time zone", s.city.clone(), Tail::Chevron).tint(WARN),
            (Screen::Time, _) => Row::new(I::Clock, "24-hour clock", "", Tail::Toggle).tint(WARN),
            (Screen::Zones, i) => {
                let z = tz::ZONES[i.min(tz::ZONES.len() - 1)];
                Row::new(I::None, z.0, tz::offset_label(z.1), Tail::Check(z.0 == s.city))
            }
            (Screen::Display, 0) => Row::new(I::Sun, "Brightness", format!("{} %", s.brightness), Tail::Chevron).tint(Rgb::hex(0xffe066)),
            (Screen::Display, 1) => Row::new(I::Moon, "Dim after", dim_label(s.dim_after), Tail::None).tint(Rgb::hex(0x8fa8ff)),
            (Screen::Display, 2) => Row::new(I::Power, "Turn off after", dim_label(s.off_after), Tail::None).tint(Rgb::hex(0xb98cff)),
            (Screen::Display, 4) => Row::new(I::Battery, "Battery", ["Auto", "Always shown", "Hidden"][s.battery.min(2) as usize], Tail::None).tint(OK),
            (Screen::Display, 3) => Row::new(I::Refresh, "Rotation", format!("{}°", s.rotation as u32 * 90), Tail::None).tint(AXIS[1].accent),
            (Screen::Display, _) => {
                let t = &THEMES[s.theme as usize % THEMES.len()];
                Row::new(I::Palette, "Colour", t.0, Tail::None).tint(t.1.accent)
            }
            (Screen::Jog, 0) => Row::new(I::Move, "X / Y speed", format!("{} mm/min", s.feed_xy), Tail::Chevron).tint(AXIS[0].accent),
            (Screen::Jog, 1) => Row::new(I::Move, "Z speed", format!("{} mm/min", s.feed_z), Tail::Chevron).tint(AXIS[2].accent),
            (Screen::Jog, 2) => Row::new(I::Refresh, "A speed", format!("{} deg/min", s.feed_a), Tail::Chevron).tint(AXIS[3].accent),
            (Screen::Jog, 3) => Row::new(I::Timer, "Release axis", if s.disarm == 0 { "Never".into() } else { format!("after {}", dim_label(s.disarm)) }, Tail::None).tint(WARN),
            (Screen::Jog, 4) => Row::new(I::Knob, "Reverse knob", "Everywhere", Tail::Toggle).tint(SETTINGS.accent),
            (Screen::Jog, 5..=8) => {
                let a = i - 5;
                let n = ["X", "Y", "Z", "A"][a];
                let sub = format!("Right turn: {n}{}", if s.axis_invert[a] { "−" } else { "+" });
                Row::new(I::Flip, format!("Invert {n}"), sub, Tail::Toggle).tint(AXIS[a].accent)
            }
            (Screen::Jog, _) => Row::new(I::Pulse, "Haptics", if env.haptics_present { "" } else { "Not fitted" }, Tail::Toggle).tint(AXIS[3].accent),

            (Screen::Screens, i) => {
                let p = (s.order.get(i).copied().unwrap_or(0) as usize).min(PAGES - 1);
                let (ic, col) = page_look(p);
                let sub = match p {
                    _ if self.grab == Some(p as u8) => "Turn, then tap to drop",
                    CAMERA => "Always last",
                    STATUS => "Always shown",
                    _ => "Tap to move",
                };
                let tail = if p == STATUS { Tail::None } else { Tail::Toggle };
                Row::new(ic, PAGE_NAMES[p], sub, tail).tint(if s.shown(p) { col } else { FAINT })
            }

            (Screen::About, 0) => Row::new(I::Info, "A Jog for Makera", format!("{} · by chixxi", crate::app::VERSION), Tail::None),
            (Screen::About, 1) => Row::new(I::Link, "Address", if env.wifi.ip.is_empty() { "—".into() } else { env.wifi.ip.clone() }, Tail::None),
            (Screen::About, 2) => Row::new(I::Wifi, "Signal", if env.wifi.state == WifiState::Up { format!("{} dBm", env.wifi.rssi) } else { "—".into() }, Tail::None),
            (Screen::About, 3) => Row::new(I::Lock, "MAC", env.mac.clone(), Tail::None),
            (Screen::About, 4) => Row::new(I::Pulse, "Renderer", format!("{:.0} fps · {} KB free", env.fps, env.heap / 1024), Tail::None),
            (Screen::About, 5) => Row::new(I::Mill, "Machine firmware", match env.machine.fw {
                Some(crate::machine::Fw::Community) => format!("{} Community", env.machine.version),
                Some(_) => format!("{} Makera", env.machine.version),
                None => "Unknown".into(),
            }, Tail::None),
            (Screen::About, 6) => Row::new(I::Power, "Restart", "", Tail::None).tint(WARN),
            (Screen::About, _) => Row::new(I::Trash, "Erase everything", "Back to factory", Tail::None).tint(BAD),
            _ => Row::new(I::None, "", "", Tail::None),
        }
    }

    fn activate(&mut self, i: usize, c: &mut Ctx) {
        let sc = self.screen();
        match (sc, i) {
            (Screen::Root, 0) => self.push(Screen::Wifi, c),
            (Screen::Root, 1) => self.push(Screen::Machine, c),
            (Screen::Root, 2) => self.push(Screen::Time, c),
            (Screen::Root, 3) => self.push(Screen::Display, c),
            (Screen::Root, 4) => self.push(Screen::Jog, c),
            (Screen::Root, 5) => self.push(Screen::Screens, c),
            (Screen::Root, _) => self.push(Screen::About, c),

            (Screen::Wifi, i) => {
                let cur = usize::from(!c.env.wifi.ssid.is_empty());
                let n = visible(c.env).count();
                if i < cur {
                    self.ssid = c.env.wifi.ssid.clone();
                    self.push(Screen::Confirm(Confirm::ForgetNet), c);
                } else if i - cur < n {
                    let w = visible(c.env).nth(i - cur).unwrap().clone();
                    self.ssid = w.ssid.clone();
                    self.secure = w.secure;
                    self.naming = false;
                    if !w.secure {
                        self.join(String::new(), c);
                    } else if let Some(p) = c.s.pass_for(&w.ssid).map(str::to_string) {
                        self.join(p, c);
                    } else {
                        self.ask_pass(c);
                    }
                } else if i - cur == n {
                    c.act(Action::WifiScan);
                    c.haptic(Haptic::Click);
                } else {
                    self.naming = true;
                    self.renaming = false;
                    self.kb.start("Network name", false);
                    self.push(Screen::WifiKey, c);
                }
            }

            (Screen::Machine, i) => {
                let n = c.env.machine.found.len();
                if i < n {
                    let b = &c.env.machine.found[i];
                    let t = Target { name: b.name.clone(), ip: b.ip.clone(), port: b.port, announced: b.name.clone(), mac: None };
                    self.set_machine(Some(t), c);
                    c.haptic(Haptic::Confirm);
                } else if i == n.max(1) {
                    self.push(Screen::Ip, c);
                } else if i == n.max(1) + 1 {
                    if let Some(m) = &c.s.machine {
                        self.renaming = true;
                        self.kb.start("Machine name", false);
                        self.kb.text = m.name.clone();
                        self.push(Screen::WifiKey, c);
                    }
                } else if n > 0 || i > 0 {
                    self.push(Screen::Confirm(Confirm::ForgetMachine), c);
                }
            }
            (Screen::Time, 0) => self.push(Screen::Zones, c),
            (Screen::Time, _) => {
                c.s.h24 = !c.s.h24;
                self.changed(c);
            }
            (Screen::Zones, i) => {
                c.s.city = tz::ZONES[i.min(tz::ZONES.len() - 1)].0.into();
                c.save();
                c.haptic(Haptic::Confirm);
                self.pop(c);
            }
            (Screen::Display, 0) => self.push(Screen::Dial(Dial::Brightness), c),
            (Screen::Display, 1) => {
                let o = [0u16, 30, 60, 300, 900, 1800];
                let k = o.iter().position(|v| *v == c.s.dim_after).unwrap_or(0);
                c.s.dim_after = o[(k + 1) % o.len()];
                self.changed(c);
            }
            (Screen::Display, 2) => {
                let o = [0u16, 300, 600, 900, 1800, 3600, 7200];
                let k = o.iter().position(|v| *v == c.s.off_after).unwrap_or(0);
                c.s.off_after = o[(k + 1) % o.len()];
                self.changed(c);
            }
            (Screen::Display, 4) => {
                c.s.battery = (c.s.battery + 1) % 3;
                self.changed(c);
            }
            (Screen::Display, 3) => {
                c.s.rotation = (c.s.rotation + 1) & 3;
                self.changed(c);
            }
            (Screen::Display, _) => {
                c.s.theme = (c.s.theme + 1) % THEMES.len() as u8;
                self.changed(c);
            }
            (Screen::Jog, 0) => self.push(Screen::Dial(Dial::FeedXy), c),
            (Screen::Jog, 1) => self.push(Screen::Dial(Dial::FeedZ), c),
            (Screen::Jog, 2) => self.push(Screen::Dial(Dial::FeedA), c),
            (Screen::Jog, 3) => {
                let o = [0u16, 30, 60, 300];
                let k = o.iter().position(|v| *v == c.s.disarm).unwrap_or(0);
                c.s.disarm = o[(k + 1) % o.len()];
                self.changed(c);
            }
            (Screen::Jog, 4) => {
                c.s.knob_invert = !c.s.knob_invert;
                self.changed(c);
            }
            (Screen::Jog, 5..=8) => {
                c.s.axis_invert[i - 5] = !c.s.axis_invert[i - 5];
                self.changed(c);
            }
            (Screen::Jog, _) => {
                c.s.haptics = !c.s.haptics;
                self.changed(c);
            }
            (Screen::About, 6) => self.push(Screen::Confirm(Confirm::Restart), c),
            (Screen::About, 7) => self.push(Screen::Confirm(Confirm::Factory), c),
            _ => {}
        }
    }

    /// Sorting: the row in hand stays put, the others make way.
    fn carry(&mut self, n: i32, c: &mut Ctx) {
        for _ in 0..n.unsigned_abs().min(PAGES as u32) {
            let l = self.stack.last_mut().unwrap();
            if c.s.shift(l.sel as usize, n.signum()) {
                l.sel += n.signum() as f32;
                l.scroll.to = l.sel;
                c.save();
                c.haptic(Haptic::Tick);
            } else {
                l.scroll.v += n.signum() as f32 * 2.0;
                c.haptic(Haptic::Reject);
                break;
            }
        }
    }
    fn tap_screen(&mut self, i: usize, x: f32, c: &mut Ctx) {
        if self.grab.take().is_some() {
            self.edit_flash = 1.0;
            c.haptic(Haptic::Confirm);
            return;
        }
        let Some(p) = c.s.order.get(i).copied() else { return };
        if x > 244.0 {
            if c.s.toggle(p as usize) {
                self.changed(c);
            } else {
                c.haptic(Haptic::Reject);
            }
        } else if p as usize == CAMERA {
            if let Some(l) = self.stack.last_mut() {
                l.scroll.v += 2.0;
            }
            c.haptic(Haptic::Reject);
        } else {
            self.grab = Some(p);
            c.haptic(Haptic::Click);
        }
    }

    fn changed(&mut self, c: &mut Ctx) {
        self.edit_flash = 1.0;
        c.save();
        c.haptic(Haptic::Click);
    }
    fn set_machine(&mut self, t: Option<Target>, c: &mut Ctx) {
        c.s.machine = t.clone();
        c.act(Action::Machine(Cmd::SetTarget(t)));
        self.changed(c);
    }
    fn ask_pass(&mut self, c: &mut Ctx) {
        self.renaming = false;
        self.kb.start(&self.ssid, true);
        self.push(Screen::WifiKey, c);
    }
    fn join(&mut self, pass: String, c: &mut Ctx) {
        self.joined_for = 0.0;
        c.act(Action::WifiJoin { ssid: self.ssid.clone(), pass });
        self.push(Screen::Joining, c);
    }
    fn submit_text(&mut self, c: &mut Ctx) {
        let t = self.kb.text.clone();
        if self.renaming {
            let name = t.trim();
            let Some(mut m) = c.s.machine.clone().filter(|_| !name.is_empty()) else {
                self.kb.reject();
                c.haptic(Haptic::Reject);
                return;
            };
            // Kept until the machine announces a different name of its own.
            m.name = name.into();
            self.renaming = false;
            self.set_machine(Some(m), c);
            self.pop(c);
            return;
        }
        if self.naming {
            if t.trim().is_empty() {
                c.haptic(Haptic::Reject);
                return;
            }
            self.ssid = t;
            self.naming = false;
            self.kb.start(&self.ssid, true);
            c.haptic(Haptic::Click);
            return;
        }
        // WPA needs 8+; an empty field means an open network.
        if !t.is_empty() && t.len() < 8 {
            self.kb.reject();
            c.haptic(Haptic::Reject);
            return;
        }
        self.join(t, c);
    }

    // ---- dials --------------------------------------------------------------

    fn dial_spec(d: Dial) -> (f32, f32, f32, &'static str) {
        match d {
            Dial::Brightness => (10.0, 100.0, 5.0, "%"),
            Dial::FeedXy => (100.0, 6000.0, 100.0, "mm/min"),
            Dial::FeedZ => (50.0, 3000.0, 50.0, "mm/min"),
            Dial::FeedA => (50.0, 1200.0, 50.0, "deg/min"),
        }
    }
    fn dial_get(d: Dial, s: &Settings) -> f32 {
        match d {
            Dial::Brightness => s.brightness as f32,
            Dial::FeedXy => s.feed_xy as f32,
            Dial::FeedZ => s.feed_z as f32,
            Dial::FeedA => s.feed_a as f32,
        }
    }
    fn dial_frac(&self, d: Dial, s: &Settings) -> f32 {
        let (lo, hi, _, _) = Self::dial_spec(d);
        (Self::dial_get(d, s) - lo) / (hi - lo)
    }
    fn dial_set(d: Dial, v: f32, s: &mut Settings) {
        match d {
            Dial::Brightness => s.brightness = v as u8,
            Dial::FeedXy => s.feed_xy = v as u16,
            Dial::FeedZ => s.feed_z = v as u16,
            Dial::FeedA => s.feed_a = v as u16,
        }
    }

    // ---- input --------------------------------------------------------------

    pub fn knob(&mut self, n: i32, c: &mut Ctx) {
        self.accel = (self.accel + n.abs() as f32).min(14.0);
        match self.screen() {
            Screen::Screens if self.grab.is_some() => self.carry(n, c),
            s if s.is_list() => {
                let cnt = self.count(s, c.env, c.s) as f32;
                let l = self.stack.last_mut().unwrap();
                // Long lists speed up as you spin.
                let boost = pick(cnt > 20.0 && self.accel > 5.0, 3.0, 1.0);
                let to = (l.sel + n as f32 * boost).clamp(0.0, cnt - 1.0);
                if to == l.sel {
                    l.scroll.v += n as f32 * 2.0;
                    c.haptic(Haptic::Reject);
                } else {
                    c.haptic(Haptic::Tick);
                }
                l.sel = to;
                l.scroll.to = to;
            }
            Screen::Dial(d) => {
                let (lo, hi, st, _) = Self::dial_spec(d);
                let boost = pick(self.accel > 7.0, 2.0, 1.0);
                let v = ((Self::dial_get(d, c.s) / st).round() * st + n as f32 * st * boost).clamp(lo, hi);
                if v != Self::dial_get(d, c.s) {
                    Self::dial_set(d, v, c.s);
                    c.haptic(Haptic::Tick);
                } else {
                    c.haptic(Haptic::Reject);
                }
            }
            Screen::Ip => {
                let boost = if self.accel > 8.0 { 10 } else if self.accel > 4.0 { 3 } else { 1 };
                let v = self.ip[self.ip_sel] as i32 + n * boost;
                self.ip[self.ip_sel] = v.rem_euclid(256) as u8;
                c.haptic(Haptic::Tick);
            }
            Screen::WifiKey => {
                self.kb.knob(n);
                c.haptic(Haptic::Tick);
            }
            _ => {}
        }
    }

    pub fn touch_down(&mut self, x: f32, y: f32, _c: &mut Ctx) {
        match self.screen() {
            Screen::WifiKey => self.kb.down(x, y),
            s if s.is_list() => self.press = Some(y),
            _ => {}
        }
    }
    pub fn touch_move(&mut self, x: f32, y: f32, _dx: f32, dy: f32, drag: Drag, c: &mut Ctx) {
        let s = self.screen();
        if s == Screen::WifiKey {
            self.kb.moved(x, y);
            return;
        }
        if drag != Drag::None {
            self.press = None;
        }
        if self.grab.is_some() && drag == Drag::Vertical {
            self.drag_y += dy;
            while self.drag_y.abs() > PITCH {
                let d = self.drag_y.signum();
                self.drag_y -= d * PITCH;
                self.carry(d as i32, c);
            }
            return;
        }
        if s.is_list() && drag == Drag::Vertical {
            let cnt = self.count(s, c.env, c.s) as f32;
            let l = self.stack.last_mut().unwrap();
            let k = pick(l.scroll.x < 0.0 || l.scroll.x > cnt - 1.0, 0.35, 1.0);
            l.scroll.x -= dy / PITCH * k;
            l.scroll.to = l.scroll.x;
            l.scroll.v = 0.0;
            let sel = l.scroll.x.round().clamp(0.0, cnt - 1.0);
            if sel != l.sel {
                l.sel = sel;
                c.haptic(Haptic::Tick);
            }
        }
    }
    pub fn touch_up(&mut self, x: f32, y: f32, dx: f32, vy: f32, drag: Drag, c: &mut Ctx) {
        self.press = None;
        let s = self.screen();
        if s == Screen::WifiKey {
            match self.kb.up(x, y) {
                crate::keyboard::Event::Submit => self.submit_text(c),
                crate::keyboard::Event::Cancel => {
                    self.renaming = false;
                    self.pop(c)
                }
                crate::keyboard::Event::Key => c.haptic(Haptic::Click),
                crate::keyboard::Event::None => {}
            }
            return;
        }
        if drag == Drag::Horizontal {
            if dx > 50.0 {
                self.pop(c);
            }
            return;
        }
        if self.grab.is_some() && drag == Drag::Vertical {
            self.drag_y = 0.0;
            return;
        }
        if s.is_list() && drag == Drag::Vertical {
            let cnt = self.count(s, c.env, c.s) as f32;
            let l = self.stack.last_mut().unwrap();
            let to = (l.scroll.x - vy / PITCH * 0.22).round().clamp(0.0, cnt - 1.0);
            l.scroll.to = to;
            l.scroll.v = -vy / PITCH;
            l.sel = to;
            return;
        }
        // Back button, bottom centre.
        if y > 298.0 && (120.0..240.0).contains(&x) {
            if let Screen::Dial(_) = s {
                c.save();
            }
            if s == Screen::Joining {
                self.pop_to(Screen::Wifi, c);
            } else if s == Screen::Ip {
                let ip = std::net::Ipv4Addr::from(self.ip);
                // Named by its announcement if it is heard; otherwise once it is.
                let announced = c.env.machine.found.iter().find(|b| b.ip == ip.to_string()).map_or(String::new(), |b| b.name.clone());
                let name = if announced.is_empty() { "Makera".into() } else { announced.clone() };
                self.set_machine(Some(Target { name, ip: ip.to_string(), port: DEFAULT_PORT, announced, mac: None }), c);
                c.haptic(Haptic::Confirm);
                self.pop(c);
            } else {
                self.pop(c);
            }
            return;
        }
        match s {
            s if s.is_list() => {
                let cnt = self.count(s, c.env, c.s);
                let l = self.stack.last_mut().unwrap();
                if self.grab.is_some() {
                    self.tap_screen(0, x, c);
                    return;
                }
                let i = (l.scroll.x + (y - 178.0) / PITCH).round();
                if i < 0.0 || i >= cnt as f32 || y < 60.0 {
                    return;
                }
                l.sel = i;
                l.scroll.to = i;
                if s == Screen::Screens {
                    self.tap_screen(i as usize, x, c);
                } else {
                    self.activate(i as usize, c);
                }
            }
            Screen::Ip => {
                if (130.0..240.0).contains(&y) {
                    self.ip_sel = (((x - 34.0) / 73.0) as i32).clamp(0, 3) as usize;
                    c.haptic(Haptic::Click);
                } else if y < 75.0 {
                    self.pop(c);
                }
            }
            Screen::Confirm(k) if (200.0..280.0).contains(&y) => {
                if x < 180.0 {
                    self.pop(c);
                    return;
                }
                c.haptic(Haptic::Confirm);
                match k {
                    Confirm::Restart => c.act(Action::Restart),
                    Confirm::Factory => c.act(Action::FactoryReset),
                    Confirm::ForgetNet => {
                        let n = self.ssid.clone();
                        c.s.nets.retain(|w| w.ssid != n);
                        c.act(Action::WifiForget(n));
                        c.save();
                        self.pop(c);
                    }
                    Confirm::ForgetMachine => {
                        self.set_machine(None, c);
                        self.pop(c);
                    }
                }
            }
            Screen::Joining => {
                if let Join::Failed(_) = c.env.wifi.join {
                    if (225.0..290.0).contains(&y) {
                        self.pop(c);
                        if self.screen() != Screen::WifiKey && self.secure {
                            self.ask_pass(c);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    pub fn update(&mut self, dt: f32, c: &mut Ctx) {
        self.trans = (self.trans + dt / 0.42).min(1.0);
        if self.trans >= 1.0 {
            self.ghost = None;
        }
        self.spin += dt;
        self.accel *= exp(-dt * 5.0);
        self.edit_flash *= exp(-dt * 5.0);
        let sc = self.screen();
        let cnt = self.count(sc, c.env, c.s) as f32;
        if let Some(l) = self.stack.last_mut() {
            if cnt > 0.0 && l.scroll.to > cnt - 1.0 {
                l.scroll.to = cnt - 1.0;
                l.sel = cnt - 1.0;
            }
            l.scroll.step(dt);
        }
        for (i, t) in self.toggles.iter_mut().enumerate() {
            t.to = pick(toggle_on(i, c.s), 1.0, 0.0);
            t.step(dt);
        }
        self.grab_vis.to = pick(self.grab.is_some(), 1.0, 0.0);
        self.grab_vis.step(dt);
        if let Screen::Dial(d) = sc {
            self.dial_vis.to = self.dial_frac(d, c.s);
        }
        self.dial_vis.step(dt);
        for i in 0..4 {
            self.ip_glow[i].to = pick(i == self.ip_sel, 1.0, 0.0);
            self.ip_glow[i].step(dt);
        }
        self.kb.update(dt);
        if sc == Screen::Joining && c.env.wifi.join == Join::Ok {
            if self.joined_for == 0.0 {
                c.haptic(Haptic::Confirm);
            }
            self.joined_for += dt;
            if self.joined_for > 1.5 {
                self.pop_to(Screen::Wifi, c);
                if c.s.machine.is_none() && self.screen() == Screen::Wifi {
                    // Guided setup: the machine is the natural next step.
                    self.pop(c);
                    if let Some(l) = self.stack.last_mut() {
                        l.sel = 1.0;
                        l.scroll.to = 1.0;
                    }
                }
            }
        }
    }

    // ---- drawing ------------------------------------------------------------

    pub fn draw(&self, p: &mut Painter, env: &Env, s: &Settings, time: f32) {
        // The spring arrives from the side; the previous level recedes.
        let t = out5(self.trans);
        let dir = if self.forward { 1.0 } else { -1.0 };
        if let Some((g, scroll)) = self.ghost {
            let k = 1.0 - t;
            p.push(-dir * 70.0 * t, 0.0, 1.0 - 0.12 * t * dir.max(0.0) + 0.08 * t * (-dir).max(0.0), k * k * k);
            self.draw_screen(p, g, scroll, env, s, time);
            p.pop();
        }
        p.push(dir * 80.0 * (1.0 - t), 0.0, 1.0 - 0.10 * (1.0 - t) * (-dir).max(0.0), smooth(t));
        let scroll = self.stack.last().map_or(0.0, |l| l.scroll.x);
        self.draw_screen(p, self.screen(), scroll, env, s, time);
        p.pop();
    }

    fn draw_screen(&self, p: &mut Painter, sc: Screen, scroll: f32, env: &Env, s: &Settings, time: f32) {
        match sc {
            sc if sc.is_list() => self.draw_list(p, sc, scroll, env, s),
            Screen::WifiKey => self.kb.draw(p),
            Screen::Joining => self.draw_joining(p, env, time),
            Screen::Ip => self.draw_ip(p),
            Screen::Dial(d) => self.draw_dial(p, d, s),
            Screen::Confirm(k) => self.draw_confirm(p, k, env),
            _ => {}
        }
    }

    fn title(&self, p: &mut Painter, t: &str) {
        p.text_tr(Face::Caption, 180.0, 46.0, Align::Center, 2.6, MUTE, 0.95, t);
    }
    fn back(&self, p: &mut Painter, k: Icon, label: &str) {
        if label.is_empty() {
            p.circle(180.0, 324.0, 21.0, PANEL.mix(INK, 0.10), 0.85);
            p.ring(180.0, 324.0, 20.5, 1.2, INK, 0.18);
            icon(p, k, 180.0, 324.0, 9.0, INK, 0.9);
        } else {
            p.rrect(128.0, 304.0, 104.0, 40.0, 20.0, SETTINGS.accent.mix(INK, 0.15), 0.95);
            p.text(Face::Body, 180.0, 330.0, Align::Center, Rgb::hex(0x0c0818), 1.0, label);
        }
    }

    fn draw_list(&self, p: &mut Painter, sc: Screen, scroll: f32, env: &Env, s: &Settings) {
        let n = self.count(sc, env, s);
        // Focus lens
        let press = self.press.is_some_and(|y| (y - 178.0).abs() < 30.0);
        let g = pick(press, 0.16, 0.09) + 0.12 * self.edit_flash;
        p.rrect(26.0, 148.0, 308.0, 60.0, 30.0, INK, g);
        p.rrect_line(26.0, 148.0, 308.0, 60.0, 30.0, 1.2, INK, 0.16 + 0.3 * self.edit_flash);
        let first = (scroll - 2.6).floor().max(0.0) as usize;
        let gv = if sc == Screen::Screens { self.grab_vis.x } else { 0.0 };
        let held = self.grab.filter(|_| sc == Screen::Screens).and_then(|g| s.order.iter().position(|p| *p == g));
        if gv > 0.01 {
            p.glow(180.0, 178.0, 150.0, SETTINGS.accent, 0.16 * gv);
            p.rrect(26.0 - 4.0 * gv, 148.0 - 3.0 * gv, 308.0 + 8.0 * gv, 60.0 + 6.0 * gv, 33.0, SETTINGS.accent.mix(PANEL, 0.45), 0.55 * gv.clamp(0.0, 1.0));
            p.rrect_line(26.0 - 4.0 * gv, 148.0 - 3.0 * gv, 308.0 + 8.0 * gv, 60.0 + 6.0 * gv, 33.0, 1.6, SETTINGS.accent, 0.9 * gv.clamp(0.0, 1.0));
            // Which ways it can go
            for q in [-1.0, 1.0] {
                let y = 178.0 + q * (41.0 + 2.5 * sin1(self.spin * 0.8));
                p.line(226.0, y - q * 2.5, 232.0, y + q * 2.5, 2.0, INK, 0.55 * gv.clamp(0.0, 1.0));
                p.line(232.0, y + q * 2.5, 238.0, y - q * 2.5, 2.0, INK, 0.55 * gv.clamp(0.0, 1.0));
            }
        }
        for i in first..n.min((scroll + 3.6).max(0.0) as usize) {
            let mut d = i as f32 - scroll;
            let mut thin = 1.0;
            match held {
                Some(h) if h == i => d = 0.0,
                Some(h) => {
                    // The others close ranks and leave a gap for the one in hand.
                    let r = i as f32 - pick(i > h, 1.0, 0.0);
                    let u = r - scroll;
                    d = u + (u + 1.0).clamp(0.0, 1.0);
                    thin = smooth(d.abs() * 1.4);
                }
                None => {}
            }
            let ad = d.abs();
            if ad > 2.4 {
                continue;
            }
            let r = self.row(sc, i, env, s);
            let y = 178.0 + d * PITCH * (1.0 - 0.035 * ad);
            // Edge fades keep rows clear of the title and back button.
            let edge = ramp(y, 58.0, 92.0) * (1.0 - ramp(y, 268.0, 304.0));
            let a = (1.0 - 0.34 * ad).clamp(0.0, 1.0) * edge * thin;
            if a < 0.02 {
                continue;
            }
            let foc = clamp01(1.0 - ad);
            let x = 64.0 + d * d * 9.0;
            let has_icon = !matches!(r.icon, Icon::None);
            let mut tx = x + 34.0;
            if has_icon {
                let rr = 18.0 - 3.0 * (1.0 - foc);
                p.circle(x, y, rr, PANEL.mix(r.color, 0.22 + 0.65 * foc), a);
                icon(p, r.icon, x, y, rr * 0.48, r.color.mix(Rgb::hex(0x0b0d16), foc), a);
            } else if let Tail::Bars(rssi, _) = r.tail {
                wifi_bars(p, x, y, 10.0, rssi, INK.mix(SETTINGS.accent, 0.5 * foc), a);
            } else {
                tx = x - 6.0;
            }
            let right = 306.0 - d * d * 9.0;
            let mut room = right - tx - 8.0;
            match r.tail {
                Tail::Chevron => {
                    p.line(right - 7.0, y - 6.0, right - 1.0, y, 2.0, INK, 0.45 * a);
                    p.line(right - 1.0, y, right - 7.0, y + 6.0, 2.0, INK, 0.45 * a);
                    room -= 14.0;
                }
                Tail::Check(true) => {
                    icon(p, Icon::Check, right - 8.0, y, 9.0, OK, a);
                    room -= 22.0;
                }
                Tail::Bars(_, true) => {
                    icon(p, Icon::Lock, right - 8.0, y, 6.5, INK, 0.5 * a);
                    room -= 18.0;
                }
                Tail::Toggle => {
                    let k = toggle_at(sc, i, s).map_or(0.0, |t| self.toggles[t].x);
                    p.rrect(right - 44.0, y - 13.0, 46.0, 26.0, 13.0, FAINT.mul(0.6).mix(OK, k.clamp(0.0, 1.0)), a * (0.75 + 0.2 * k.clamp(0.0, 1.0)));
                    p.circle(right - 31.0 + 20.0 * k, y, 10.0, INK, a);
                    room -= 52.0;
                }
                Tail::Spin => {
                    let t = self.spin;
                    p.arc(right - 10.0, y, 8.0, 2.2, t * 0.9, 0.25 + 0.2 * sin1(t * 0.6), SETTINGS.b, INK, a);
                    room -= 26.0;
                }
                _ => {}
            }
            let face = if ad < 0.5 { Face::Title } else { Face::Body };
            if r.sub.is_empty() {
                p.text_fit(face, tx, y + 7.0, Align::Left, room, INK, a, &r.title);
            } else {
                p.text_fit(face, tx, y + 0.0 - 1.0 * foc, Align::Left, room, INK, a, &r.title);
                p.text_fit(Face::Caption, tx, y + 18.0, Align::Left, room, MUTE, a, &r.sub);
            }
        }
        // Position on the bezel
        if n > 4 {
            let span = 0.16;
            let len = (4.0 / n as f32).clamp(0.12, 1.0) * span;
            let f = clamp01(scroll / (n as f32 - 1.0).max(1.0));
            p.arc(180.0, 180.0, 172.0, 3.0, 0.25 - span / 2.0, span, INK, INK, 0.10);
            p.arc(180.0, 180.0, 172.0, 3.0, 0.25 - span / 2.0 + (span - len) * f, len, SETTINGS.accent, SETTINGS.accent, 0.85);
        }
        self.title(p, sc.title());
        if sc == Screen::Screens && gv < 0.5 {
            p.text(Face::Caption, 180.0, 68.0, Align::Center, MUTE, 0.55 * (1.0 - 2.0 * gv).clamp(0.0, 1.0) * (1.0 - clamp01(scroll * 2.0)), "Left to right");
        }
        self.back(p, if sc == Screen::Root { Icon::Close } else { Icon::Back }, "");
    }

    fn draw_dial(&self, p: &mut Painter, d: Dial, s: &Settings) {
        p.text_tr(Face::Caption, 180.0, 128.0, Align::Center, 2.0, MUTE, 0.95, Screen::Dial(d).title());
        let (_, _, _, unit) = Self::dial_spec(d);
        let f = self.dial_vis.x.clamp(0.0, 1.0);
        let (a0, span) = (-0.36, 0.72);
        p.arc(180.0, 180.0, 128.0, 14.0, a0, span, INK, INK, 0.08);
        p.arc(180.0, 180.0, 128.0, 14.0, a0, (span * f).max(0.001), SETTINGS.b, SETTINGS.accent.mix(INK, 0.3), 1.0);
        let a = a0 + span * f;
        let (sn, cs) = (sin1(a), sin1(a + 0.25));
        let (kx, ky) = (180.0 + sn * 128.0, 180.0 - cs * 128.0);
        p.glow(kx, ky, 40.0, SETTINGS.accent, 0.7);
        p.circle(kx, ky, 11.0, INK, 1.0);
        for i in 0..=40 {
            let q = i as f32 / 40.0;
            let an = a0 + span * q;
            let (sn, cs) = (sin1(an), sin1(an + 0.25));
            let on = clamp01((f - q) * 14.0 + 0.5);
            p.tick_mark(180.0 + sn * 107.0, 180.0 - cs * 107.0, 180.0 + sn * 112.0, 180.0 - cs * 112.0, 1.5, INK, 0.12 + 0.4 * on);
        }
        let v = Self::dial_get(d, s);
        p.big(Face::Thin, 180.0, 200.0, 66.0, Align::Center, 0.0, INK, 1.0, &format!("{v:.0}"));
        p.text(Face::Body, 180.0, 228.0, Align::Center, MUTE, 1.0, unit);
        self.back(p, Icon::Check, "");
    }

    fn draw_ip(&self, p: &mut Painter) {
        self.title(p, "IP ADDRESS");
        p.text(Face::Body, 180.0, 100.0, Align::Center, MUTE, 0.9, "Tap a number, turn the knob");
        for i in 0..4 {
            let x = 34.0 + 73.0 * i as f32 + 36.5;
            let k = clamp01(self.ip_glow[i].x);
            p.rrect(x - 33.0, 148.0 - 4.0 * k, 66.0, 64.0 + 8.0 * k, 20.0, PANEL.mix(SETTINGS.accent, 0.10 + 0.28 * k), 0.85);
            p.rrect_line(x - 33.0, 148.0 - 4.0 * k, 66.0, 64.0 + 8.0 * k, 20.0, 1.3, SETTINGS.accent, 0.15 + 0.75 * k);
            p.big(Face::Display, x, 190.0 + k, 25.0 + 2.0 * k, Align::Center, 0.0, INK, 0.6 + 0.4 * k, &self.ip[i].to_string());
        }
        p.text(Face::Caption, 180.0, 250.0, Align::Center, FAINT.mix(INK, 0.3), 0.9, "Swipe right to cancel");
        self.back(p, Icon::Check, "Use this");
    }

    fn draw_confirm(&self, p: &mut Painter, k: Confirm, env: &Env) {
        let (ic, title, sub, yes, col) = match k {
            Confirm::Restart => (Icon::Power, "Restart?".to_string(), "Settings are kept".to_string(), "Restart", WARN),
            Confirm::Factory => (Icon::Alert, "Erase all?".into(), "Wi-Fi, machine, everything".into(), "Erase", BAD),
            Confirm::ForgetNet => (Icon::Wifi, "Forget network?".into(), self.ssid.clone(), "Forget", BAD),
            Confirm::ForgetMachine => (Icon::Mill, "Forget machine?".into(), env.machine.target.as_ref().map_or(String::new(), |t| t.name.clone()), "Forget", BAD),
        };
        p.glow(180.0, 96.0, 60.0, col, 0.4);
        icon(p, ic, 180.0, 96.0, 20.0, col, 1.0);
        p.big(Face::Display, 180.0, 164.0, 31.0, Align::Center, 0.0, INK, 1.0, &title);
        p.text_fit(Face::Body, 180.0, 192.0, Align::Center, 260.0, MUTE, 1.0, &sub);
        for (x, c, t, ink) in [(48.0, PANEL.mix(INK, 0.16), "Cancel", INK), (186.0, col, yes, Rgb::hex(0x0c0a10))] {
            p.rrect(x, 222.0, 126.0, 50.0, 25.0, c, 0.95);
            p.text(Face::Body, x + 63.0, 253.0, Align::Center, ink, 1.0, t);
        }
    }

    fn draw_joining(&self, p: &mut Painter, env: &Env, time: f32) {
        let (title, sub, col) = match &env.wifi.join {
            Join::Ok => ("Connected", env.wifi.ip.clone(), OK),
            Join::Failed(e) => ("Couldn't join", e.clone(), BAD),
            _ => ("Joining", self.ssid.clone(), SETTINGS.accent),
        };
        p.glow(180.0, 128.0, 96.0, col, 0.35);
        match &env.wifi.join {
            Join::Ok => {
                let t = out5(clamp01(self.joined_for / 0.5));
                p.ring(180.0, 128.0, 40.0, 3.0, OK, 1.0);
                icon(p, Icon::Check, 180.0, 128.0, 20.0 * back(t), OK, t);
            }
            Join::Failed(_) => {
                p.ring(180.0, 128.0, 40.0, 3.0, BAD, 0.8);
                icon(p, Icon::Close, 180.0, 128.0, 18.0, BAD, 1.0);
            }
            _ => {
                for (r, sp, l) in [(40.0, 0.7, 0.3), (50.0, -0.45, 0.22), (60.0, 0.3, 0.16)] {
                    p.arc(180.0, 128.0, r, 3.0, time * sp, l + 0.1 * sin1(time * 0.5 + r), SETTINGS.b, INK, 0.9);
                }
                icon(p, Icon::Wifi, 180.0, 126.0, 13.0, INK, 0.7 + 0.3 * sin1(time));
            }
        }
        p.big(Face::Display, 180.0, 226.0, 31.0, Align::Center, 0.0, INK, 1.0, title);
        p.text_fit(Face::Body, 180.0, 254.0, Align::Center, 270.0, MUTE, 1.0, &sub);
        if matches!(env.wifi.join, Join::Failed(_)) && self.secure {
            p.text(Face::Body, 180.0, 283.0, Align::Center, SETTINGS.accent, 1.0, "Tap to try again");
        }
        if env.wifi.join != Join::Ok {
            self.back(p, Icon::Back, "");
        }
    }
}
