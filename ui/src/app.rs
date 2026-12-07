//! Top-level state: input, gestures, page flow and orb choreography.

use crate::actions::Actions;
use crate::alerts::Alerts;
use crate::env::*;
use crate::fans::Fans;
use crate::fluid::Fluid;
use crate::font::Face;
use crate::jog::Jog;
use crate::machine::{self, Link, State};
use crate::math::*;
use crate::menu::Menu;
use crate::orb::Palette;
use crate::raster::{Align, Painter};
use crate::jobctl::Jobs;
use crate::probe::Probing;
use crate::scaling::Scaling;
use crate::vacuum::Vacuum;
pub use crate::settings::{ACTIONS, CAMERA, FANS, JOBS, JOG, PAGES, PROBE, SCALING, STATUS, TOOLS, VACUUM};
use crate::settings::{Settings, Slots};
use crate::status::Status;
use crate::theme::*;
use crate::tools::Tools;
use crate::viewer::Viewer;
use std::time::Instant;

pub const HOLD_SECS: f32 = 5.0;
const HOLD_SHOW: f32 = 0.45;
/// One second longer than the animation needs, so the text can be read.
const BOOT_SECS: f32 = 5.7;
/// Shown on the boot screen and in Settings → About.
pub const VERSION: &str = concat!("v", env!("CARGO_PKG_VERSION"));

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Boot,
    Main,
    Settings,
}

#[derive(Clone, Copy, Debug)]
pub enum Input {
    Touch { down: bool, x: f32, y: f32 },
    Knob(i32),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Drag {
    None,
    Horizontal,
    Vertical,
}

#[derive(Clone, Copy, Debug)]
pub struct Touch {
    pub down: bool,
    pub x0: f32,
    pub y0: f32,
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
    pub t: f32,
    pub drag: Drag,
    consumed: bool,
}

/// Text that cross-dissolves through a blur whenever it changes.
pub struct Swap {
    pub cur: String,
    prev: String,
    t: f32,
}
impl Default for Swap {
    fn default() -> Self {
        Self { cur: String::new(), prev: String::new(), t: 1.0 }
    }
}
impl Swap {
    pub fn set(&mut self, s: &str) {
        if self.cur != s {
            self.prev = std::mem::replace(&mut self.cur, s.to_string());
            self.t = 0.0;
        }
    }
    pub fn step(&mut self, dt: f32) {
        self.t = (self.t + dt / 0.55).min(1.0);
    }
    #[allow(clippy::too_many_arguments)]
    pub fn big(&self, p: &mut Painter, face: Face, x: f32, y: f32, size: f32, c: Rgb, a: f32) {
        let o = ramp(self.t, 0.0, 0.45);
        if o < 1.0 {
            p.big(face, x, y - 10.0 * o, size, Align::Center, 7.0 * o, c, a * (1.0 - o), &self.prev);
        }
        let i = out5(ramp(self.t, 0.25, 1.0));
        p.big(face, x, y + 12.0 * (1.0 - i), size, Align::Center, 7.0 * (1.0 - i), c, a * i, &self.cur);
    }
    #[allow(clippy::too_many_arguments)]
    pub fn text(&self, p: &mut Painter, face: Face, x: f32, y: f32, max: f32, c: Rgb, a: f32) {
        let o = ramp(self.t, 0.0, 0.4);
        if o < 1.0 {
            p.text_fit(face, x, y - 8.0 * o, Align::Center, max, c, a * (1.0 - o), &self.prev);
        }
        let i = out5(ramp(self.t, 0.25, 1.0));
        p.text_fit(face, x, y + 8.0 * (1.0 - i), Align::Center, max, c, a * i, &self.cur);
    }
}

/// Everything a screen may use or cause.
pub struct Ctx<'a> {
    pub s: &'a mut Settings,
    pub env: &'a Env,
    pub out: &'a mut Vec<Action>,
    pub now: Instant,
    pub time: f32,
}
impl Ctx<'_> {
    pub fn act(&mut self, a: Action) {
        self.out.push(a);
    }
    pub fn haptic(&mut self, h: Haptic) {
        if self.s.haptics {
            self.out.push(Action::Haptic(h));
        }
    }
    pub fn save(&mut self) {
        self.out.push(Action::Save);
    }
}

pub struct App {
    pub settings: Settings,
    pub out: Vec<Action>,
    pub mode: Mode,
    t: f32,
    mode_t: f32,
    pub pan: Spring,
    pan_base: f32,
    pub page: usize,
    touch: Touch,
    hold: f32,
    hold_vis: f32,
    menu_in: Spring,
    intro: f32,
    idle_for: f32,
    backlight: Spring,
    sent_bl: f32,
    asleep: bool,
    /// The display is off altogether (after `off_after`)
    off: bool,
    // Orb choreography
    pal: Palette,
    level: Spring,
    amp: Spring,
    power: Spring,
    radius: Spring,
    orb_y: Spring,
    slosh: Spring,
    dim: Spring,
    fluid: Fluid,
    lag: [f32; 8],
    /// Rotation on the glass, and how far the picture has folded away to change it
    rot: u8,
    fold: f32,
    speed: f32,
    burst: f32,
    tz_sent: String,
    status: Status,
    jog: Jog,
    pub menu: Menu,
    pub tools: Tools,
    pub viewer: Viewer,
    pub fans: Fans,
    pub scaling: Scaling,
    pub vacuum: Vacuum,
    pub actions: Actions,
    pub jobs: Jobs,
    pub probing: Probing,
    pub alerts: Alerts,
}

