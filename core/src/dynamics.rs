//! Noise gate and compressor on every input strip (and the settings of the
//! hum remover and noise suppressor that run before them, see [`crate::cleanup`],
//! and of the ducker and clip guard that run after the fader, see
//! [`DuckRt`] and [`crate::limiter`]).
//!
//! Both work on one gain per strip, the same for left and right (stereo
//! linked), worked out from the louder side after mono and the input gain.
//! They sit before the EQ, so their thresholds read the level the GAIN knob
//! sets, and the EQ shapes what is left.
//!
//! * **Gate.** Opens when the level goes over its threshold (fading in over
//!   the attack time), stays open while it stays above a point 4 dB lower
//!   (so it does not chatter on a level near the threshold), then waits the
//!   hold time and fades down to its range over the release time. A range of
//!   -80 dB closes it fully; -10 dB only turns the background down.
//! * **Compressor.** Feed-forward, peak detecting, with a soft knee: above
//!   the threshold the level rises only 1/ratio as fast. The gain reduction
//!   follows the level with the attack time and lets go with the release time
//!   (smoothed in dB, so it never pumps unevenly); the make-up gain is added
//!   after it.
//!
//! Real-time behaviour (see [`DynRt::process`]):
//! * **Transparent when off.** With both off and settled, the signal passes
//!   bit for bit and nothing is computed.
//! * **Click-free.** Switching either one off, or moving the make-up gain,
//!   glides over 10 ms; switching one on, and every other setting, acts
//!   through the attack and release smoothing.
//! * **No added latency** (no look-ahead) and **real-time safe**: no
//!   allocation, locks or syscalls; parameters are atomics read once per
//!   cycle; the state never becomes non-finite.

use crate::engine::{AtomicF32, NUM_STRIPS};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering::Relaxed};

/// One setting: config key, name for people, unit, range, default.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spec {
    /// Key of the setting in the config file (for example `gate_threshold`).
    pub key: &'static str,
    /// Name for people.
    pub label: &'static str,
    /// Unit shown next to the value: `dB`, `ms` or `:1`.
    pub unit: &'static str,
    /// Lowest value, in `unit`.
    pub min: f32,
    /// Highest value, in `unit`.
    pub max: f32,
    /// Default value, in `unit`.
    pub def: f32,
}

const fn spec(key: &'static str, label: &'static str, unit: &'static str, min: f32, max: f32, def: f32) -> Spec {
    Spec { key, label, unit, min, max, def }
}

/// Number of gate settings, the length of [`GATE`].
pub const GATE_N: usize = 5;
/// Index of the gate threshold (dB) in [`GATE`] and [`DynSettings::gate`].
pub const G_THRESHOLD: usize = 0;
/// Index of the gate range (dB), how far a closed gate turns the signal down.
pub const G_RANGE: usize = 1;
/// Index of the gate attack time (ms).
pub const G_ATTACK: usize = 2;
/// Index of the gate hold time (ms).
pub const G_HOLD: usize = 3;
/// Index of the gate release time (ms).
pub const G_RELEASE: usize = 4;

/// The gate's settings, in this order everywhere (config, GUI protocol).
pub const GATE: [Spec; GATE_N] = [
    spec("gate_threshold", "Threshold", "dB", -80.0, 0.0, -50.0),
    spec("gate_range", "Range", "dB", -80.0, 0.0, -80.0),
    spec("gate_attack", "Attack", "ms", 0.1, 50.0, 1.0),
    spec("gate_hold", "Hold", "ms", 0.0, 2000.0, 100.0),
    spec("gate_release", "Release", "ms", 5.0, 4000.0, 200.0),
];

/// Number of compressor settings, the length of [`COMP`].
pub const COMP_N: usize = 6;
/// Index of the compressor threshold (dB) in [`COMP`] and [`DynSettings::comp`].
pub const C_THRESHOLD: usize = 0;
/// Index of the compressor ratio (`:1`).
pub const C_RATIO: usize = 1;
/// Index of the compressor knee width (dB).
pub const C_KNEE: usize = 2;
/// Index of the compressor attack time (ms).
pub const C_ATTACK: usize = 3;
/// Index of the compressor release time (ms).
pub const C_RELEASE: usize = 4;
/// Index of the compressor make-up gain (dB).
pub const C_MAKEUP: usize = 5;

/// The compressor's settings, in this order everywhere.
pub const COMP: [Spec; COMP_N] = [
    spec("comp_threshold", "Threshold", "dB", -60.0, 0.0, -18.0),
    spec("comp_ratio", "Ratio", ":1", 1.0, 20.0, 3.0),
    spec("comp_knee", "Knee", "dB", 0.0, 24.0, 6.0),
    spec("comp_attack", "Attack", "ms", 0.1, 200.0, 10.0),
    spec("comp_release", "Release", "ms", 10.0, 4000.0, 150.0),
    spec("comp_makeup", "Make-up", "dB", 0.0, 24.0, 0.0),
];

/// Number of noise suppressor settings, the length of [`DENOISE`].
pub const DENOISE_N: usize = 1;
/// Index of the noise suppressor amount (%) in [`DENOISE`] and [`DynSettings::denoise`].
pub const D_AMOUNT: usize = 0;

/// The noise suppressor's settings (see [`crate::cleanup`]).
pub const DENOISE: [Spec; DENOISE_N] = [spec("denoise_amount", "Amount", "%", 0.0, 100.0, 100.0)];

/// Number of ducker settings, the length of [`DUCK`].
pub const DUCK_N: usize = 6;
/// Index of the ducker's key strip (1 to 8): the strip whose sound turns this one down.
pub const K_KEY: usize = 0;
/// Index of the ducker threshold (dB): the key strip's level that starts the ducking.
pub const K_THRESHOLD: usize = 1;
/// Index of the ducker depth (dB): how far the strip is turned down.
pub const K_DEPTH: usize = 2;
/// Index of the ducker attack time (ms): how fast it goes down.
pub const K_ATTACK: usize = 3;
/// Index of the ducker hold time (ms): how long it stays down after the key goes quiet.
pub const K_HOLD: usize = 4;
/// Index of the ducker release time (ms): how fast it comes back.
pub const K_RELEASE: usize = 5;

/// The ducker's settings, in this order everywhere.
pub const DUCK: [Spec; DUCK_N] = [
    spec("duck_key", "Key strip", "", 1.0, NUM_STRIPS as f32, 1.0),
    spec("duck_threshold", "Threshold", "dB", -80.0, 0.0, -40.0),
    spec("duck_depth", "Depth", "dB", -60.0, 0.0, -15.0),
    spec("duck_attack", "Attack", "ms", 1.0, 1000.0, 30.0),
    spec("duck_hold", "Hold", "ms", 0.0, 3000.0, 300.0),
    spec("duck_release", "Release", "ms", 10.0, 5000.0, 800.0),
];

