//! Brickwall limiters: a true-peak look-ahead limiter on every bus
//! ([`TruePeakRt`], like Voicemeeter's LIMIT, but on the buses), and a
//! zero-latency sample-peak limiter as the clip guard at the end of every
//! input strip (after its fader and ducker, before its routes:
//! [`LimitRt::process_to`]).
//!
//! The bus limiter is the last stage of a bus: after its EQ, input gain, fader and
//! balance, before its meter, its sends to other buses, its device or cable,
//! the recorder and VBAN. Whatever the fader says, nothing leaves the bus
//! louder than the limit.
//!
//! * **True peak on the buses.** The bus limiter also reads the peaks
//!   between the samples (8x oversampled; ITU-R BS.1770 meters use 4x), which
//!   a DAC, an MP3 or an Opus stream rebuild and which can be 3 dB over the
//!   largest sample. It sees them [`LOOKAHEAD_MS`] early and turns the gain
//!   down smoothly before they come, so a limit of -1 dB means -1 dBTP. The
//!   price is that delay on the bus while its limiter is on (about 1.2 ms,
//!   also on its sends to other buses, the recorder and VBAN;
//!   switching it on or off crossfades, so the jump in time never clicks).
//! * **A hard ceiling.** One gain for left and right (stereo linked); the
//!   clip guard's peak detector jumps up at once (no attack time, no
//!   look-ahead), so every sample is held at or under the ceiling. On both,
//!   a final clamp catches the last bit of float rounding: no sample ever
//!   exceeds the ceiling, for any input.
//! * **Gentle release.** The detector holds a peak for [`HOLD_MS`], then
//!   lets go over [`RELEASE_MS`], so bass and steady tones are not chopped
//!   up wave by wave.
//! * **Moving the limit.** Lowering it acts at once (the new ceiling holds
//!   from the first sample); raising it glides over one cycle, so it never
//!   clicks and never lets anything over the new setting either.
//! * **Off** at the top of the range ([`LIMIT_OFF_DB`], +12 dB, the top of
//!   the fader): the signal passes bit for bit and nothing is computed.
//! * **Real-time safe**: no allocation, locks or syscalls; the setting is an
//!   atomic read once per cycle. The clip guard adds no latency.

use crate::engine::{AtomicF32, db_to_gain};

/// Lowest limit, dBFS.
pub const LIMIT_MIN_DB: f32 = -40.0;
/// The top of the range: the limiter is off.
pub const LIMIT_OFF_DB: f32 = crate::engine::MAX_GAIN_DB;
/// How long a peak is held before the gain starts to come back.
pub const HOLD_MS: f32 = 5.0;
/// Time constant of the gain coming back after a peak.
pub const RELEASE_MS: f32 = 80.0;
/// How fast the shown gain reduction falls back (dB per second), so the
/// page (30 reads a second) sees short peaks too.
const SHOW_FALL_DB_PER_S: f32 = 20.0;

/// A limit in range (NaN = off), not rounded.
#[inline]
pub fn clamp_limit(db: f32) -> f32 {
    if db.is_nan() { LIMIT_OFF_DB } else { db.clamp(LIMIT_MIN_DB, LIMIT_OFF_DB) }
}

/// Is a limit (clamped) the "off" position?
#[inline]
pub fn is_off(db: f32) -> bool {
    clamp_limit(db) >= LIMIT_OFF_DB
}

/// A limit as read from a config, scene or command: dB, clamped to its
/// range, rounded to 0.1 dB. `off` (any case) is [`LIMIT_OFF_DB`].
///
/// # Errors
/// A message when `v` is neither `off` nor a finite number.
pub fn parse_limit(v: &str) -> Result<f32, String> {
    let v = v.trim();
    if v.eq_ignore_ascii_case("off") {
        return Ok(LIMIT_OFF_DB);
    }
    let g: f32 = v.parse().map_err(|_| format!("expected a number or off, got {v:?}"))?;
    if !g.is_finite() {
        return Err(format!("expected a finite number, got {v:?}"));
    }
    Ok((clamp_limit(g) * 10.0).round() / 10.0)
}

/// The limiter's setting and what it does, shared with the UI.
#[derive(Debug)]
pub struct LimitParams {
    /// The limit, dBFS; [`LIMIT_OFF_DB`] = off.
    db: AtomicF32,
    /// Gain reduction now, dB (≥ 0), falling back slowly after a peak.
    pub gr: AtomicF32,
}

impl Default for LimitParams {
    fn default() -> Self {
        Self { db: AtomicF32::new(LIMIT_OFF_DB), gr: AtomicF32::new(0.0) }
    }
}