impl App {
    pub fn new(settings: Settings) -> App {
        let mut a = App {
            settings,
            out: vec![],
            mode: Mode::Boot,
            t: 0.0,
            mode_t: 0.0,
            pan: Spring::new(0.0, 2.6, 0.86),
            pan_base: 0.0,
            page: STATUS,
            touch: Touch { down: false, x0: 0.0, y0: 0.0, x: 0.0, y: 0.0, vx: 0.0, vy: 0.0, t: 0.0, drag: Drag::None, consumed: true },
            hold: 0.0,
            hold_vis: 0.0,
            menu_in: Spring::new(0.0, 2.2, 0.82),
            intro: 0.0,
            idle_for: 0.0,
            backlight: Spring::new(0.0, 1.6, 1.0),
            sent_bl: -1.0,
            asleep: false,
            off: false,
            pal: THEMES[0].1,
            level: Spring::new(10.0, 0.55, 0.75),
            amp: Spring::new(16.0, 0.6, 0.9),
            power: Spring::new(0.0, 0.9, 1.0),
            radius: Spring::new(2.0, 1.1, 0.62),
            orb_y: Spring::new(180.0, 0.9, 0.85),
            slosh: Spring::new(0.0, 0.85, 0.20),
            dim: Spring::new(1.0, 1.4, 1.0),
            fluid: Fluid::new(),
            lag: [0.0; 8],
            rot: 0,
            fold: 0.0,
            speed: 1.0,
            burst: 0.0,
            tz_sent: String::new(),
            status: Status::default(),
            jog: Jog::new(),
            menu: Menu::new(),
            tools: Tools::new(),
            viewer: Viewer::new(),
            fans: Fans::new(),
            scaling: Scaling::new(),
            vacuum: Vacuum::new(),
            actions: Actions::new(),
            jobs: Jobs::new(),
            probing: Probing::new(),
            alerts: Alerts::new(),
        };
        a.pal = THEMES[a.settings.theme as usize % THEMES.len()].1;
        a.settings.sanitize();
        a.page = a.slots().at(0);
        a.rot = a.settings.rotation;
        a.jog.step = a.settings.jog_step as usize;
        a
    }

    pub fn skip_boot(&mut self) {
        if self.mode == Mode::Boot {
            self.enter_main();
        }
    }
    fn enter_main(&mut self) {
        self.mode = Mode::Main;
        self.mode_t = 0.0;
        self.intro = 0.0;
    }
    pub fn slots(&self) -> Slots {
        self.settings.slots()
    }
    /// Screens may have been hidden or moved: stay on this one if it still exists.
    fn resync(&mut self) {
        let s = self.slots();
        if s.of(self.page) > 99.0 {
            self.page = s.at(0);
        }
        self.pan.set(s.of(self.page));
    }
    /// The hand turned something: the liquid follows.
    fn stir(&mut self, n: f32) {
        self.fluid.stir(n);
        self.slosh.v = (self.slosh.v - n * 0.16).clamp(-1.1, 1.1);
    }
    /// Only the camera picture is changing. The caller may halve the frame rate
    /// and leave the time to the decoder.
    /// The backlight is off: nothing on screen needs drawing smoothly.
    pub fn dark(&self) -> bool {
        self.off && self.sent_bl == 0.0
    }
    pub fn relaxed(&self) -> bool {
        self.dark()
            || self.mode == Mode::Main
            && self.page == CAMERA
            && self.viewer.wanted
            && !self.viewer.busy()
            && !self.touch.down
            && (self.pan.x - self.slots().of(CAMERA)).abs() < 0.01
            && self.alerts.cover() < 0.01
    }
    /// The only situation in which the knob may move the machine: the jog screen
    /// is settled in place, awake, with nothing over it and no finger dragging it.
    fn jog_showing(&self) -> bool {
        self.mode == Mode::Main
            && self.page == JOG
            && (self.pan.x - self.slots().of(JOG)).abs() < 0.04
            && (self.pan.to - self.slots().of(JOG)).abs() < 0.04
            && !(self.touch.down && self.touch.drag != Drag::None)
            && self.alerts.active.is_none()
            && self.hold_vis < 0.25
            && !self.asleep
    }
    pub fn jog_axis(&self) -> Option<usize> {
        self.jog.axis
    }
    pub fn go_page(&mut self, n: usize) {
        self.page = n;
        self.resync();
    }
    pub fn open_settings(&mut self) {
        self.mode = Mode::Settings;
        self.mode_t = 0.0;
        self.menu.open();
        self.menu_in.to = 1.0;
        self.hold = 0.0;
        self.burst = 1.0;
        self.fans.leave();
        self.scaling.leave();
        self.vacuum.leave();
        self.actions.leave();
        self.jobs.leave();
        self.probing.leave();
        self.disarm();
    }
    fn close_settings(&mut self) {
        self.mode = Mode::Main;
        self.mode_t = 0.0;
        self.menu_in.to = 0.0;
        self.intro = 0.15;
        self.resync();
    }
    fn disarm(&mut self) {
        self.jog.release();
        self.out.push(Action::Machine(machine::Cmd::CancelJog));
    }

    /// Returns true when the event should not reach the UI.
    fn wake(&mut self) -> bool {
        self.idle_for = 0.0;
        self.off = false;
        std::mem::replace(&mut self.asleep, false)
    }
    /// Dimmed or off: whatever was armed or being set is let go.
    fn fall_asleep(&mut self) {
        if self.asleep {
            return;
        }
        self.asleep = true;
        self.fans.leave();
        self.scaling.leave();
        self.vacuum.leave();
        self.actions.leave();
        self.jobs.leave();
        self.probing.leave();
        self.disarm();
    }

