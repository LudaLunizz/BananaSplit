//! Voice clean-up on the input strips: a hum remover and a noise suppressor.
//!
//! Both run first in a strip, right after mono, before the gate, the
//! compressor and the EQ, so those see the cleaned signal (a gate no longer
//! has to sit above the hiss to close, and hum no longer holds it open).
//! Their settings live with the gate and compressor in
//! [`DynParams`](crate::dynamics::DynParams).
//!
//! * **Hum remover.** Narrow notches on the mains frequency (50 or 60 Hz)
//!   and every harmonic of it up to [`HUM_TOP_HZ`]: the buzz of an onboard
//!   sound card or a ground loop. Every notch is [`HUM_WIDTH_HZ`] wide
//!   (-3 dB), whatever its frequency, so the voice between them loses about
//!   half a dB. No added latency.
//! * **Noise suppressor.** RNNoise (Jean-Marc Valin's recurrent network, in
//!   the Rust port `nnnoiseless`, copied into [`crate::rnnoise`], BSD-3-Clause): learns what is voice and
//!   what is steady noise (hiss, fans, hum leftovers) in 22 bands, 100 times
//!   a second, and turns the noise down. The amount blends the suppressed
//!   signal with the original (100 % = fully suppressed). It works in 10 ms
//!   frames and its window overlaps one more frame, so a strip with it on
//!   runs **20 ms (960 samples) behind** the
//!   other strips. It only works at 48 kHz; at any other rate it passes the
//!   signal through untouched ([`CleanRt::denoise_ready`] says which).
//!
//! Real-time behaviour:
//! * **Transparent when off.** Both off and settled: bit for bit unchanged,
//!   nothing computed.
//! * **Click-free.** The hum remover cross-fades in and out over 5 ms
//!   (switching 50 ↔ 60 fades out, retunes, fades in). Switching the
//!   suppressor on or off changes the strip's delay, so the strip dips:
//!   5 ms fade out, 30 ms of silence while the frames refill, 5 ms
//!   fade in. Amount changes glide.
//! * **Real-time safe.** Both suppressor states and every FFT table are
//!   built up front; a frame is processed in place with no allocation, locks
//!   or syscalls (`linux/tests/cleanup_no_alloc.rs`).

use crate::dynamics::{D_AMOUNT, DENOISE, DynParams, HUM_CHOICES};
use crate::eq::{Coefs, Kind, Lanes, clean, coefs_q, mix, svf};
use crate::rnnoise::{DenoiseState, FRAME_SIZE};
use std::sync::atomic::Ordering::Relaxed;

/// Harmonics of the mains frequency are notched up to this frequency, Hz.
pub const HUM_TOP_HZ: f32 = 1000.0;
/// Width of every hum notch (-3 dB), Hz: wide enough for the mains
/// frequency's drift on the 20th harmonic, narrow enough to leave the voice.
pub const HUM_WIDTH_HZ: f32 = 4.0;
/// Most notches any mains frequency needs (50 Hz: 50, 100, ... 1000).
const MAX_NOTCHES: usize = (HUM_TOP_HZ / 50.0) as usize;
/// Length of the hum remover's cross-fade and of the suppressor's fades.
const FADE_S: f64 = 0.005;
/// RNNoise frame: 10 ms at 48 kHz.
pub const FRAME: usize = FRAME_SIZE;
/// The only rate RNNoise is trained for.
pub const DENOISE_RATE: u32 = 48_000;
/// After the suppressor is switched on, its output is held silent this long:
/// the full delay, plus one frame for its memory of old input to flush.
const REFILL: usize = 3 * FRAME;
/// What RNNoise adds: the frame being collected plus its window's overlap.
pub const DENOISE_DELAY: usize = 2 * FRAME;
/// RNNoise wants samples on the 16-bit scale.
const SCALE: f32 = 32768.0;
/// Largest sample fed to RNNoise (32x full scale, after [`SCALE`]).
const INPUT_LIMIT: f32 = 32.0 * SCALE;

/// The hum remover of one strip.
#[derive(Clone)]
struct Hum {
    /// Mains frequency the notches are tuned to now (0 = none yet).
    hz: u16,
    /// Number of notches in use.
    n: usize,
    c: [Coefs; MAX_NOTCHES],
    s: [[Lanes; 2]; MAX_NOTCHES],
    /// Dry/wet, 0 = bypassed.
    wet: f32,
}