/// Number of clip guard settings, the length of [`GUARD`].
pub const GUARD_N: usize = 1;
/// Index of the clip guard's ceiling (dBFS).
pub const CG_CEILING: usize = 0;

/// The clip guard's settings: nothing leaves the strip above the ceiling.
pub const GUARD: [Spec; GUARD_N] = [spec("clipguard_ceiling", "Ceiling", "dB", -24.0, 0.0, -1.0)];

/// The ducker's key strip (index 0..7) from its setting (1 to 8, rounded and clamped).
#[inline]
pub fn duck_key_index(v: f32) -> usize {
    (DUCK[K_KEY].clamp(v).round() as usize).clamp(1, NUM_STRIPS) - 1
}

/// Mains frequencies the hum remover takes (0 = off).
pub const HUM_CHOICES: [u16; 3] = [0, 50, 60];

/// A hum setting from the config or a command: `off`/`0`, `50` or `60`.
///
/// # Errors
///
/// Returns a message naming the accepted values for anything else.
pub fn parse_hum(v: &str) -> Result<u16, String> {
    match v.trim().to_ascii_lowercase().as_str() {
        "off" | "0" => Ok(0),
        "50" => Ok(50),
        "60" => Ok(60),
        o => Err(format!("hum must be off, 50 or 60, got {o:?}")),
    }
}

/// How far below its threshold the gate closes again.
pub const GATE_HYSTERESIS_DB: f32 = 4.0;

/// Settings are stored rounded to 0.1.
pub fn round(v: f32) -> f32 {
    (v * 10.0).round() / 10.0
}

impl Spec {
    /// In range and rounded; a non-finite value becomes the default.
    pub fn clamp(&self, v: f32) -> f32 {
        if v.is_finite() { round(v.clamp(self.min, self.max)) } else { self.def }
    }

    /// A config value: a number in range (a typo must not silently become
    /// something else).
    ///
    /// # Errors
    ///
    /// Returns a message naming the setting when `v` (trimmed) is not a
    /// number, or is not finite or lies outside `min..=max`.
    pub fn parse(&self, v: &str) -> Result<f32, String> {
        let s = v.trim();
        let x: f32 = s.parse().map_err(|_| format!("{} must be a number, got {s:?}", self.key))?;
        if !x.is_finite() || x < self.min || x > self.max {
            return Err(format!("{} {s} is out of range ({} to {} {})", self.key, self.min, self.max, self.unit));
        }
        Ok(round(x))
    }
}

/// One strip's gate and compressor as stored in the config file.
#[derive(Debug, Clone, PartialEq)]
pub struct DynSettings {
    /// Whether the gate is on.
    pub gate_on: bool,
    /// The gate's settings in the order of [`GATE`], in each setting's own unit.
    pub gate: [f32; GATE_N],
    /// Whether the compressor is on.
    pub comp_on: bool,
    /// The compressor's settings in the order of [`COMP`], in each setting's own unit.
    pub comp: [f32; COMP_N],
    /// Hum remover: mains frequency in Hz (50 or 60), 0 = off.
    pub hum: u16,
    /// Whether the noise suppressor is on.
    pub denoise_on: bool,
    /// The noise suppressor's settings in the order of [`DENOISE`].
    pub denoise: [f32; DENOISE_N],
    /// Whether the ducker is on.
    pub duck_on: bool,
    /// The ducker's settings in the order of [`DUCK`].
    pub duck: [f32; DUCK_N],
    /// Whether the clip guard is on.
    pub guard_on: bool,
    /// The clip guard's settings in the order of [`GUARD`].
    pub guard: [f32; GUARD_N],
}

impl Default for DynSettings {
    fn default() -> Self {
        DynSettings {
            gate_on: false,
            gate: GATE.map(|s| s.def),
            comp_on: false,
            comp: COMP.map(|s| s.def),
            hum: 0,
            denoise_on: false,
            denoise: DENOISE.map(|s| s.def),
            duck_on: false,
            duck: DUCK.map(|s| s.def),
            guard_on: false,
            guard: GUARD.map(|s| s.def),
        }
    }
}

/// One strip's gate and compressor, shared with the audio thread.
#[derive(Debug)]
pub struct DynParams {
    /// Whether the gate is on.
    pub gate_on: AtomicBool,
    /// The gate's settings in the order of [`GATE`], in each setting's own unit.
    pub gate: [AtomicF32; GATE_N],
    /// Whether the compressor is on.
    pub comp_on: AtomicBool,
    /// The compressor's settings in the order of [`COMP`], in each setting's own unit.
    pub comp: [AtomicF32; COMP_N],
    /// The gate's gain in the last cycle at its lowest, dB (0 = open).
    pub gate_gr: AtomicF32,
    /// The compressor's gain reduction in the last cycle at its deepest,
    /// dB (0 = none; the make-up gain is not counted).
    pub comp_gr: AtomicF32,
    /// Hum remover: mains frequency in Hz (50 or 60), 0 = off.
    pub hum: AtomicU16,
    /// Whether the noise suppressor is on.
    pub denoise_on: AtomicBool,
    /// The noise suppressor's settings in the order of [`DENOISE`].
    pub denoise: [AtomicF32; DENOISE_N],
    /// How much the noise suppressor turned the strip down in the last cycle, dB (0 = nothing, or off).
    pub denoise_gr: AtomicF32,
    /// Whether the ducker is on.
    pub duck_on: AtomicBool,
    /// The ducker's settings in the order of [`DUCK`].
    pub duck: [AtomicF32; DUCK_N],
    /// How far the ducker turned the strip down in the last cycle at its deepest, dB (0 = not at all).
    pub duck_gr: AtomicF32,
    /// Whether the clip guard is on.
    pub guard_on: AtomicBool,
    /// The clip guard's settings in the order of [`GUARD`].
    pub guard: [AtomicF32; GUARD_N],
    /// How far the clip guard turned the strip down lately, dB (≥ 0, falls back slowly like the bus limiter's).
    pub guard_gr: AtomicF32,
}

impl Default for DynParams {
    fn default() -> Self {
        DynParams {
            gate_on: AtomicBool::new(false),
            gate: GATE.map(|s| AtomicF32::new(s.def)),
            comp_on: AtomicBool::new(false),
            comp: COMP.map(|s| AtomicF32::new(s.def)),
            gate_gr: AtomicF32::new(0.0),
            comp_gr: AtomicF32::new(0.0),
            hum: AtomicU16::new(0),
            denoise_on: AtomicBool::new(false),
            denoise: DENOISE.map(|s| AtomicF32::new(s.def)),
            denoise_gr: AtomicF32::new(0.0),
            duck_on: AtomicBool::new(false),
            duck: DUCK.map(|s| AtomicF32::new(s.def)),
            duck_gr: AtomicF32::new(0.0),
            guard_on: AtomicBool::new(false),
            guard: GUARD.map(|s| AtomicF32::new(s.def)),
            guard_gr: AtomicF32::new(0.0),
        }
    }
}