    pub fn input(&mut self, i: Input, env: &Env, now: Instant) {
        let first = match i {
            Input::Touch { down, .. } => down && !self.touch.down,
            Input::Knob(_) => true,
        };
        if (first || self.touch.down) && self.wake() {
            // The touch or turn that wakes the screen does nothing else, so a
            // stray bump can never move the machine.
            self.touch.down = matches!(i, Input::Touch { down: true, .. });
            self.touch.consumed = true;
            return;
        }
        match i {
            Input::Knob(n) => self.knob(n, env, now),
            Input::Touch { down, x, y } => self.touch_event(down, x, y, env, now),
        }
    }

    fn knob(&mut self, n: i32, env: &Env, now: Instant) {
        let n = if self.settings.knob_invert { -n } else { n };
        // Judged now, not at the last frame.
        let showing = self.jog_showing();
        self.jog.active &= showing;
        self.hold = 0.0;
        if self.alerts.active.is_some() && self.mode != Mode::Boot {
            self.alerts.knob(n);
            self.stir(n as f32 * 0.8);
            return;
        }
        self.touch.consumed |= self.touch.down;
        let mut stir = 1.0;
        let App { settings, out, menu, jog, tools, viewer, fans, scaling, vacuum, actions, jobs, probing, t, .. } = self;
        let mut c = Ctx { s: settings, env, out, now, time: *t };
        match self.mode {
            Mode::Boot => {}
            Mode::Settings => {
                menu.knob(n, &mut c);
                stir = 0.6;
            }
            Mode::Main if self.page == TOOLS => {
                tools.knob(n, &mut c);
                stir = 0.8;
            }
            Mode::Main if self.page == CAMERA => viewer.knob(n, &mut c),
            Mode::Main if self.page == FANS => fans.knob(n, &mut c),
            Mode::Main if self.page == SCALING => scaling.knob(n, &mut c),
            Mode::Main if self.page == VACUUM => vacuum.knob(n, &mut c),
            Mode::Main if self.page == ACTIONS => actions.knob(n, &mut c),
            Mode::Main if self.page == PROBE => probing.knob(n, &mut c),
            Mode::Main if self.page == JOBS => {
                let _ = jobs;
                c.haptic(Haptic::Tick);
            }
            Mode::Main if self.page == JOG && showing => {
                jog.knob(n, &mut c);
                stir = 1.2;
            }
            Mode::Main => c.haptic(Haptic::Tick),
        }
        if self.mode != Mode::Boot {
            self.stir(n as f32 * stir);
        }
    }

