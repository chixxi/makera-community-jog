//! Makera (Carvera family) wire protocol and a self-contained client.
//!
//! Plain `std::net`, so exactly the same code runs on the knob and in the Mac
//! simulator. The client owns one thread; the UI only ever sees `View`.
//!
//! Safety rules enforced here, independent of the UI:
//!  * a jog is only sent when a status newer than `FRESH` says it is allowed
//!  * a jog that could not be sent within `JOG_TTL` is discarded, never late
//!  * jogs are refused while any job, hold, alarm, homing or tool change runs
//!  * "continue" is sent once, only if a status read after the request still
//!    shows the machine waiting for exactly that
//!  * files are read only while the machine is known not to be cutting

use crate::job::{self, Index, Indexer, Unpacker};
use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream, UdpSocket};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const DEFAULT_PORT: u16 = 2222;
const BEACON_PORT: u16 = 3333;
const FRESH: Duration = Duration::from_millis(1500);
const JOG_TTL: Duration = Duration::from_millis(350);

const PTYPE_SINGLE: u8 = 0xA1;
const PTYPE_MULTI: u8 = 0xA2;
const PTYPE_VERSION: u8 = 0x71;
const PTYPE_STATUS: u8 = 0x81;
const PTYPE_DIAG: u8 = 0x82;
const PTYPE_LOAD: u8 = 0x83;
const PTYPE_LOAD_END: u8 = 0x84;
const PTYPE_LOAD_ERR: u8 = 0x85;
const PTYPE_INFO: u8 = 0x90;
const FILE_START: u8 = 0xB0;
const FILE_MD5: u8 = 0xB1;
const FILE_VIEW: u8 = 0xB2;
const FILE_DATA: u8 = 0xB3;
const FILE_END: u8 = 0xB4;
const FILE_CAN: u8 = 0xB5;
const CONT_TTL: Duration = Duration::from_secs(6);
const GCODES: &str = "/sd/gcodes";
const MAX_FILE: u32 = 40 << 20;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum State {
    #[default]
    Unknown,
    Idle,
    Run,
    Home,
    Hold,
    Pause,
    Wait,
    Tool,
    Alarm,
    Sleep,
    Other,
}
impl State {
    pub fn parse(s: &str) -> State {
        match s.trim() {
            "" => State::Unknown,
            "Idle" => State::Idle,
            "Run" | "Jog" => State::Run,
            "Home" => State::Home,
            "Hold" => State::Hold,
            "Pause" => State::Pause,
            "Wait" => State::Wait,
            "Tool" => State::Tool,
            "Alarm" | "Halt" => State::Alarm,
            "Sleep" => State::Sleep,
            _ => State::Other,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            State::Unknown => "Unknown",
            State::Idle => "Idle",
            State::Run => "Running",
            State::Home => "Homing",
            State::Hold => "On hold",
            State::Pause => "Paused",
            State::Wait => "Waiting",
            State::Tool => "Tool change",
            State::Alarm => "Alarm",
            State::Sleep => "Asleep",
            State::Other => "Busy",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Job {
    pub lines: i32,
    pub percent: i32,
    pub secs: i32,
    /// None when the firmware does not report it
    pub playing: Option<bool>,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Status {
    pub state: State,
    pub raw_state: String,
    pub mpos: [f32; 4],
    pub wpos: [f32; 4],
    pub has_pos: bool,
    pub feed: f32,
    pub feed_ovr: f32,
    pub spindle: f32,
    /// Percent of the programmed spindle speed
    pub spindle_ovr: f32,
    pub tool: i32,
    /// Tool the machine asks for (manual tool change machines)
    pub target: i32,
    pub job: Option<Job>,
    pub halt: i32,
    pub wcs: i32,
    pub inch: bool,
    pub laser: bool,
    /// Factory model number: 1 Carvera, 2 Carvera Air, higher the Z1 family
    pub model: i32,
    /// Spindle and power unit, °C
    pub temps: [Option<f32>; 2],
    /// Automatic vacuum with the spindle (`M331`), the S field's fourth value
    pub vac_mode: bool,
    /// Automatic external output with the spindle (`M331.3`, Community 2.2+)
    pub ext_mode: Option<bool>,
}

impl Status {
    /// True while a program (not one of our own jogs) is in charge.
    pub fn program_running(&self, own_motion: bool) -> bool {
        if let Some(j) = self.job {
            match j.playing {
                Some(true) => return true,
                Some(false) => {}
                // Old firmware: a `P` block while running means a program.
                None if self.state == State::Run => return true,
                None => {}
            }
        }
        self.state == State::Run && !own_motion
    }
}

pub fn parse_status(text: &str) -> Option<Status> {
    let a = text.rfind('<')?;
    let e = a + text[a..].find('>')?;
    let mut it = text[a + 1..e].split('|');
    let raw = it.next()?.trim();
    let mut s = Status { raw_state: raw.into(), state: State::parse(raw), tool: -1, target: -1, halt: -1, ..Default::default() };
    for part in it {
        let Some((k, v)) = part.split_once(':') else { continue };
        let f: Vec<f32> = v.split(',').map(|x| x.trim().parse().unwrap_or(0.0)).collect();
        let n = f.len();
        let get = |i: usize| f.get(i).copied().unwrap_or(0.0);
        match k {
            "MPos" if n >= 3 => {
                s.mpos[..n.min(4)].copy_from_slice(&f[..n.min(4)]);
                s.has_pos = true;
            }
            "WPos" if n >= 3 => s.wpos[..n.min(4)].copy_from_slice(&f[..n.min(4)]),
            "F" => {
                s.feed = get(0);
                s.feed_ovr = get(2);
            }
            "S" => {
                s.spindle = get(0);
                s.spindle_ovr = get(2);
                let t = |i: usize| f.get(i).copied().filter(|v| *v > 0.0 && *v < 200.0);
                s.temps = match n {
                    5 => [t(4), None],
                    8 => [None, t(4)],
                    9.. => [t(4), t(5)],
                    _ => [None, None],
                };
                s.vac_mode = n > 3 && get(3) != 0.0;
                // As the Community Controller reads it
                s.ext_mode = match n {
                    10.. => Some(get(8) != 0.0),
                    8 | 9 => Some(get(n - 1) != 0.0),
                    _ => None,
                };
            }
            "L" => s.laser = get(0) != 0.0,
            "T" => {
                s.tool = get(0) as i32;
                if n >= 3 {
                    s.target = get(2) as i32;
                }
            }
            "P" => {
                s.job = Some(Job {
                    lines: get(0) as i32,
                    percent: (get(1) as i32).clamp(0, 100),
                    secs: get(2) as i32,
                    playing: (n >= 4).then(|| get(3) != 0.0),
                })
            }
            "G" => s.wcs = get(0) as i32,
            "H" => s.halt = get(0) as i32,
            "C" => {
                s.model = get(0) as i32;
                s.inch = get(2) as i32 == 1;
            }
            _ => {}
        }
    }
    // The Community firmware keeps reporting the last (or no) job with
    // `playing` off. That is a job only while it is paused.
    if let Some(j) = s.job {
        let sane = (1..i32::MAX).contains(&j.lines);
        if j.playing == Some(false) && !(s.state == State::Pause && sane) {
            s.job = None;
        }
    }
    Some(s)
}

/// The `diagnose` report: `{S:..|V:1,30|F:0,0|..}`. V is the power unit's fan
/// on machines without a tool changer, F the spindle's. Spindle first here.
pub fn parse_fans(text: &str) -> Option<[u8; 2]> {
    let a = text.rfind('{')?;
    let e = a + text[a..].find('}')?;
    let get = |k: &str| {
        let v = text[a + 1..e].split('|').find_map(|p| p.strip_prefix(k))?;
        let mut v = v.split(',').map(|x| x.trim().parse::<f32>().unwrap_or(0.0));
        let (on, p) = (v.next()?, v.next()?);
        Some(if on != 0.0 { p.clamp(0.0, 100.0) as u8 } else { 0 })
    };
    Some([get("F:")?, get("V:")?])
}

/// Light and external output (vacuum) from the `diagnose` report:
/// `|G:light,beep,extin,extout,extout power`.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Extras {
    pub light: bool,
    /// Power of the external output in percent, 0 when off; None if not reported
    pub vac: Option<u8>,
}
pub fn parse_extras(text: &str) -> Option<Extras> {
    let a = text.rfind('{')?;
    let e = a + text[a..].find('}')?;
    let g = text[a + 1..e].split('|').find_map(|p| p.strip_prefix("G:"))?;
    let v: Vec<f32> = g.split(',').map(|x| x.trim().parse().unwrap_or(0.0)).collect();
    let vac = (v.len() >= 5).then(|| if v[3] != 0.0 { v[4].clamp(0.0, 100.0) as u8 } else { 0 });
    Some(Extras { light: v.first().is_some_and(|l| *l != 0.0), vac })
}

/// What the vacuum (the external output) should do.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Vac {
    Off,
    /// On with the spindle, at the firmware's vacuum power
    Auto,
    Level(u8),
}
/// Community 2.2 brought `M331.3`; Makera's firmware runs the Z1's external
/// output from `M331`.
pub fn vac_auto_supported(fw: Fw, version: &str) -> bool {
    fw == Fw::Stock || !["0.", "1.", "2.0.", "2.1."].iter().any(|o| version.starts_with(o))
}
/// Whether automatic vacuum is on, as this firmware reports it.
pub fn vac_auto(fw: Fw, s: &Status) -> Option<bool> {
    match fw {
        Fw::Community => s.ext_mode,
        Fw::Stock => Some(s.vac_mode),
    }
}
pub fn vac_lines(v: Vac, fw: Fw) -> Vec<String> {
    let (on, off) = match fw {
        Fw::Community => ("M331.3", "M332.3"),
        Fw::Stock => ("M331", "M332"),
    };
    match v {
        Vac::Off => vec![off.into(), "M852".into()],
        Vac::Level(0) => vec![off.into(), "M852".into()],
        Vac::Level(p) => vec![off.into(), format!("M851 S{}", p.min(100))],
        // Off by hand first, so it follows the spindle from now on.
        Vac::Auto => vec!["M852".into(), on.into()],
    }
}
pub fn light_line(on: bool) -> &'static str {
    if on { "M821" } else { "M822" }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Beacon {
    pub name: String,
    pub ip: String,
    pub port: u16,
    pub busy: bool,
    pub state: String,
}
pub fn parse_beacon(line: &str) -> Option<Beacon> {
    let p: Vec<&str> = line.trim().split(',').map(str::trim).collect();
    if p.len() < 3 {
        return None;
    }
    p[1].parse::<Ipv4Addr>().ok()?;
    Some(Beacon {
        name: p[0].into(),
        ip: p[1].into(),
        port: p[2].parse().ok().filter(|v| *v != 0).unwrap_or(DEFAULT_PORT),
        busy: p.get(3).is_some_and(|v| *v != "0" && !v.is_empty()),
        state: p.get(4).unwrap_or(&"").to_string(),
    })
}

/// The chosen machine as its announcements show it now, if that differs:
/// - same address, new name: the machine was renamed, so the knob takes the name;
/// - same name, new address (only once the old one has gone `silent`): it moved.
///   With two machines of that name there is no telling which is ours, so it stays.
/// A name set by hand stays until the machine's own name changes.
pub fn reconcile(cur: &Target, found: &[Beacon], silent: bool) -> Option<Target> {
    if let Some(b) = found.iter().find(|b| b.ip == cur.ip) {
        if b.name == cur.announced && b.port == cur.port {
            return None;
        }
        let mut t = cur.clone();
        if b.name != cur.announced {
            t.name = b.name.clone();
            t.announced = b.name.clone();
        }
        t.port = b.port;
        return Some(t);
    }
    if !silent {
        return None;
    }
    let known = if cur.announced.is_empty() { &cur.name } else { &cur.announced };
    let mut same = found.iter().filter(|b| &b.name == known);
    let b = same.next()?;
    if same.next().is_some() {
        return None;
    }
    Some(Target { name: cur.name.clone(), ip: b.ip.clone(), port: b.port, announced: b.name.clone(), mac: None })
}

pub fn crc16(data: &[u8]) -> u16 {
    let mut c = 0u16;
    for &b in data {
        c ^= (b as u16) << 8;
        for _ in 0..8 {
            c = if c & 0x8000 != 0 { (c << 1) ^ 0x1021 } else { c << 1 };
        }
    }
    c
}
pub fn encode(ptype: u8, data: &[u8]) -> Vec<u8> {
    let len = (data.len() + 3) as u16;
    let mut v = vec![0x86, 0x68, (len >> 8) as u8, len as u8, ptype];
    v.extend_from_slice(data);
    let c = crc16(&v[2..]);
    v.extend_from_slice(&[(c >> 8) as u8, c as u8, 0x55, 0xAA]);
    v
}

/// Incremental frame decoder; resynchronises on garbage.
#[derive(Default)]
pub struct Decoder {
    buf: Vec<u8>,
}
impl Decoder {
    pub fn push(&mut self, d: &[u8]) {
        self.buf.extend_from_slice(d);
        if self.buf.len() > 32768 {
            let cut = self.buf.len() - 16384;
            self.buf.drain(..cut);
        }
    }
    pub fn next_frame(&mut self) -> Option<(u8, Vec<u8>)> {
        loop {
            let Some(p) = self.buf.windows(2).position(|w| w == [0x86, 0x68]) else {
                let keep = self.buf.len().min(1);
                let cut = self.buf.len() - keep;
                self.buf.drain(..cut);
                return None;
            };
            self.buf.drain(..p);
            if self.buf.len() < 4 {
                return None;
            }
            let len = ((self.buf[2] as usize) << 8) | self.buf[3] as usize;
            if !(3..=8200).contains(&len) {
                self.buf.drain(..2);
                continue;
            }
            let total = 4 + len + 2;
            if self.buf.len() < total {
                return None;
            }
            let body = &self.buf[2..4 + len - 2];
            let want = ((self.buf[4 + len - 2] as u16) << 8) | self.buf[4 + len - 1] as u16;
            if self.buf[total - 2..total] != [0x55, 0xAA] || crc16(body) != want {
                self.buf.drain(..2);
                continue;
            }
            let out = (body[2], body[3..].to_vec());
            self.buf.drain(..total);
            return Some(out);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Link {
    /// No machine has been chosen yet
    #[default]
    Unset,
    NoNetwork,
    Searching,
    /// Talking to it over TCP
    Online,
    /// Alive, but another controller owns the console
    Busy,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lock {
    Offline,
    Busy,
    Program,
    Homing,
    Hold,
    Alarm,
    Tool,
    NotReady,
    Stale,
    Inch,
    Running,
    Firmware,
}
impl Lock {
    pub fn text(self) -> &'static str {
        match self {
            Lock::Offline => "Machine offline",
            Lock::Busy => "Console in use elsewhere",
            Lock::Program => "Job in progress",
            Lock::Homing => "Homing",
            Lock::Hold => "Job on hold",
            Lock::Alarm => "Machine in alarm",
            Lock::Tool => "Changing tool",
            Lock::NotReady => "Machine not ready",
            Lock::Stale => "Waiting for machine",
            Lock::Firmware => "Identifying machine",
            Lock::Running => "Machine is running",
            Lock::Inch => "Machine in inch mode",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct View {
    pub seq: u32,
    pub link: Link,
    pub status: Status,
    pub at: Option<Instant>,
    /// Our own jog is (or may still be) moving the machine
    pub own_motion: bool,
    /// A live console session is held open for jogging
    pub live: bool,
    pub found: Vec<Beacon>,
    pub jog_dropped: u32,
    pub target: Option<Target>,
    /// Axis limits in mm/min (deg/min for A), as reported by the machine
    pub rates: Option<[f32; 4]>,
    /// File being run, and what is known about it
    pub file: Option<String>,
    pub index: Option<Arc<Index>>,
    /// Progress of reading the job file
    pub reading: Option<f32>,
    pub cont: Cont,
    pub cont_seq: u32,
    pub fw: Option<Fw>,
    pub version: String,
    /// Spindle fan, power fan, in percent
    pub fans: Option<[u8; 2]>,
    pub fans_at: Option<Instant>,
    /// Light and vacuum, read with the fans
    pub extras: Option<Extras>,
    pub op: Cont,
    pub op_seq: u32,
}

/// The two firmware families disagree about the meaning of `$J`'s F.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fw {
    /// Makera: F is a fraction of the axis maximum
    Stock,
    /// Carvera Community: F is mm/min
    Community,
}
/// "2.3.0c-RC1" is Community, "1.1.4" is Makera. Anything else is unknown.
pub fn parse_version(t: &str) -> Option<(Fw, String)> {
    let t = t.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    let t = t.trim_start_matches(['v', 'V']);
    let v: String = t.chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')).collect();
    let num: String = v.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    let mut p = num.split('.');
    if !(0..3).all(|_| p.next().is_some_and(|n| !n.is_empty() && n.len() < 4)) {
        return None;
    }
    let fw = if v[num.len()..].starts_with(['c', 'C']) { Fw::Community } else { Fw::Stock };
    Some((fw, v))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Cont {
    #[default]
    None,
    Pending,
    Sent,
    /// Another controller has the console
    Console,
    /// The machine is no longer waiting for this
    Gone,
    NoAnswer,
    /// Unlocked, but the alarm came straight back
    StillLocked,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Resume {
    /// Tool changed; the number is the tool that was asked for
    Tool(i32),
    Paused,
    /// Clear the alarm; optionally raise Z to the top afterwards
    Unlock { lift: bool },
}

impl View {
    /// Is jogging allowed right now, and if not, why?
    pub fn lock(&self, now: Instant) -> Option<Lock> {
        match self.link {
            Link::Online => {}
            Link::Busy => return Some(Lock::Busy),
            _ => return Some(Lock::Offline),
        }
        if let Some(l) = status_lock(&self.status, self.own_motion) {
            return Some(l);
        }
        // Guessing the jog dialect wrong means crawling or racing.
        if self.fw.is_none() {
            return Some(Lock::Firmware);
        }
        // In live mode we poll fast; a short gap already means trouble.
        let limit = if self.live { FRESH } else { Duration::from_secs(6) };
        match self.at {
            Some(t) if now.saturating_duration_since(t) < limit => None,
            _ => Some(Lock::Stale),
        }
    }
    /// A program with progress to show, as opposed to just being busy.
    pub fn job_shown(&self) -> bool {
        self.job_active() && self.status.job.is_some()
    }
    pub fn job_active(&self) -> bool {
        matches!(self.link, Link::Online | Link::Busy)
            && (self.status.program_running(self.own_motion)
                || (self.status.job.is_some() && matches!(self.status.state, State::Hold | State::Pause | State::Wait | State::Tool)))
    }
}

/// Places the machine can go to by itself (`M496.x`).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Goto {
    Clearance,
    WorkOrigin,
    /// Lower left of the job's path, in work coordinates
    PathOrigin(f32, f32),
    Anchor1,
    Anchor2,
}
/// What can be done to a running job.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum JobAct {
    /// Stop at the next safe point, console free (`suspend`)
    Pause,
    Resume,
    /// Feed hold, at once (`!`)
    Hold,
    /// Out of feed hold (`~`)
    Release,
    Stop,
}

/// What the actions, probing and job screens can start.
#[derive(Clone, PartialEq, Debug)]
pub enum Op {
    Home,
    Change(i32),
    Calibrate,
    Goto(Goto),
    /// A probing cycle, `M460`…`M469`
    Probe(String),
    Job(JobAct),
}
impl Op {
    fn line(&self) -> String {
        match self {
            Op::Home => "$H".into(),
            Op::Change(t) => format!("M6T{t}"),
            Op::Calibrate => "M491".into(),
            Op::Goto(Goto::Clearance) => "M496.1".into(),
            Op::Goto(Goto::WorkOrigin) => "M496.2".into(),
            Op::Goto(Goto::Anchor1) => "M496.3".into(),
            Op::Goto(Goto::Anchor2) => "M496.4".into(),
            Op::Goto(Goto::PathOrigin(x, y)) => format!("M496.5 X{}Y{}", num3(*x), num3(*y)),
            Op::Probe(l) => l.clone(),
            Op::Job(JobAct::Pause) => "suspend".into(),
            Op::Job(JobAct::Resume) => "resume".into(),
            Op::Job(JobAct::Stop) => "abort".into(),
            Op::Job(_) => String::new(),
        }
    }
    /// Sent as a single control byte instead of a line.
    fn realtime(&self) -> Option<u8> {
        match self {
            Op::Job(JobAct::Hold) => Some(b'!'),
            Op::Job(JobAct::Release) => Some(b'~'),
            _ => None,
        }
    }
    /// Why not, if not. Everything but pausing and stopping moves the machine.
    pub fn refused(&self, s: &Status) -> Option<&'static str> {
        if let Op::Job(a) = self {
            let playing = s.job.is_some();
            return match a {
                _ if !playing => Some("No job running"),
                JobAct::Pause | JobAct::Hold if s.state == State::Run => None,
                JobAct::Resume if s.state == State::Pause => None,
                JobAct::Release if s.state == State::Hold => None,
                JobAct::Stop if matches!(s.state, State::Run | State::Pause | State::Hold) => None,
                JobAct::Stop if s.state == State::Tool => Some("Finish the tool change first"),
                JobAct::Resume | JobAct::Release => Some("Not paused"),
                _ => Some("Not running"),
            };
        }
        if s.job.is_some() {
            return Some(Lock::Program.text());
        }
        match (self, s.state) {
            // Homing is the cure for several alarms.
            (Op::Home, State::Alarm) if s.halt <= 20 => return None,
            (_, State::Idle) => {}
            (_, State::Alarm) => return Some(Lock::Alarm.text()),
            (_, State::Home) => return Some(Lock::Homing.text()),
            (_, State::Tool) => return Some(Lock::Tool.text()),
            (_, State::Hold | State::Pause | State::Wait) => return Some(Lock::Hold.text()),
            (_, State::Run) => return Some(Lock::Running.text()),
            _ => return Some(Lock::NotReady.text()),
        }
        match self {
            Op::Home | Op::Goto(_) => None,
            _ if s.laser => Some("Laser mode is on"),
            Op::Calibrate if s.tool < 0 => Some("No tool in the spindle"),
            Op::Change(t) if *t == s.tool => Some("Already in the spindle"),
            Op::Change(t) if !(0..=999).contains(t) && !is_3d_probe(*t) => Some("No such tool"),
            Op::Probe(l) if !probe_fits(l, s.tool) => Some("3D probe not in the spindle"),
            // Distances are millimetres.
            Op::Probe(_) if s.inch => Some(Lock::Inch.text()),
            Op::Probe(l) if !is_probe_line(l) => Some("Not a probing command"),
            _ => None,
        }
    }
}
/// One `M460`…`M469` line and nothing else.
pub fn is_probe_line(l: &str) -> bool {
    let ok = l.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b' '));
    ok && (is_z_probe_line(l) || l.starts_with("M46") && l.as_bytes().get(3).is_some_and(|c| c.is_ascii_digit()))
}
/// The firmware's own Z probe (`M495 … O`): works with the wired probe too.
/// Exactly `M495 X.. Y.. O.. F..`: nothing that levels or scans margins.
pub fn is_z_probe_line(l: &str) -> bool {
    let w: Vec<&str> = l.split(' ').collect();
    w.len() == 5 && w[0] == "M495" && w[1..].iter().zip(['X', 'Y', 'O', 'F']).all(|(t, c)| t.starts_with(c) && t.len() > 1)
}
/// The probe a probing line needs is in the spindle.
pub fn probe_fits(l: &str, tool: i32) -> bool {
    is_3d_probe(tool) || (tool == 0 && is_z_probe_line(l))
}
/// Up to three decimals, without the slow float formatter.
pub fn num3(v: f32) -> String {
    let m = (v.abs() * 1000.0 + 0.5) as i64;
    let mut t = format!("{}{}", if v < 0.0 && m > 0 { "-" } else { "" }, m / 1000);
    let f = m % 1000;
    if f > 0 {
        let d = format!("{f:03}");
        t.push('.');
        t.push_str(d.trim_end_matches('0'));
    }
    t
}
/// Fans may be set whenever the machine is listening to its console.
pub fn fans_locked(s: &Status) -> Option<&'static str> {
    match s.state {
        State::Idle | State::Run | State::Pause => None,
        State::Alarm => Some(Lock::Alarm.text()),
        State::Tool => Some(Lock::Tool.text()),
        State::Home => Some(Lock::Homing.text()),
        State::Hold | State::Wait => Some(Lock::Hold.text()),
        _ => Some(Lock::NotReady.text()),
    }
}
/// The 3D probe's number differs between the two firmwares.
pub fn probe_3d(fw: Fw) -> i32 {
    match fw {
        Fw::Community => 999_990,
        Fw::Stock => 9999,
    }
}
pub fn is_3d_probe(t: i32) -> bool {
    t == 9999 || (999_990..=999_999).contains(&t)
}
/// How a tool number is shown everywhere.
pub fn tool_label(t: i32) -> String {
    match t {
        0 => "Probe".into(),
        t if is_3d_probe(t) => "3D probe".into(),
        8888 => "Laser".into(),
        t => format!("T{t}"),
    }
}
/// Takes effect at once on Community 2.1+, as its Controller does it.
pub fn scale_line(fw: Fw, version: &str, spindle: bool, percent: u8) -> String {
    let p = percent.clamp(if spindle && fw == Fw::Stock { 50 } else { 10 }, 200);
    let old = ["0.", "1.", "2.0."].iter().any(|o| version.starts_with(o));
    match (fw == Fw::Community && !old, spindle) {
        (true, false) => format!("$F S{p}"),
        (true, true) => format!("$O S{p}"),
        (false, false) => format!("M220 S{p}"),
        (false, true) => format!("M223 S{p}"),
    }
}
pub fn fan_line(fan: usize, percent: u8) -> String {
    match (fan, percent.min(100)) {
        (0, 0) => "M812".into(),
        (0, p) => format!("M811 S{p}"),
        (_, 0) => "M802".into(),
        (_, p) => format!("M801 S{p}"),
    }
}

pub fn status_lock(s: &Status, own_motion: bool) -> Option<Lock> {
    if s.program_running(own_motion) {
        // Run without a job: spindle on by hand, MDI, another controller.
        return Some(if s.job.is_some() { Lock::Program } else { Lock::Running });
    }
    match s.state {
        // Step sizes are millimetres; never guess under G20.
        State::Idle | State::Run if s.inch => Some(Lock::Inch),
        State::Idle | State::Run => None,
        State::Home => Some(Lock::Homing),
        State::Hold | State::Pause | State::Wait => Some(Lock::Hold),
        State::Alarm => Some(Lock::Alarm),
        State::Tool => Some(Lock::Tool),
        _ => Some(Lock::NotReady),
    }
}

#[derive(Clone, Debug, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct Target {
    /// Shown on the knob. Starts as the name the machine announces; can be changed.
    pub name: String,
    pub ip: String,
    pub port: u16,
    /// The name the machine itself last announced: its identity across address
    /// changes. Empty until it has been heard.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub announced: String,
    /// Hardware address, learnt once connected. Lets the knob introduce
    /// itself to the machine without broadcasts (see `Arp`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mac: Option<[u8; 6]>,
}

/// Address resolution help from the platform. Access points can stop delivering
/// broadcasts to a station, so neither side can look the other up: the knob
/// then sends its ARP request straight to the machine's remembered address.
#[derive(Clone, Copy)]
pub struct Arp {
    /// Send an ARP request for `ip` to `mac` itself rather than to everyone
    pub nudge: fn(Ipv4Addr, [u8; 6]),
    /// The hardware address the network stack has for `ip`
    pub lookup: fn(Ipv4Addr) -> Option<[u8; 6]>,
}

#[derive(Clone, Debug)]
pub enum Cmd {
    SetTarget(Option<Target>),
    /// Keep a console session open and poll fast (jog screen armed)
    Live(bool),
    Jog { axis: char, dist: f32, feed: f32, at: Instant },
    /// Forget any jog not yet sent
    CancelJog,
    Network(bool),
    Continue(Resume),
    Operate(Op),
    /// Keep reading the fan speeds (the fan screen is showing)
    WatchFans(bool),
    /// Keep reading light and vacuum (their screen is showing)
    WatchExtras(bool),
    Vacuum(Vac),
    Light(bool),
    /// Poll a little faster (the scaling screen is showing)
    Brisk(bool),
    Scale { spindle: bool, percent: u8 },
    /// Fan 0 is the spindle's, 1 the power unit's
    Fan { fan: usize, percent: u8 },
}

pub fn jog_line(fw: Fw, axis: char, dist: f32, feed: f32, rates: Option<[f32; 4]>) -> String {
    if fw == Fw::Community {
        // Limited to the axis maximum by the firmware itself.
        return format!("$J {axis}{dist:.3} F{:.0}", feed.clamp(10.0, 12000.0));
    }
    // Without the machine's own limits assume fast ones, so the result can only
    // be slower than asked for.
    let max = rates.unwrap_or([6000.0, 6000.0, 4000.0, 12000.0]);
    let i = "XYZA".find(axis).unwrap_or(0);
    let scale = (feed / max[i].max(1.0)).clamp(0.002, 1.0);
    format!("$J {axis}{dist:.3} F{scale:.4}")
}
/// The speed a jog will really run at.
pub fn jog_speed(axis: usize, feed: f32, rates: Option<[f32; 4]>) -> f32 {
    // For look-ahead the cautious guess is the opposite one: slow limits.
    let max = rates.unwrap_or([1000.0, 1000.0, 600.0, 1000.0]);
    feed.min(max[axis])
}
/// Answer to `M203.1`: " X: 20  Y: 20  Z: 10  A: 60 " in mm/s.
pub fn parse_rates(t: &str) -> Option<[f32; 4]> {
    let mut r = [0.0; 4];
    for (i, k) in ["X:", "Y:", "Z:", "A:"].iter().enumerate() {
        let p = t.find(k)? + 2;
        let n: String = t[p..].trim_start().chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
        r[i] = n.parse::<f32>().ok()? * 60.0;
        if !(1.0..200_000.0).contains(&r[i]) {
            return None;
        }
    }
    Some(r)
}

#[derive(Clone, Copy, PartialEq)]
enum Proto {
    Unknown,
    Framed,
    Plain,
}

struct Session {
    s: TcpStream,
    dec: Decoder,
    text: String,
    proto: Proto,
    opened: Instant,
    queried: Option<Instant>,
    probes: u8,
    heard: bool,
    info: String,
    load: String,
    load_done: Option<bool>,
    diag: String,
    version: Option<(Fw, String)>,
    files: Vec<(u8, Vec<u8>)>,
}

impl Session {
    fn open(t: &Target, proto: Proto) -> std::io::Result<Session> {
        let ip: Ipv4Addr = t.ip.parse().map_err(|_| std::io::Error::from(ErrorKind::InvalidInput))?;
        let s = TcpStream::connect_timeout(&SocketAddr::from((ip, t.port)), Duration::from_millis(900))?;
        let _ = s.set_nodelay(true);
        s.set_write_timeout(Some(Duration::from_millis(400)))?;
        s.set_nonblocking(true)?;
        Ok(Session {
            s,
            dec: Decoder::default(),
            text: String::new(),
            proto,
            opened: Instant::now(),
            queried: None,
            probes: 0,
            heard: false,
            info: String::new(),
            load: String::new(),
            load_done: None,
            diag: String::new(),
            version: None,
            files: vec![],
        })
    }
    fn write(&mut self, b: &[u8]) -> std::io::Result<()> {
        // Frames are tiny; a full send buffer means the peer is gone.
        let mut off = 0;
        let t = Instant::now();
        while off < b.len() {
            match self.s.write(&b[off..]) {
                Ok(0) => return Err(ErrorKind::WriteZero.into()),
                Ok(n) => off += n,
                Err(e) if e.kind() == ErrorKind::WouldBlock && t.elapsed() < Duration::from_millis(300) => {
                    std::thread::sleep(Duration::from_millis(2))
                }
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
    fn query(&mut self) -> std::io::Result<()> {
        self.queried = Some(Instant::now());
        match self.proto {
            Proto::Plain => self.write(b"?"),
            Proto::Framed => self.write(&encode(PTYPE_SINGLE, b"?")),
            Proto::Unknown => {
                // Framed first (Z1), then fall back to a bare '?'.
                self.probes += 1;
                if self.probes % 2 == 1 { self.write(&encode(PTYPE_SINGLE, b"?")) } else { self.write(b"?") }
            }
        }
    }
    /// A single control byte: feed hold, resume.
    fn realtime(&mut self, b: u8) -> std::io::Result<()> {
        if self.proto == Proto::Plain { self.write(&[b]) } else { self.write(&encode(PTYPE_SINGLE, &[b])) }
    }
    fn line(&mut self, l: &str) -> std::io::Result<()> {
        // Framed lines carry no newline: the firmware compares some verbatim.
        if self.proto == Proto::Plain { self.write(format!("{l}\n").as_bytes()) } else { self.write(&encode(PTYPE_MULTI, l.as_bytes())) }
    }
    fn file(&mut self, t: u8, data: &[u8]) -> std::io::Result<()> {
        self.write(&encode(t, data))
    }
    /// The console answer outranks the version frame.
    fn scan_version(&mut self) {
        if let Some((_, v)) = self.info.split_once("version = ") {
            if v.contains('\n') {
                if let Some(v) = parse_version(v) {
                    self.version = Some(v);
                }
            }
        }
    }
    /// Drain the socket. Returns the newest status seen.
    fn pump(&mut self) -> std::io::Result<Option<Status>> {
        let mut out = None;
        let mut b = [0u8; 2048];
        loop {
            match self.s.read(&mut b) {
                Ok(0) => return Err(ErrorKind::ConnectionAborted.into()),
                Ok(n) => {
                    self.heard = true;
                    self.dec.push(&b[..n]);
                    while let Some((t, body)) = self.dec.next_frame() {
                        self.proto = Proto::Framed;
                        match t {
                            FILE_MD5..=0xB6 => {
                                self.files.push((t, body));
                                continue;
                            }
                            PTYPE_LOAD_END => self.load_done = Some(true),
                            PTYPE_LOAD_ERR => self.load_done = Some(false),
                            PTYPE_VERSION => {
                                if let Some(v) = parse_version(&String::from_utf8_lossy(&body)) {
                                    self.version.get_or_insert(v);
                                }
                            }
                            _ => {}
                        }
                        let text = String::from_utf8_lossy(&body);
                        match t {
                            PTYPE_DIAG => self.diag = text.trim_matches('\0').into(),
                            PTYPE_LOAD if self.load.len() < 200_000 => self.load.push_str(&text),
                            PTYPE_INFO => {
                                if self.info.len() > 4000 {
                                    self.info.clear();
                                }
                                self.info.push_str(text.trim_matches('\0'));
                                self.scan_version();
                            }
                            PTYPE_STATUS | 0x00..=0x7f | 0x86..=0x8f => {}
                            _ => continue,
                        }
                        // Status may also arrive as plain info text.
                        if matches!(t, PTYPE_STATUS | PTYPE_INFO) {
                            if let Some(s) = parse_status(&text) {
                                out = Some(s);
                            }
                        }
                    }
                    if self.proto != Proto::Framed {
                        let t = String::from_utf8_lossy(&b[..n]).into_owned();
                        self.text.push_str(&t);
                        if self.info.len() > 4000 {
                            self.info.clear();
                        }
                        self.info.push_str(&t);
                        self.scan_version();
                        if let Some(s) = parse_status(&self.text) {
                            self.proto = Proto::Plain;
                            out = Some(s);
                            self.text.clear();
                        }
                        if self.text.len() > 4096 {
                            self.text.clear();
                        }
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
        if out.is_some() {
            self.queried = None;
        }
        Ok(out)
    }
}

fn base(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}
fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

pub struct Client {
    view: Arc<Mutex<View>>,
    rx: Receiver<Cmd>,
    target: Option<Target>,
    net: bool,
    want_live: bool,
    udp: Option<UdpSocket>,
    udp_retry: Instant,
    sess: Option<Session>,
    proto: Proto,
    next_poll: Instant,
    fails: u32,
    status: Status,
    status_at: Option<Instant>,
    beacon_at: Option<Instant>,
    beacon_busy: bool,
    found: Vec<(Beacon, Instant)>,
    pending: Option<(char, f32, f32, Instant)>,
    motion_until: Instant,
    motion_cap: Instant,
    jogged_at: Option<Instant>,
    dropped: u32,
    beacon_state: State,
    fw: Option<Fw>,
    version: String,
    asked_fw: Option<Instant>,
    lift: Option<Instant>,
    unlocked: Option<Instant>,
    rates: Option<[f32; 4]>,
    asked_rates: bool,
    cont: Cont,
    cont_seq: u32,
    cont_req: Option<(Resume, Instant)>,
    op: Cont,
    op_seq: u32,
    op_req: Option<(Op, Instant)>,
    want_fans: bool,
    want_extras: bool,
    vac_req: Option<(Vac, Instant)>,
    light_req: Option<(bool, Instant)>,
    extras: Option<Extras>,
    fan_req: [Option<(u8, Instant)>; 2],
    scale_req: [Option<(u8, Instant)>; 2],
    brisk: bool,
    arp: Option<Arp>,
    fans: Option<[u8; 2]>,
    fans_at: Option<Instant>,
    asked_fans: Option<Instant>,
    file: Option<String>,
    asked_file: Option<Instant>,
    listing: Vec<job::Entry>,
    listed_at: Option<Instant>,
    cache: Vec<(job::Entry, Arc<Index>)>,
    xfer: Option<Xfer>,
    xfer_retry: Instant,
    bad: Vec<job::Entry>,
}

enum Xfer {
    /// Waiting for the answer to `version`
    Version(Instant),
    /// Waiting for the answer to `diagnose`
    Fans(Instant),
    /// Waiting for the answer to `progress`
    Progress(Instant),
    List(Instant),
    Get(Box<Get>),
}
struct Get {
    entry: job::Entry,
    up: Unpacker,
    ix: Indexer,
    seq: u32,
    total: u32,
    bytes: u32,
    heard: Instant,
    retries: u8,
    /// What was asked for last, to repeat on a timeout
    last: (u8, Vec<u8>),
}

impl Client {
    /// Let the platform help with address resolution.
    pub fn with_arp(mut self, a: Arp) -> Client {
        self.arp = Some(a);
        self
    }
    pub fn new(view: Arc<Mutex<View>>, rx: Receiver<Cmd>) -> Client {
        let now = Instant::now();
        Client {
            view, rx,
            target: None,
            net: false,
            want_live: false,
            udp: None,
            udp_retry: now,
            sess: None,
            proto: Proto::Unknown,
            next_poll: now,
            fails: 0,
            status: Status::default(),
            status_at: None,
            beacon_at: None,
            beacon_busy: false,
            found: vec![],
            pending: None,
            motion_until: now,
            motion_cap: now,
            jogged_at: None,
            dropped: 0,
            beacon_state: State::Unknown,
            fw: None,
            version: String::new(),
            asked_fw: None,
            lift: None,
            unlocked: None,
            rates: None,
            asked_rates: false,
            cont: Cont::None,
            cont_seq: 0,
            cont_req: None,
            op: Cont::None,
            op_seq: 0,
            op_req: None,
            want_fans: false,
            fan_req: [None; 2],
            want_extras: false,
            vac_req: None,
            light_req: None,
            extras: None,
            scale_req: [None; 2],
            brisk: false,
            arp: None,
            fans: None,
            fans_at: None,
            asked_fans: None,
            file: None,
            asked_file: None,
            listing: vec![],
            listed_at: None,
            cache: vec![],
            xfer: None,
            xfer_retry: now,
            bad: vec![],
        }
    }

    pub fn run(mut self) {
        loop {
            let wait = if self.sess.is_some() { 4 } else { 20 };
            match self.rx.recv_timeout(Duration::from_millis(wait)) {
                Ok(c) => {
                    self.command(c);
                    while let Ok(c) = self.rx.try_recv() {
                        self.command(c);
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {}
            }
            self.tick();
        }
    }

    fn command(&mut self, c: Cmd) {
        match c {
            Cmd::SetTarget(t) => {
                // Same address: only the name changed. Keep the session and what was learnt.
                if let (Some(new), Some(cur)) = (&t, &mut self.target) {
                    if new.ip == cur.ip && new.port == cur.port {
                        let mac = new.mac.or(cur.mac);
                        *cur = Target { mac, ..new.clone() };
                        return;
                    }
                }
                if t != self.target {
                    self.close();
                    self.target = t;
                    self.proto = Proto::Unknown;
                    self.status = Status::default();
                    self.status_at = None;
                    self.beacon_at = None;
                    self.fails = 0;
                    self.pending = None;
                    self.next_poll = Instant::now();
                    self.rates = None;
                    self.asked_rates = false;
                    self.fw = None;
                    self.version.clear();
                    self.asked_fw = None;
                    self.lift = None;
                    self.cont_req = None;
                    self.op_req = None;
                    self.fan_req = [None; 2];
                    self.scale_req = [None; 2];
                    self.fans = None;
                    self.fans_at = None;
                    self.extras = None;
                    self.file = None;
                    self.listing.clear();
                    self.listed_at = None;
                    self.cache.clear();
                    self.bad.clear();
                }
            }
            Cmd::Continue(r) => {
                self.lift = None;
                self.cont_req = Some((r, Instant::now()));
                self.cont = Cont::Pending;
                self.cont_seq = self.cont_seq.wrapping_add(1);
                // A file read must never delay it.
                if matches!(self.xfer, Some(Xfer::Get(_))) {
                    self.close();
                }
                self.next_poll = Instant::now();
            }
            Cmd::Operate(o) => {
                self.lift = None;
                self.pending = None;
                self.op_req = Some((o, Instant::now()));
                self.op = Cont::Pending;
                self.op_seq = self.op_seq.wrapping_add(1);
                if matches!(self.xfer, Some(Xfer::Get(_))) {
                    self.close();
                }
                self.next_poll = Instant::now();
            }
            Cmd::WatchFans(v) => {
                self.want_fans = v;
                if v {
                    self.asked_fans = None;
                    self.next_poll = Instant::now();
                }
            }
            Cmd::WatchExtras(v) => {
                self.want_extras = v;
                if v {
                    self.asked_fans = None;
                    self.next_poll = Instant::now();
                }
            }
            Cmd::Vacuum(v) => {
                self.vac_req = Some((v, Instant::now()));
                self.next_poll = Instant::now();
            }
            Cmd::Light(on) => {
                self.light_req = Some((on, Instant::now()));
                self.next_poll = Instant::now();
            }
            Cmd::Fan { fan, percent } if fan < 2 => {
                self.fan_req[fan] = Some((percent.min(100), Instant::now()));
                self.next_poll = Instant::now();
            }
            Cmd::Fan { .. } => {}
            Cmd::Brisk(v) => {
                self.brisk = v;
                if v {
                    self.next_poll = Instant::now();
                }
            }
            Cmd::Scale { spindle, percent } => {
                self.scale_req[spindle as usize] = Some((percent, Instant::now()));
                self.next_poll = Instant::now();
            }
            Cmd::Live(v) => {
                if v && !self.want_live {
                    if self.xfer.is_some() {
                        self.close();
                    }
                    self.next_poll = Instant::now();
                }
                self.want_live = v;
                if !v {
                    self.pending = None;
                }
            }
            Cmd::Jog { axis, dist, feed, at } => {
                if !dist.is_finite() || !"XYZA".contains(axis) {
                    return;
                }
                self.pending = match self.pending {
                    Some((a, d, _, t)) if a == axis => Some((axis, d + dist, feed, t.max(at))),
                    _ => Some((axis, dist, feed, at)),
                };
            }
            Cmd::CancelJog => self.pending = None,
            Cmd::Network(v) => {
                if v != self.net {
                    self.net = v;
                    self.close();
                    self.udp = None;
                    self.udp_retry = Instant::now();
                    self.fails = 0;
                    self.next_poll = Instant::now();
                    if !v {
                        self.status_at = None;
                        self.beacon_at = None;
                        self.found.clear();
                    }
                }
            }
        }
    }

    fn close(&mut self) {
        if let (Some(s), Some(Xfer::Get(_))) = (&mut self.sess, &self.xfer) {
            let _ = s.file(FILE_CAN, b"");
            self.xfer_retry = Instant::now() + Duration::from_secs(20);
        }
        self.xfer = None;
        self.sess = None;
        self.asked_rates = false;
    }

    /// Is the machine known, right now, not to be moving through a program?
    /// The UDP beacon is an independent witness while a file is being read.
    fn may_read(&self, now: Instant) -> bool {
        let still = |s: State| matches!(s, State::Idle | State::Tool | State::Pause);
        let st = self.status_at.filter(|a| now - *a < Duration::from_secs(3));
        let be = self.beacon_at.filter(|a| now - *a < Duration::from_secs(3));
        match (st, be) {
            (Some(a), Some(b)) if b > a => still(self.beacon_state) && still(self.status.state),
            (Some(_), _) => still(self.status.state),
            (None, Some(_)) => still(self.beacon_state),
            (None, None) => false,
        }
    }

    fn own_motion(&self, now: Instant) -> bool {
        now < self.motion_until
    }

    fn tick(&mut self) {
        let now = Instant::now();
        if self.net {
            self.poll_beacon(now);
            self.poll_session(now);
        }
        self.send_jog();
        self.publish();
    }

    fn poll_beacon(&mut self, now: Instant) {
        if self.udp.is_none() && now >= self.udp_retry {
            self.udp_retry = now + Duration::from_secs(5);
            match UdpSocket::bind(("0.0.0.0", BEACON_PORT)) {
                Ok(s) => {
                    let _ = s.set_nonblocking(true);
                    let _ = s.set_broadcast(true);
                    log::info!("beacon: listening on {BEACON_PORT}");
                    self.udp = Some(s);
                }
                Err(e) => log::warn!("beacon: bind {BEACON_PORT}: {e}"),
            }
        }
        let Some(u) = &self.udp else { return };
        let mut buf = [0u8; 256];
        let mut got = vec![];
        for _ in 0..8 {
            match u.recv_from(&mut buf) {
                Ok((n, from)) => {
                    let line = String::from_utf8_lossy(&buf[..n]);
                    if let Some(b) = parse_beacon(&line) {
                        if !self.found.iter().any(|(f, _)| f.ip == b.ip) {
                            log::info!("beacon: {} from {from}", line.trim());
                        }
                        got.push(b);
                    }
                }
                Err(_) => break,
            }
        }
        for b in got {
            if let Some(t) = &mut self.target {
                if b.ip == t.ip {
                    self.beacon_at = Some(now);
                    if !b.state.is_empty() {
                        self.beacon_state = State::parse(&b.state);
                    }
                    self.beacon_busy = b.busy;
                    // The beacon is authoritative only while TCP is silent.
                    if self.status_at.map_or(true, |a| now - a > Duration::from_secs(3)) && !b.state.is_empty() {
                        self.status.state = State::parse(&b.state);
                        self.status.raw_state = b.state.clone();
                    }
                }
            }
            if let Some(f) = self.found.iter_mut().find(|(f, _)| f.ip == b.ip) {
                *f = (b, now);
            } else if self.found.len() < 12 {
                self.found.push((b, now));
            }
        }
        self.found.retain(|(_, t)| now - *t < Duration::from_secs(15));
    }

    fn poll_session(&mut self, now: Instant) {
        let Some(t) = self.target.clone() else { return };
        if self.sess.is_none() {
            if now < self.next_poll {
                return;
            }
            // Somebody else owns the console: do not fight for it.
            let held = self.beacon_busy
                && self.beacon_at.is_some_and(|b| now - b < Duration::from_secs(5))
                && self.status_at.map_or(true, |a| now - a > Duration::from_secs(3));
            if held && self.cont_req.is_none() && self.op_req.is_none() {
                self.next_poll = now + Duration::from_millis(1000);
                return;
            }
            // Not heard from it yet, or it stopped answering: it may not know
            // our hardware address, and may never hear us ask by broadcast.
            if let (Some(a), Some(mac), Ok(ip)) = (self.arp, t.mac, t.ip.parse::<Ipv4Addr>()) {
                if self.fails > 0 || self.status_at.is_none() {
                    (a.nudge)(ip, mac);
                }
            }
            match Session::open(&t, self.proto) {
                Ok(s) => {
                    if self.fails > 0 {
                        log::info!("machine: connected to {}:{} after {} failures", t.ip, t.port, self.fails);
                    }
                    self.sess = Some(s)
                }
                Err(e) => {
                    if self.fails < 3 || self.fails % 10 == 0 {
                        log::warn!("machine: connect {}:{}: {e} ({:?})", t.ip, t.port, e.kind());
                    }
                    if self.cont_req.take().is_some() {
                        self.cont = Cont::Console;
                    }
                    if self.op_req.take().is_some() {
                        self.op = Cont::Console;
                    }
                    self.failed();
                    return;
                }
            }
        }
        let now = Instant::now();
        let live = self.want_live;
        let mut err = false;
        let mut done = false;
        let mut fresh = false;
        if let Some(s) = &mut self.sess {
            match s.pump() {
                Ok(Some(st)) => {
                    self.proto = s.proto;
                    if st.raw_state != self.status.raw_state || st.halt != self.status.halt {
                        log::info!("machine {} halt {} job {:?} tool {} target {} framed {}", st.raw_state, st.halt, st.job, st.tool, st.target, s.proto == Proto::Framed);
                    }
                    self.status = st;
                    self.status_at = Some(now);
                    self.fails = 0;
                    if live {
                        self.next_poll = now + Duration::from_millis(110);
                    } else if self.xfer.is_some() {
                        self.next_poll = now + Duration::from_millis(600);
                    } else {
                        done = true;
                    }
                    fresh = true;
                }
                Ok(None) => {}
                Err(e) => {
                    log::warn!("machine: read: {e}");
                    err = true
                }
            }
            if !err && !done {
                let due = match s.queried {
                    None => now >= self.next_poll || s.opened == now || !s.heard,
                    Some(q) => now - q > Duration::from_millis(if s.proto == Proto::Unknown { 400 } else { 600 }),
                };
                if due {
                    if let Err(e) = s.query() {
                        log::warn!("machine: write: {e}");
                        err = true;
                    }
                }
                let quiet = now - self.status_at.filter(|a| *a > s.opened).unwrap_or(s.opened);
                // During a file read the beacon may stand in for the status.
                if quiet > Duration::from_millis(1800) && !self.xfer.is_some() {
                    log::warn!("machine: no status for {} ms (heard {}, proto framed {})", quiet.as_millis(), s.heard, s.proto == Proto::Framed);
                    err = true;
                }
            }
        }
        if fresh {
            self.learn_mac();
        }
        if fresh && !err {
            err = self.resume_if_asked().is_err() || self.lift_if_clear(now).is_err() || self.operate_if_asked().is_err() || self.set_fans(now).is_err();
            if self.fw.is_none() && live && !err && self.asked_fw.map_or(true, |t| now - t > Duration::from_secs(3)) {
                self.asked_fw = Some(now);
                err = self.sess.as_mut().is_some_and(|s| s.line("version").is_err());
            }
            if live && self.rates.is_none() && !self.asked_rates && !err && status_lock(&self.status, false).is_none() {
                self.asked_rates = true;
                err = self.sess.as_mut().is_some_and(|s| s.line("M203.1").is_err());
            }
            if done && !err && self.begin_task(now) {
                done = false;
                self.next_poll = now + Duration::from_millis(600);
            }
        }
        if let Some(v) = self.sess.as_ref().and_then(|s| s.version.clone()) {
            if self.fw != Some(v.0) || self.version != v.1 {
                log::info!("machine firmware {} ({:?})", v.1, v.0);
                self.fw = Some(v.0);
                self.version = v.1;
            }
        }
        if let (None, Some(s)) = (self.rates, &self.sess) {
            self.rates = parse_rates(&s.info);
        }
        if !err && self.xfer.is_some() {
            match self.drive_task(now) {
                Ok(true) => {}
                Ok(false) => {
                    self.xfer = None;
                    // Something else may be worth fetching while connected.
                    if !self.begin_task(now) {
                        done = true;
                    }
                }
                Err(()) => {
                    self.xfer_retry = now + Duration::from_secs(20);
                    done = true;
                }
            }
        }
        if err {
            self.close();
            self.failed();
        } else if done {
            self.close();
            // Gentle background polling so other controllers can get in.
            let slow = if self.own_motion(now) || self.cont_req.is_some() || self.op_req.is_some() || self.lift.is_some() { 300 } else if self.brisk { 450 } else { 1400 };
            self.next_poll = now + Duration::from_millis(slow);
        }
    }

    /// Send the confirmation if, and only if, the status just read agrees.
    fn resume_if_asked(&mut self) -> std::io::Result<()> {
        let Some((r, at)) = self.cont_req else { return Ok(()) };
        if !self.status_at.is_some_and(|a| a > at) {
            return Ok(());
        }
        self.cont_req = None;
        let st = &self.status;
        let line = match r {
            Resume::Tool(t) if st.state == State::Tool && (st.target == t || t < 0) => "M490.2",
            Resume::Paused if st.state == State::Pause => "resume",
            // Reasons above 20 need a reset or a power cycle.
            Resume::Unlock { .. } if st.state == State::Alarm && st.halt <= 20 => "$X",
            _ => {
                self.cont = Cont::Gone;
                return Ok(());
            }
        };
        let Some(s) = &mut self.sess else { return Ok(()) };
        match s.line(line) {
            Ok(()) => {
                match r {
                    // Not done until the alarm is seen to be gone.
                    Resume::Unlock { .. } => {
                        self.unlocked = Some(Instant::now());
                        if matches!(r, Resume::Unlock { lift: true }) {
                            self.lift = Some(Instant::now());
                        }
                    }
                    _ => self.cont = Cont::Sent,
                }
                Ok(())
            }
            Err(e) => {
                self.cont = Cont::NoAnswer;
                Err(e)
            }
        }
    }

    /// Start an action once, if the status just read still allows it.
    fn operate_if_asked(&mut self) -> std::io::Result<()> {
        let Some((o, at)) = self.op_req.clone() else { return Ok(()) };
        if !self.status_at.is_some_and(|a| a > at) {
            return Ok(());
        }
        self.op_req = None;
        // The wrong firmware would take the probe's number for a cutter.
        let alien = matches!(o, Op::Change(t) if is_3d_probe(t) && self.fw.map(probe_3d) != Some(t))
            // Probing cycles exist only in the Community firmware.
            || (matches!(o, Op::Probe(_)) && self.fw != Some(Fw::Community));
        if alien || self.unlocked.is_some() || o.refused(&self.status).is_some() {
            self.op = Cont::Gone;
            return Ok(());
        }
        let Some(s) = &mut self.sess else { return Ok(()) };
        let line = o.line();
        log::info!("send {line}{}", o.realtime().map_or(String::new(), |b| (b as char).to_string()));
        let sent = match o.realtime() {
            Some(b) => s.realtime(b),
            None => s.line(&line),
        };
        match sent {
            Ok(()) => self.op = Cont::Sent,
            Err(e) => {
                self.op = Cont::NoAnswer;
                return Err(e);
            }
        }
        Ok(())
    }

    fn set_fans(&mut self, now: Instant) -> std::io::Result<()> {
        for fan in 0..2 {
            let Some((p, at)) = self.fan_req[fan] else { continue };
            // Too old to still be what is wanted, or not the moment for it.
            if now - at > Duration::from_secs(4) || fans_locked(&self.status).is_some() {
                self.fan_req[fan] = None;
                continue;
            }
            if let Some(s) = &mut self.sess {
                let line = fan_line(fan, p);
                log::info!("send {line}");
                s.line(&line)?;
                self.fan_req[fan] = None;
                // Read back what it really did.
                self.asked_fans = None;
            }
        }
        if let Some((v, at)) = self.vac_req {
            if now - at > Duration::from_secs(4) || fans_locked(&self.status).is_some() {
                self.vac_req = None;
            } else if let (Some(s), Some(fw)) = (&mut self.sess, self.fw) {
                for line in vac_lines(v, fw) {
                    log::info!("send {line}");
                    s.line(&line)?;
                }
                self.vac_req = None;
                self.asked_fans = None;
            }
        }
        if let Some((on, at)) = self.light_req {
            if now - at > Duration::from_secs(4) || fans_locked(&self.status).is_some() {
                self.light_req = None;
            } else if let Some(s) = &mut self.sess {
                let line = light_line(on);
                log::info!("send {line}");
                s.line(line)?;
                self.light_req = None;
                self.asked_fans = None;
            }
        }
        for i in 0..2 {
            let Some((p, at)) = self.scale_req[i] else { continue };
            if now - at > Duration::from_secs(4) || fans_locked(&self.status).is_some() {
                self.scale_req[i] = None;
                continue;
            }
            if let (Some(s), Some(fw)) = (&mut self.sess, self.fw) {
                let line = scale_line(fw, &self.version, i == 1, p);
                log::info!("send {line}");
                s.line(&line)?;
                self.scale_req[i] = None;
            }
        }
        Ok(())
    }

    /// After an unlock: confirm the alarm is gone, then raise Z if asked to.
    fn lift_if_clear(&mut self, now: Instant) -> std::io::Result<()> {
        let Some(at) = self.unlocked else { return Ok(()) };
        if !self.status_at.is_some_and(|a| a > at) || now - at < Duration::from_millis(250) {
            return Ok(());
        }
        if self.status.state == State::Alarm {
            if now - at > Duration::from_millis(2500) {
                self.unlocked = None;
                self.lift = None;
                self.cont = Cont::StillLocked;
            }
            return Ok(());
        }
        self.unlocked = None;
        if self.lift.take().is_none() {
            self.cont = Cont::Sent;
            return Ok(());
        }
        // Only from a standstill; anything else means someone else took over.
        if self.status.state != State::Idle {
            self.cont = Cont::Gone;
            return Ok(());
        }
        // Machine coordinates, 2 mm below the top. The unit is whatever is modal.
        let line = if self.status.inch { "G53 G0 Z-0.08" } else { "G53 G0 Z-2" };
        let Some(s) = &mut self.sess else { return Ok(()) };
        s.line(line)?;
        self.cont = Cont::Sent;
        self.motion_until = now + Duration::from_secs(5);
        self.motion_cap = now + Duration::from_secs(15);
        self.jogged_at = Some(now);
        Ok(())
    }

    /// Start reading something, if there is a reason and it is safe.
    fn begin_task(&mut self, now: Instant) -> bool {
        if self.want_live || self.cont_req.is_some() || self.op_req.is_some() || self.unlocked.is_some() || self.proto == Proto::Unknown {
            return false;
        }
        let running = self.status.job.is_some();
        let Some(s) = &mut self.sess else { return false };
        if self.fw.is_none() && self.asked_fw.map_or(true, |t| now - t > Duration::from_secs(5)) {
            self.asked_fw = Some(now);
            s.info.clear();
            if s.line("version").is_ok() {
                self.xfer = Some(Xfer::Version(now));
                return true;
            }
        }
        if (self.want_fans || self.want_extras) && self.asked_fans.map_or(true, |t| now - t > Duration::from_millis(1800)) {
            self.asked_fans = Some(now);
            s.info.clear();
            s.diag.clear();
            if s.line("diagnose").is_ok() {
                self.xfer = Some(Xfer::Fans(now));
                return true;
            }
        }
        if running && self.file.is_none() && self.asked_file.map_or(true, |t| now - t > Duration::from_secs(8)) {
            self.asked_file = Some(now);
            s.info.clear();
            if s.line("progress").is_ok() {
                self.xfer = Some(Xfer::Progress(now));
                return true;
            }
        }
        if !running {
            self.file = None;
            self.asked_file = None;
        }
        // File transfer exists only in the framed protocol.
        if self.proto != Proto::Framed || now < self.xfer_retry || !self.may_read(now) {
            return false;
        }
        let name = self.file.as_deref().map(base);
        let stale = self.listed_at.map_or(true, |t| now - t > Duration::from_secs(if running { 600 } else { 90 }));
        // At a pause in a job, look again: the file may have been replaced.
        let pick = |l: &[job::Entry]| match name {
            Some(n) => l.iter().find(|e| e.name == n).cloned(),
            None if running => None,
            None => l.iter().filter(|e| job::is_gcode(&e.name)).max_by_key(|e| e.stamp).cloned(),
        };
        let have = pick(&self.listing);
        if stale || (name.is_some() && have.is_none()) {
            if self.listed_at.is_some_and(|t| now - t < Duration::from_secs(15)) {
                return false;
            }
            self.listed_at = Some(now);
            let Some(s) = &mut self.sess else { return false };
            s.load.clear();
            s.load_done = None;
            let dir = self.file.as_deref().and_then(|f| f.rfind('/').map(|i| f[..i].to_string())).filter(|d| !d.is_empty());
            let dir = dir.unwrap_or_else(|| GCODES.into()).replace(' ', "\x01");
            if s.line(&format!("ls -e -s {dir}")).is_ok() {
                self.xfer = Some(Xfer::List(now));
                return true;
            }
            return false;
        }
        let Some(e) = have else { return false };
        if e.size > MAX_FILE || self.bad.contains(&e) || self.cache.iter().any(|c| c.0 == e) {
            return false;
        }
        let path = match &self.file {
            Some(f) if base(f) == e.name => f.clone(),
            _ => format!("{GCODES}/{}", e.name),
        };
        let cmd = format!("download {}\n", path.replace(' ', "\x01")).into_bytes();
        let Some(s) = &mut self.sess else { return false };
        s.files.clear();
        if s.file(FILE_START, &cmd).is_err() {
            return false;
        }
        self.xfer = Some(Xfer::Get(Box::new(Get {
            ix: Indexer::new(&e.name),
            entry: e,
            up: Unpacker::new(),
            seq: 0,
            total: 0,
            bytes: 0,
            heard: now,
            retries: 0,
            last: (FILE_START, cmd),
        })));
        true
    }

    /// Ok(true) still busy, Ok(false) finished, Err given up.
    fn drive_task(&mut self, now: Instant) -> Result<bool, ()> {
        let readable = self.may_read(now);
        let Some(s) = &mut self.sess else { return Err(()) };
        match &mut self.xfer {
            None => Ok(false),
            Some(Xfer::Version(t)) => Ok(s.version.is_none() && now - *t < Duration::from_millis(900)),
            Some(Xfer::Fans(t)) => {
                if let Some(f) = parse_fans(&s.diag).or_else(|| parse_fans(&s.info)) {
                    let x = parse_extras(&s.diag).or_else(|| parse_extras(&s.info));
                    if x.is_some() && self.extras != x {
                        log::info!("extras {x:?} vacuum auto {:?}", self.fw.and_then(|fw| vac_auto(fw, &self.status)));
                    }
                    self.extras = x.or(self.extras);
                    if self.fans != Some(f) {
                        log::info!("fans spindle {} % power {} %, temperatures {:?}", f[0], f[1], self.status.temps);
                    }
                    self.fans = Some(f);
                    self.fans_at = Some(now);
                    return Ok(false);
                }
                Ok(now - *t < Duration::from_millis(900))
            }
            Some(Xfer::Progress(t)) => {
                if let Some(f) = job::parse_progress(&s.info) {
                    self.file = Some(f);
                    return Ok(false);
                }
                Ok(now - *t < Duration::from_millis(700))
            }
            Some(Xfer::List(t)) => {
                if s.load_done.is_some() {
                    self.listing = job::parse_ls(&s.load);
                    s.load = String::new();
                    return Ok(false);
                }
                if now - *t > Duration::from_secs(5) {
                    return Err(());
                }
                Ok(true)
            }
            Some(Xfer::Get(g)) => {
                // The one rule that matters: hands off while it is cutting.
                if !readable {
                    return Err(());
                }
                for (t, body) in std::mem::take(&mut s.files) {
                    g.heard = now;
                    let next = match t {
                        FILE_CAN => {
                            self.bad.push(g.entry.clone());
                            self.xfer = None;
                            return Ok(false);
                        }
                        FILE_MD5 if g.total == 0 => (FILE_VIEW, vec![]),
                        FILE_VIEW if g.seq == 0 && body.len() >= 4 => {
                            g.total = be32(&body);
                            g.seq = 1;
                            (FILE_DATA, 1u32.to_be_bytes().to_vec())
                        }
                        FILE_DATA if body.len() >= 4 && g.seq > 0 => {
                            if be32(&body) != g.seq {
                                continue;
                            }
                            let ix = &mut g.ix;
                            g.bytes += body.len() as u32 - 4;
                            let ok = g.up.feed(&body[4..], |d| ix.feed(d)).is_ok() && g.bytes <= MAX_FILE;
                            if ok && g.seq < g.total {
                                g.seq += 1;
                                (FILE_DATA, g.seq.to_be_bytes().to_vec())
                            } else {
                                let _ = s.file(if ok { FILE_END } else { FILE_CAN }, b"");
                                let Some(Xfer::Get(g)) = self.xfer.take() else { return Err(()) };
                                let g = *g;
                                if ok {
                                    let mut ix = g.ix;
                                    g.up.finish(|d| ix.feed(d));
                                    self.cache.retain(|c| c.0.name != g.entry.name);
                                    self.cache.insert(0, (g.entry, Arc::new(ix.finish())));
                                    self.cache.truncate(4);
                                } else {
                                    self.bad.push(g.entry);
                                }
                                return Ok(false);
                            }
                        }
                        _ => continue,
                    };
                    if s.file(next.0, &next.1).is_err() {
                        return Err(());
                    }
                    g.retries = 0;
                    g.last = next;
                }
                if now - g.heard > Duration::from_millis(2500) {
                    g.retries += 1;
                    if g.retries > 3 {
                        return Err(());
                    }
                    g.heard = now;
                    let (t, b) = g.last.clone();
                    return s.file(t, &b).map(|_| true).map_err(|_| ());
                }
                Ok(true)
            }
        }
    }

    /// Remember the machine's hardware address while it is answering.
    fn learn_mac(&mut self) {
        let (Some(a), Some(t)) = (self.arp, &mut self.target) else { return };
        let Ok(ip) = t.ip.parse::<Ipv4Addr>() else { return };
        if let Some(m) = (a.lookup)(ip).filter(|m| *m != [0; 6] && Some(*m) != t.mac) {
            log::info!("machine: {} is at {:02x?}", t.ip, m);
            t.mac = Some(m);
        }
    }

    fn failed(&mut self) {
        self.fails += 1;
        let back = if self.want_live { 500 } else { 1200 + 600 * self.fails.min(6) as u64 };
        self.next_poll = Instant::now() + Duration::from_millis(back);
        if self.fails > 3 {
            self.proto = Proto::Unknown;
        }
    }

    fn send_jog(&mut self) {
        let Some((axis, dist, feed, at)) = self.pending else { return };
        let now = Instant::now();
        if now.saturating_duration_since(at) > JOG_TTL || dist.abs() < 0.0005 {
            self.pending = None;
            if dist.abs() >= 0.0005 {
                self.dropped += 1;
            }
            return;
        }
        let own = self.own_motion(now);
        let fresh = self.status_at.is_some_and(|a| now - a < FRESH);
        if !self.want_live || !fresh || status_lock(&self.status, own).is_some() {
            return; // stays pending until TTL, then is discarded
        }
        let (Some(s), Some(fw)) = (&mut self.sess, self.fw) else { return };
        self.pending = None;
        let line = jog_line(fw, axis, dist, feed, self.rates);
        log::info!("send {line}");
        if s.line(&line).is_ok() {
            let speed = jog_speed("XYZA".find(axis).unwrap_or(0), feed, self.rates);
            let secs = dist.abs() / speed.max(10.0) * 60.0;
            let base = self.motion_until.max(now + Duration::from_millis(600));
            self.motion_until = base + Duration::from_secs_f32(secs.min(8.0) * 1.1);
            // Acceleration can outlast the estimate, but never by much.
            self.motion_cap = self.motion_until + Duration::from_secs(3);
            self.jogged_at = Some(now);
        } else {
            self.dropped += 1;
            self.close();
            self.failed();
        }
    }

    fn publish(&mut self) {
        let now = Instant::now();
        // Follow the real move: shrink when the machine reports Idle, stretch a
        // little (bounded) while it is still running our move.
        if self.own_motion(now) && self.status_at.is_some_and(|a| now - a < Duration::from_millis(60)) {
            let soon = now + Duration::from_millis(500);
            let settled = self.jogged_at.map_or(true, |j| now - j > Duration::from_millis(400));
            match self.status.state {
                State::Idle if settled && self.motion_until > soon => self.motion_until = soon,
                State::Run if self.motion_until < soon => self.motion_until = soon.min(self.motion_cap).max(self.motion_until),
                _ => {}
            }
        }
        if self.unlocked.is_some_and(|t| now - t > CONT_TTL) {
            self.unlocked = None;
            self.lift = None;
            self.cont = Cont::NoAnswer;
        }
        if self.cont_req.is_some_and(|(_, t)| now - t > CONT_TTL) {
            self.cont_req = None;
            self.cont = Cont::NoAnswer;
        }
        if self.op_req.as_ref().is_some_and(|(_, t)| now - *t > CONT_TTL) {
            self.op_req = None;
            self.op = Cont::NoAnswer;
        }
        let name = self.file.as_deref().map(base);
        let index = match name {
            Some(n) => self.cache.iter().find(|c| c.0.name == n).map(|c| c.1.clone()),
            None if self.status.job.is_none() => self.cache.first().map(|c| c.1.clone()),
            None => None,
        };
        let reading = match &self.xfer {
            Some(Xfer::Get(g)) => Some(if g.total > 0 { g.seq as f32 / g.total as f32 } else { 0.0 }),
            _ => None,
        };
        let tcp = self.status_at.is_some_and(|a| now - a < Duration::from_secs(6));
        let bea = self.beacon_at.is_some_and(|a| now - a < Duration::from_secs(6));
        let link = if self.target.is_none() {
            Link::Unset
        } else if !self.net {
            Link::NoNetwork
        } else if tcp {
            Link::Online
        } else if bea {
            Link::Busy
        } else {
            Link::Searching
        };
        let mut v = self.view.lock().unwrap();
        let found: Vec<Beacon> = self.found.iter().map(|f| f.0.clone()).collect();
        let own = now < self.motion_until;
        let live = self.sess.is_some() && self.want_live;
        if v.link != link || v.status != self.status || v.at != self.status_at || v.own_motion != own
            || v.live != live || v.found != found || v.jog_dropped != self.dropped || v.target != self.target
            || v.rates != self.rates || v.file != self.file || v.reading != reading || v.cont != self.cont
            || v.fans != self.fans || v.fans_at != self.fans_at || v.extras != self.extras || v.op != self.op || v.op_seq != self.op_seq
            || v.cont_seq != self.cont_seq || v.fw != self.fw || v.version != self.version || v.index.as_ref().map(Arc::as_ptr) != index.as_ref().map(Arc::as_ptr)
        {
            let seq = v.seq.wrapping_add(1);
            *v = View {
                seq, link, own_motion: own, live, found,
                status: self.status.clone(),
                at: self.status_at,
                jog_dropped: self.dropped,
                target: self.target.clone(),
                rates: self.rates,
                file: self.file.clone(),
                index,
                reading,
                cont: self.cont,
                cont_seq: self.cont_seq,
                fw: self.fw,
                version: self.version.clone(),
                fans: self.fans,
                fans_at: self.fans_at,
                extras: self.extras,
                op: self.op,
                op_seq: self.op_seq,
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDLE: &str = "<Idle|MPos:-1.5,-2.25,-3.0,0.0,0.0|WPos:10.5,20.25,-3.125,90.0|F:0.0,3000.0,100.0|S:0.0,0.0,100.0,0,24.5|T:1,0.0|W:4.1|L:0,0,0,0.0,100.0|G:0|C:5,0,0,1>";

    #[test]
    fn status_idle() {
        let s = parse_status(IDLE).unwrap();
        assert_eq!(s.state, State::Idle);
        assert_eq!(s.wpos, [10.5, 20.25, -3.125, 90.0]);
        assert_eq!(s.tool, 1);
        assert!(s.job.is_none());
        assert_eq!(status_lock(&s, false), None);
    }
    #[test]
    fn program_locks_jog_even_during_own_motion() {
        let s = parse_status("<Run|MPos:0,0,0|WPos:0,0,0|P:120,43,724,1>").unwrap();
        assert_eq!(s.job.unwrap().percent, 43);
        assert_eq!(status_lock(&s, false), Some(Lock::Program));
        assert_eq!(status_lock(&s, true), Some(Lock::Program));
        let s = parse_status("<Run|MPos:0,0,0|P:120,43,724>").unwrap();
        assert_eq!(status_lock(&s, true), Some(Lock::Program));
    }
    #[test]
    fn run_without_job_is_locked_unless_ours() {
        let s = parse_status("<Run|MPos:0,0,0|P:0,0,0,0>").unwrap();
        assert_eq!(status_lock(&s, false), Some(Lock::Running));
        assert_eq!(status_lock(&s, true), None);
        let s = parse_status("<Run|MPos:0,0,0>").unwrap();
        assert_eq!(status_lock(&s, false), Some(Lock::Running));
        let s = parse_status("<Tool|MPos:0,0,0|T:1,-3.2,4|P:9,40,10>").unwrap();
        assert_eq!((s.tool, s.target), (1, 4));
    }
    #[test]
    fn other_states_lock() {
        for (t, l) in [("Home", Lock::Homing), ("Hold", Lock::Hold), ("Alarm", Lock::Alarm), ("Tool", Lock::Tool), ("Sleep", Lock::NotReady), ("Weird", Lock::NotReady)] {
            let s = parse_status(&format!("<{t}|MPos:0,0,0>")).unwrap();
            assert_eq!(status_lock(&s, true), Some(l), "{t}");
        }
    }
    #[test]
    fn frame_roundtrip_with_garbage_and_split() {
        let mut d = Decoder::default();
        let f = encode(0x81, IDLE.as_bytes());
        let mut bytes = vec![1, 2, 0x86, 0x86];
        bytes.extend(&f);
        bytes.extend([0x86, 0x68, 0xff, 0xff]);
        bytes.extend(&f);
        let mut got = 0;
        for b in bytes {
            d.push(&[b]);
            while let Some((t, body)) = d.next_frame() {
                assert_eq!(t, 0x81);
                assert_eq!(body, IDLE.as_bytes());
                got += 1;
            }
        }
        assert_eq!(got, 2);
    }
    #[test]
    fn crc_is_xmodem() {
        assert_eq!(crc16(b"123456789"), 0x31C3);
    }
    #[test]
    fn community_firmware_idles_with_a_leftover_job() {
        // As sent by a Z1 Pro on 2.3.0c.
        let s = parse_status("<Idle|MPos:0,0,0,0|T:1,0.0,-1,0|P:4294967295,0,0,0,0|C:4,0,0,1>").unwrap();
        assert_eq!((s.job, status_lock(&s, false)), (None, None));
        // Jogging: ours is fine, somebody else's is not.
        let s = parse_status("<Run|MPos:0,0,0,0|P:812,100,300,0,812>").unwrap();
        assert_eq!((s.job, status_lock(&s, true), status_lock(&s, false)), (None, None, Some(Lock::Running)));
        // A manual tool change is not a job either, a running one is.
        assert!(parse_status("<Tool|T:1,0,2,0|P:812,100,300,0,812>").unwrap().job.is_none());
        assert!(parse_status("<Tool|T:1,0,2,0|P:812,40,300,1,815>").unwrap().job.is_some());
        // Paused mid-way it still is the job.
        assert!(parse_status("<Pause|MPos:0,0,0|P:812,40,300,0,812>").unwrap().job.is_some());
        assert!(parse_status("<Pause|MPos:0,0,0|P:4294967295,0,0,0,0>").unwrap().job.is_none());
    }
    #[test]
    fn firmware_families() {
        let f = |s| parse_version(s).map(|v| v.0);
        assert_eq!(f("2.2.0c\n"), Some(Fw::Community));
        assert_eq!(f("2.3.0c-RC1\r\n"), Some(Fw::Community));
        assert_eq!(f("v2.1.0C"), Some(Fw::Community));
        assert_eq!(f("1.1.4"), Some(Fw::Stock));
        assert_eq!(f("1.1.4-RC2"), Some(Fw::Stock));
        assert_eq!(f("edge-12ab"), None);
        assert_eq!(f("2.2"), None);
        assert_eq!(f(""), None);
    }
    #[test]
    fn beacon() {
        let b = parse_beacon("Makera Z1,10.0.0.7,2222,1,Run\n").unwrap();
        assert!(b.busy && b.state == "Run" && b.port == 2222);
        assert!(parse_beacon("x,notip,1").is_none());
    }

    #[test]
    fn follows_the_machine() {
        let b = |name: &str, ip: &str| parse_beacon(&format!("{name},{ip},2222,0,Idle")).unwrap();
        let t = |name: &str, ip: &str, announced: &str| Target { name: name.into(), ip: ip.into(), port: 2222, announced: announced.into(), mac: Some([1; 6]) };
        // First heard: the knob takes the machine's name.
        let n = reconcile(&t("Makera", "10.1.1.20", ""), &[b("Z1 Pro", "10.1.1.20")], false).unwrap();
        assert_eq!((n.name.as_str(), n.announced.as_str(), n.mac), ("Z1 Pro", "Z1 Pro", Some([1; 6])));
        // Nothing new.
        assert_eq!(reconcile(&t("Z1 Pro", "10.1.1.20", "Z1 Pro"), &[b("Z1 Pro", "10.1.1.20")], false), None);
        // Renamed by hand: kept while the machine still announces its old name.
        assert_eq!(reconcile(&t("Shop", "10.1.1.20", "Z1 Pro"), &[b("Z1 Pro", "10.1.1.20")], false), None);
        // The machine renamed itself, same address: take the new name.
        let n = reconcile(&t("Shop", "10.1.1.20", "Z1 Pro"), &[b("Carvera", "10.1.1.20")], false).unwrap();
        assert_eq!((n.name.as_str(), n.announced.as_str()), ("Carvera", "Carvera"));
        // Moved: same name elsewhere, once the old address is silent. The own name stays.
        let cur = t("Shop", "10.1.1.20", "Z1 Pro");
        let other = b("Other", "10.1.1.9");
        assert_eq!(reconcile(&cur, &[other.clone(), b("Z1 Pro", "10.1.1.27")], false), None);
        let n = reconcile(&cur, &[other.clone(), b("Z1 Pro", "10.1.1.27")], true).unwrap();
        assert_eq!((n.name.as_str(), n.ip.as_str(), n.mac), ("Shop", "10.1.1.27", None));
        // Not heard of, or two of that name: stay.
        assert_eq!(reconcile(&cur, &[other], true), None);
        assert_eq!(reconcile(&cur, &[b("Z1 Pro", "10.1.1.27"), b("Z1 Pro", "10.1.1.28")], true), None);
        // Never heard before (typed in): its name stands in for the announced one.
        let n = reconcile(&t("Makera", "10.1.1.20", ""), &[b("Makera", "10.1.1.27")], true).unwrap();
        assert_eq!((n.ip.as_str(), n.announced.as_str()), ("10.1.1.27", "Makera"));
    }

    #[test]
    fn jog_text() {
        // F is a fraction of the axis maximum.
        let r = parse_rates(" X: 20  Y: 20  Z: 10  A: 60 \n").unwrap();
        assert_eq!(r, [1200.0, 1200.0, 600.0, 3600.0]);
        assert_eq!(jog_line(Fw::Stock, 'X', -0.01, 600.0, Some(r)), "$J X-0.010 F0.5000");
        assert_eq!(jog_line(Fw::Stock, 'Z', 1.0, 3000.0, Some(r)), "$J Z1.000 F1.0000");
        // Unknown limits: never faster than asked on any plausible machine.
        assert_eq!(jog_line(Fw::Stock, 'X', 1.0, 1200.0, None), "$J X1.000 F0.2000");
        assert!(parse_rates("X: 20 Y: 0 Z: 1 A: 1").is_none());
        assert_eq!(jog_speed(2, 1500.0, Some(r)), 600.0);
        // ... and mm/min on the Community firmware.
        assert_eq!(jog_line(Fw::Community, 'X', -0.01, 2500.0, Some(r)), "$J X-0.010 F2500");
        assert_eq!(jog_line(Fw::Community, 'Y', 1.0, 600.0, None), "$J Y1.000 F600");
    }
}