impl DynParams {
    /// The current settings as a plain value. Lock-free; the fields are read one by one.
    pub fn settings(&self) -> DynSettings {
        DynSettings {
            gate_on: self.gate_on.load(Relaxed),
            gate: std::array::from_fn(|i| self.gate[i].load()),
            comp_on: self.comp_on.load(Relaxed),
            comp: std::array::from_fn(|i| self.comp[i].load()),
            hum: self.hum.load(Relaxed),
            denoise_on: self.denoise_on.load(Relaxed),
            denoise: std::array::from_fn(|i| self.denoise[i].load()),
            duck_on: self.duck_on.load(Relaxed),
            duck: std::array::from_fn(|i| self.duck[i].load()),
            guard_on: self.guard_on.load(Relaxed),
            guard: std::array::from_fn(|i| self.guard[i].load()),
        }
    }

    /// Set every setting and both switches from `s`.
    ///
    /// Each value is first passed through [`Spec::clamp`], so it ends up in range and rounded to 0.1; a non-finite value becomes the setting's default.
    pub fn apply(&self, s: &DynSettings) {
        for (i, a) in self.gate.iter().enumerate() {
            a.store(GATE[i].clamp(s.gate[i]));
        }
        for (i, a) in self.comp.iter().enumerate() {
            a.store(COMP[i].clamp(s.comp[i]));
        }
        for (i, a) in self.denoise.iter().enumerate() {
            a.store(DENOISE[i].clamp(s.denoise[i]));
        }
        for (i, a) in self.duck.iter().enumerate() {
            a.store(DUCK[i].clamp(s.duck[i]));
        }
        for (i, a) in self.guard.iter().enumerate() {
            a.store(GUARD[i].clamp(s.guard[i]));
        }
        self.hum.store(if HUM_CHOICES.contains(&s.hum) { s.hum } else { 0 }, Relaxed);
        self.gate_on.store(s.gate_on, Relaxed);
        self.comp_on.store(s.comp_on, Relaxed);
        self.denoise_on.store(s.denoise_on, Relaxed);
        self.duck_on.store(s.duck_on, Relaxed);
        self.guard_on.store(s.guard_on, Relaxed);
    }

    /// Every setting back to its default; the on/off switches stay.
    pub fn reset_settings(&self) {
        for (a, s) in self.gate.iter().zip(&GATE) {
            a.store(s.def);
        }
        for (a, s) in self.comp.iter().zip(&COMP) {
            a.store(s.def);
        }
        for (a, s) in self.denoise.iter().zip(&DENOISE) {
            a.store(s.def);
        }
        for (a, s) in self.duck.iter().zip(&DUCK) {
            a.store(s.def);
        }
        for (a, s) in self.guard.iter().zip(&GUARD) {
            a.store(s.def);
        }
    }
}

// ---------------------------------------------------------------------------
// Signal processing
// ---------------------------------------------------------------------------

/// Length of the on/off and make-up glides.
const FADE_S: f32 = 0.010;
/// Release of the gate's level detector (between two peaks of a low note).
const GATE_DETECT_S: f32 = 0.020;
/// Release of the compressor's level detector. Without it the gain follows the
/// rectified waveform of a low note (60 Hz measured -22 to -44 dB THD).
const COMP_DETECT_S: f32 = 0.020;
/// Level the detectors treat as silence.
const FLOOR: f32 = 1e-9;