    fn touch_event(&mut self, down: bool, x: f32, y: f32, env: &Env, now: Instant) {
        if down && !self.touch.down {
            self.touch = Touch { down: true, x0: x, y0: y, x, y, vx: 0.0, vy: 0.0, t: 0.0, drag: Drag::None, consumed: false };
            self.pan_base = self.pan.x;
            if self.mode == Mode::Boot {
                self.skip_boot();
                self.touch.consumed = true;
            }
            if self.alerts.active.is_some() && self.mode != Mode::Boot {
                self.alerts.touch_down(x, y);
                return;
            }
            if self.mode == Mode::Settings {
                let App { settings, out, menu, t, .. } = self;
                menu.touch_down(x, y, &mut Ctx { s: settings, env, out, now, time: *t });
            }
            if self.mode == Mode::Main && (self.pan.x - self.pan.to).abs() < 0.04 {
                let App { settings, out, actions, jobs, probing, t, page, .. } = self;
                let mut c = Ctx { s: settings, env, out, now, time: *t };
                match *page {
                    ACTIONS => actions.touch_down(x, y, &mut c),
                    JOBS => jobs.touch_down(x, y, &mut c),
                    PROBE => probing.touch_down(x, y, &mut c),
                    _ => {}
                }
            }
            return;
        }
        if down {
            let tt = &mut self.touch;
            tt.vx = lerp(tt.vx, (x - tt.x) * 60.0, 0.35);
            tt.vy = lerp(tt.vy, (y - tt.y) * 60.0, 0.35);
            let (px, py) = (tt.x, tt.y);
            tt.x = x;
            tt.y = y;
            if tt.consumed {
                return;
            }
            if self.alerts.active.is_some() {
                // Sliding off the button is how to change one's mind.
                if (x - self.touch.x0).abs() > 60.0 || (y - self.touch.y0).abs() > 40.0 {
                    self.alerts.cancel_press();
                    self.touch.drag = Drag::Vertical;
                }
                return;
            }
            let tt = &mut self.touch;
            let (dx, dy) = (x - tt.x0, y - tt.y0);
            if tt.drag == Drag::None && dx * dx + dy * dy > 14.0 * 14.0 {
                tt.drag = if dx.abs() >= dy.abs() { Drag::Horizontal } else { Drag::Vertical };
                if tt.drag == Drag::Horizontal {
                    tt.x0 = x;
                }
                self.actions.cancel_press();
                self.jobs.cancel_press();
                self.probing.cancel_press();
                self.hold = 0.0;
            }
            let look = self.mode == Mode::Main && self.page == CAMERA && self.viewer.captures() && self.pan.x > self.slots().of(CAMERA) - 0.02;
            if look && self.touch.drag != Drag::None {
                self.viewer.drag(x - px, y - py);
                return;
            }
            match self.mode {
                Mode::Main if self.touch.drag == Drag::Horizontal => {
                    let mut v = self.pan_base - (x - self.touch.x0) / 300.0;
                    if v < 0.0 {
                        v *= 0.3;
                    }
                    let last = self.slots().last();
                    if v > last {
                        v = last + (v - last) * 0.3;
                    }
                    self.pan.x = v;
                    self.pan.to = v;
                    self.pan.v = 0.0;
                    self.slosh.v += (x - px) * 0.004;
                }
                Mode::Settings => {
                    let drag = self.touch.drag;
                    let App { settings, out, menu, t, .. } = self;
                    menu.touch_move(x, y, x - px, y - py, drag, &mut Ctx { s: settings, env, out, now, time: *t });
                }
                _ => {}
            }
            return;
        }
        if !self.touch.down {
            return;
        }
        self.touch.down = false;
        let tt = self.touch;
        self.hold = 0.0;
        self.actions.cancel_press();
        self.jobs.cancel_press();
        self.probing.cancel_press();
        if tt.consumed {
            return;
        }
        if self.alerts.active.is_some() && self.mode != Mode::Boot {
            let App { settings, out, alerts, t, .. } = self;
            alerts.touch_up(tt.x, tt.y, tt.drag != Drag::None, &mut Ctx { s: settings, env, out, now, time: *t });
            return;
        }
        let looked = self.mode == Mode::Main && self.page == CAMERA && self.viewer.captures();
        match self.mode {
            Mode::Main if looked && tt.drag != Drag::None => {}
            Mode::Main if tt.drag == Drag::Horizontal => {
                let mut to = self.pan.x.round();
                if tt.vx.abs() > 260.0 {
                    to = self.pan_base.round() - tt.vx.signum();
                }
                let slots = self.slots();
                let to = to.clamp(0.0, slots.last());
                let id = slots.at(to as usize);
                self.pan.to = to;
                self.pan.v = -tt.vx / 300.0;
                if id != self.page {
                    self.set_page(id);
                }
            }
            Mode::Main if tt.drag == Drag::None && tt.t < 0.7 => {
                let App { settings, out, jog, tools, viewer, alerts, fans, scaling, vacuum, actions, jobs, probing, t, page, .. } = self;
                let mut c = Ctx { s: settings, env, out, now, time: *t };
                match *page {
                    JOG => jog.tap(tt.x, tt.y, &mut c),
                    TOOLS => tools.tap(tt.x, tt.y, &mut c),
                    CAMERA => viewer.tap(&mut c),
                    FANS => fans.tap(tt.x, tt.y, &mut c),
                    SCALING => scaling.tap(tt.x, tt.y, &mut c),
                    VACUUM => vacuum.tap(tt.x, tt.y, &mut c),
                    JOBS => jobs.tap(tt.x, tt.y, &mut c),
                    PROBE => probing.tap(tt.x, tt.y, &mut c),
                    ACTIONS => actions.tap(tt.x, tt.y, &mut c),
                    _ if alerts.pending() && tt.y > 225.0 => alerts.reopen(&mut c),
                    _ => {}
                }
            }
            Mode::Settings => {
                let App { settings, out, menu, t, .. } = self;
                let mut c = Ctx { s: settings, env, out, now, time: *t };
                menu.touch_up(tt.x, tt.y, tt.x - tt.x0, tt.vy, tt.drag, &mut c);
                if menu.want_close() {
                    self.close_settings();
                }
            }
            _ => {}
        }
    }

    fn set_page(&mut self, n: usize) {
        self.page = n;
        if n != JOG {
            self.disarm();
        }
        self.fans.leave();
        self.scaling.leave();
        self.vacuum.leave();
        self.actions.leave();
        self.jobs.leave();
        self.probing.leave();
        if self.settings.haptics {
            self.out.push(Action::Haptic(Haptic::Click));
        }
    }