impl Hum {
    fn new() -> Hum {
        Hum { hz: 0, n: 0, c: [Coefs::default(); MAX_NOTCHES], s: [[[0.0; 2]; 2]; MAX_NOTCHES], wet: 0.0 }
    }

    fn tune(&mut self, hz: u16, sr: f64) {
        self.hz = hz;
        self.n = 0;
        self.s = [[[0.0; 2]; 2]; MAX_NOTCHES];
        if hz == 0 {
            return;
        }
        let mut f = hz as f32;
        // (below 0.45 of the rate only: a notch near Nyquist would cut the top)
        while f <= HUM_TOP_HZ && (f as f64) < 0.45 * sr && self.n < MAX_NOTCHES {
            self.c[self.n] = coefs_q(Kind::Notch, f, 0.0, f64::from(f / HUM_WIDTH_HZ), sr);
            self.n += 1;
            f += hz as f32;
        }
    }

    /// One sample through every notch, blended by `w`.
    #[inline(always)]
    fn step(&mut self, x: Lanes, w: f32) -> Lanes {
        let mut y = x;
        for k in 0..self.n {
            y = svf(&self.c[k], &mut self.s[k], y);
        }
        if w == 1.0 { y } else { mix(x, y, w) }
    }

    fn scrub(&mut self) {
        for st in &mut self.s[..self.n] {
            *st = st.map(|l| l.map(clean));
        }
    }
}

/// Where the suppressor is in switching on or off.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Path {
    /// Not delayed, not suppressed (off, or fading out of the direct path).
    Direct,
    /// Through the suppressor, 20 ms late.
    Delayed,
}

/// The noise suppressor of one strip: one RNNoise state per side.
struct Denoise {
    st: [Box<DenoiseState>; 2],
    /// Input of the frame being collected.
    inb: [[f32; FRAME]; 2],
    /// The dry signal, delayed as much as the suppressed one (ring).
    dly: [[f32; DENOISE_DELAY]; 2],
    dpos: usize,
    /// Suppressed output of the last frame, played while the next one fills.
    outb: [[f32; FRAME]; 2],
    /// RNNoise's input (scaled copy of `inb`) and output.
    work_in: [f32; FRAME],
    work_out: [f32; FRAME],
    pos: usize,
    path: Path,
    /// Level of the path in use, 0..1 (the dip when switching).
    level: f32,
    /// Samples to stay silent after entering the delayed path.
    hold: usize,
    /// Amount 0..1 now (glides to the setting).
    amount: f32,
    /// The last frame ran in mono (the right side's state was not fed).
    was_mono: bool,
}

impl Denoise {
    fn new() -> Denoise {
        Denoise {
            st: [DenoiseState::new(), DenoiseState::new()],
            inb: [[0.0; FRAME]; 2],
            dly: [[0.0; DENOISE_DELAY]; 2],
            dpos: 0,
            outb: [[0.0; FRAME]; 2],
            work_in: [0.0; FRAME],
            work_out: [0.0; FRAME],
            pos: 0,
            path: Path::Direct,
            level: 1.0,
            hold: 0,
            amount: 1.0,
            was_mono: false,
        }
    }

    fn clear(&mut self) {
        self.inb = [[0.0; FRAME]; 2];
        self.dly = [[0.0; DENOISE_DELAY]; 2];
        self.dpos = 0;
        self.outb = [[0.0; FRAME]; 2];
        self.pos = 0;
    }

    /// Run RNNoise over the collected frame of each side (`mono`: left only,
    /// copied to the right).
    fn run_frame(&mut self, mono: bool) {
        if self.was_mono && !mono {
            // the right side heard nothing while mono: it starts from the
            // left's memory (both had the same input), not from the audio of
            // when mono was switched on
            let [l, r] = &mut self.st;
            r.copy_state_from(l);
        }
        self.was_mono = mono;
        let sides = if mono { 1 } else { 2 };
        for c in 0..sides {
            for (w, x) in self.work_in.iter_mut().zip(&self.inb[c]) {
                // A huge finite sample (a corrupt VBAN float) would turn
                // into inf here, and inf - inf in the input high-pass makes
                // its memory NaN for good: the strip would stay silent.
                // (NaN too: the hum notches before this can make one from
                // such a sample within the cycle, and clamp lets NaN through)
                let v = x * SCALE;
                *w = if v.is_nan() { 0.0 } else { v.clamp(-INPUT_LIMIT, INPUT_LIMIT) };
            }
            self.st[c].process_frame(&mut self.work_out, &self.work_in);
            for (o, y) in self.outb[c].iter_mut().zip(&self.work_out) {
                *o = clean(y / SCALE);
            }
        }
        if mono {
            self.outb[1] = self.outb[0];
        }
    }
}