#[inline(always)]
fn db_to_gain(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

#[inline(always)]
fn to_db(x: f32) -> f32 {
    20.0 * x.max(FLOOR).log10()
}

/// One-pole coefficient for time constant `secs`.
#[inline]
fn coef(secs: f32, sr: f32) -> f32 {
    if secs <= 0.0 { 0.0 } else { (-1.0 / (secs * sr)).exp() }
}

/// Static curve of the compressor: gain change in dB (≤ 0) for a level `x`
/// in dB, with a soft knee of width `knee` around the threshold `t`.
#[inline]
pub fn comp_curve(x: f32, t: f32, ratio: f32, knee: f32) -> f32 {
    let over = x - t;
    let slope = 1.0 / ratio.max(1.0) - 1.0;
    if 2.0 * over <= -knee {
        0.0
    } else if knee > 0.0 && 2.0 * over < knee {
        let k = over + knee / 2.0;
        slope * k * k / (2.0 * knee)
    } else {
        slope * over
    }
}

/// Linear level at or below which [`comp_curve`] is exactly 0, so the
/// logarithm can be skipped. It sits 0.01 dB inside the bottom of the knee:
/// about 1000 times the rounding of `log10f`, so no sample at the edge can
/// come out differently from working the curve out.
#[inline]
fn knee_floor(t: f32, knee: f32) -> f32 {
    db_to_gain(t - knee / 2.0 - 0.01)
}

#[inline(always)]
fn finite_or(v: f32, fallback: f32) -> f32 {
    if v.is_finite() { v } else { fallback }
}

/// Per strip state of the audio thread.
#[derive(Debug, Clone)]
pub struct DynRt {
    sr: f32,
    /// Gate gain, linear (1 = open).
    gate_g: f32,
    /// Gate level detector, linear.
    gate_env: f32,
    gate_open: bool,
    /// Samples of hold left.
    hold_left: u32,
    /// Compressor level detector, linear (instant attack, `COMP_DETECT_S` release).
    comp_env: f32,
    /// Compressor gain change, dB (≤ 0).
    comp_db: f32,
    /// Make-up gain now, dB (glides to the setting, or to 0 when off).
    makeup: f32,
}

impl DynRt {
    /// State for a strip at sample rate `sample_rate` (Hz), with the gate open and nothing reduced.
    pub fn new(sample_rate: u32) -> DynRt {
        let mut d = DynRt {
            sr: 48_000.0,
            gate_g: 1.0,
            gate_env: 0.0,
            gate_open: false,
            hold_left: 0,
            comp_env: 0.0,
            comp_db: 0.0,
            makeup: 0.0,
        };
        d.set_sample_rate(sample_rate);
        d
    }

    /// Set the sample rate in Hz, which the time settings are converted with.
    ///
    /// Rates below 8000 Hz are treated as 8000 Hz.
    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        self.sr = sample_rate.max(8000) as f32;
    }

    /// Settled with both off: the signal passes untouched.
    #[inline]
    /// The gate's detector and open state back to a new one's (the gate is off).
    fn forget_gate(&mut self) {
        self.gate_open = false;
        self.gate_env = 0.0;
        self.hold_left = 0;
    }

    fn idle(&self) -> bool {
        self.gate_g == 1.0 && self.comp_db == 0.0 && self.makeup == 0.0
    }

    /// Jump to the settings with no glides (the strip was silent, so
    /// nothing can be heard): a gate that is on starts closed.
    pub fn reset(&mut self, p: &DynParams) {
        let gate_on = p.gate_on.load(Relaxed);
        let comp_on = p.comp_on.load(Relaxed);
        self.gate_g = if gate_on { db_to_gain(GATE[G_RANGE].clamp(p.gate[G_RANGE].load())) } else { 1.0 };
        self.gate_env = 0.0;
        self.gate_open = false;
        self.hold_left = 0;
        self.comp_env = 0.0;
        self.comp_db = 0.0;
        self.makeup = if comp_on { COMP[C_MAKEUP].clamp(p.comp[C_MAKEUP].load()) } else { 0.0 };
        p.gate_gr.store(if gate_on { to_db(self.gate_g) } else { 0.0 });
        p.comp_gr.store(0.0);
    }

    /// Gate and compress one cycle of a stereo strip in place. `trim` is
    /// the strip's input gain (linear), applied later with the fader: the
    /// detectors read the level as if it were already applied.
    pub fn process(&mut self, p: &DynParams, l: &mut [f32], r: &mut [f32], trim: f32) {
        let n = l.len().min(r.len());
        let gate_on = p.gate_on.load(Relaxed);
        let comp_on = p.comp_on.load(Relaxed);
        if !gate_on && !comp_on && self.idle() {
            self.forget_gate();
            p.gate_gr.store(0.0);
            p.comp_gr.store(0.0);
            return;
        }
        let sr = self.sr;
        let gs: [f32; GATE_N] = std::array::from_fn(|i| GATE[i].clamp(p.gate[i].load()));
        let cs: [f32; COMP_N] = std::array::from_fn(|i| COMP[i].clamp(p.comp[i].load()));

        // gate
        let open_at = db_to_gain(gs[G_THRESHOLD]);
        let close_at = db_to_gain(gs[G_THRESHOLD] - GATE_HYSTERESIS_DB);
        let range = db_to_gain(gs[G_RANGE]);
        let g_att = coef(gs[G_ATTACK] / 1000.0, sr);
        let g_rel = coef(gs[G_RELEASE] / 1000.0, sr);
        let hold = (gs[G_HOLD] / 1000.0 * sr) as u32;
        let detect = coef(GATE_DETECT_S, sr);
        let fade = coef(FADE_S, sr);
        // compressor
        let (t, ratio, knee) = (cs[C_THRESHOLD], cs[C_RATIO], cs[C_KNEE]);
        let c_att = coef(cs[C_ATTACK] / 1000.0, sr);
        let c_rel = coef(cs[C_RELEASE] / 1000.0, sr);
        let c_detect = coef(COMP_DETECT_S, sr);
        let makeup_target = if comp_on { cs[C_MAKEUP] } else { 0.0 };
        let trim = finite_or(trim, 1.0).abs();
        let knee_floor = knee_floor(t, knee);
        // The last gain worked out from dB, reused while the dB value stays put.
        let (mut last_db, mut last_g) = (0.0f32, 1.0f32);

        let (mut gate_min, mut comp_min) = (1.0f32, 0.0f32);
        for i in 0..n {
            // (capped: a huge but finite sample times the input gain would be inf,
            // and inf in the dB smoother turns the gain into NaN)
            let x = (l[i].abs().max(r[i].abs()) * trim).min(f32::MAX);

            // ---- gate: target gain, then a glide towards it
            let target = if gate_on {
                self.gate_env = x.max(self.gate_env * detect);
                if self.gate_env >= open_at {
                    self.gate_open = true;
                    self.hold_left = hold;
                } else if self.gate_open && self.gate_env < close_at {
                    if self.hold_left > 0 {
                        self.hold_left -= 1;
                    } else {
                        self.gate_open = false;
                    }
                } else if self.gate_open {
                    self.hold_left = hold;
                }
                if self.gate_open { 1.0 } else { range }
            } else {
                // off: the detector and the open state are forgotten, so the gate
                // switched on again starts closed as a new one does
                self.forget_gate();
                1.0
            };
            if self.gate_g != target {
                let a = if !gate_on {
                    fade
                } else if target > self.gate_g {
                    g_att
                } else {
                    g_rel
                };
                self.gate_g = target + (self.gate_g - target) * a;
                // (1e-5 is -0.0001 dB; closer, f32 steps near 1.0 can stall the glide)
                if (self.gate_g - target).abs() < 1e-5 {
                    self.gate_g = target;
                }
            }
            gate_min = gate_min.min(self.gate_g);

            // ---- compressor: gain change in dB, smoothed
            let want = if comp_on {
                self.comp_env = x.max(self.comp_env * c_detect);
                if self.comp_env > knee_floor { comp_curve(to_db(self.comp_env), t, ratio, knee) } else { 0.0 }
            } else {
                self.comp_env = 0.0;
                0.0
            };
            if self.comp_db != want {
                let a = if !comp_on {
                    fade
                } else if want < self.comp_db {
                    c_att
                } else {
                    c_rel
                };
                self.comp_db = want + (self.comp_db - want) * a;
                if (self.comp_db - want).abs() < 1e-4 {
                    self.comp_db = want;
                }
            }
            comp_min = comp_min.min(self.comp_db);
            if self.makeup != makeup_target {
                self.makeup = makeup_target + (self.makeup - makeup_target) * fade;
                if (self.makeup - makeup_target).abs() < 1e-4 {
                    self.makeup = makeup_target;
                }
            }

            let db = self.comp_db + self.makeup;
            let g = if db == 0.0 {
                self.gate_g
            } else {
                if db != last_db {
                    (last_db, last_g) = (db, db_to_gain(db));
                }
                self.gate_g * last_g
            };
            l[i] *= g;
            r[i] *= g;
        }
        // never let a bad value stick
        self.gate_g = finite_or(self.gate_g, 1.0).clamp(0.0, 1.0);
        self.gate_env = finite_or(self.gate_env, 0.0).min(f32::MAX);
        // On digital silence the detector decays into the subnormal range and
        // then rounds back to itself forever (slow maths on x86): flush it,
        // like eq.rs clean() does.
        if self.gate_env < 1e-20 {
            self.gate_env = 0.0;
        }
        self.comp_env = finite_or(self.comp_env, 0.0).min(f32::MAX);
        if self.comp_env < 1e-20 {
            self.comp_env = 0.0;
        }
        self.comp_db = finite_or(self.comp_db, 0.0).min(0.0);
        self.makeup = finite_or(self.makeup, 0.0);
        p.gate_gr.store(to_db(gate_min).max(-120.0));
        p.comp_gr.store(comp_min.max(-120.0));
    }

    /// True if the gate or the compressor is (or is gliding) in the path.
    pub fn active(&self) -> bool {
        !self.idle()
    }
}

