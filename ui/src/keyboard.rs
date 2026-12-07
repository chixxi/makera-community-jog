//! Touch keyboard shaped for the round panel.
//!
//! Press, slide to correct, release to type. The bubble above the finger shows
//! what will be entered. The knob changes layers.

use crate::font::Face;
use crate::icons::*;
use crate::math::*;
use crate::raster::{Align, Painter};
use crate::theme::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Event {
    None,
    Key,
    Submit,
    Cancel,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum K {
    Ch(char),
    Shift,
    Del,
    Layer,
    Space,
    Go,
    Cancel,
    Peek,
}

#[derive(Clone, Copy, Debug)]
struct Key {
    k: K,
    x: f32,
    y: f32,
    w: f32,
}

const LAYERS: [[&str; 3]; 4] = [
    ["qwertyuiop", "asdfghjkl", "zxcvbnm"],
    ["QWERTYUIOP", "ASDFGHJKL", "ZXCVBNM"],
    ["1234567890", "-/:;()$&@", ".,?!'\"_"],
    ["[]{}#%^*+=", "\\|~<>`€£¥", ".,?!'\"_"],
];
const KH: f32 = 42.0;
const Y0: f32 = 152.0;

pub struct Keyboard {
    pub text: String,
    prompt: String,
    secret: bool,
    peek: bool,
    layer: usize,
    prev_layer: usize,
    lt: f32,
    hot: Option<Key>,
    bubble: Spring,
    last: f32,
    shake: Spring,
    caret: f32,
    grow: f32,
}
impl Default for Keyboard {
    fn default() -> Self {
        Self::new()
    }
}

impl Keyboard {
    pub fn new() -> Keyboard {
        Keyboard {
            text: String::new(),
            prompt: String::new(),
            secret: false,
            peek: true,
            layer: 0,
            prev_layer: 0,
            lt: 1.0,
            hot: None,
            bubble: Spring::new(0.0, 5.0, 0.6),
            last: 9.0,
            shake: Spring::new(0.0, 6.0, 0.2),
            caret: 0.0,
            grow: 0.0,
        }
    }
    pub fn start(&mut self, prompt: &str, secret: bool) {
        *self = Keyboard { prompt: prompt.into(), secret, ..Keyboard::new() };
    }
    pub fn reject(&mut self) {
        self.shake.v += 60.0;
    }
    fn set_layer(&mut self, l: usize) {
        if l != self.layer {
            self.prev_layer = self.layer;
            self.layer = l;
            self.lt = 0.0;
        }
    }
    pub fn knob(&mut self, n: i32) {
        let l = (self.layer as i32 + n.signum()).rem_euclid(4) as usize;
        self.set_layer(l);
    }

    fn keys(layer: usize) -> Vec<Key> {
        let mut v = Vec::with_capacity(36);
        let row = |v: &mut Vec<Key>, s: &str, y: f32, w: f32| {
            let n = s.chars().count() as f32;
            for (i, c) in s.chars().enumerate() {
                v.push(Key { k: K::Ch(c), x: 180.0 + (i as f32 - (n - 1.0) / 2.0) * w, y, w });
            }
        };
        let l = LAYERS[layer];
        row(&mut v, l[0], Y0, 34.0);
        row(&mut v, l[1], Y0 + KH, 34.5);
        row(&mut v, l[2], Y0 + KH * 2.0, 34.0);
        let y = Y0 + KH * 2.0;
        v.push(Key { k: K::Shift, x: 37.0, y, w: 46.0 });
        v.push(Key { k: K::Del, x: 323.0, y, w: 46.0 });
        let y = Y0 + KH * 3.0;
        v.push(Key { k: K::Layer, x: 82.0, y, w: 56.0 });
        v.push(Key { k: K::Space, x: 166.0, y, w: 104.0 });
        v.push(Key { k: K::Go, x: 254.0, y, w: 66.0 });
        v
    }
    fn hit(&self, x: f32, y: f32) -> Option<Key> {
        if y < 60.0 && (130.0..230.0).contains(&x) {
            return Some(Key { k: K::Cancel, x: 180.0, y: 34.0, w: 40.0 });
        }
        if (90.0..128.0).contains(&y) && x > 262.0 {
            return Some(Key { k: K::Peek, x: 292.0, y: 108.0, w: 40.0 });
        }
        if y < Y0 - KH * 0.62 {
            return None;
        }
        Self::keys(self.layer)
            .into_iter()
            .map(|k| {
                let ox = ((x - k.x).abs() - k.w * 0.5).max(0.0);
                let oy = ((y - k.y).abs() - KH * 0.5).max(0.0);
                // Ties (inside the key) resolve to the nearest centre.
                (ox * ox + oy * oy + (x - k.x).abs() * 0.01, k)
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .filter(|b| b.0 < 30.0 * 30.0)
            .map(|b| b.1)
    }
    pub fn down(&mut self, x: f32, y: f32) {
        self.hot = self.hit(x, y);
        self.bubble.set(0.3);
        self.bubble.to = 1.0;
    }
    pub fn moved(&mut self, x: f32, y: f32) {
        if self.hot.is_some() {
            let h = self.hit(x, y);
            if h.map(|k| k.k) != self.hot.map(|k| k.k) {
                self.bubble.x = 0.8;
            }
            self.hot = h;
        }
    }
    pub fn up(&mut self, x: f32, y: f32) -> Event {
        let k = self.hit(x, y).filter(|_| self.hot.is_some());
        self.hot = None;
        self.bubble.to = 0.0;
        let Some(k) = k else { return Event::None };
        match k.k {
            K::Ch(c) => {
                if self.text.len() + c.len_utf8() <= 63 {
                    self.text.push(c);
                    self.last = 0.0;
                    self.grow = 1.0;
                }
                if self.layer == 1 {
                    self.set_layer(0);
                }
            }
            K::Space => {
                self.text.push(' ');
                self.last = 0.0;
            }
            K::Del => {
                self.text.pop();
                self.last = 9.0;
            }
            K::Shift => {
                let l = [1, 0, 3, 2][self.layer];
                self.set_layer(l);
            }
            K::Layer => {
                let l = if self.layer < 2 { 2 } else { 0 };
                self.set_layer(l);
            }
            K::Peek => self.peek = !self.peek,
            K::Go => return Event::Submit,
            K::Cancel => return Event::Cancel,
        }
        Event::Key
    }
    pub fn update(&mut self, dt: f32) {
        self.lt = (self.lt + dt / 0.22).min(1.0);
        self.bubble.step(dt);
        self.shake.step(dt);
        self.last += dt;
        self.caret += dt;
        self.grow *= exp(-dt * 9.0);
    }

    pub fn draw(&self, p: &mut Painter) {
        icon(p, Icon::Close, 180.0, 34.0, 9.0, INK, 0.6);
        p.text_fit(Face::Caption, 180.0, 72.0, Align::Center, 200.0, MUTE, 1.0, &self.prompt);
        // Field
        let sx = self.shake.x;
        let col = if sx.abs() > 0.5 { BAD } else { SETTINGS.accent };
        p.rrect(62.0 + sx, 84.0, 236.0, 42.0, 21.0, PANEL.mix(col, 0.12), 0.9);
        p.rrect_line(62.0 + sx, 84.0, 236.0, 42.0, 21.0, 1.3, col, 0.4 + 0.5 * self.grow);
        let hide = self.secret && !self.peek;
        let n = self.text.chars().count();
        let shown: String = self.text.chars().enumerate().map(|(i, c)| if hide && !(i + 1 == n && self.last < 0.9) { '•' } else { c }).collect();
        let f = crate::font::font(Face::Title);
        let room = pick(self.secret, 186.0, 204.0);
        let mut t = shown.as_str();
        while f.width(t, false, 0.0) > room {
            t = &t[t.chars().next().map_or(0, char::len_utf8)..];
        }
        if t.is_empty() {
            p.text(Face::Body, 80.0 + sx, 111.0, Align::Left, FAINT.mix(INK, 0.15), 1.0, if self.secret { "Password" } else { "Name" });
        }
        let w = p.text(Face::Title, 80.0 + sx, 112.0, Align::Left, INK, 1.0, t);
        let blink = 0.5 + 0.5 * sin1(self.caret * 0.9);
        p.line(83.0 + w + sx, 95.0, 83.0 + w + sx, 115.0, 2.0, SETTINGS.accent, blink);
        if self.secret {
            let ic = pick(self.peek, 1.0, 0.4);
            p.arc(277.0 + sx, 112.0, 11.0, 1.8, -0.14, 0.28, INK, INK, ic);
            p.arc(277.0 + sx, 98.0, 11.0, 1.8, 0.36, 0.28, INK, INK, ic);
            p.circle(277.0 + sx, 105.0, 3.0, INK, ic);
        }
        // Keys: layers slide past each other.
        let t = out5(self.lt);
        if t < 1.0 {
            self.draw_keys(p, self.prev_layer, (1.0 - t) * (1.0 - t), -10.0 * t);
        }
        self.draw_keys(p, self.layer, t, 10.0 * (1.0 - t));
        for (i, _) in LAYERS.iter().enumerate() {
            let on = pick(i == self.layer, 1.0, 0.25);
            p.circle(162.0 + 12.0 * i as f32, 316.0, 2.4, INK, on);
        }
        // Magnifier
        let b = self.bubble.x;
        if let (Some(k), true) = (self.hot, b > 0.02) {
            if let K::Ch(c) = k.k {
                let (bx, by) = (k.x.clamp(44.0, 316.0), k.y - 46.0);
                let r = 26.0 * b;
                p.glow(bx, by, r * 1.8, SETTINGS.accent, 0.5);
                p.circle(bx, by, r, SETTINGS.accent.mix(INK, 0.2), 1.0);
                if b > 0.5 {
                    p.text(Face::Head, bx, by + 9.0, Align::Center, Rgb::hex(0x0c0818), 1.0, &c.to_string());
                }
            }
        }
    }

    fn draw_keys(&self, p: &mut Painter, layer: usize, a: f32, dy: f32) {
        for k in Self::keys(layer) {
            let hot = self.hot.is_some_and(|h| h.k == k.k);
            let y = k.y + if matches!(k.k, K::Ch(_)) { dy } else { 0.0 };
            let base = pick(hot, 0.35, 0.0);
            match k.k {
                K::Ch(c) => {
                    p.rrect(k.x - k.w / 2.0 + 1.5, y - 18.5, k.w - 3.0, 37.0, 10.0, INK, (0.075 + base) * a);
                    p.text(Face::Title, k.x, y + 7.0, Align::Center, INK, a, &c.to_string());
                }
                K::Shift => {
                    p.rrect(k.x - 21.0, y - 18.5, 42.0, 37.0, 12.0, INK, (0.13 + base + pick(layer == 1, 0.3, 0.0)) * a);
                    if layer < 2 {
                        icon(p, Icon::Shift, k.x, y, 8.5, INK, a);
                    } else {
                        p.text(Face::Caption, k.x, y + 5.0, Align::Center, INK, a, if layer == 2 { "#+=" } else { "123" });
                    }
                }
                K::Del => {
                    p.rrect(k.x - 21.0, y - 18.5, 42.0, 37.0, 12.0, INK, (0.13 + base) * a);
                    icon(p, Icon::Delete, k.x, y, 9.5, INK, a);
                }
                K::Layer => {
                    p.rrect(k.x - 26.0, y - 18.5, 52.0, 37.0, 18.0, INK, (0.13 + base) * a);
                    p.text(Face::Caption, k.x, y + 5.0, Align::Center, INK, a, if layer < 2 { "123" } else { "abc" });
                }
                K::Space => p.rrect(k.x - 50.0, y - 18.5, 100.0, 37.0, 18.0, INK, (0.09 + base) * a),
                K::Go => {
                    p.rrect(k.x - 32.0, y - 18.5, 64.0, 37.0, 18.0, SETTINGS.accent.mix(INK, 0.15 + base), a);
                    p.text(Face::Body, k.x, y + 6.0, Align::Center, Rgb::hex(0x0c0818), a, if self.secret { "Join" } else { "Next" });
                }
                _ => {}
            }
        }
    }
}
