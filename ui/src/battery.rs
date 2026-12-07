//! The battery, if there is one.
//!
//! The board divides its 5 V rail in half into GPIO1. On USB that reads about
//! 5 V; on the battery version, unplugged, it reads the cell itself.

use crate::math::*;

/// A lithium cell at rest, volts to percent.
const CURVE: [(f32, f32); 11] = [
    (3.30, 0.0),
    (3.50, 6.0),
    (3.60, 14.0),
    (3.65, 22.0),
    (3.70, 32.0),
    (3.75, 42.0),
    (3.80, 52.0),
    (3.90, 65.0),
    (4.00, 78.0),
    (4.10, 90.0),
    (4.18, 100.0),
];

pub fn percent(v: f32) -> f32 {
    if v <= CURVE[0].0 {
        return 0.0;
    }
    for w in CURVE.windows(2) {
        let ((a, pa), (b, pb)) = (w[0], w[1]);
        if v <= b {
            return lerp(pa, pb, (v - a) / (b - a));
        }
    }
    100.0
}

/// What the rail says about the power.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Source {
    /// Running on the cell, at this voltage
    Cell(f32),
    /// USB (or a charger) is in
    External,
    /// Nothing sensible: no divider, or a reading out of range
    Unknown,
}
pub fn source(rail: Option<f32>) -> Source {
    match rail {
        Some(v) if (2.9..=4.45).contains(&v) => Source::Cell(v),
        Some(v) if (4.55..=5.6).contains(&v) => Source::External,
        _ => Source::Unknown,
    }
}

#[derive(Default)]
pub struct Gauge {
    /// A cell has been seen since start
    pub seen: bool,
    pub source: Option<Source>,
    shown: Option<f32>,
    /// Shown percent, steady: a cell's voltage wobbles with the load
    pub percent: f32,
}

impl Gauge {
    pub fn update(&mut self, rail: Option<f32>, dt: f32) {
        let s = source(rail);
        if let Source::Cell(v) = s {
            self.seen = true;
            let p = percent(v);
            // Quick at first, then very slow.
            self.shown = Some(match self.shown {
                None => p,
                Some(x) => lerp(x, p, 1.0 - exp(-dt / 20.0)),
            });
            self.percent = self.shown.unwrap_or(0.0);
        }
        self.source = Some(s);
    }
    /// Whether it belongs on screen. `mode`: 0 auto, 1 always, 2 never.
    pub fn visible(&self, mode: u8) -> bool {
        match mode {
            1 => true,
            2 => false,
            _ => self.seen,
        }
    }
    pub fn charging(&self) -> bool {
        self.source == Some(Source::External)
    }
    pub fn known(&self) -> bool {
        self.shown.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_shows_only_after_a_cell_was_seen() {
        let mut g = Gauge::default();
        for _ in 0..100 {
            g.update(Some(5.02), 0.5);
        }
        assert!(!g.visible(0) && g.visible(1) && !g.visible(2) && g.charging());
        g.update(Some(3.95), 0.5);
        assert!(g.visible(0) && !g.charging());
        assert!((g.percent - 71.5).abs() < 0.5, "{}", g.percent);
        // Plugged in again: still shown, now charging
        g.update(Some(5.0), 0.5);
        assert!(g.visible(0) && g.charging());
        assert!(g.visible(0));
        g.update(None, 0.5);
        assert!(g.visible(0), "a bad reading does not hide it");
        assert_eq!((percent(3.0), percent(4.3)), (0.0, 100.0));
    }
}