/// How far below its threshold the ducker's key counts as quiet again.
pub const DUCK_HYSTERESIS_DB: f32 = 3.0;

/// The audio thread's half of one strip's ducker.
///
/// It turns its strip down while another strip (the key, usually the
/// microphone) is above a threshold: music under the voice. The key's level
/// is read after that strip's fader and mute, in the same cycle, so a muted
/// microphone never ducks anything and the ducker adds no latency.
///
/// * **Smooth.** The gain moves in dB: down to the depth over the attack
///   time, and after the key has been quiet for the hold time back up over
///   the release time. Speech pauses shorter than the hold leave it down.
/// * **Transparent when off.** Off and settled, the signal passes bit for
///   bit and nothing is computed; switched off while down, it comes back
///   over the release time (never in one step).
/// * **Real-time safe**: no allocation, locks or syscalls.
#[derive(Debug, Clone)]
pub struct DuckRt {
    sr: f32,
    /// Gain change now, dB (≤ 0).
    db: f32,
    /// Key level detector, linear.
    env: f32,
    /// Whether the key counts as sounding.
    keyed: bool,
    /// Samples of hold left.
    hold_left: u32,
}

impl DuckRt {
    /// A ducker at sample rate `sample_rate` (Hz), not ducking.
    pub fn new(sample_rate: u32) -> DuckRt {
        DuckRt { sr: sample_rate.max(8000) as f32, db: 0.0, env: 0.0, keyed: false, hold_left: 0 }
    }

    /// Set the sample rate in Hz (below 8000 Hz counts as 8000).
    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        self.sr = sample_rate.max(8000) as f32;
    }

    /// True while the ducker turns (or is gliding back from turning) its strip down.
    pub fn active(&self) -> bool {
        self.db != 0.0
    }

    /// Back to not ducking with no glide (the strip was silent).
    pub fn reset(&mut self, p: &DynParams) {
        self.db = 0.0;
        self.env = 0.0;
        self.keyed = false;
        self.hold_left = 0;
        p.duck_gr.store(0.0);
    }

    /// Duck one cycle of a stereo strip in place. `key` is the key strip's
    /// signal of this cycle (`None`: the key is silent, muted, or the strip
    /// itself), left and right, as long as `l`/`r` or longer.
    pub fn process(&mut self, p: &DynParams, key: Option<(&[f32], &[f32])>, l: &mut [f32], r: &mut [f32]) {
        let n = l.len().min(r.len());
        let mut g = [1.0f32; 256];
        let mut i0 = 0;
        loop {
            let len = 256.min(n - i0);
            let k = key.map(|(kl, kr)| (kl.get(i0..).unwrap_or(&[]), kr.get(i0..).unwrap_or(&[])));
            if self.gains(p, k, &mut g[..len]) {
                for i in 0..len {
                    l[i0 + i] *= g[i];
                    r[i0 + i] *= g[i];
                }
            }
            i0 += len;
            if i0 >= n {
                break;
            }
        }
    }

    /// Work out the strip's gain for each sample of `g` (linear, 1 = not
    /// ducked) from the key's signal, without touching the strip. Returns
    /// false when nothing is ducked this cycle (then `g` holds only 1.0 or
    /// was not touched, and the strip passes bit for bit). The engine uses this so every
    /// ducker reads its key before any strip is ducked.
    pub fn gains(&mut self, p: &DynParams, key: Option<(&[f32], &[f32])>, g: &mut [f32]) -> bool {
        let n = g.len();
        let on = p.duck_on.load(Relaxed);
        if !on && self.db == 0.0 {
            self.env = 0.0;
            self.keyed = false;
            self.hold_left = 0;
            p.duck_gr.store(0.0);
            return false;
        }
        let ks: [f32; DUCK_N] = std::array::from_fn(|i| DUCK[i].clamp(p.duck[i].load()));
        let sr = self.sr;
        let open_at = db_to_gain(ks[K_THRESHOLD]);
        let close_at = db_to_gain(ks[K_THRESHOLD] - DUCK_HYSTERESIS_DB);
        let depth = ks[K_DEPTH];
        let att = coef(ks[K_ATTACK] / 1000.0, sr);
        let rel = coef(ks[K_RELEASE] / 1000.0, sr);
        let hold = (ks[K_HOLD] / 1000.0 * sr) as u32;
        let detect = coef(GATE_DETECT_S, sr);
        let key = key.filter(|(kl, kr)| kl.len() >= n && kr.len() >= n);
        let (mut last_db, mut last_g) = (0.0f32, 1.0f32);
        let mut deepest = 0.0f32;
        for i in 0..n {
            let x = match key {
                Some((kl, kr)) if on => finite_or(kl[i].abs().max(kr[i].abs()), 0.0).min(f32::MAX),
                _ => 0.0,
            };
            self.env = x.max(self.env * detect);
            if on && self.env >= open_at {
                self.keyed = true;
                self.hold_left = hold;
            } else if self.keyed && (!on || self.env < close_at) {
                if on && self.hold_left > 0 {
                    self.hold_left -= 1;
                } else {
                    self.keyed = false;
                }
            } else if self.keyed {
                self.hold_left = hold;
            }
            let want = if self.keyed { depth } else { 0.0 };
            if self.db != want {
                let a = if want < self.db { att } else { rel };
                self.db = want + (self.db - want) * a;
                if (self.db - want).abs() < 1e-4 {
                    self.db = want;
                }
            }
            deepest = deepest.min(self.db);
            if self.db != last_db {
                (last_db, last_g) = (self.db, db_to_gain(self.db));
            }
            g[i] = last_g;
        }
        self.db = finite_or(self.db, 0.0).clamp(-120.0, 0.0);
        self.env = finite_or(self.env, 0.0).min(f32::MAX);
        if self.env < 1e-20 {
            self.env = 0.0;
        }
        p.duck_gr.store(deepest.max(-120.0));
        deepest != 0.0
    }
}

// =========================================================================
#[cfg(test)]
mod tests {
    use super::*;

    const SR: u32 = 48_000;

    fn run(d: &mut DynRt, p: &DynParams, level: f32, frames: usize) -> Vec<f32> {
        let mut l = vec![level; frames];
        let mut r = vec![-level; frames];
        let mut i0 = 0;
        while i0 < frames {
            let len = 128.min(frames - i0);
            d.process(p, &mut l[i0..i0 + len], &mut r[i0..i0 + len], 1.0);
            i0 += len;
        }
        assert_eq!(l.iter().map(|x| -x).collect::<Vec<_>>(), r, "left and right get the same gain");
        l
    }