    pub fn update(&mut self, dt: f32, env: &Env, now: Instant) {
        let dt = dt.clamp(0.0005, 0.1);
        self.t += dt;
        self.mode_t += dt;
        if self.mode != Mode::Boot {
            self.intro = (self.intro + dt / 1.5).min(1.0);
        }
        if self.tz_sent != self.settings.city {
            self.tz_sent = self.settings.city.clone();
            self.out.push(Action::Timezone(self.settings.posix_tz()));
        }
        if self.mode == Mode::Boot && self.mode_t > BOOT_SECS {
            self.enter_main();
        }

        // Long press
        if self.touch.down {
            self.touch.t += dt;
        }
        let holding = self.mode == Mode::Main && self.alerts.active.is_none() && self.touch.down && !self.touch.consumed && self.touch.drag == Drag::None && !self.actions.pressing() && !self.jobs.pressing() && !self.probing.pressing();
        if holding {
            self.hold = self.touch.t;
            self.idle_for = 0.0;
            if self.hold >= HOLD_SECS {
                self.touch.consumed = true;
                if self.settings.haptics {
                    self.out.push(Action::Haptic(Haptic::Confirm));
                }
                self.open_settings();
            }
        } else {
            self.hold = 0.0;
        }
        let hv = ramp(self.hold, HOLD_SHOW, HOLD_SECS);
        let k = pick(hv > self.hold_vis, 20.0, 7.0);
        self.hold_vis = lerp(self.hold_vis, hv, 1.0 - exp(-dt * k));

        // Display power
        if !self.touch.down {
            self.idle_for += dt;
        }
        if self.alerts.fresh() && self.asleep {
            self.asleep = false;
            self.off = false;
        }
        if env.machine.job_active() || self.alerts.fresh() || self.mode == Mode::Boot {
            // Keep the progress visible while cutting.
            self.idle_for = 0.0;
        }
        let limit = self.settings.dim_after as f32;
        if limit > 0.0 && self.idle_for > limit {
            self.fall_asleep();
        }
        let off = self.settings.off_after as f32;
        if off > 0.0 && self.idle_for > off && !self.off {
            self.fall_asleep();
            self.off = true;
        }
        let full = self.settings.brightness as f32 / 100.0;
        self.backlight.to = if self.off {
            0.0
        } else if self.asleep {
            (full * 0.12).max(0.02)
        } else {
            full
        };
        self.backlight.step(dt);
        let mut bl = self.backlight.x.clamp(0.0, 1.0);
        if self.off && bl < 0.004 {
            bl = 0.0;
        }
        if (bl - self.sent_bl).abs() > 0.004 || (bl == self.backlight.to && self.sent_bl != bl) {
            self.sent_bl = bl;
            self.out.push(Action::Backlight(bl));
        }

        // Turning the picture: fold away, turn unseen, unfold.
        if self.settings.rotation != self.rot {
            self.fold += dt / 0.16;
            if self.fold >= 1.0 {
                self.fold = 1.0;
                self.rot = self.settings.rotation;
                self.out.push(Action::Rotate(self.rot));
                // A finger still down means something else now.
                self.touch.consumed = true;
            }
        } else {
            self.fold = (self.fold - dt / 0.38).max(0.0);
        }

        self.pan.step(dt);
        self.menu_in.step(dt);
        self.burst *= exp(-dt * 2.2);

        let visible = self.jog_showing();
        let cam = self.mode == Mode::Main && !self.asleep && self.pan.x.max(self.pan.to) > self.slots().of(CAMERA) - 0.6;
        let fans_near = self.mode == Mode::Main && !self.asleep && self.page == FANS;
        let scale_near = self.mode == Mode::Main && !self.asleep && self.page == SCALING;
        let vac_near = self.mode == Mode::Main && !self.asleep && self.page == VACUUM;
        let ctl = |p: usize| self.mode == Mode::Main && self.page == p && self.alerts.active.is_none();
        let (job_near, probe_near) = (ctl(JOBS), ctl(PROBE));
        let acting = self.mode == Mode::Main && self.page == ACTIONS && self.alerts.active.is_none();
        {
            let App { settings, out, status, jog, menu, tools, viewer, fans, scaling, vacuum, actions, jobs, probing, alerts, t, mode, lag, pan, .. } = self;
            let mut c = Ctx { s: settings, env, out, now, time: *t };
            jog.update(dt, visible, &mut c);
            viewer.update(dt, cam, &mut c);
            // Screens out of sight only need to keep up now and then.
            for (i, page) in [STATUS, TOOLS, FANS, ACTIONS, SCALING, JOBS, PROBE, VACUUM].into_iter().enumerate() {
                let off = c.s.slots().of(page);
                lag[i] += dt;
                let seen = (off - pan.x).abs() < 1.0 || (off - pan.to).abs() < 1.0;
                if !seen && lag[i] < 0.1 {
                    continue;
                }
                let dt = std::mem::take(&mut lag[i]);
                match page {
                    STATUS => status.update(dt, &mut c),
                    TOOLS => tools.update(dt, &mut c),
                    FANS => fans.update(dt, fans_near, &mut c),
                    SCALING => scaling.update(dt, scale_near, &mut c),
                    JOBS => jobs.update(dt, job_near, &mut c),
                    PROBE => probing.update(dt, probe_near, &mut c),
                    VACUUM => vacuum.update(dt, vac_near, &mut c),
                    _ => actions.update(dt, acting, &mut c),
                }
            }
            if *mode != Mode::Boot {
                    alerts.update(dt, &mut c);
            }
            if *mode == Mode::Settings {
                menu.update(dt, &mut c);
            }
        }
        if self.mode == Mode::Settings && self.menu.want_close() {
            self.close_settings();
        }
        if self.jobs.take_paused() {
            self.alerts.expect(crate::alerts::Kind::Paused);
        }
        if self.actions.take_fired() | self.jobs.take_fired() | self.probing.take_fired() {
            self.touch.consumed = true;
            self.fluid.drop(60.0);
        }
        self.choreograph(dt, env);
    }

    fn status_palette(&self, env: &Env) -> Palette {
        let m = &env.machine;
        match m.link {
            Link::Online | Link::Busy => {}
            _ => return OFFLINE,
        }
        if m.job_active() && m.status.state == State::Run {
            return RUN;
        }
        match m.status.state {
            State::Alarm => ALARM,
            State::Hold | State::Pause | State::Wait | State::Tool => HOLD,
            State::Home => RUN,
            _ => THEMES[self.settings.theme as usize % THEMES.len()].1,
        }
    }

