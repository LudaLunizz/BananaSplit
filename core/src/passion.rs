//! Passion Fruit: a round tone pad on every input strip.
//!
//! One point inside a circle shapes a voice without touching the EQ bands:
//!
//! * **Left ↔ right: warm ↔ bright.** A tilt: a low shelf at 250 Hz and a
//!   high shelf at 5 kHz move by the same amount in opposite directions,
//!   up to ±[`TILT_DB`] at the edge.
//! * **Up: presence and a light echo.** A bell at 3 kHz rises up to
//!   +[`PRESENCE_UP_DB`], and a short, dark echo fades in up to
//!   [`ECHO_MAX`] (-14 dB).
//! * **Down: softer, closer.** The same bell dips up to -[`PRESENCE_DOWN_DB`];
//!   no echo.
//!
//! The centre is neutral. The point is kept inside the unit circle: a point
//! outside is pulled back onto the edge along its own direction.
//!
//! The tone half reuses the strip EQ's filters ([`crate::eq::EqRt`]), so it
//! glides and cross-fades like the EQ does and passes bit for bit while flat
//! or off. The echo is a feedback delay with a one-pole low-pass in the loop,
//! its level ramped over each cycle. Its line is allocated once, in
//! [`PassionRt::new`], for the longest delay at [`MAX_RATE`]; the audio
//! thread never allocates.
//!
//! This is BananaSplit's own design. The mapping is a starting point to be
//! judged by ear, not a copy of another mixer's panel.

use crate::engine::AtomicF32;
use crate::eq::{BANDS, Band, DEFAULT_BANDS, EqParams, EqRt, Kind, clean};
use crate::util::ramp;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// Shelf gain at the left or right edge, dB.
pub const TILT_DB: f32 = 6.0;
/// Presence bell gain at the top, dB.
pub const PRESENCE_UP_DB: f32 = 5.0;
/// Presence bell cut at the bottom, dB.
pub const PRESENCE_DOWN_DB: f32 = 4.0;
/// Echo level at the top (linear, about -14 dB).
pub const ECHO_MAX: f32 = 0.2;
/// Echo delay, ms.
pub const ECHO_MS: f32 = 90.0;
/// Echo feedback (each repeat about -9 dB below the last).
pub const ECHO_FEEDBACK: f32 = 0.35;
/// Low-pass in the echo loop, Hz: every repeat gets darker.
pub const ECHO_DAMP_HZ: f32 = 3500.0;
/// The highest sample rate the echo line is sized for; above it the delay gets shorter.
pub const MAX_RATE: u32 = 192_000;

const LOW_HZ: f32 = 250.0;
const HIGH_HZ: f32 = 5000.0;
const PRESENCE_HZ: f32 = 3000.0;
const LINE: usize = (ECHO_MS as usize) * (MAX_RATE as usize) / 1000;

/// The pad as the config and the UIs see it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PassionSettings {
    /// Whether the pad shapes the sound at all.
    pub on: bool,
    /// -1 (warm) .. +1 (bright).
    pub x: f32,
    /// -1 (soft) .. +1 (presence and echo).
    pub y: f32,
}

impl Default for PassionSettings {
    fn default() -> Self {
        PassionSettings { on: false, x: 0.0, y: 0.0 }
    }
}

impl PassionSettings {
    /// The same settings with the point inside the unit circle (non-finite → 0,
    /// outside → pulled onto the edge) and rounded to 0.01.
    pub fn sanitized(self) -> Self {
        let fin = |v: f32| if v.is_finite() { v } else { 0.0 };
        let (mut x, mut y) = (fin(self.x), fin(self.y));
        let r = (x * x + y * y).sqrt(); // not hypot: hypotf needs glibc 2.35, the package targets 2.34
        if r > 1.0 {
            x /= r;
            y /= r;
        }
        let round = |v: f32| (v * 100.0).round() / 100.0;
        PassionSettings { on: self.on, x: round(x), y: round(y) }
    }

