//! The camera screen. Turn to zoom, drag to look around, tap to reset.

use crate::app::Ctx;
use crate::camera::CamState;
use crate::env::*;
use crate::font::Face;
use crate::icons::*;
use crate::math::*;
use crate::raster::{Align, Painter, Shot};
use crate::theme::*;

pub struct Viewer {
    zoom: Spring,
    px: Spring,
    py: Spring,
    live: Spring,
    chrome: f32,
    spin: f32,
    pub wanted: bool,
    off_for: f32,
}
impl Default for Viewer {
    fn default() -> Self {
        Self::new()
    }
}
impl Viewer {
    pub fn new() -> Viewer {
        Viewer {
            zoom: Spring::new(1.0, 2.4, 0.85),
            px: Spring::new(0.0, 2.6, 0.9),
            py: Spring::new(0.0, 2.6, 0.9),
            live: Spring::new(0.0, 1.1, 1.0),
            chrome: 0.0,
            spin: 0.0,
            wanted: false,
            off_for: 99.0,
        }
    }
    /// Zoomed in, a drag looks around instead of changing page.
    pub fn captures(&self) -> bool {
        self.zoom.to > 1.05 && self.live.to > 0.5
    }
    /// Zooming or panning right now: wants every frame.
    pub fn busy(&self) -> bool {
        self.chrome > 0.0 || !self.px.still() || !self.py.still() || !self.zoom.still()
    }
    pub fn live(&self) -> f32 {
        clamp01(self.live.x)
    }
    pub fn knob(&mut self, n: i32, c: &mut Ctx) {
        let z = (self.zoom.to * 1.12f32.powi(n)).clamp(0.75, 3.5);
        // A gentle detent at the natural size.
        let z = if (z - 1.0).abs() < 0.055 { 1.0 } else { z };
        c.haptic(if z == self.zoom.to { Haptic::Reject } else { Haptic::Tick });
        self.zoom.to = z;
        self.chrome = 1.6;
        self.limit();
    }
    pub fn drag(&mut self, dx: f32, dy: f32) {
        let k = 480.0 / 360.0 / self.zoom.x;
        self.px.x -= dx * k;
        self.py.x -= dy * k;
        self.px.set(self.px.x);
        self.py.set(self.py.x);
        self.limit();
        self.px.x = self.px.x.clamp(-400.0, 400.0);
    }
    fn limit(&mut self) {
        // Keep at least the middle of the picture on screen.
        let half = 240.0 / self.zoom.to;
        let (mx, my) = ((320.0 - half * 0.8).max(0.0), (240.0 - half * 0.8).max(0.0));
        let on = pick(self.zoom.to > 1.05, 1.0, 0.0);
        self.px.to = self.px.to.clamp(-mx * on, mx * on);
        self.py.to = self.py.to.clamp(-my * on, my * on);
    }
    pub fn tap(&mut self, c: &mut Ctx) {
        self.chrome = 2.0;
        if self.zoom.to != 1.0 {
            self.zoom.to = 1.0;
            self.px.to = 0.0;
            self.py.to = 0.0;
            c.haptic(Haptic::Click);
        }
    }
    /// `near`: the page is on screen, or being dragged onto it.
    pub fn update(&mut self, dt: f32, near: bool, c: &mut Ctx) {
        self.off_for = if near { 0.0 } else { self.off_for + dt };
        // Linger a moment so a quick glance elsewhere does not reconnect.
        let want = self.off_for < 1.5;
        if want != self.wanted {
            self.wanted = want;
            c.act(Action::Camera(want));
            if !want {
                self.zoom.set(1.0);
                self.px.set(0.0);
                self.py.set(0.0);
            }
        }
        self.live.to = pick(want && c.env.camera.state == CamState::Live, 1.0, 0.0);
        for s in [&mut self.zoom, &mut self.px, &mut self.py, &mut self.live] {
            s.step(dt);
        }
        self.chrome = (self.chrome - dt).max(0.0);
        self.spin += dt;
    }

    /// The picture itself, behind everything else. `off` is the page offset.
    pub fn shot(&self, off: f32, a: f32) -> Option<Shot> {
        let a = a * self.live() * (1.0 - smooth(off.abs() * 1.2));
        (a > 0.01).then(|| Shot { alpha: a, dx: off * 250.0, zoom: self.zoom.x * (0.86 + 0.14 * self.live.x), x: self.px.x, y: self.py.x })
    }

    pub fn draw(&self, p: &mut Painter, env: &Env, accent: Rgb, intro: f32, time: f32) {
        let live = self.live();
        let idle = (1.0 - live) * out5(ramp(intro, 0.1, 0.8));
        // Glass edge
        if live > 0.01 {
            p.ring(180.0, 180.0, 177.0, 2.2, accent.mix(INK, 0.4), 0.55 * live);
        }
        if idle > 0.01 {
            let lost = env.camera.state == CamState::Lost;
            let c = if lost { FAINT.mix(INK, 0.25) } else { accent };
            p.glow(180.0, 150.0, 90.0, c, 0.3 * idle);
            for (r, sp, l) in [(46.0, 0.5, 0.30), (58.0, -0.33, 0.20), (70.0, 0.22, 0.12)] {
                let k = pick(lost, 0.25, 0.9);
                p.arc(180.0, 150.0, r, 2.6, time * sp, l + 0.08 * sin1(time * 0.4 + r), c.mix(PANEL, 0.6), c, k * idle);
            }
            icon(p, Icon::Camera, 180.0, 151.0, 20.0, INK, idle * if lost { 0.55 } else { 0.75 + 0.25 * sin1(time * 0.9) });
            let (t, s) = match (env.camera.state, env.machine.target.is_some()) {
                (_, false) => ("No machine", "Choose one in settings"),
                (CamState::Lost, _) => ("No picture", "Trying again"),
                _ => ("Camera", "Connecting"),
            };
            p.big(Face::Display, 180.0, 258.0, 31.0, Align::Center, 7.0 * (1.0 - idle), INK, idle, t);
            p.text(Face::Body, 180.0, 286.0, Align::Center, MUTE, idle, s);
        }
        if live > 0.01 {
            let a = live * out5(ramp(intro, 0.2, 0.9));
            let b = 0.6 + 0.4 * sin1(time * 0.8);
            p.rrect(146.0, 26.0, 68.0, 26.0, 13.0, Rgb::hex(0x05060a), 0.55 * a);
            p.glow(161.0, 39.0, 13.0, BAD, b * a);
            p.circle(161.0, 39.0, 3.8, BAD, a);
            p.text_tr(Face::Caption, 189.0, 44.0, Align::Center, 1.0, INK, a, "LIVE");
            // Zoom scale on the bezel
            let z = clamp01(self.chrome * 2.0) * live;
            if z > 0.01 {
                let f = ((self.zoom.x.max(0.01) / 0.75).ln() / (3.5f32 / 0.75).ln()).clamp(0.0, 1.0);
                p.arc(180.0, 180.0, 168.0, 5.0, 0.17, 0.16, INK, INK, 0.18 * z);
                p.arc(180.0, 180.0, 168.0, 5.0, 0.17, (0.16 * f).max(0.001), accent, INK, z);
                p.rrect(150.0, 300.0, 60.0, 28.0, 14.0, Rgb::hex(0x05060a), 0.6 * z);
                p.text(Face::Body, 180.0, 320.0, Align::Center, INK, z, &format!("{:.1}×", self.zoom.x));
            }
        }
    }
}