    fn approx(a: f32, b: f32, tol: f32) -> bool {
        (a - b).abs() <= tol
    }

    #[test]
    fn off_is_bit_exact() {
        let p = DynParams::default();
        let mut d = DynRt::new(SR);
        let mut l: Vec<f32> = (0..256).map(|i| (i as f32 * 0.37).sin() * 0.9).collect();
        let mut r: Vec<f32> = (0..256).map(|i| (i as f32 * 0.11).cos() * 0.2).collect();
        let (l0, r0) = (l.clone(), r.clone());
        d.process(&p, &mut l, &mut r, 3.0);
        assert_eq!((l, r), (l0, r0));
        assert!(!d.active());
    }

    #[test]
    fn compressor_follows_its_curve_and_adds_makeup() {
        let p = DynParams::default();
        p.comp_on.store(true, Relaxed);
        p.comp[C_THRESHOLD].store(-20.0);
        p.comp[C_RATIO].store(4.0);
        p.comp[C_KNEE].store(0.0);
        let mut d = DynRt::new(SR);
        // a steady -8 dBFS level: 12 dB over, 4:1 -> 3 dB over, so -9 dB
        let x = db_to_gain(-8.0);
        let out = run(&mut d, &p, x, SR as usize / 2);
        let got = to_db(*out.last().unwrap());
        assert!(approx(got, -17.0, 0.05), "{got}");
        assert!(approx(p.comp_gr.load(), -9.0, 0.05), "{}", p.comp_gr.load());
        // below the threshold nothing changes (after the release)
        let out = run(&mut d, &p, db_to_gain(-30.0), 3 * SR as usize);
        assert!(approx(to_db(*out.last().unwrap()), -30.0, 0.01));
        // make-up gain glides in
        p.comp[C_MAKEUP].store(6.0);
        let out = run(&mut d, &p, db_to_gain(-30.0), SR as usize / 10);
        assert!(approx(to_db(*out.last().unwrap()), -24.0, 0.01));
        assert!(to_db(out[0]) < -29.0, "no step: {}", to_db(out[0]));
    }

    /// THD+N (dB) of a low sine through the compressor: fit and subtract the tone.
    fn comp_thd_db(freq: f32, attack: f32, release: f32) -> f32 {
        let p = DynParams::default();
        p.comp_on.store(true, Relaxed);
        p.comp[C_THRESHOLD].store(-24.0);
        p.comp[C_RATIO].store(4.0);
        p.comp[C_KNEE].store(0.0);
        p.comp[C_ATTACK].store(attack);
        p.comp[C_RELEASE].store(release);
        let mut d = DynRt::new(SR);
        let w = 2.0 * std::f64::consts::PI * freq as f64 / SR as f64;
        let n = SR as usize; // 1 s, whole cycles for 60 and 100 Hz
        let tone: Vec<f32> = (0..2 * n).map(|i| (0.5 * (w * i as f64).sin()) as f32).collect();
        let mut l = tone.clone();
        let mut r = tone;
        for c in 0..2 * n / 128 {
            let s = c * 128;
            d.process(&p, &mut l[s..s + 128], &mut r[s..s + 128], 1.0);
        }
        let y = &l[n..]; // settled second
        let (mut a, mut b) = (0.0f64, 0.0f64);
        for (i, v) in y.iter().enumerate() {
            let ph = w * (n + i) as f64;
            a += *v as f64 * ph.sin();
            b += *v as f64 * ph.cos();
        }
        let (a, b) = (2.0 * a / n as f64, 2.0 * b / n as f64);
        let (mut res, mut sig) = (0.0f64, 0.0f64);
        for (i, v) in y.iter().enumerate() {
            let ph = w * (n + i) as f64;
            let fit = a * ph.sin() + b * ph.cos();
            res += (*v as f64 - fit).powi(2);
            sig += fit * fit;
        }
        (10.0 * (res / sig).log10()) as f32
    }

    #[test]
    fn a_low_note_is_not_distorted_by_the_compressor() {
        // before the detector release: -44 dB at 10/150 ms and -22 dB at 0.1/10 ms (60 Hz)
        for (f, att, rel, limit) in [(60.0, 10.0, 150.0, -50.0), (60.0, 1.0, 50.0, -44.0), (100.0, 0.1, 10.0, -32.0)] {
            let thd = comp_thd_db(f, att, rel);
            eprintln!("{f} Hz {att}/{rel} ms: {thd:.1} dB");
            assert!(thd < limit, "{f} Hz {att}/{rel} ms: {thd:.1} dB");
        }
    }

    #[test]
    fn the_input_gain_counts_for_the_threshold() {
        let p = DynParams::default();
        p.comp_on.store(true, Relaxed);
        p.comp[C_KNEE].store(0.0);
        let mut d = DynRt::new(SR);
        let x = db_to_gain(-25.0); // -19 dB with +6 dB of input gain: under the threshold
        let mut l = vec![x; 4800];
        let mut r = l.clone();
        d.process(&p, &mut l, &mut r, db_to_gain(6.0));
        assert_eq!(*l.last().unwrap(), x);
        let mut l = vec![x; 48_000];
        let mut r = l.clone();
        d.process(&p, &mut l, &mut r, db_to_gain(19.0)); // 12 over at 3:1 -> -8 dB
        assert!(approx(to_db(*l.last().unwrap()) - to_db(x), -8.0, 0.05));
    }

    #[test]
    fn soft_knee_is_continuous() {
        let (t, ratio, knee) = (-20.0, 4.0, 6.0);
        assert_eq!(comp_curve(-30.0, t, ratio, knee), 0.0);
        assert_eq!(comp_curve(-23.0, t, ratio, knee), 0.0);
        assert!(approx(comp_curve(-17.0, t, ratio, knee), -0.75 * 3.0, 1e-5));
        let mut prev = 0.0;
        for i in 0..=400 {
            let x = -40.0 + i as f32 * 0.1;
            let y = comp_curve(x, t, ratio, knee);
            assert!(y <= 0.0 && y <= prev + 1e-6 && (prev - y) < 0.1, "x {x}: {y}");
            prev = y;
        }
        assert_eq!(comp_curve(0.0, -10.0, 1.0, 0.0), 0.0, "1:1 does nothing");
    }

    #[test]
    fn the_curve_is_zero_up_to_the_knee_floor() {
        // the compressor skips the logarithm at or below knee_floor, which is
        // only right if the curve would have said 0 there anyway
        let mut checked = 0;
        for ti in 0..=60 {
            for ki in 0..=24 {
                let (t, knee) = (-(ti as f32), ki as f32);
                let floor = knee_floor(t, knee);
                let mut x = floor * 0.99;
                while x <= floor * 1.01 {
                    if x <= floor {
                        assert_eq!(comp_curve(to_db(x), t, 20.0, knee), 0.0, "t {t} knee {knee} x {x}");
                        checked += 1;
                    }
                    x = f32::from_bits(x.to_bits() + 97);
                }
            }
        }
        assert!(checked > 10_000, "{checked}");
    }