    fn choreograph(&mut self, dt: f32, env: &Env) {
        let m = &env.machine;
        let online = matches!(m.link, Link::Online | Link::Busy);
        let job = m.job_shown();
        let (mut pal, mut level, mut amp, mut power, mut speed, mut radius, mut oy) =
            (self.status_palette(env), 72.0, 17.0, 1.0, 1.0, 176.5, 180.0);
        if job {
            let pc = m.status.job.map_or(0, |j| j.percent) as f32 / 100.0;
            let pc = crate::tools::place(m).map_or(pc, |p| p.total);
            level = lerp(120.0, -120.0, pc);
            speed = pick(m.status.state == State::Run, 2.0, 0.5);
            power = 0.86;
        } else if !online {
            level = 92.0;
            power = 0.85;
            speed = 0.6;
            amp = 13.0;
        } else if m.status.state == State::Alarm {
            amp = 24.0;
            speed = 1.8;
        } else if m.status.state == State::Home {
            speed = 2.0;
        }
        if self.mode == Mode::Main {
            match self.page {
                // Calm water under the beads, almost none behind the picture.
                TOOLS | CAMERA => {
                    level = 128.0;
                    amp = 11.0;
                    power = pick(self.page == CAMERA, 0.45, 0.6);
                }
                FANS => {
                    let f = self.fans.focus();
                    pal = self.fans.palette();
                    level = lerp(116.0, self.fans.level(), f);
                    amp = 11.0 + 5.0 * f;
                    power = 0.62 + 0.2 * f;
                    speed = 0.8 + 1.8 * f * self.fans.speed();
                }
                VACUUM => {
                    let f = self.vacuum.focus();
                    pal = pal.mix(&self.vacuum.palette(), 0.35 + 0.65 * f);
                    level = lerp(116.0, self.vacuum.level(), f);
                    amp = 11.0 + 5.0 * f;
                    power = 0.62 + 0.2 * f;
                    speed = 0.8 + 2.2 * f * self.vacuum.power();
                }
                SCALING => {
                    let f = self.scaling.focus();
                    pal = pal.mix(&self.scaling.palette(), 0.25 + 0.75 * f);
                    level = lerp(116.0, self.scaling.level(), f);
                    amp = 11.0 + 5.0 * f;
                    power = 0.62 + 0.2 * f;
                }
                PROBE => {
                    let h = self.probing.energy();
                    pal = pal.mix(&self.probing.palette(), 0.45 + 0.55 * smooth(h * 2.0));
                    level = lerp(lerp(112.0, 96.0, clamp01(self.probing.level() as f32 / 2.0)), -120.0, smooth(h));
                    amp = 12.0 + 14.0 * h;
                    power = 0.6 + 0.4 * h;
                    speed = 0.8 + 3.0 * h;
                }
                JOBS if m.job_shown() => {
                    let h = self.jobs.energy();
                    pal = pal.mix(&self.jobs.palette(m), 0.3 + 0.7 * h);
                    level = lerp(level, -120.0, smooth(h));
                    amp += 14.0 * h;
                    speed += 2.0 * h;
                }
                JOBS => {
                    level = 126.0;
                    amp = 10.0;
                    power = 0.55;
                    speed = 0.6;
                }
                ACTIONS => {
                    let h = self.actions.energy();
                    pal = pal.mix(&self.actions.palette(), 0.35 + 0.65 * smooth(h * 2.0));
                    level = lerp(118.0, -130.0, smooth(h));
                    amp = 12.0 + 16.0 * h;
                    power = 0.62 + 0.4 * h;
                    speed = 0.8 + 3.0 * h;
                }
                _ => {}
            }
        }
        if self.mode == Mode::Main && self.page == JOG {
            let lk = self.jog.locked(m);
            let k = 1.0 - clamp01((self.pan.x - self.slots().of(JOG)).abs());
            let jp = match (self.jog.axis, lk) {
                (Some(a), false) => AXIS[a],
                _ if job || m.status.state == State::Alarm => pal,
                _ => DISARMED,
            };
            pal = pal.mix(&jp, smooth(k * 2.0));
            level = lerp(level, 96.0, k);
            power = lerp(power, pick(self.jog.axis.is_some() && !lk, 0.95, 0.7), k);
            amp = lerp(amp, 13.0, k);
        }
        if self.hold_vis > 0.01 {
            // Pressing gathers the liquid.
            let h = self.hold_vis;
            pal = pal.mix(&SETTINGS, h);
            level = lerp(level, -20.0, h);
            amp += 16.0 * h;
            speed += 3.0 * h;
            power += 0.25 * h;
            radius -= 7.0 * h;
        }
        if self.mode == Mode::Settings {
            pal = SETTINGS;
            level = self.menu.orb_level();
            power = 0.5;
            amp = 14.0;
            speed = 0.7;
            radius = 206.0;
        }
        if self.mode == Mode::Boot {
            let t = self.mode_t;
            pal = THEMES[self.settings.theme as usize % THEMES.len()].1;
            radius = if t < 0.55 { 2.0 } else { pick(t < 4.55, 66.0, 176.5) };
            oy = pick((1.9..4.55).contains(&t), 152.0, 180.0);
            level = lerp(60.0, -6.0, out5(ramp(t, 0.6, 2.2)));
            amp = 30.0 - 10.0 * ramp(t, 1.0, 2.5);
            power = 1.15 * ramp(t, 0.5, 1.1);
            speed = 5.0 - 3.0 * ramp(t, 1.0, 2.6);
        }
        let al = self.alerts.cover();
        if al > 0.001 && self.mode != Mode::Boot {
            pal = pal.mix(&self.alerts.palette(), al);
            level = lerp(level, self.alerts.level(), al);
            amp = lerp(amp, 15.0 + 10.0 * self.alerts.energy(), al);
            power = lerp(power, 0.8 + 0.2 * self.alerts.energy(), al);
            speed = lerp(speed, 0.9 + 1.6 * self.alerts.energy(), al);
            radius = lerp(radius, 176.5, al);
        }
        level -= 60.0 * self.burst;
        power += 0.6 * self.burst;
        self.level.to = level;
        self.amp.to = amp;
        self.power.to = power;
        self.radius.to = radius;
        self.orb_y.to = oy;
        self.dim.to = 1.0;
        self.level.step(dt);
        self.amp.step(dt);
        self.power.step(dt);
        self.radius.step(dt);
        self.orb_y.step(dt);
        self.slosh.step(dt);
        self.fluid.step(dt);
        self.dim.step(dt);
        self.pal = self.pal.mix(&pal, 1.0 - exp(-dt * 4.2));
        self.speed = lerp(self.speed, speed, 1.0 - exp(-dt * 3.0));
    }