/// The audio thread's hum remover and noise suppressor of one strip.
pub struct CleanRt {
    sr: f64,
    hum: Hum,
    dn: Denoise,
    /// Per-sample step of the 5 ms fades.
    fade: f32,
    /// Per-sample glide coefficient of the amount.
    glide: f32,
}

impl std::fmt::Debug for CleanRt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CleanRt").field("sr", &self.sr).field("hum", &self.hum.hz).field("path", &self.dn.path).finish()
    }
}

impl CleanRt {
    /// Clean-up state for one strip at `sample_rate` Hz, both stages off.
    /// Allocates the two suppressor states (not real-time safe: build it
    /// before the audio starts).
    pub fn new(sample_rate: u32) -> CleanRt {
        let mut c = CleanRt { sr: 48_000.0, hum: Hum::new(), dn: Denoise::new(), fade: 0.0, glide: 0.0 };
        c.set_sample_rate(sample_rate);
        c
    }

    /// Retune for a new sample rate (Hz); rates below 8000 Hz count as 8000.
    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        self.sr = sample_rate.max(8000) as f64;
        self.fade = (1.0 / (FADE_S * self.sr)).min(1.0) as f32;
        self.glide = (1.0 - (-1.0 / (0.02 * self.sr)).exp()) as f32;
        let hz = self.hum.hz;
        self.hum.tune(hz, self.sr);
        if !self.denoise_ready() {
            self.dn.path = Path::Direct;
            self.dn.level = 1.0;
        }
    }

    /// True when the suppressor can run at this rate (48 kHz).
    pub fn denoise_ready(&self) -> bool {
        self.sr == DENOISE_RATE as f64
    }

    /// Both stages settled and off: the signal passes untouched.
    fn idle(&self) -> bool {
        self.hum.wet == 0.0 && self.dn.path == Path::Direct && self.dn.level == 1.0
    }

    fn want_denoise(&self, p: &DynParams) -> bool {
        p.denoise_on.load(Relaxed) && self.denoise_ready()
    }

    fn want_hum(p: &DynParams) -> u16 {
        let hz = p.hum.load(Relaxed);
        if HUM_CHOICES.contains(&hz) { hz } else { 0 }
    }

    /// Jump to the settings with no fades (the strip was silent). A
    /// suppressor that is on starts on the delayed path, held silent until
    /// its frames are full again.
    pub fn reset(&mut self, p: &DynParams) {
        let hz = Self::want_hum(p);
        if hz != self.hum.hz {
            self.hum.tune(hz, self.sr);
        } else {
            self.hum.s = [[[0.0; 2]; 2]; MAX_NOTCHES];
        }
        self.hum.wet = if hz != 0 { 1.0 } else { 0.0 };
        self.reset_denoise(p);
    }

    /// The suppressor part of [`reset`](Self::reset).
    fn reset_denoise(&mut self, p: &DynParams) {
        self.dn.clear();
        if self.want_denoise(p) {
            self.dn.path = Path::Delayed;
            self.dn.level = 0.0;
            self.dn.hold = REFILL;
        } else {
            self.dn.path = Path::Direct;
            self.dn.level = 1.0;
            self.dn.hold = 0;
        }
        self.dn.amount = DENOISE[D_AMOUNT].clamp(p.denoise[D_AMOUNT].load()) / 100.0;
        p.denoise_gr.store(0.0);
    }

    /// The strip is silent this cycle (muted, or another strip solos): take
    /// the settings at once like [`reset`](Self::reset), but the hum notches
    /// and a suppressor that is on keep listening to the input, so they are
    /// ready the moment the strip is heard again. (A reset every silent cycle cut the first
    /// 30 ms after each unmute: push-to-talk lost the start of every word.)
    pub fn listen(&mut self, p: &DynParams, l: &[f32], r: &[f32], mono: bool) {
        let hz = Self::want_hum(p);
        if hz != self.hum.hz {
            self.hum.tune(hz, self.sr);
        }
        self.hum.wet = if hz != 0 { 1.0 } else { 0.0 };
        let fin = crate::engine::sanitize;
        if !self.want_denoise(p) {
            self.reset_denoise(p);
            // the notches keep listening too: started from rest, they let the
            // hum through for a few hundred ms after each unmute
            if self.hum.wet > 0.0 {
                for i in 0..l.len().min(r.len()) {
                    let (a, b) = (fin(l[i]), fin(r[i]));
                    let m = 0.5 * (a + b);
                    self.hum.step(if mono { [m, m] } else { [a, b] }, 1.0);
                }
                self.hum.scrub();
            }
            return;
        }
        if self.dn.path != Path::Delayed {
            self.dn.clear();
            self.dn.path = Path::Delayed;
            self.dn.level = 0.0;
            self.dn.hold = REFILL;
        }
        self.dn.amount = DENOISE[D_AMOUNT].clamp(p.denoise[D_AMOUNT].load()) / 100.0;
        for i in 0..l.len().min(r.len()) {
            let (mut a, mut b) = (fin(l[i]), fin(r[i]));
            if mono {
                let m = 0.5 * (a + b);
                (a, b) = (m, m);
            }
            let x = if self.hum.wet > 0.0 { self.hum.step([a, b], 1.0) } else { [a, b] };
            let d = self.dn.dpos;
            self.dn.dly[0][d] = x[0];
            self.dn.dly[1][d] = if mono { x[0] } else { x[1] };
            self.dn.dpos = if d + 1 == DENOISE_DELAY { 0 } else { d + 1 };
            self.dn.inb[0][self.dn.pos] = x[0];
            self.dn.inb[1][self.dn.pos] = if mono { x[0] } else { x[1] };
            self.dn.pos += 1;
            if self.dn.pos == FRAME {
                self.dn.pos = 0;
                self.dn.run_frame(mono);
            }
            if self.dn.hold > 0 {
                self.dn.hold -= 1;
            } else {
                self.dn.level = 1.0;
            }
        }
        if self.hum.wet > 0.0 {
            self.hum.scrub();
        }
        p.denoise_gr.store(0.0);
    }

    /// Clean one cycle of a stereo strip in place. `mono`: both sides carry
    /// the same signal, so the suppressor runs once and copies it.
    pub fn process(&mut self, p: &DynParams, l: &mut [f32], r: &mut [f32], mono: bool) {
        let n = l.len().min(r.len());
        let hum_hz = Self::want_hum(p);
        let dn_on = self.want_denoise(p);
        if hum_hz == 0 && !dn_on && self.idle() {
            p.denoise_gr.store(0.0);
            return;
        }

        // ---- hum remover: whole cycle, before the suppressor
        if hum_hz != self.hum.hz && self.hum.wet == 0.0 {
            // bypassed: retune at once (to the new frequency, or to none)
            self.hum.tune(hum_hz, self.sr);
        }
        let hum_target = if hum_hz != 0 && hum_hz == self.hum.hz { 1.0 } else { 0.0 };
        if self.hum.wet > 0.0 || hum_target > 0.0 {
            for i in 0..n {
                let w = self.hum.wet;
                if w != hum_target {
                    self.hum.wet = if hum_target > w { (w + self.fade).min(1.0) } else { (w - self.fade).max(0.0) };
                }
                [l[i], r[i]] = self.hum.step([l[i], r[i]], w);
            }
            self.hum.scrub();
            if self.hum.wet == 0.0 && hum_hz != self.hum.hz {
                self.hum.tune(hum_hz, self.sr);
            }
        }

        // ---- noise suppressor
        if !dn_on && self.dn.path == Path::Direct && self.dn.level == 1.0 {
            p.denoise_gr.store(0.0);
            return;
        }
        let amount_target = DENOISE[D_AMOUNT].clamp(p.denoise[D_AMOUNT].load()) / 100.0;
        let want = if dn_on { Path::Delayed } else { Path::Direct };
        let mut frames = 0u32;
        let (mut e_in, mut e_out) = (0.0f32, 0.0f32);
        for i in 0..n {
            let x = [l[i], r[i]];
            // Always keep the frames filling, so the delayed path is ready
            // the moment it is wanted (and has no stale audio in it).
            let d = self.dn.dpos;
            let dry = [self.dn.dly[0][d], self.dn.dly[1][d]];
            self.dn.dly[0][d] = x[0];
            self.dn.dly[1][d] = if mono { x[0] } else { x[1] };
            self.dn.dpos = if d + 1 == DENOISE_DELAY { 0 } else { d + 1 };
            let wet = [self.dn.outb[0][self.dn.pos], self.dn.outb[1][self.dn.pos]];
            self.dn.inb[0][self.dn.pos] = x[0];
            self.dn.inb[1][self.dn.pos] = if mono { x[0] } else { x[1] };
            self.dn.pos += 1;
            if self.dn.pos == FRAME {
                self.dn.pos = 0;
                if self.dn.path == Path::Delayed || want == Path::Delayed {
                    self.dn.run_frame(mono);
                    frames += 1;
                }
            }
            // switching: fade the path in use out, change, hold, fade in
            if self.dn.path != want {
                self.dn.level -= self.fade;
                if self.dn.level <= 0.0 {
                    self.dn.level = 0.0;
                    self.dn.path = want;
                    self.dn.hold = if want == Path::Delayed { REFILL } else { 0 };
                }
            } else if self.dn.hold > 0 {
                self.dn.hold -= 1;
            } else if self.dn.level < 1.0 {
                self.dn.level = (self.dn.level + self.fade).min(1.0);
            }
            self.dn.amount += (amount_target - self.dn.amount) * self.glide;
            if (self.dn.amount - amount_target).abs() < 1e-5 {
                self.dn.amount = amount_target;
            }
            let y = match self.dn.path {
                Path::Direct => x,
                Path::Delayed => mix(dry, wet, self.dn.amount),
            };
            if self.dn.path == Path::Delayed {
                // the meter: what leaves against the same (delayed) input,
                // after the amount's mix
                let sides = if mono { 1 } else { 2 };
                for c in 0..sides {
                    e_in += dry[c] * dry[c];
                    e_out += y[c] * y[c];
                }
            }
            let g = self.dn.level;
            l[i] = y[0] * g;
            r[i] = if mono { y[0] * g } else { y[1] * g };
        }
        if !dn_on && self.dn.path == Path::Direct && self.dn.level == 1.0 {
            // just finished switching off: next cycles skip all of this
            self.dn.clear();
        }
        if frames > 0 || e_in > 1e-12 {
            let gr = if e_in > 1e-12 { (10.0 * (e_out.max(1e-20) / e_in).log10()).clamp(-60.0, 0.0) } else { 0.0 };
            p.denoise_gr.store(gr);
        }
    }

    /// True if either stage is (or is fading) in the signal path.
    #[cfg(test)]
    pub fn active(&self) -> bool {
        !self.idle()
    }
}