    /// Config value: `on|off X Y`, e.g. `on -0.30 0.45`.
    pub fn to_config(&self) -> String {
        format!("{} {:.2} {:.2}", if self.on { "on" } else { "off" }, self.x, self.y)
    }

    /// Parse a config value written by [`Self::to_config`]; the point is sanitized.
    ///
    /// # Errors
    ///
    /// Returns a message when the value is not `on|off X Y` with two numbers.
    pub fn parse(v: &str) -> Result<Self, String> {
        let bad = || format!("bad passion value {v:?} (expected on|off X Y, e.g. on -0.30 0.45)");
        let mut it = v.split_whitespace();
        let on = match it.next().map(str::to_ascii_lowercase).as_deref() {
            Some("on" | "true") => true,
            Some("off" | "false") => false,
            _ => return Err(bad()),
        };
        let mut num = || it.next().and_then(|t| t.parse::<f32>().ok()).filter(|f| f.is_finite()).ok_or_else(bad);
        let (x, y) = (num()?, num()?);
        if it.next().is_some() {
            return Err(bad());
        }
        Ok(PassionSettings { on, x, y }.sanitized())
    }

    /// The tone bands for this point: low shelf, presence bell, high shelf;
    /// the other three bands are off.
    pub fn bands(&self) -> [Band; BANDS] {
        let s = self.sanitized();
        let presence = if s.y > 0.0 { s.y * PRESENCE_UP_DB } else { s.y * PRESENCE_DOWN_DB };
        let mut b = DEFAULT_BANDS.map(|d| Band { on: false, ..d });
        b[0] = Band { on: true, kind: Kind::LowShelf, freq: LOW_HZ, gain_db: -s.x * TILT_DB, q: 0.71 };
        b[1] = Band { on: true, kind: Kind::Bell, freq: PRESENCE_HZ, gain_db: presence, q: 1.0 };
        b[2] = Band { on: true, kind: Kind::HighShelf, freq: HIGH_HZ, gain_db: s.x * TILT_DB, q: 0.71 };
        b
    }

    /// Echo level for this point, 0 .. [`ECHO_MAX`] (only the upper half has echo).
    pub fn echo(&self) -> f32 {
        let s = self.sanitized();
        if s.on { s.y.max(0.0) * ECHO_MAX } else { 0.0 }
    }
}

/// One strip's pad, shared between the control threads and the audio thread.
#[derive(Debug, Default)]
pub struct PassionParams {
    on: AtomicBool,
    x: AtomicF32,
    y: AtomicF32,
    /// The tone half, worked out from the point by [`Self::apply`].
    tone: EqParams,
    /// The echo level, worked out from the point by [`Self::apply`].
    echo: AtomicF32,
}

impl PassionParams {
    /// Set the pad (sanitized). Control threads only: it works out the bands here
    /// so the audio thread only reads them.
    pub fn apply(&self, s: &PassionSettings) {
        let s = s.sanitized();
        self.x.store(s.x);
        self.y.store(s.y);
        self.tone.store_bands(&s.bands());
        self.echo.store(s.echo());
        self.tone.on.store(s.on, Relaxed);
        self.on.store(s.on, Relaxed);
    }

    /// The pad now.
    pub fn settings(&self) -> PassionSettings {
        PassionSettings { on: self.on.load(Relaxed), x: self.x.load(), y: self.y.load() }
    }
}

/// The audio thread's half of one strip's pad.
#[derive(Debug)]
pub struct PassionRt {
    tone: EqRt,
    /// Left line, then right line, each [`LINE`] long.
    line: Box<[f32]>,
    pos: usize,
    /// Delay in samples at the current rate (≤ LINE).
    len: usize,
    damp: f32,
    lp: [f32; 2],
    /// Echo level reached at the end of the last cycle.
    wet: f32,
    /// The line may hold sound (cleared once the echo has faded out).
    dirty: bool,
}

