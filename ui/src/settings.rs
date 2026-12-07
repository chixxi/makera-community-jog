use crate::machine::Target;
use serde::{Deserialize, Serialize};

/// Screens, by a number that is stored and must never change its meaning.
pub const STATUS: usize = 0;
pub const JOG: usize = 1;
pub const TOOLS: usize = 2;
pub const CAMERA: usize = 3;
pub const FANS: usize = 4;
pub const ACTIONS: usize = 5;
pub const SCALING: usize = 6;
pub const JOBS: usize = 7;
pub const PROBE: usize = 8;
pub const VACUUM: usize = 9;
pub const PAGES: usize = 10;
/// The camera always comes last.
const ORDER: [u8; PAGES] = [STATUS as u8, JOBS as u8, JOG as u8, TOOLS as u8, SCALING as u8, VACUUM as u8, FANS as u8, ACTIONS as u8, PROBE as u8, CAMERA as u8];
pub const PAGE_NAMES: [&str; PAGES] = ["Status", "Jog", "Tools", "Camera", "Fans", "Actions", "Scaling", "Job", "Probing", "Vacuum & light"];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Net {
    pub ssid: String,
    pub pass: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub nets: Vec<Net>,
    pub machine: Option<Target>,
    pub city: String,
    pub h24: bool,
    pub brightness: u8,
    /// Seconds until the display dims, 0 = never
    pub dim_after: u16,
    /// Seconds until the display turns off completely, 0 = never
    pub off_after: u16,
    pub theme: u8,
    /// Quarter turns of the picture, clockwise
    pub rotation: u8,
    /// Battery on the home screen: 0 auto, 1 shown, 2 hidden
    pub battery: u8,
    pub feed_xy: u16,
    pub feed_z: u16,
    pub feed_a: u16,
    pub knob_invert: bool,
    /// Turn direction per axis, X Y Z A
    pub axis_invert: [bool; 4],
    pub jog_step: u8,
    /// Every screen once, camera last
    pub order: Vec<u8>,
    pub hidden: Vec<u8>,
    pub haptics: bool,
    /// Probing parameters in thousandths, by kind and G-code letter ("4X").
    /// Whole numbers: reading floats trips an Xtensa compiler bug.
    pub probe: std::collections::BTreeMap<String, i32>,
    /// Seconds until the selected jog axis is released, 0 = never
    pub disarm: u16,
    pub work_coords: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            nets: vec![],
            machine: None,
            city: "UTC".into(),
            h24: true,
            brightness: 90,
            dim_after: 300,
            off_after: 1800,
            theme: 0,
            rotation: 0,
            battery: 0,
            feed_xy: 3000,
            feed_z: 1500,
            feed_a: 800,
            knob_invert: false,
            axis_invert: [false; 4],
            jog_step: 1,
            order: ORDER.to_vec(),
            hidden: vec![],
            haptics: true,
            probe: Default::default(),
            disarm: 60,
            work_coords: true,
        }
    }
}

impl Settings {
    pub fn from_json(s: &str) -> Settings {
        let mut v: Settings = serde_json::from_str(s).unwrap_or_default();
        v.sanitize();
        v
    }
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
    pub fn sanitize(&mut self) {
        self.brightness = self.brightness.clamp(10, 100);
        self.theme = self.theme.min(crate::theme::THEMES.len() as u8 - 1);
        self.feed_xy = self.feed_xy.clamp(100, 6000);
        self.feed_z = self.feed_z.clamp(50, 3000);
        self.feed_a = self.feed_a.clamp(50, 1200);
        self.nets.truncate(8);
        self.rotation &= 3;
        self.battery = self.battery.min(2);
        self.jog_step = self.jog_step.min(3);
        let mut o: Vec<u8> = vec![];
        for p in &self.order {
            if ORDER.contains(p) && *p != CAMERA as u8 && !o.contains(p) {
                o.push(*p);
            }
        }
        // Screens new to this version go where they belong: after the one
        // they follow by default.
        for (i, p) in ORDER.iter().enumerate() {
            if *p != CAMERA as u8 && !o.contains(p) {
                let at = ORDER[..i].iter().rev().find_map(|q| o.iter().position(|x| x == q)).map_or(0, |k| k + 1);
                o.insert(at, *p);
            }
        }
        o.push(CAMERA as u8);
        self.order = o;
        self.hidden.retain(|p| ORDER.contains(p) && *p != STATUS as u8);
        self.hidden.sort();
        self.hidden.dedup();
    }
    pub fn shown(&self, page: usize) -> bool {
        // Status is where a dismissed alert can be found again.
        page == STATUS || !self.hidden.contains(&(page as u8))
    }
    pub fn toggle(&mut self, page: usize) -> bool {
        if page == STATUS {
            return false;
        }
        if self.shown(page) {
            self.hidden.push(page as u8);
        } else {
            self.hidden.retain(|p| *p != page as u8);
        }
        true
    }
    /// Move the screen at `i` one place along. False when it cannot go there.
    pub fn shift(&mut self, i: usize, dir: i32) -> bool {
        let to = i as i32 + dir;
        let end = PAGES as i32 - 1;
        if i as i32 >= end || !(0..end).contains(&to) || self.order.len() != PAGES {
            return false;
        }
        self.order.swap(i, to as usize);
        true
    }
    /// The screens to swipe through, left to right.
    pub fn slots(&self) -> Slots {
        let mut s = Slots { id: [STATUS; PAGES], n: 0 };
        for p in &self.order {
            if self.shown(*p as usize) && s.n < PAGES {
                s.id[s.n] = *p as usize;
                s.n += 1;
            }
        }
        s.n = s.n.max(1);
        s
    }
    pub fn probe_value(&self, key: &str) -> Option<f32> {
        self.probe.get(key).map(|v| *v as f32 / 1000.0)
    }
    pub fn set_probe_value(&mut self, key: String, v: Option<f32>) {
        match v {
            Some(v) => self.probe.insert(key, (v * 1000.0).round() as i32),
            None => self.probe.remove(&key),
        };
    }
    pub fn feed(&self, axis: usize) -> f32 {
        match axis {
            2 => self.feed_z as f32,
            3 => self.feed_a as f32,
            _ => self.feed_xy as f32,
        }
    }
    pub fn posix_tz(&self) -> &'static str {
        crate::tz::ZONES[crate::tz::index(&self.city)].1
    }
    pub fn remember(&mut self, ssid: &str, pass: &str) {
        self.nets.retain(|n| n.ssid != ssid);
        self.nets.insert(0, Net { ssid: ssid.into(), pass: pass.into() });
        self.nets.truncate(8);
    }
    pub fn pass_for(&self, ssid: &str) -> Option<&str> {
        self.nets.iter().find(|n| n.ssid == ssid).map(|n| n.pass.as_str())
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Slots {
    id: [usize; PAGES],
    n: usize,
}
impl Slots {
    pub fn all(&self) -> &[usize] {
        &self.id[..self.n]
    }
    pub fn last(&self) -> f32 {
        (self.n - 1) as f32
    }
    pub fn at(&self, i: usize) -> usize {
        self.id[i.min(self.n - 1)]
    }
    /// Where a screen is; far off to the right when it is hidden.
    pub fn of(&self, page: usize) -> f32 {
        self.all().iter().position(|p| *p == page).map_or(1000.0, |i| i as f32)
    }
}