impl LimitParams {
    /// The limit, dBFS (clamped).
    pub fn load(&self) -> f32 {
        clamp_limit(self.db.load())
    }
    /// Set the limit, dBFS; clamped to [`LIMIT_MIN_DB`] ..= [`LIMIT_OFF_DB`]
    /// (NaN = off). Safe to call from any thread.
    pub fn store(&self, db: f32) {
        self.db.store(clamp_limit(db));
    }
    /// The ceiling as a sample value, `None` when off.
    #[inline]
    fn ceiling(&self) -> Option<f32> {
        let db = self.load();
        if db >= LIMIT_OFF_DB { None } else { Some(db_to_gain(db)) }
    }
}

/// The audio thread's half of one clip guard (a strip's sample-peak limiter).
#[derive(Debug)]
pub struct LimitRt {
    sr: f32,
    /// Peak detector, linear (what the gain is worked out from).
    env: f32,
    /// Samples the detector still holds its peak.
    hold_left: u32,
    /// The ceiling at the end of the last cycle, `None` = off.
    ceil: Option<f32>,
    /// Shown gain reduction, dB.
    show: f32,
}

impl LimitRt {
    /// A limiter for the given sample rate (Hz) with no peak held and nothing
    /// shown as gain reduction.
    pub fn new(sample_rate: u32) -> Self {
        let mut l = Self { sr: 48_000.0, env: 0.0, hold_left: 0, ceil: None, show: 0.0 };
        l.set_sample_rate(sample_rate);
        l
    }

    /// Change the sample rate (Hz) the hold and release times are worked out
    /// for. Rates under 8000 Hz are treated as 8000.
    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        self.sr = sample_rate.max(8000) as f32;
    }

    /// Limit one cycle of a stereo bus in place. The samples must be finite
    /// (the engine sanitizes them first).
    #[cfg(test)]
    pub fn process(&mut self, p: &LimitParams, l: &mut [f32], r: &mut [f32]) {
        let shown = self.process_to(p.ceiling(), l, r);
        p.gr.store(shown);
    }

    /// Limit one cycle to `target` (a linear ceiling, `None` = off) and
    /// return the gain reduction to show, dB (≥ 0). Same behaviour as
    /// [`LimitRt::process`]: switching off or raising the ceiling glides over
    /// one cycle, lowering it acts at once. The samples must be finite.
    pub fn process_to(&mut self, target: Option<f32>, l: &mut [f32], r: &mut [f32]) -> f32 {
        let n = l.len().min(r.len());
        let target = target
            .map(|c| if c.is_finite() { c.clamp(db_to_gain(LIMIT_MIN_DB), db_to_gain(LIMIT_OFF_DB)) } else { 1.0 });
        let fall = SHOW_FALL_DB_PER_S * n as f32 / self.sr;
        if self.ceil.is_none() && target.is_none() {
            // off and settled: untouched
            self.env = 0.0;
            self.hold_left = 0;
            self.show = (self.show - fall).max(0.0);
            return self.show;
        }
        let top = db_to_gain(LIMIT_OFF_DB);
        let to = target.unwrap_or(top);
        // Lower at once, raise over the cycle: never over the setting.
        let from = self.ceil.unwrap_or(top).min(to);
        let rel = (-1000.0 / (RELEASE_MS * self.sr)).exp();
        let hold_n = (HOLD_MS * 0.001 * self.sr) as u32;
        let (mut env, mut hold_left) = (self.env, self.hold_left);
        let mut g_min = 1.0f32;
        for i in 0..n {
            let c = if from == to || i + 1 >= n { to } else { from + (to - from) * ((i + 1) as f32 / n as f32) };
            let x = l[i].abs().max(r[i].abs());
            if x >= env {
                env = x;
                hold_left = hold_n;
            } else if hold_left > 0 {
                hold_left -= 1;
            } else {
                env = (env * rel).max(x);
                // Flush: the decay would stall in the subnormal range and every
                // sample would then run slow denormal maths.
                if env < 1e-20 {
                    env = 0.0;
                }
            }
            if env > c {
                let g = c / env;
                l[i] = (l[i] * g).clamp(-c, c);
                r[i] = (r[i] * g).clamp(-c, c);
                g_min = g_min.min(g);
            }
        }
        self.ceil = target;
        if target.is_some() {
            self.env = env;
            self.hold_left = hold_left;
        } else {
            self.env = 0.0;
            self.hold_left = 0;
        }
        let gr = if g_min < 1.0 { -20.0 * g_min.log10() } else { 0.0 };
        self.show = gr.max(self.show - fall).max(0.0);
        self.show
    }

    /// Forget any held peak and the shown reduction, and count as off (the
    /// channel was silent; on again, the ceiling holds from the first sample).
    pub fn forget(&mut self) {
        self.env = 0.0;
        self.hold_left = 0;
        self.ceil = None;
        self.show = 0.0;
    }

    /// True while the limiter is on or still gliding off.
    pub fn engaged(&self) -> bool {
        self.ceil.is_some()
    }
}

// ---------------------------------------------------------------------------
// The bus limiter: true peak, look-ahead
// ---------------------------------------------------------------------------