// =========================================================================
#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::PI;

    fn params() -> DynParams {
        DynParams::default()
    }

    fn sine(f: f32, a: f32, start: usize, n: usize) -> Vec<f32> {
        (start..start + n).map(|i| a * (2.0 * PI * f * i as f32 / 48_000.0).sin()).collect()
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
    }

    fn run(c: &mut CleanRt, p: &DynParams, x: &[f32], mono: bool) -> Vec<f32> {
        let mut out = Vec::new();
        for chunk in x.chunks(256) {
            let (mut l, mut r) = (chunk.to_vec(), chunk.to_vec());
            c.process(p, &mut l, &mut r, mono);
            assert_eq!(l, r, "same input, same output on both sides");
            out.extend_from_slice(&l);
        }
        out
    }

    #[test]
    fn off_is_bit_exact() {
        let p = params();
        let mut c = CleanRt::new(48_000);
        let x: Vec<f32> = (0..4800).map(|i| ((i * 7919) % 2001) as f32 / 1000.0 - 1.0).collect();
        assert_eq!(run(&mut c, &p, &x, false), x);
        assert!(!c.active());
    }

    #[test]
    fn hum_notches_the_series_and_keeps_the_voice_band() {
        let p = params();
        p.hum.store(50, Relaxed);
        let mut c = CleanRt::new(48_000);
        c.reset(&p);
        for (f, want_max) in [(50.0, 0.05), (100.0, 0.05), (200.0, 0.05), (950.0, 0.05), (1000.0, 0.05)] {
            let y = run(&mut c, &p, &sine(f, 0.5, 0, 48_000), false);
            let r = rms(&y[24_000..]) / (0.5 / 2f32.sqrt());
            assert!(r < want_max, "{f} Hz left at {r}");
        }
        for f in [75.0, 125.0, 330.0, 1500.0, 3000.0] {
            let y = run(&mut c, &p, &sine(f, 0.5, 0, 48_000), false);
            let r = rms(&y[24_000..]) / (0.5 / 2f32.sqrt());
            assert!(r > 0.9, "{f} Hz between the notches kept at {r}");
        }
    }

    #[test]
    fn hum_switching_is_click_free() {
        let p = params();
        let mut c = CleanRt::new(48_000);
        let mut out = Vec::new();
        let mut t = 0;
        for hz in [0u16, 50, 60, 0] {
            p.hum.store(hz, Relaxed);
            let x = sine(440.0, 0.5, t, 9600);
            out.extend(run(&mut c, &p, &x, false));
            t += 9600;
        }
        let rough = out.windows(3).map(|w| (w[2] - 2.0 * w[1] + w[0]).abs()).fold(0.0, f32::max);
        // a 440 Hz sine at 0.5 has a second difference of 0.042
        assert!(rough < 0.06, "roughness {rough}");
        assert!(!c.active());
    }

    /// Noise in, suppressed noise out; a switch on and off dips without a click.
    #[test]
    fn denoise_turns_steady_noise_down_and_switches_cleanly() {
        let p = params();
        let mut c = CleanRt::new(48_000);
        let mut seed = 0x1234_5678_9abc_def0u64;
        let mut noise = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            ((seed >> 40) as f32 / (1u64 << 24) as f32 - 0.5) * 0.004
        };
        let x: Vec<f32> = (0..48_000 * 3).map(|_| noise()).collect();
        let before = run(&mut c, &p, &x[..48_000], false);
        assert_eq!(before, x[..48_000]);
        p.denoise_on.store(true, Relaxed);
        let on = run(&mut c, &p, &x[48_000..96_000], false);
        let r_in = rms(&x[48_000 + 24_000..96_000]);
        let r_out = rms(&on[24_000..]);
        assert!(r_out < r_in * 0.3, "noise {r_in} -> {r_out}");
        assert!(p.denoise_gr.load() < -6.0, "meter {}", p.denoise_gr.load());
        // the dip: no sample jumps more than the noise itself does
        let jump = on.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        assert!(jump < 0.01, "jump {jump}");
        p.denoise_on.store(false, Relaxed);
        let off = run(&mut c, &p, &x[96_000..], false);
        assert!(!c.active());
        assert_eq!(&off[2000..], &x[96_000 + 2000..], "direct again");
    }

    #[test]
    fn denoise_needs_48k() {
        let p = params();
        p.denoise_on.store(true, Relaxed);
        let mut c = CleanRt::new(44_100);
        assert!(!c.denoise_ready());
        let x = sine(300.0, 0.3, 0, 4410);
        assert_eq!(run(&mut c, &p, &x, false), x);
    }

    #[test]
    fn amount_zero_is_the_dry_signal_twenty_ms_late() {
        let p = params();
        p.denoise_on.store(true, Relaxed);
        p.denoise[D_AMOUNT].store(0.0);
        let mut c = CleanRt::new(48_000);
        c.reset(&p);
        let x = sine(300.0, 0.3, 0, 48_000);
        let y = run(&mut c, &p, &x, true);
        for i in 10_000..48_000 {
            assert!((y[i] - x[i - DENOISE_DELAY]).abs() < 1e-6, "sample {i}");
        }
    }

    /// One absurd sample (finite, but beyond what inf-free maths can square)
    /// must not stop the suppressor for good.
    #[test]
    fn denoise_survives_a_huge_sample() {
        for hum in [0, 50] {
            let p = params();
            p.denoise_on.store(true, Relaxed);
            p.hum.store(hum, Relaxed);
            let mut c = CleanRt::new(48_000);
            c.reset(&p);
            let mut x = sine(330.0, 0.3, 0, 4 * 48_000);
            // as the engine hands it over (sanitized)
            x[10_000] = crate::engine::sanitize(1e35);
            let y = run(&mut c, &p, &x, true);
            assert!(y.iter().all(|v| v.is_finite()), "hum {hum}");
            // the notches ring a while after a +36 dBFS click; then all is back
            let r = rms(&y[3 * 48_000..]) / (0.3 / 2f32.sqrt());
            assert!((0.8..1.2).contains(&r), "hum {hum}: not back after the spike: {r}");
            // the same while muted (the suppressor listens)
            let mut c = CleanRt::new(48_000);
            c.reset(&p);
            for chunk in x[..24_000].chunks(256) {
                c.listen(&p, chunk, chunk, true);
            }
            let y = run(&mut c, &p, &x[24_000..], true);
            let r = rms(&y[2 * 48_000..]) / (0.3 / 2f32.sqrt());
            assert!((0.8..1.2).contains(&r), "hum {hum}, muted at the spike: not back after it: {r}");
        }
    }

    /// The meter shows what really leaves: at amount 0 the dry signal
    /// passes, so nothing is taken away.
    #[test]
    fn denoise_meter_follows_the_amount() {
        let p = params();
        p.denoise_on.store(true, Relaxed);
        p.denoise[D_AMOUNT].store(0.0);
        let mut c = CleanRt::new(48_000);
        c.reset(&p);
        let mut seed = 0x0bad_cafe_1234_5678u64;
        let x: Vec<f32> = (0..48_000)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                ((seed >> 40) as f32 / (1u64 << 24) as f32 - 0.5) * 0.004
            })
            .collect();
        run(&mut c, &p, &x, true);
        assert!(p.denoise_gr.load() > -0.5, "meter {} at amount 0", p.denoise_gr.load());
    }

    /// Muted with the suppressor on, then unmuted: the voice is there at
    /// once (20 ms late, as always while it is on), not after a refill.
    #[test]
    fn denoise_is_ready_when_a_muted_strip_opens() {
        let p = params();
        p.denoise_on.store(true, Relaxed);
        p.denoise[D_AMOUNT].store(0.0);
        let mut c = CleanRt::new(48_000);
        c.reset(&p);
        let x = sine(300.0, 0.3, 0, 48_000);
        // half a second muted (the engine calls listen), then heard
        for chunk in x[..24_000].chunks(256) {
            c.listen(&p, chunk, chunk, true);
        }
        let y = run(&mut c, &p, &x[24_000..], true);
        for i in 0..2_000 {
            assert!((y[i] - x[24_000 + i - DENOISE_DELAY]).abs() < 1e-6, "sample {i} after the unmute");
        }
        // switched off while muted: back on the direct path at once
        p.denoise_on.store(false, Relaxed);
        c.listen(&p, &x[..256], &x[..256], true);
        assert!(!c.active());
    }

    /// Muted with the hum remover on and the suppressor off, then unmuted:
    /// the hum stays out from the first cycle on.
    #[test]
    fn hum_stays_out_when_a_muted_strip_opens() {
        let p = params();
        p.hum.store(50, Relaxed);
        let mut c = CleanRt::new(48_000);
        c.reset(&p);
        let x = sine(50.0, 0.5, 0, 48_000);
        for chunk in x[..24_000].chunks(256) {
            c.listen(&p, chunk, chunk, false);
        }
        // the first 200 ms after the unmute
        let y = run(&mut c, &p, &x[24_000..33_600], false);
        let r = rms(&y) / (0.5 / 2f32.sqrt());
        assert!(r < 0.05, "hum left at {r} after the unmute");
    }

    /// Mono, then stereo again with the suppressor on: the right side does
    /// not replay what it heard before mono was switched on.
    #[test]
    fn stereo_after_mono_does_not_replay_old_audio_on_the_right() {
        let p = params();
        p.denoise_on.store(true, Relaxed);
        let mut c = CleanRt::new(48_000);
        c.reset(&p);
        let cycle = |c: &mut CleanRt, r: Vec<f32>, mono: bool| {
            let mut l = vec![0.0; r.len()];
            let mut r = r;
            c.process(&p, &mut l, &mut r, mono);
            r
        };
        for k in 0..100 {
            cycle(&mut c, sine(300.0, 0.5, k * 480, 480), false);
        }
        for _ in 0..100 {
            cycle(&mut c, vec![0.0; 480], true);
        }
        let mut peak = 0f32;
        for _ in 0..10 {
            peak = cycle(&mut c, vec![0.0; 480], false).iter().fold(peak, |m, v| m.max(v.abs()));
        }
        assert!(peak < 1e-4, "old audio on the right: {peak}");
    }
}
