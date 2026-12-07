//! Line icons, drawn as vectors so they can scale and fade with everything else.
use crate::math::*;
use crate::raster::Painter;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Icon {
    None, Wifi, Mill, Clock, Sun, Move, Info, Lock, Check, Back, Close, Plus, Refresh, Trash,
    Delete, Shift, Power, Globe, Palette, Moon, Knob, Pulse, Link, Alert, Timer, Pause, Stop, Camera,
    Fan, Home, Layers, Flip, Tool, Gauge, Probe, Battery, Air,
}

/// `s` is the half-extent in px.
pub fn icon(p: &mut Painter, k: Icon, x: f32, y: f32, s: f32, c: Rgb, a: f32) {
    let w = (s * 0.17).max(1.4);
    let l = |p: &mut Painter, x0: f32, y0: f32, x1: f32, y1: f32| {
        p.line(x + x0 * s, y + y0 * s, x + x1 * s, y + y1 * s, w, c, a)
    };
    let arc = |p: &mut Painter, cx: f32, cy: f32, r: f32, a0: f32, len: f32| {
        p.arc(x + cx * s, y + cy * s, r * s, w, a0, len, c, c, a)
    };
    let dot = |p: &mut Painter, cx: f32, cy: f32, r: f32| p.circle(x + cx * s, y + cy * s, r * s, c, a);
    match k {
        Icon::None => {}
        Icon::Air => {
            // A swirl drawn in to the middle
            arc(p, 0.0, 0.0, 0.95, 0.05, 0.55);
            arc(p, 0.0, 0.0, 0.62, 0.55, 0.55);
            arc(p, 0.0, 0.0, 0.3, 0.1, 0.6);
            dot(p, 0.0, 0.0, 0.12);
        }
        Icon::Wifi => {
            dot(p, 0.0, 0.62, 0.15);
            for r in [0.55, 0.98, 1.42] {
                arc(p, 0.0, 0.62, r, -0.115, 0.23);
            }
        }
        Icon::Mill => {
            p.rrect_line(x - 0.55 * s, y - 0.95 * s, 1.1 * s, 0.75 * s, 0.22 * s, w, c, a);
            l(p, -0.25, -0.15, -0.25, 0.25);
            l(p, 0.25, -0.15, 0.25, 0.25);
            l(p, -0.25, 0.25, 0.0, 0.62);
            l(p, 0.25, 0.25, 0.0, 0.62);
            l(p, -0.95, 0.95, 0.95, 0.95);
        }
        Icon::Clock => {
            arc(p, 0.0, 0.0, 0.92, 0.0, 1.0);
            l(p, 0.0, 0.0, 0.0, -0.52);
            l(p, 0.0, 0.0, 0.38, 0.22);
        }
        Icon::Sun => {
            arc(p, 0.0, 0.0, 0.42, 0.0, 1.0);
            for i in 0..8 {
                let (sn, cs) = (sin1(i as f32 / 8.0), sin1(i as f32 / 8.0 + 0.25));
                l(p, sn * 0.72, cs * 0.72, sn, cs);
            }
        }
        Icon::Moon => {
            arc(p, 0.0, 0.0, 0.85, 0.30, 0.66);
            arc(p, 0.42, -0.38, 0.62, 0.36, 0.36);
        }
        Icon::Move => {
            l(p, -1.0, 0.0, 1.0, 0.0);
            l(p, 0.0, -1.0, 0.0, 1.0);
            for (dx, dy) in [(1.0f32, 0.0f32), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
                for q in [-1.0, 1.0] {
                    l(p, dx, dy, dx * 0.7 + dy * 0.3 * q, dy * 0.7 + dx * 0.3 * q);
                }
            }
        }
        Icon::Info => {
            arc(p, 0.0, 0.0, 0.92, 0.0, 1.0);
            dot(p, 0.0, -0.42, 0.13);
            l(p, 0.0, -0.05, 0.0, 0.45);
        }
        Icon::Lock => {
            p.rrect(x - 0.68 * s, y - 0.12 * s, 1.36 * s, 1.08 * s, 0.26 * s, c, a);
            arc(p, 0.0, -0.22, 0.42, -0.25, 0.5);
            l(p, -0.42, -0.22, -0.42, 0.0);
            l(p, 0.42, -0.22, 0.42, 0.0);
        }
        Icon::Check => {
            l(p, -0.72, 0.05, -0.2, 0.55);
            l(p, -0.2, 0.55, 0.75, -0.5);
        }
        Icon::Back => {
            l(p, 0.32, -0.68, -0.36, 0.0);
            l(p, -0.36, 0.0, 0.32, 0.68);
        }
        Icon::Close => {
            l(p, -0.55, -0.55, 0.55, 0.55);
            l(p, -0.55, 0.55, 0.55, -0.55);
        }
        Icon::Plus => {
            l(p, -0.75, 0.0, 0.75, 0.0);
            l(p, 0.0, -0.75, 0.0, 0.75);
        }
        Icon::Refresh => {
            arc(p, 0.0, 0.0, 0.8, 0.08, 0.78);
            l(p, 0.0, -0.8, 0.0, -0.8);
            l(p, -0.1, -0.82, -0.5, -1.0);
            l(p, -0.1, -0.82, -0.38, -0.42);
        }
        Icon::Trash => {
            l(p, -0.8, -0.6, 0.8, -0.6);
            l(p, -0.25, -0.9, 0.25, -0.9);
            p.rrect_line(x - 0.58 * s, y - 0.6 * s, 1.16 * s, 1.5 * s, 0.22 * s, w, c, a);
        }
        Icon::Delete => {
            l(p, -0.35, -0.6, 0.95, -0.6);
            l(p, 0.95, -0.6, 0.95, 0.6);
            l(p, 0.95, 0.6, -0.35, 0.6);
            l(p, -0.35, 0.6, -0.95, 0.0);
            l(p, -0.95, 0.0, -0.35, -0.6);
            l(p, 0.1, -0.22, 0.54, 0.22);
            l(p, 0.1, 0.22, 0.54, -0.22);
        }
        Icon::Shift => {
            l(p, 0.0, -0.8, -0.8, 0.05);
            l(p, 0.0, -0.8, 0.8, 0.05);
            l(p, -0.8, 0.05, -0.35, 0.05);
            l(p, 0.8, 0.05, 0.35, 0.05);
            l(p, -0.35, 0.05, -0.35, 0.75);
            l(p, 0.35, 0.05, 0.35, 0.75);
            l(p, -0.35, 0.75, 0.35, 0.75);
        }
        Icon::Power => {
            arc(p, 0.0, 0.08, 0.8, 0.1, 0.8);
            l(p, 0.0, -0.95, 0.0, -0.1);
        }
        Icon::Globe => {
            arc(p, 0.0, 0.0, 0.92, 0.0, 1.0);
            l(p, -0.92, 0.0, 0.92, 0.0);
            arc(p, -0.62, 0.0, 1.1, 0.10, 0.30);
            arc(p, 0.62, 0.0, 1.1, 0.60, 0.30);
        }
        Icon::Palette => {
            arc(p, 0.0, 0.0, 0.92, 0.0, 1.0);
            dot(p, -0.4, -0.2, 0.17);
            dot(p, 0.1, -0.45, 0.17);
            dot(p, 0.45, 0.0, 0.17);
            dot(p, 0.05, 0.45, 0.17);
        }
        Icon::Knob => {
            arc(p, 0.0, 0.0, 0.62, 0.0, 1.0);
            l(p, 0.0, -0.3, 0.0, -0.62);
            arc(p, 0.0, 0.0, 1.0, 0.62, 0.76);
        }
        Icon::Pulse => {
            l(p, -1.0, 0.0, -0.45, 0.0);
            l(p, -0.45, 0.0, -0.15, -0.7);
            l(p, -0.15, -0.7, 0.2, 0.7);
            l(p, 0.2, 0.7, 0.45, 0.0);
            l(p, 0.45, 0.0, 1.0, 0.0);
        }
        Icon::Link => {
            arc(p, -0.45, 0.0, 0.48, 0.5, 0.5);
            arc(p, 0.45, 0.0, 0.48, 0.0, 0.5);
            l(p, -0.35, 0.0, 0.35, 0.0);
        }
        Icon::Alert => {
            arc(p, 0.0, 0.0, 0.92, 0.0, 1.0);
            l(p, 0.0, -0.48, 0.0, 0.1);
            dot(p, 0.0, 0.45, 0.13);
        }
        Icon::Pause => {
            p.rrect(x - 0.6 * s, y - 0.75 * s, 0.4 * s, 1.5 * s, 0.14 * s, c, a);
            p.rrect(x + 0.2 * s, y - 0.75 * s, 0.4 * s, 1.5 * s, 0.14 * s, c, a);
        }
        Icon::Stop => p.rrect(x - 0.62 * s, y - 0.62 * s, 1.24 * s, 1.24 * s, 0.24 * s, c, a),
        Icon::Camera => {
            p.rrect_line(x - 0.95 * s, y - 0.6 * s, 1.9 * s, 1.35 * s, 0.35 * s, w, c, a);
            arc(p, 0.0, 0.08, 0.36, 0.0, 1.0);
            l(p, -0.3, -0.82, 0.3, -0.82);
        }
        Icon::Fan => {
            for i in 0..4 {
                let t = i as f32 / 4.0;
                let (s0, c0, s1, c1) = (sin1(t), sin1(t + 0.25), sin1(t + 0.09), sin1(t + 0.34));
                p.line(x + s0 * 0.22 * s, y - c0 * 0.22 * s, x + s1 * 0.80 * s, y - c1 * 0.80 * s, w * 2.4, c, a);
            }
            dot(p, 0.0, 0.0, 0.22);
        }
        Icon::Home => {
            l(p, -0.95, -0.02, 0.0, -0.88);
            l(p, 0.0, -0.88, 0.95, -0.02);
            l(p, -0.66, -0.20, -0.66, 0.82);
            l(p, 0.66, -0.20, 0.66, 0.82);
            l(p, -0.66, 0.82, 0.66, 0.82);
        }
        Icon::Layers => {
            p.rrect_line(x - 0.95 * s, y - 0.62 * s, 0.62 * s, 1.24 * s, 0.2 * s, w, c, 0.55 * a);
            p.rrect(x - 0.28 * s, y - 0.85 * s, 0.56 * s, 1.7 * s, 0.2 * s, c, a);
            p.rrect_line(x + 0.33 * s, y - 0.62 * s, 0.62 * s, 1.24 * s, 0.2 * s, w, c, 0.55 * a);
        }
        Icon::Flip => {
            for q in [-1.0, 1.0] {
                l(p, -0.85, -0.38 * q, 0.85, -0.38 * q);
                l(p, 0.85 * q, -0.38 * q, 0.45 * q, -0.38 * q - 0.36);
                l(p, 0.85 * q, -0.38 * q, 0.45 * q, -0.38 * q + 0.36);
            }
        }
        Icon::Tool => {
            p.rrect(x - 0.32 * s, y - 0.95 * s, 0.64 * s, 0.9 * s, 0.14 * s, c, a);
            l(p, -0.2, 0.0, -0.2, 0.55);
            l(p, 0.2, 0.0, 0.2, 0.55);
            l(p, -0.2, 0.55, 0.0, 0.92);
            l(p, 0.2, 0.55, 0.0, 0.92);
            l(p, -0.2, 0.42, 0.2, 0.14);
        }
        Icon::Probe => {
            p.rrect(x - 0.42 * s, y - 0.95 * s, 0.84 * s, 0.7 * s, 0.18 * s, c, a);
            l(p, 0.0, -0.25, 0.0, 0.45);
            dot(p, 0.0, 0.62, 0.22);
        }
        Icon::Battery => {
            p.rrect_line(x - 0.9 * s, y - 0.48 * s, 1.6 * s, 0.96 * s, 0.22 * s, w, c, a);
            p.rrect(x + 0.74 * s, y - 0.22 * s, 0.2 * s, 0.44 * s, 0.08 * s, c, a);
            p.rrect(x - 0.68 * s, y - 0.27 * s, 0.9 * s, 0.54 * s, 0.1 * s, c, a);
        }
        Icon::Gauge => {
            arc(p, 0.0, 0.15, 0.95, 0.66, 0.68);
            l(p, 0.0, 0.15, 0.42, -0.36);
            dot(p, 0.0, 0.15, 0.17);
        }
        Icon::Timer => {
            arc(p, 0.0, 0.1, 0.82, 0.0, 1.0);
            l(p, 0.0, 0.1, 0.35, -0.25);
            l(p, -0.25, -0.98, 0.25, -0.98);
        }
    }
}

/// Wi-Fi fan with per-bar strength.
pub fn wifi_bars(p: &mut Painter, x: f32, y: f32, s: f32, rssi: i8, c: Rgb, a: f32) {
    let w = (s * 0.2).max(1.5);
    let lv = if rssi >= -58 { 3 } else if rssi >= -68 { 2 } else if rssi >= -78 { 1 } else { 0 };
    p.circle(x, y + 0.62 * s, 0.17 * s, c, a);
    for (i, r) in [0.55, 0.98, 1.42].into_iter().enumerate() {
        let k = pick(i < lv, 1.0, 0.22);
        p.arc(x, y + 0.62 * s, r * s, w, -0.115, 0.23, c, c, a * k);
    }
}