/// Taps of the true-peak interpolator on each side of the gap it fills.
const TP_HALF: usize = 12;
/// The detector rates the sample this many samples behind the newest (it
/// needs the samples after it to rebuild the waveform).
const TP_DELAY: usize = TP_HALF - 1;
/// Kaiser β of the interpolator's window.
const TP_BETA: f64 = 6.0;
/// Oversampling of the true-peak detector: points rebuilt per gap, plus one.
/// (4x, as BS.1770 meters use, can miss the top of a 20 kHz peak by 0.5 dB.)
const TP_OS: usize = 8;
/// How early the bus limiter turns the gain down for a peak (the attack).
pub const LOOKAHEAD_MS: f32 = 1.0;
/// Most look-ahead samples (1 ms up to 192 kHz, shorter above).
const MAX_AHEAD: usize = 192;
/// Frames of history kept (a power of two): the delay, and what the detector
/// reads back to catch up when the limiter is switched on.
const HIST: usize = 512;
const MASK: usize = HIST - 1;
const _: () = assert!(2 * MAX_AHEAD + 2 * TP_HALF + 1 < HIST);

/// The fixed-size history of a [`TruePeakRt`] (boxed: about 12 KB).
#[derive(Debug)]
struct Hist {
    /// Input frames, by sample number.
    x: [[f32; 2]; HIST],
    /// Their peak (the larger side), by sample number.
    pk: [f32; HIST],
    /// Gain each sample needs to stay under the ceiling, by sample number.
    need: [f32; HIST],
    /// Sliding minimum of `need` over `ahead + 1` samples, by sample number.
    mins: [f32; HIST],
    /// Sample numbers whose `need` can still be the sliding minimum.
    dq: [u32; HIST],
}

/// The audio thread's half of one bus limiter: true-peak, with look-ahead.
///
/// The gain for each sample is worked out [`LOOKAHEAD_MS`] before the sample
/// leaves: every sample's need (ceiling over its true peak), then the lowest
/// need of the next `ahead + 1` samples, then the average of that over
/// `ahead + 1` samples, which is a smooth slope down that reaches each
/// sample's need by the time the sample leaves. Hold and release come after,
/// on the gain itself (they only ever lower it, so the ceiling still holds).
#[derive(Debug)]
pub struct TruePeakRt {
    sr: f32,
    /// Look-ahead samples beyond the detector's own delay.
    ahead: usize,
    hold_n: u32,
    /// Release factor per sample.
    rel: f32,
    /// The interpolator: weights for the points 1/8 .. 7/8 of the way from
    /// the sample before to the rated one.
    h: [[f32; 2 * TP_HALF]; TP_OS - 1],
    /// The most any rebuilt point can be over the largest tap (sum of |weights|).
    h_bound: f32,
    hist: Box<Hist>,
    /// Samples written so far (wrapping): the next sample's number.
    w: u32,
    dq_head: u32,
    dq_tail: u32,
    /// Sum of `mins` over the last `ahead + 1` samples.
    sum: f64,
    /// The gain applied, after hold and release.
    gain: f32,
    /// How far under 1 the release is (kept apart from `gain`: near 1.0 an
    /// f32 gain moves in steps bigger than a release step, and would stall).
    cut: f32,
    hold_left: u32,
    /// The ceiling at the end of the last cycle, `None` = off.
    ceil: Option<f32>,
    /// Shown gain reduction, dB.
    show: f32,
}

impl TruePeakRt {
    /// A bus limiter for the given sample rate (Hz), off, with silence behind it.
    pub fn new(sample_rate: u32) -> Self {
        let mut h = [[0.0f32; 2 * TP_HALF]; TP_OS - 1];
        for (k, row) in h.iter_mut().enumerate() {
            let u = (k + 1) as f64 / TP_OS as f64;
            let mut w = [0.0f64; 2 * TP_HALF];
            for (j, v) in w.iter_mut().enumerate() {
                // distance from the point to tap j (taps: rated sample - TP_HALF ..)
                let t = (TP_HALF - 1) as f64 + u - j as f64;
                let sinc = if t == 0.0 { 1.0 } else { (std::f64::consts::PI * t).sin() / (std::f64::consts::PI * t) };
                let r = t / TP_HALF as f64;
                let win =
                    crate::ring::bessel_i0(TP_BETA * (1.0 - r * r).max(0.0).sqrt()) / crate::ring::bessel_i0(TP_BETA);
                *v = sinc * win;
            }
            let sum: f64 = w.iter().sum();
            for (o, v) in row.iter_mut().zip(w) {
                *o = (v / sum) as f32;
            }
        }
        let h_bound = h.iter().map(|row| row.iter().map(|c| c.abs()).sum::<f32>()).fold(1.0f32, f32::max);
        let hist = Box::new(Hist {
            x: [[0.0; 2]; HIST],
            pk: [0.0; HIST],
            need: [1.0; HIST],
            mins: [1.0; HIST],
            dq: [0; HIST],
        });
        let mut l = Self {
            sr: 48_000.0,
            ahead: 48,
            hold_n: 0,
            rel: 0.0,
            h,
            h_bound,
            hist,
            w: 0,
            dq_head: 0,
            dq_tail: 0,
            sum: 0.0,
            gain: 1.0,
            cut: 0.0,
            hold_left: 0,
            ceil: None,
            show: 0.0,
        };
        l.set_sample_rate(sample_rate);
        l
    }