    pub fn draw(&mut self, p: &mut Painter, env: &Env, dt: f32) {
        p.begin();
        p.video = None;
        let slots = self.slots();
        let last = slots.last();
        let boot = self.mode == Mode::Boot;
        {
            let o = &mut p.orb;
            o.phase += dt * self.speed;
            o.waves = *self.fluid.waves();
            o.flow = self.fluid.flow;
            let u = &mut o.u;
            u.cx = 180.0;
            if self.mode == Mode::Main {
                // A touch of parallax and overscroll stretch.
                u.cx -= (self.pan.x - self.pan.x.clamp(0.0, last)) * 60.0;
            }
            u.cy = self.orb_y.x;
            u.radius = self.radius.x.max(16.0);
            u.level = self.level.x;
            u.amp = self.amp.x + 9.0 * self.fluid.energy;
            // Never more than a lean: the waves do the rest.
            u.tilt = self.slosh.x * 0.34 / (1.0 + self.slosh.x.abs() * 2.4) + if boot { 0.28 * (1.0 - out5(ramp(self.mode_t, 0.5, 2.6))) } else { 0.0 };
            u.spread = 22.0;
            u.power = self.power.x.max(0.0);
            u.rim = if boot { ramp(self.mode_t, 0.45, 0.9) } else { 1.0 } + self.hold_vis * 0.5 + self.burst * 0.4;
            u.glow = if boot { 1.3 * ramp(self.mode_t, 0.5, 1.0) } else { 0.5 + self.hold_vis };
            u.dim = self.dim.x * (1.0 - smooth(self.fold));
            if boot && self.mode_t < 0.5 {
                u.dim = 0.0;
            }
            u.pal = self.pal;
        }

        if boot {
            self.draw_boot(p);
            return;
        }
        let fold = smooth(self.fold);
        p.push(0.0, 0.0, 1.0 - 0.14 * fold, (1.0 - fold) * (1.0 - fold));
        let cover = self.alerts.cover();
        let under = 1.0 - smooth(cover * 1.6);
        let now_menu = clamp01(self.menu_in.x);
        // Orb is irrelevant where the picture covers it.
        p.video = self.viewer.shot(slots.of(CAMERA) - self.pan.x, under * (1.0 - smooth(now_menu * 1.4)) * (1.0 - clamp01(self.hold_vis * 4.0) * 0.8));
        p.push(0.0, 0.0, 1.0 - 0.10 * cover, under);
        if now_menu < 0.995 {
            let k = 1.0 - now_menu;
            p.push(0.0, 0.0, 1.0 + 0.22 * now_menu, k * k);
            let time = self.t;
            for (i, page) in slots.all().iter().enumerate() {
                let off = i as f32 - self.pan.x;
                if off.abs() >= 0.98 {
                    continue;
                }
                let a = 1.0 - smooth(off.abs() * 1.25);
                p.push(off * 250.0, 0.0, 1.0 - 0.16 * off.abs(), a * (1.0 - clamp01(self.hold_vis * 7.0)));
                match *page {
                    STATUS => self.status.draw(p, env, &self.settings, &self.pal, self.intro, time, self.alerts.pending()),
                    JOG => self.jog.draw(p, env, &self.settings, self.intro, time),
                    TOOLS => self.tools.draw(p, env, self.pal.accent, self.intro),
                    FANS => self.fans.draw(p, env, self.intro),
                    SCALING => self.scaling.draw(p, env, self.intro),
                    VACUUM => self.vacuum.draw(p, env, self.intro),
                    ACTIONS => self.actions.draw(p, env, self.intro, time),
                    JOBS => self.jobs.draw(p, env, self.intro, time),
                    PROBE => self.probing.draw(p, env, &self.settings, self.intro),
                    _ => self.viewer.draw(p, env, self.pal.accent, self.intro, time),
                }
                p.pop();
            }
            self.draw_dots(p, slots.all().len());
            p.pop();
        }
        if now_menu > 0.005 {
            let k = now_menu;
            p.push(0.0, 0.0, 0.86 + 0.14 * self.menu_in.x, k * k);
            self.menu.draw(p, env, &self.settings, self.t);
            p.pop();
        }
        p.pop();
        self.draw_hold(p);
        self.alerts.draw(p, env);
        if self.burst > 0.02 {
            let r = 20.0 + 190.0 * out5(1.0 - self.burst);
            p.ring(180.0, 180.0, r, 1.0 + 5.0 * self.burst, SETTINGS.rim, self.burst * 0.8);
        }
        p.pop();
    }

    fn draw_dots(&self, p: &mut Painter, n: usize) {
        if n < 2 {
            return;
        }
        let a = out5(ramp(self.intro, 0.6, 1.0)) * (1.0 - clamp01(self.hold_vis * 7.0));
        for i in 0..n {
            let on = clamp01(1.0 - (i as f32 - self.pan.x).abs());
            let w = 5.0 + 13.0 * on;
            // The elongated pill follows the finger.
            let cx = 180.0 + (i as f32 - (n - 1) as f32 / 2.0) * 16.0;
            p.rrect(cx - w / 2.0, 334.0, w, 5.0, 2.5, INK, a * (0.28 + 0.62 * on));
        }
    }