impl PassionRt {
    /// Allocates the echo line; call it off the audio thread.
    pub fn new(sample_rate: u32) -> Self {
        let mut p = PassionRt {
            tone: EqRt::new(sample_rate),
            line: vec![0.0; 2 * LINE].into_boxed_slice(),
            pos: 0,
            len: 1,
            damp: 0.0,
            lp: [0.0; 2],
            wet: 0.0,
            dirty: false,
        };
        p.set_sample_rate(sample_rate);
        p
    }

    /// Re-tune for `sample_rate`. No allocation; clears the echo.
    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        let sr = sample_rate.max(8000) as f32;
        self.tone.set_sample_rate(sample_rate);
        self.len = ((ECHO_MS * 0.001 * sr) as usize).clamp(1, LINE);
        self.damp = 1.0 - (-2.0 * std::f32::consts::PI * ECHO_DAMP_HZ / sr).exp();
        self.clear(LINE);
    }

    /// Empty the first `upto` samples of each side's line (all a delay of
    /// `len` uses; the whole line after a rate change).
    fn clear(&mut self, upto: usize) {
        let (ll, rl) = self.line.split_at_mut(LINE);
        ll[..upto].fill(0.0);
        rl[..upto].fill(0.0);
        self.lp = [0.0; 2];
        self.pos = 0;
        self.dirty = false;
    }

    /// A silent cycle: jump to the settings at once (nothing can be heard).
    /// The echo is emptied too, so an unmute never replays old sound.
    pub fn reset(&mut self, p: &PassionParams) {
        self.tone.reset(&p.tone);
        self.wet = target(p);
        if self.dirty {
            self.clear(self.len); // (the line is sized for 192 kHz: at 48 kHz a quarter is used)
        }
    }

    /// Shape one cycle in place. Real-time safe.
    pub fn process(&mut self, p: &PassionParams, l: &mut [f32], r: &mut [f32]) {
        self.tone.process(&p.tone, l, r);
        let t = target(p);
        if t == 0.0 && self.wet == 0.0 {
            if self.dirty {
                self.clear(self.len);
            }
            return;
        }
        self.dirty = true;
        let (w0, n, len, a) = (self.wet, l.len().min(r.len()), self.len, self.damp);
        let (ll, rl) = self.line.split_at_mut(LINE);
        for i in 0..n {
            let w = ramp(w0, t, i, n);
            let pos = self.pos;
            for (c, (x, line)) in [(&mut l[i], &mut *ll), (&mut r[i], &mut *rl)].into_iter().enumerate() {
                let d = line[pos];
                self.lp[c] = clean(self.lp[c] + a * (d - self.lp[c]));
                line[pos] = clean(*x + ECHO_FEEDBACK * self.lp[c]);
                *x += w * d;
            }
            self.pos = if pos + 1 >= len { 0 } else { pos + 1 };
        }
        self.wet = t;
    }
}