    /// Change the sample rate (Hz); rates under 8000 Hz count as 8000. The
    /// history is cleared (silence), and the limiter counts as off until its
    /// next cycle. No allocation.
    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        self.sr = sample_rate.max(8000) as f32;
        self.ahead = ((LOOKAHEAD_MS * 0.001 * self.sr).round() as usize).clamp(1, MAX_AHEAD);
        self.hold_n = ((HOLD_MS * 0.001 * self.sr) as u32).max(self.ahead as u32);
        self.rel = (-1000.0 / (RELEASE_MS * self.sr)).exp();
        self.hist.x = [[0.0; 2]; HIST];
        self.hist.pk = [0.0; HIST];
        self.ceil = None;
        self.show = 0.0;
        self.restart();
    }

    /// The delay the limiter adds while it is on, in samples.
    pub fn latency(&self) -> usize {
        self.ahead + TP_DELAY
    }

    /// Detector, average and gain back to "nothing seen" (the history stays).
    fn restart(&mut self) {
        self.hist.need = [1.0; HIST];
        self.hist.mins = [1.0; HIST];
        self.dq_head = 0;
        self.dq_tail = 0;
        self.sum = (self.ahead + 1) as f64;
        self.gain = 1.0;
        self.cut = 0.0;
        self.hold_left = 0;
    }

    /// The true peak around sample `m` (stereo linked): the larger of the
    /// sample and the seven points rebuilt between it and the one before.
    /// Reads the history up to `m + TP_DELAY`. When no tap comes near the
    /// ceiling `c`, no rebuilt point can pass it either: the result is then
    /// only the largest tap (cheap, and enough to say "under").
    #[inline]
    fn true_peak(&self, m: u32, c: f32) -> f32 {
        let x = &self.hist.x;
        let base = m.wrapping_sub(TP_HALF as u32);
        let near =
            (0..2 * TP_HALF as u32).map(|j| self.hist.pk[base.wrapping_add(j) as usize & MASK]).fold(0.0f32, f32::max);
        if near * self.h_bound <= c {
            return near;
        }
        let mut pk = self.hist.pk[m as usize & MASK];
        for h in &self.h {
            let (mut a, mut b) = (0.0f32, 0.0f32);
            for (j, c) in h.iter().enumerate() {
                let f = x[base.wrapping_add(j as u32) as usize & MASK];
                a += c * f[0];
                b += c * f[1];
            }
            pk = pk.max(a.abs()).max(b.abs());
        }
        pk
    }

    /// Rate the sample `TP_DELAY` behind the newest (number `t`) against
    /// ceiling `c`, and return the averaged gain for the sample that leaves
    /// now (`ahead` before the rated one).
    #[inline]
    fn rate(&mut self, t: u32, c: f32) -> f32 {
        let m = t.wrapping_sub(TP_DELAY as u32);
        let pk = self.true_peak(m, c);
        let need = if pk > c { c / pk } else { 1.0 };
        let ahead = self.ahead as u32;
        let hist = &mut *self.hist;
        hist.need[m as usize & MASK] = need;
        // sliding minimum over m - ahead ..= m
        while self.dq_tail != self.dq_head
            && hist.need[hist.dq[self.dq_tail.wrapping_sub(1) as usize & MASK] as usize & MASK] >= need
        {
            self.dq_tail = self.dq_tail.wrapping_sub(1);
        }
        hist.dq[self.dq_tail as usize & MASK] = m;
        self.dq_tail = self.dq_tail.wrapping_add(1);
        while m.wrapping_sub(hist.dq[self.dq_head as usize & MASK]) > ahead {
            self.dq_head = self.dq_head.wrapping_add(1);
        }
        let low = hist.need[hist.dq[self.dq_head as usize & MASK] as usize & MASK];
        // average of the minimum over the same length
        let gone = hist.mins[m.wrapping_sub(ahead + 1) as usize & MASK];
        hist.mins[m as usize & MASK] = low;
        if m as usize & MASK == 0 {
            // now and then from scratch, so rounding never adds up
            self.sum = (0..=ahead).map(|k| hist.mins[m.wrapping_sub(k) as usize & MASK] as f64).sum();
        } else {
            self.sum += low as f64 - gone as f64;
        }
        (self.sum / (ahead + 1) as f64) as f32
    }

    /// Limit one cycle of a stereo bus in place: the output is the input
    /// [`latency`](Self::latency) samples late, under the ceiling in true
    /// peak. Off and settled it passes bit for bit, with no delay. The
    /// samples must be finite (the engine sanitizes them first).
    pub fn process(&mut self, p: &LimitParams, l: &mut [f32], r: &mut [f32]) {
        let n = l.len().min(r.len());
        let target = p.ceiling();
        let fall = SHOW_FALL_DB_PER_S * n as f32 / self.sr;
        let lat = self.latency() as u32;
        if self.ceil.is_none() && target.is_none() {
            // off and settled: untouched, only remembered for switching on
            for i in 0..n {
                self.hist.x[self.w as usize & MASK] = [l[i], r[i]];
                self.hist.pk[self.w as usize & MASK] = l[i].abs().max(r[i].abs());
                self.w = self.w.wrapping_add(1);
            }
            self.show = (self.show - fall).max(0.0);
            p.gr.store(self.show);
            return;
        }
        let top = db_to_gain(LIMIT_OFF_DB);
        let to = target.unwrap_or(top);
        // Lower at once, raise over the cycle.
        let from = self.ceil.unwrap_or(top).min(to);
        let switching_on = self.ceil.is_none();
        let switching_off = target.is_none();
        if switching_on {
            // catch the detector up on what is already in the history, so the
            // first samples that leave are rated too
            self.restart();
            let back = 2 * self.ahead as u32 + 2;
            for k in (1..=back).rev() {
                self.rate(self.w.wrapping_sub(k), to);
            }
        }
        let mut g_min = 1.0f32;
        for i in 0..n {
            let c = if from == to || i + 1 >= n { to } else { from + (to - from) * ((i + 1) as f32 / n as f32) };
            let t = self.w;
            let dry = [l[i], r[i]];
            self.hist.x[t as usize & MASK] = dry;
            self.hist.pk[t as usize & MASK] = dry[0].abs().max(dry[1].abs());
            self.w = t.wrapping_add(1);
            let s = self.rate(t, c);
            // hold and release, on the gain: they only ever lower it
            if s <= self.gain {
                self.gain = s;
                self.cut = 1.0 - s;
                self.hold_left = self.hold_n;
            } else if self.hold_left > 0 {
                self.hold_left -= 1;
            } else {
                self.cut *= self.rel;
                self.gain = s.min(1.0 - self.cut);
                // (1e-5 is -0.0001 dB: land exactly)
                if s - self.gain < 1e-5 {
                    self.gain = s;
                    self.cut = 1.0 - s;
                }
            }
            g_min = g_min.min(self.gain);
            let late = self.hist.x[t.wrapping_sub(lat) as usize & MASK];
            let (mut a, mut b) = (late[0] * self.gain, late[1] * self.gain);
            if switching_on || switching_off {
                // crossfade between the undelayed and the delayed signal
                let k = (i + 1) as f32 / n as f32;
                let k = if switching_on { k } else { 1.0 - k };
                a = dry[0] + (a - dry[0]) * k;
                b = dry[1] + (b - dry[1]) * k;
            }
            l[i] = a.clamp(-c, c);
            r[i] = b.clamp(-c, c);
        }
        self.ceil = target;
        let gr = if g_min < 1.0 { -20.0 * g_min.log10() } else { 0.0 };
        self.show = gr.max(self.show - fall).max(0.0);
        p.gr.store(self.show);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rig(db: f32) -> (LimitParams, LimitRt) {
        let p = LimitParams::default();
        p.store(db);
        (p, LimitRt::new(48_000))
    }

    /// A small deterministic noise source (xorshift), -1..1.
    struct Noise(u32);
    impl Noise {
        fn next(&mut self) -> f32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 17;
            self.0 ^= self.0 << 5;
            (self.0 as f32 / u32::MAX as f32) * 2.0 - 1.0
        }
    }

    #[test]
    fn the_detector_settles_to_zero_after_a_peak() {
        let (p, mut rt) = rig(-6.0);
        let mut l = vec![0.0f32; 256];
        let mut r = vec![0.0f32; 256];
        l[0] = 1.0;
        rt.process(&p, &mut l, &mut r);
        for _ in 0..(20 * 48_000 / 256) {
            let mut l = vec![0.0f32; 256];
            let mut r = vec![0.0f32; 256];
            rt.process(&p, &mut l, &mut r);
        }
        assert_eq!(rt.env, 0.0, "stuck in the subnormals");
    }

    #[test]
    fn off_by_default_and_bit_exact() {
        let p = LimitParams::default();
        assert_eq!(p.load(), LIMIT_OFF_DB);
        let mut rt = LimitRt::new(48_000);
        let mut l: Vec<f32> = (0..256).map(|i| (i as f32 * 0.37).sin() * 3.0).collect();
        let mut r: Vec<f32> = l.iter().map(|x| -x * 0.5).collect();
        let (l0, r0) = (l.clone(), r.clone());
        rt.process(&p, &mut l, &mut r);
        assert_eq!(l, l0);
        assert_eq!(r, r0);
        assert_eq!(p.gr.load(), 0.0);
    }

    #[test]
    fn never_over_the_ceiling() {
        // every limit, loud noise up to +24 dB over full scale, odd cycle sizes
        for limit in [-40.0, -24.0, -12.5, -6.0, -0.1, 0.0, 6.0, 11.9] {
            let (p, mut rt) = rig(limit);
            let c = db_to_gain(limit);
            let mut noise = Noise(0x9E37_79B9);
            for (k, n) in [1usize, 7, 64, 128, 333, 1024, 4096].iter().cycle().take(60).enumerate() {
                let amp = 16.0 * (k % 5) as f32 / 4.0;
                let mut l: Vec<f32> = (0..*n).map(|_| noise.next() * amp).collect();
                let mut r: Vec<f32> = (0..*n).map(|_| noise.next() * amp * 0.7).collect();
                rt.process(&p, &mut l, &mut r);
                for (a, b) in l.iter().zip(&r) {
                    assert!(a.abs() <= c && b.abs() <= c, "limit {limit}: {a} {b} over {c}");
                }
            }
        }
    }

    #[test]
    fn extreme_samples_stay_under() {
        let (p, mut rt) = rig(-3.0);
        let c = db_to_gain(-3.0);
        let mut l = vec![f32::MAX, -f32::MAX, 1e30, f32::MIN_POSITIVE, 0.0, -0.0, 1.0];
        let mut r = vec![-f32::MAX, 3.0, -1e-30, 1e38, 0.0, 5.0, -1.0];
        rt.process(&p, &mut l, &mut r);
        assert!(l.iter().chain(&r).all(|x| x.is_finite() && x.abs() <= c), "{l:?} {r:?}");
    }

    #[test]
    fn quiet_signal_passes_unchanged() {
        let (p, mut rt) = rig(-6.0);
        let mut l: Vec<f32> = (0..512).map(|i| (i as f32 * 0.1).sin() * 0.25).collect();
        let mut r = l.clone();
        let l0 = l.clone();
        rt.process(&p, &mut l, &mut r);
        assert_eq!(l, l0);
        assert_eq!(p.gr.load(), 0.0);
    }

    #[test]
    fn lowering_holds_at_once_raising_glides() {
        let (p, mut rt) = rig(0.0);
        let loud = |n| vec![2.0f32; n];
        let (mut l, mut r) = (loud(128), loud(128));
        rt.process(&p, &mut l, &mut r);
        assert!(l.iter().all(|&x| x <= 1.0));
        // lower to -12: the very first sample is already under it
        p.store(-12.0);
        let c = db_to_gain(-12.0);
        let (mut l, mut r) = (loud(128), loud(128));
        rt.process(&p, &mut l, &mut r);
        assert!(l.iter().all(|&x| x <= c), "{}", l[0]);
        // raise to -6: glides up, never past -6, lands on it at the end
        p.store(-6.0);
        let c6 = db_to_gain(-6.0);
        let (mut l, mut r) = (loud(128), loud(128));
        rt.process(&p, &mut l, &mut r);
        assert!(l.iter().all(|&x| x <= c6));
        assert!(l[0] < c6 * 0.99, "jumped: {}", l[0]);
        assert!(l.windows(2).all(|w| w[1] >= w[0]), "not a glide");
        assert!((l[127] - c6).abs() < 1e-6);
        assert!(p.gr.load() > 5.0);
    }

    #[test]
    fn switching_off_glides_then_bit_exact() {
        let (p, mut rt) = rig(-6.0);
        let (mut l, mut r) = (vec![1.0f32; 64], vec![1.0f32; 64]);
        rt.process(&p, &mut l, &mut r);
        p.store(LIMIT_OFF_DB);
        let (mut l, mut r) = (vec![1.0f32; 64], vec![1.0f32; 64]);
        rt.process(&p, &mut l, &mut r);
        assert!(l[0] < 0.6 && l[63] == 1.0, "{} {}", l[0], l[63]);
        let (mut l, mut r) = (vec![1.5f32; 64], vec![-7.0f32; 64]);
        rt.process(&p, &mut l, &mut r);
        assert!(l.iter().all(|&x| x == 1.5) && r.iter().all(|&x| x == -7.0));
    }

    #[test]
    fn stereo_linked_and_releases() {
        let (p, mut rt) = rig(-6.0);
        let c = db_to_gain(-6.0);
        // a peak on the left turns the right down by the same gain
        let (mut l, mut r) = (vec![1.0f32], vec![0.25f32]);
        rt.process(&p, &mut l, &mut r);
        assert!((l[0] - c).abs() < 1e-6);
        assert!((r[0] - 0.25 * c).abs() < 1e-6);
        // then quiet: the gain is back after hold + a few release times
        let n = (0.5 * 48_000.0) as usize;
        let (mut l, mut r) = (vec![0.1f32; n], vec![0.1f32; n]);
        rt.process(&p, &mut l, &mut r);
        assert!(l[0] < 0.1, "held");
        assert_eq!(l[n - 1], 0.1, "released");
    }

    #[test]
    fn parse_and_clamp() {
        assert_eq!(parse_limit("-6.04"), Ok(-6.0));
        assert_eq!(parse_limit("off"), Ok(LIMIT_OFF_DB));
        assert_eq!(parse_limit(" OFF "), Ok(LIMIT_OFF_DB));
        assert_eq!(parse_limit("-99"), Ok(LIMIT_MIN_DB));
        assert_eq!(parse_limit("40"), Ok(LIMIT_OFF_DB));
        assert!(parse_limit("nan").is_err());
        assert!(parse_limit("x").is_err());
        assert!(is_off(f32::NAN) && is_off(12.0) && !is_off(11.9));
    }

    // ---- the bus limiter (true peak) -------------------------------------

    /// Reference true-peak meter for the tests: 32x oversampled, a 64-tap-per-side
    /// Kaiser-windowed sinc in f64 (far finer than the limiter's own detector).
    fn true_peak_ref(x: &[f32]) -> f64 {
        const HALF: i64 = 64;
        let i0 = |v: f64| crate::ring::bessel_i0(v);
        let mut pk = 0.0f64;
        for m in HALF as usize..x.len() - HALF as usize {
            for k in 0..32 {
                let p = m as f64 + k as f64 / 32.0;
                let mut v = 0.0f64;
                for j in (m as i64 - HALF + 1)..=(m as i64 + HALF) {
                    let t = p - j as f64;
                    let s = if t == 0.0 { 1.0 } else { (std::f64::consts::PI * t).sin() / (std::f64::consts::PI * t) };
                    let r = t / HALF as f64;
                    v += x[j as usize] as f64 * s * i0(10.0 * (1.0 - r * r).max(0.0).sqrt()) / i0(10.0);
                }
                pk = pk.max(v.abs());
            }
        }
        pk
    }

    /// `secs` of a sine at `freq` Hz (48 kHz), amplitude `amp`, starting at phase `ph`.
    fn sine(freq: f64, amp: f64, ph: f64, frames: usize) -> Vec<f32> {
        let w = 2.0 * std::f64::consts::PI * freq / 48_000.0;
        (0..frames).map(|i| (amp * (w * i as f64 + ph).sin()) as f32).collect()
    }

    /// Run `x` (both sides) through a bus limiter at `limit` dB in cycles of `cycle`.
    fn bus(limit: f32, x: &[f32], cycle: usize) -> (Vec<f32>, TruePeakRt) {
        let p = LimitParams::default();
        p.store(limit);
        let mut rt = TruePeakRt::new(48_000);
        let mut out = x.to_vec();
        let mut r = x.to_vec();
        for (a, b) in out.chunks_mut(cycle).zip(r.chunks_mut(cycle)) {
            rt.process(&p, a, b);
        }
        assert_eq!(out, r, "left and right get the same gain");
        (out, rt)
    }

    #[test]
    fn bus_limiter_holds_the_ceiling_in_true_peak() {
        // the EBU Tech 3341 trap: fs/4 at 45 degrees, every sample at +-1, true peak +3 dBTP
        let x = sine(12_000.0, std::f64::consts::SQRT_2, std::f64::consts::FRAC_PI_4, 9600);
        assert!(x.iter().all(|v| (v.abs() - 1.0).abs() < 1e-6));
        let input_tp = 20.0 * true_peak_ref(&x).log10();
        assert!((input_tp - 3.01).abs() < 0.05, "{input_tp}");
        let (y, _) = bus(-1.0, &x, 128);
        let tp = 20.0 * true_peak_ref(&y[4800..]).log10();
        assert!(tp <= -1.0 + 0.1, "bus limiter at -1 dB: {tp:.2} dBTP");
        // the clip guard (sample peak) lets the same signal through at about +2 dBTP
        let (p, mut g) = rig(-1.0);
        let (mut a, mut b) = (x.clone(), x.clone());
        g.process(&p, &mut a, &mut b);
        assert!(20.0 * true_peak_ref(&a[4800..]).log10() > 1.5);
    }

    #[test]
    fn bus_limiter_true_peak_across_the_band() {
        // loud sines (+6 dBFS) over the band, at several phases: the reference meter
        // reads the ceiling within 0.05 dB (EBU allows a meter +0.2 dB)
        let mut worst = f64::MIN;
        for f in [100.0, 1_000.0, 5_000.0, 9_999.0, 15_000.0, 18_000.0, 20_000.0] {
            for ph in [0.0, 0.4, 0.8, 1.2] {
                let x = sine(f, 2.0, ph, 7200);
                let (y, _) = bus(-1.0, &x, 256);
                let tp = 20.0 * true_peak_ref(&y[4800..]).log10();
                worst = worst.max(tp);
                assert!(y.iter().all(|v| v.abs() <= db_to_gain(-1.0)), "{f} Hz: sample over");
            }
        }
        assert!(worst <= -1.0 + 0.05, "{worst:.3} dBTP");
    }

    #[test]
    fn bus_limiter_off_is_bit_exact_and_on_but_quiet_is_a_clean_delay() {
        let x = sine(997.0, 0.25, 0.3, 4096);
        let (y, _) = bus(LIMIT_OFF_DB, &x, 128);
        assert_eq!(y, x, "off: untouched, no delay");
        // on, but under the ceiling: the same samples, `latency` late
        let p = LimitParams::default();
        let mut rt = TruePeakRt::new(48_000);
        let lat = rt.latency();
        assert_eq!(lat, 48 + TP_DELAY);
        p.store(-6.0);
        let (mut a, mut b) = (x.clone(), x.clone());
        // switched on while off settled: crossfades in over the first cycle, then exact
        for (ca, cb) in a.chunks_mut(128).zip(b.chunks_mut(128)) {
            rt.process(&p, ca, cb);
        }
        assert_eq!(&a[128..], &x[128 - lat..x.len() - lat]);
        assert_eq!(p.gr.load(), 0.0);
    }

    #[test]
    fn bus_limiter_never_over_the_ceiling_on_noise() {
        for limit in [-40.0, -12.5, -1.0, 0.0, 6.0, 11.9] {
            let p = LimitParams::default();
            p.store(limit);
            let c = db_to_gain(limit);
            let mut rt = TruePeakRt::new(48_000);
            let mut noise = Noise(0x9E37_79B9);
            for (k, n) in [1usize, 7, 64, 128, 333, 1024, 4096].iter().cycle().take(60).enumerate() {
                let amp = 16.0 * (k % 5) as f32 / 4.0;
                let mut l: Vec<f32> = (0..*n).map(|_| noise.next() * amp).collect();
                let mut r: Vec<f32> = (0..*n).map(|_| noise.next() * amp * 0.7).collect();
                rt.process(&p, &mut l, &mut r);
                assert!(l.iter().chain(&r).all(|v| v.is_finite() && v.abs() <= c), "limit {limit}");
            }
        }
    }

    #[test]
    fn bus_limiter_switching_never_clicks() {
        // a quiet tone (under the ceiling): switching on and off moves the signal
        // 1.2 ms in time, crossfaded, so no step is bigger than the tone's own
        let x = sine(440.0, 0.5, 0.0, 48_000);
        let max_step = 0.5 * 2.0 * std::f32::consts::PI * 440.0 / 48_000.0 * 1.05;
        let p = LimitParams::default();
        let mut rt = TruePeakRt::new(48_000);
        let mut y = Vec::new();
        for (k, c) in x.chunks(256).enumerate() {
            p.store(if (k / 20) % 2 == 1 { -3.0 } else { LIMIT_OFF_DB });
            let (mut a, mut b) = (c.to_vec(), c.to_vec());
            rt.process(&p, &mut a, &mut b);
            y.extend_from_slice(&a);
        }
        // a crossfade between the tone and itself 55 samples late is a smooth sum
        let worst = y.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0f32, f32::max);
        assert!(worst <= max_step * 1.6, "step {worst} vs {max_step}");
        // in the off stretch after a switch-off (cycles 160..180) it is bit exact again
        assert_eq!(&y[170 * 256..171 * 256], &x[170 * 256..171 * 256]);
    }

    #[test]
    fn bus_limiter_gain_falls_ahead_of_a_peak_and_comes_back() {
        // quiet, then a loud burst: the gain is already down when the burst leaves,
        // goes down smoothly before it (no step), and is back after hold + release
        let n = 96_000;
        let mut x = vec![0.0f32; n];
        for (i, v) in x.iter_mut().enumerate() {
            let a = if (10_000..10_480).contains(&i) { 2.0 } else { 0.1 };
            *v = a * ((i as f32) * 0.05).sin();
        }
        let (y, rt) = bus(-6.0, &x, 128);
        let lat = rt.latency();
        let c = db_to_gain(-6.0);
        assert!(y.iter().all(|v| v.abs() <= c));
        // the quiet part right before the burst leaves already turned down
        let before = 10_000 + lat - 5;
        assert!(y[before].abs() < x[before - lat].abs() * 0.9 || x[before - lat].abs() < 1e-3);
        // long after: back to unity, exactly
        assert_eq!(y[n - 1], x[n - 1 - lat]);
    }
}