    fn draw_hold(&self, p: &mut Painter) {
        let h = self.hold_vis;
        if h < 0.004 {
            return;
        }
        let a = clamp01(h * 8.0);
        p.arc(180.0, 180.0, 168.0, 5.0, 0.0, h, SETTINGS.b, SETTINGS.accent, a);
        let (sn, cs) = (sin1(h), sin1(h + 0.25));
        p.glow(180.0 + 168.0 * sn, 180.0 - 168.0 * cs, 30.0, SETTINGS.accent, 0.8 * a);
        p.circle(180.0 + 168.0 * sn, 180.0 - 168.0 * cs, 4.5, INK, a);
        let b = 6.0 * (1.0 - clamp01(h * 6.0));
        p.big(Face::Display, 180.0, 188.0, 34.0, Align::Center, b, INK, a, "Settings");
        let left = (HOLD_SECS * (1.0 - h)).ceil().max(1.0) as i32;
        p.text(Face::Body, 180.0, 216.0, Align::Center, MUTE, a, &format!("Keep holding · {left}"));
    }

    fn draw_boot(&self, p: &mut Painter) {
        let t = self.mode_t;
        let pal = &self.pal;
        // Ignition: a single point of light.
        let ig = ramp(t, 0.10, 0.5) * (1.0 - ramp(t, 0.55, 0.95));
        if ig > 0.0 {
            p.glow(180.0, 180.0, 30.0 + 70.0 * smooth(ramp(t, 0.1, 0.6)), pal.c, ig);
            p.glow(180.0, 180.0, 18.0, Rgb::WHITE, ig);
            p.circle(180.0, 180.0, 2.2 + 1.5 * sin1(t * 3.0), Rgb::WHITE, ig);
        }
        // Shockwaves
        for (s, amt) in [(0.55, 0.7), (0.72, 0.35)] {
            let w = ramp(t, s, s + 1.1);
            if w > 0.0 && w < 1.0 {
                p.ring(180.0, 180.0, 12.0 + 190.0 * out5(w), 0.6 + 3.0 * (1.0 - w), pal.rim, (1.0 - w) * amt);
            }
        }
        // Planet dial: ticks unfurl around the sphere.
        let out = out5(ramp(t, 4.45, 5.15));
        let cy = self.orb_y.x;
        for i in 0..72 {
            let f = i as f32 / 72.0;
            let k = back(ramp(t, 0.95 + f * 0.75, 1.5 + f * 0.75));
            if k <= 0.0 {
                continue;
            }
            let spin = 0.22 * out5(ramp(t, 0.9, 3.0)) + 0.1 * out;
            let a = f + spin;
            let (sn, cs) = (sin1(a), sin1(a + 0.25));
            let major = i % 6 == 0;
            let mj = major as i32 as f32;
            let r0 = 80.0 + 4.0 * (1.0 - k) + 110.0 * out;
            let r1 = r0 + (4.5 + 4.5 * mj) * k;
            let sweep = clamp01(1.0 - ((a - t * 0.55).rem_euclid(1.0)) * 4.0);
            let al = (0.28 + 0.37 * mj + 0.7 * sweep) * k.min(1.0) * (1.0 - out);
            let c = pal.rim.mix(Rgb::WHITE, sweep);
            p.tick_mark(180.0 + sn * r0, cy - cs * r0, 180.0 + sn * r1, cy - cs * r1, 1.3 + 0.5 * mj, c, al);
        }
        // Wordmark, letter by letter out of the blur.
        let word = "A Jog";
        let f = crate::font::font(Face::Display);
        let size = 34.0;
        let (track, k0) = (2.5, size / f.size);
        let total: f32 = word.chars().map(|c| f.glyph(f.glyph_or_box(c)).adv * k0 + track).sum::<f32>() - track;
        let mut x = 180.0 - total / 2.0;
        for (i, c) in word.chars().enumerate() {
            let adv = f.glyph(f.glyph_or_box(c)).adv * k0;
            let d = i as f32 * 0.07;
            let e = out5(ramp(t, 1.75 + d, 2.5 + d));
            let q = ramp(t, 4.3 + d * 0.4, 4.65 + d * 0.4);
            p.big_char(Face::Display, x + adv / 2.0 + (1.0 - e) * 10.0, 282.0 + 14.0 * (1.0 - e) - 14.0 * q * q, size,
                8.0 * (1.0 - e) + 8.0 * q, INK, e * (1.0 - q), c);
            x += adv + track;
        }
        // Below it, line by line: what, who, which version.
        let lines: [(Face, f32, Rgb, f32, &str); 3] =
            [(Face::Body, 307.0, MUTE, 0.95, "for Makera"), (Face::Caption, 324.0, MUTE, 0.75, "by chixxi"), (Face::Caption, 340.0, FAINT, 0.75, VERSION)];
        for (i, (face, y, c, a, txt)) in lines.into_iter().enumerate() {
            let d = i as f32 * 0.18;
            let e = out5(ramp(t, 2.2 + d, 2.9 + d)) * (1.0 - ramp(t, 4.25 + d * 0.3, 4.55 + d * 0.3));
            p.text(face, 180.0, y + 6.0 * (1.0 - e), Align::Center, c, e * a, txt);
        }
    }
}