fn target(p: &PassionParams) -> f32 {
    if p.on.load(Relaxed) { p.echo.load().clamp(0.0, ECHO_MAX) } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(on: bool, x: f32, y: f32) -> PassionParams {
        let p = PassionParams::default();
        p.apply(&PassionSettings { on, x, y });
        p
    }

    #[test]
    fn point_stays_in_the_circle() {
        let s = PassionSettings { on: true, x: 3.0, y: 4.0 }.sanitized();
        assert_eq!((s.x, s.y), (0.6, 0.8));
        let s = PassionSettings { on: true, x: f32::NAN, y: -0.5 }.sanitized();
        assert_eq!((s.x, s.y), (0.0, -0.5));
    }

    #[test]
    fn config_round_trip() {
        let s = PassionSettings { on: true, x: -0.3, y: 0.45 };
        assert_eq!(s.to_config(), "on -0.30 0.45");
        assert_eq!(PassionSettings::parse(&s.to_config()).unwrap(), s);
        assert_eq!(PassionSettings::parse("off 0 0").unwrap(), PassionSettings::default());
        for bad in ["", "on", "on 1", "maybe 0 0", "on 0 0 0", "on nan 0", "on x 0"] {
            assert!(PassionSettings::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn axes_map_to_tone_and_echo() {
        let warm = PassionSettings { on: true, x: -1.0, y: 0.0 }.bands();
        assert_eq!((warm[0].gain_db, warm[2].gain_db), (TILT_DB, -TILT_DB));
        let up = PassionSettings { on: true, x: 0.0, y: 1.0 };
        assert_eq!((up.bands()[1].gain_db, up.echo()), (PRESENCE_UP_DB, ECHO_MAX));
        let down = PassionSettings { on: true, x: 0.0, y: -1.0 };
        assert_eq!((down.bands()[1].gain_db, down.echo()), (-PRESENCE_DOWN_DB, 0.0));
        assert!(PassionSettings::default().bands()[3..].iter().all(|b| !b.on));
    }

    #[test]
    fn off_or_centre_passes_bit_for_bit() {
        for p in [set(false, 0.7, 0.7), set(true, 0.0, 0.0)] {
            let mut rt = PassionRt::new(48_000);
            let x: Vec<f32> = (0..256).map(|i| (i as f32 * 0.05).sin() * 0.5).collect();
            let (mut l, mut r) = (x.clone(), x.clone());
            rt.process(&p, &mut l, &mut r);
            assert_eq!(l, x);
            assert_eq!(r, x);
        }
    }

    #[test]
    fn top_echoes_after_the_delay_and_dies_away() {
        let p = set(true, 0.0, 1.0);
        let mut rt = PassionRt::new(48_000);
        rt.reset(&p); // start at full echo
        let delay = (ECHO_MS * 48.0) as usize;
        let mut l = vec![0.0f32; 512];
        l[0] = 1.0;
        let mut out = Vec::new();
        for _ in 0..40 {
            let mut r = l.clone();
            rt.process(&p, &mut l, &mut r);
            out.extend_from_slice(&l);
            l.fill(0.0);
        }
        let echo = out[delay - 50..delay + 200].iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!(echo > 0.01 && echo < ECHO_MAX * 1.5, "first repeat {echo} (the presence boost is echoed too)");
        assert!(out[1..delay - 50].iter().all(|v| v.abs() < 0.5), "nothing before the repeat but the bell's ring");
        let tail = out[out.len() - 512..].iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!(tail < 1e-3, "tail {tail}");
        assert!(out.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn echo_line_is_cleared_after_it_fades() {
        let p = set(true, 0.0, 1.0);
        let mut rt = PassionRt::new(48_000);
        let mut l = vec![0.5f32; 256];
        let mut r = l.clone();
        rt.process(&p, &mut l, &mut r);
        p.apply(&PassionSettings { on: true, x: 0.0, y: 0.0 });
        let (mut l, mut r) = (vec![0.0f32; 256], vec![0.0f32; 256]);
        rt.process(&p, &mut l, &mut r); // ramps out
        rt.process(&p, &mut l, &mut r); // idle: clears
        assert!(rt.line.iter().all(|&v| v == 0.0));
    }

    #[test]
    fn a_silent_cycle_empties_the_echo() {
        // A mute (or another strip's solo) must not keep old sound for the unmute.
        let p = set(true, 0.0, 1.0);
        let mut rt = PassionRt::new(48_000);
        let (mut l, mut r) = (vec![0.5f32; 512], vec![0.5f32; 512]);
        rt.process(&p, &mut l, &mut r);
        rt.reset(&p);
        for _ in 0..20 {
            let (mut l, mut r) = (vec![0.0f32; 512], vec![0.0f32; 512]);
            rt.process(&p, &mut l, &mut r);
            assert!(l.iter().chain(&r).all(|&v| v == 0.0), "old sound came back");
        }
    }
}