    #[test]
    fn gate_closes_after_hold_and_opens_on_sound() {
        let p = DynParams::default();
        p.gate_on.store(true, Relaxed);
        p.gate[G_THRESHOLD].store(-40.0);
        p.gate[G_RANGE].store(-60.0);
        p.gate[G_HOLD].store(50.0);
        p.gate[G_RELEASE].store(20.0);
        let mut d = DynRt::new(SR);
        d.reset(&p);
        // background at -50 dB: stays closed at -60 dB
        let out = run(&mut d, &p, db_to_gain(-50.0), 4800);
        assert!(approx(to_db(out[0]), -110.0, 0.1), "starts closed: {}", to_db(out[0]));
        assert!(approx(p.gate_gr.load(), -60.0, 0.1));
        // speech at -20 dB: open within a few ms (1 ms attack)
        let out = run(&mut d, &p, db_to_gain(-20.0), 960);
        assert!(approx(to_db(out[959]), -20.0, 0.01));
        assert!(to_db(out[0]) < -40.0, "it was closed when the sound started: {}", to_db(out[0]));
        // back to background: open through the hold (50 ms) ...
        let out = run(&mut d, &p, db_to_gain(-50.0), 2000);
        assert!(approx(to_db(out[1999]), -50.0, 0.01), "held open");
        // ... then down to the range
        let out = run(&mut d, &p, db_to_gain(-50.0), 24_000);
        assert!(approx(to_db(*out.last().unwrap()), -110.0, 0.1));
        // a level just under the threshold, but above the hysteresis, keeps it open
        run(&mut d, &p, db_to_gain(-20.0), 960);
        let out = run(&mut d, &p, db_to_gain(-42.0), 24_000);
        assert!(approx(to_db(*out.last().unwrap()), -42.0, 0.01));
    }

    #[test]
    fn a_gate_switched_on_again_starts_closed() {
        let p = DynParams::default();
        p.gate_on.store(true, Relaxed);
        p.gate[G_THRESHOLD].store(-40.0);
        p.gate[G_RANGE].store(-60.0);
        p.gate[G_HOLD].store(50.0);
        p.gate[G_RELEASE].store(20.0);
        let mut d = DynRt::new(SR);
        d.reset(&p);
        run(&mut d, &p, db_to_gain(-20.0), 4800);
        assert!(d.gate_open);
        // off for a while, then on with only background (-50 dB, under the threshold)
        p.gate_on.store(false, Relaxed);
        run(&mut d, &p, db_to_gain(-50.0), 4800);
        p.gate_on.store(true, Relaxed);
        let out = run(&mut d, &p, db_to_gain(-50.0), 24_000);
        assert!(!d.gate_open);
        assert!(approx(to_db(*out.last().unwrap()), -110.0, 0.1), "{}", to_db(*out.last().unwrap()));
    }

    #[test]
    fn long_silence_flushes_the_gate_detector() {
        let p = DynParams::default();
        p.gate_on.store(true, Relaxed);
        let mut d = DynRt::new(SR);
        d.reset(&p);
        run(&mut d, &p, db_to_gain(-20.0), 960);
        // 3 s of digital silence: without the flush the detector stalls at
        // a subnormal (about 6.7e-43) after about 1.6 s
        for _ in 0..30 {
            run(&mut d, &p, 0.0, 4800);
            assert!(d.gate_env == 0.0 || d.gate_env.is_normal(), "subnormal detector: {:e}", d.gate_env);
        }
        assert_eq!(d.gate_env, 0.0);
    }

    #[test]
    fn switching_off_glides_back_to_bit_exact() {
        let p = DynParams::default();
        p.gate_on.store(true, Relaxed);
        p.comp_on.store(true, Relaxed);
        p.comp[C_MAKEUP].store(6.0);
        let mut d = DynRt::new(SR);
        d.reset(&p);
        run(&mut d, &p, 0.5, 4800);
        p.gate_on.store(false, Relaxed);
        p.comp_on.store(false, Relaxed);
        let out = run(&mut d, &p, 0.5, 128);
        for w in out.windows(2) {
            assert!((w[1] - w[0]).abs() < 0.02, "no step: {} {}", w[0], w[1]);
        }
        run(&mut d, &p, 0.5, 48_000);
        assert!(!d.active(), "{d:?}");
        let mut l = vec![0.3f32; 64];
        let mut r = vec![0.1f32; 64];
        d.process(&p, &mut l, &mut r, 1.0);
        assert!(l.iter().all(|&x| x == 0.3) && r.iter().all(|&x| x == 0.1));
    }

    #[test]
    fn bad_input_and_settings_stay_finite() {
        let p = DynParams::default();
        p.gate_on.store(true, Relaxed);
        p.comp_on.store(true, Relaxed);
        p.comp[C_RATIO].store(f32::NAN);
        p.gate[G_ATTACK].store(f32::INFINITY);
        p.comp[C_MAKEUP].store(1e9);
        let mut d = DynRt::new(SR);
        let mut l = vec![f32::MAX, 0.0, 1e-30, 2.0];
        let mut r = vec![0.0, f32::MAX, 0.0, -2.0];
        d.process(&p, &mut l, &mut r, f32::NAN);
        assert!(l.iter().chain(&r).all(|x| x.is_finite()), "{l:?} {r:?}");
        assert!(p.gate_gr.load().is_finite() && p.comp_gr.load().is_finite());
    }

    #[test]
    fn a_huge_sample_with_input_gain_stays_finite() {
        // a finite sample above f32::MAX / 15.85 times +24 dB of input gain
        // overflows to inf at the detector (issue #46)
        for ratio in [3.0, 1.0] {
            let p = DynParams::default();
            p.gate_on.store(true, Relaxed);
            p.comp_on.store(true, Relaxed);
            p.comp[C_RATIO].store(ratio);
            let mut d = DynRt::new(SR);
            let mut l = vec![f32::MAX, 3e37, 0.1, 0.1];
            let mut r = vec![0.0, -3e37, 0.1, -0.1];
            d.process(&p, &mut l, &mut r, db_to_gain(24.0));
            assert!(l.iter().chain(&r).all(|x| x.is_finite()), "ratio {ratio}: {l:?} {r:?}");
            assert!(p.gate_gr.load().is_finite() && p.comp_gr.load().is_finite());
            // and the next cycle is normal again
            let out = run(&mut d, &p, 0.01, 48_000);
            assert!(out.iter().all(|x| x.is_finite()));
        }
    }

    fn duck_rig() -> (DynParams, DuckRt) {
        let p = DynParams::default();
        p.duck_on.store(true, Relaxed);
        p.duck[K_THRESHOLD].store(-40.0);
        p.duck[K_DEPTH].store(-20.0);
        p.duck[K_ATTACK].store(10.0);
        p.duck[K_HOLD].store(100.0);
        p.duck[K_RELEASE].store(50.0);
        (p, DuckRt::new(SR))
    }

    /// Run the ducker on a steady 0.5 strip with a steady key level; returns the strip's last sample.
    fn duck_run(d: &mut DuckRt, p: &DynParams, key: f32, frames: usize) -> Vec<f32> {
        let mut out = Vec::with_capacity(frames);
        let mut done = 0;
        while done < frames {
            let len = 128.min(frames - done);
            let k = vec![key; len];
            let mut l = vec![0.5f32; len];
            let mut r = vec![-0.5f32; len];
            d.process(p, Some((&k, &k)), &mut l, &mut r);
            assert_eq!(l.iter().map(|x| -x).collect::<Vec<_>>(), r);
            out.extend_from_slice(&l);
            done += len;
        }
        out
    }

    #[test]
    fn ducker_goes_down_while_the_key_speaks_and_comes_back_after_the_hold() {
        let (p, mut d) = duck_rig();
        // key quiet (-50 dB): nothing happens, bit for bit
        let out = duck_run(&mut d, &p, db_to_gain(-50.0), 4800);
        assert!(out.iter().all(|&x| x == 0.5));
        assert!(!d.active());
        // key speaks (-20 dB): down by 20 dB within a few attack times
        let out = duck_run(&mut d, &p, db_to_gain(-20.0), 9600);
        assert!(approx(to_db(*out.last().unwrap()), to_db(0.5) - 20.0, 0.05), "{}", to_db(*out.last().unwrap()));
        assert!(to_db(out[0]) > to_db(0.5) - 1.0, "no step down: {}", to_db(out[0]));
        assert!(approx(p.duck_gr.load(), -20.0, 0.05));
        for w in out.windows(2) {
            assert!((w[1] - w[0]).abs() < 0.01, "smooth: {} {}", w[0], w[1]);
        }
        // key quiet again: still down through the hold (100 ms) ...
        let out = duck_run(&mut d, &p, db_to_gain(-60.0), 2400);
        assert!(approx(to_db(*out.last().unwrap()), to_db(0.5) - 20.0, 0.05), "held down");
        // ... then back up over the release
        let out = duck_run(&mut d, &p, db_to_gain(-60.0), 48_000);
        assert_eq!(*out.last().unwrap(), 0.5);
        assert!(!d.active());
        // just under the threshold but above the hysteresis keeps it down
        duck_run(&mut d, &p, db_to_gain(-20.0), 9600);
        let out = duck_run(&mut d, &p, db_to_gain(-42.0), 48_000);
        assert!(approx(to_db(*out.last().unwrap()), to_db(0.5) - 20.0, 0.05));
    }

    #[test]
    fn ducker_off_or_without_a_key_is_bit_exact_and_switching_off_glides_back() {
        let (p, mut d) = duck_rig();
        p.duck_on.store(false, Relaxed);
        let out = duck_run(&mut d, &p, 1.0, 4800);
        assert!(out.iter().all(|&x| x == 0.5), "off");
        p.duck_on.store(true, Relaxed);
        let mut l = vec![0.5f32; 256];
        let mut r = l.clone();
        d.process(&p, None, &mut l, &mut r);
        assert!(l.iter().all(|&x| x == 0.5), "no key");
        duck_run(&mut d, &p, 1.0, 9600);
        assert!(d.active());
        p.duck_on.store(false, Relaxed);
        let out = duck_run(&mut d, &p, 1.0, 256);
        for w in out.windows(2) {
            assert!((w[1] - w[0]).abs() < 0.01, "no step up: {} {}", w[0], w[1]);
        }
        let out = duck_run(&mut d, &p, 1.0, 48_000);
        assert_eq!(*out.last().unwrap(), 0.5);
        assert!(!d.active());
    }

    #[test]
    fn ducker_stays_finite_on_bad_input() {
        let (p, mut d) = duck_rig();
        p.duck[K_ATTACK].store(f32::NAN);
        p.duck[K_DEPTH].store(f32::INFINITY);
        let k = [f32::NAN, f32::INFINITY, f32::MAX, 0.0];
        let mut l = vec![0.5f32; 4];
        let mut r = l.clone();
        d.process(&p, Some((&k, &k)), &mut l, &mut r);
        assert!(l.iter().chain(&r).all(|x| x.is_finite()));
        assert!(p.duck_gr.load().is_finite());
        // a short key is ignored, not read past its end
        let short = [1.0f32; 2];
        let mut l = vec![0.5f32; 4];
        let mut r = l.clone();
        d.process(&p, Some((&short, &short)), &mut l, &mut r);
        assert!(l.iter().all(|x| x.is_finite()));
    }

    #[test]
    fn duck_key_index_rounds_and_clamps() {
        assert_eq!(duck_key_index(1.0), 0);
        assert_eq!(duck_key_index(3.4), 2);
        assert_eq!(duck_key_index(8.0), 7);
        assert_eq!(duck_key_index(99.0), 7);
        assert_eq!(duck_key_index(f32::NAN), 0);
    }

    #[test]
    fn settings_round_trip_and_clamp() {
        let p = DynParams::default();
        let mut s = DynSettings { gate_on: true, duck_on: true, guard_on: true, ..DynSettings::default() };
        s.gate[G_THRESHOLD] = -42.04;
        s.comp[C_RATIO] = 100.0;
        s.duck[K_DEPTH] = -70.0;
        s.guard[CG_CEILING] = 3.0;
        p.apply(&s);
        let back = p.settings();
        assert!(back.gate_on && !back.comp_on && back.duck_on && back.guard_on);
        assert_eq!(back.gate[G_THRESHOLD], -42.0);
        assert_eq!(back.comp[C_RATIO], 20.0);
        assert_eq!(back.duck[K_DEPTH], -60.0);
        assert_eq!(back.guard[CG_CEILING], 0.0);
        p.reset_settings();
        assert_eq!(
            p.settings(),
            DynSettings { gate_on: true, duck_on: true, guard_on: true, ..DynSettings::default() }
        );
        assert_eq!(GATE[G_HOLD].parse(" 250 "), Ok(250.0));
        assert!(GATE[G_HOLD].parse("-1").unwrap_err().contains("out of range"));
        assert!(COMP[C_RATIO].parse("x").unwrap_err().contains("number"));
    }
}
