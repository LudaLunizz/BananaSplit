//! Feature extraction (band energies, cepstra, pitch correlation) and output synthesis.

use super::fft::{Cpx, RealFft};
use super::pitch::PitchFinder;
use super::{
    CEPS_MEM, FRAME_SIZE, FREQ_SIZE, NB_BANDS, NB_DELTA_CEPS, NB_FEATURES, PITCH_BUF_SIZE, WINDOW_SIZE, apply_window,
    apply_window_in_place, common, compute_band_corr, dct, interp_band_gain,
};

const INPUT_MEM: usize = if FRAME_SIZE > PITCH_BUF_SIZE { FRAME_SIZE } else { PITCH_BUF_SIZE };

/// The high-pass biquad on the input: `y[n] = x[n] + b0 x[n-1] + b1 x[n-2] - a0 y[n-1] - a1 y[n-2]`.
const HP_A: [f32; 2] = [-1.99599, 0.99600];
const HP_B: [f32; 2] = [-2.0, 1.0];

fn biquad_hp(output: &mut [f32], mem: &mut [f32; 2], input: &[f32]) {
    let a0 = HP_A[0] as f64;
    let a1 = HP_A[1] as f64;
    let b0 = HP_B[0] as f64;
    let b1 = HP_B[1] as f64;
    for (&x, y) in input.iter().zip(output) {
        let x64 = x as f64;
        let y64 = x64 + mem[0] as f64;
        mem[0] = (mem[1] as f64 + (b0 * x64 - a0 * y64)) as f32;
        mem[1] = (b1 * x64 - a1 * y64) as f32;
        *y = y64 as f32;
    }
    // After digital silence the state would settle on a subnormal (about 2e-41)
    // forever and every frame would run slow maths; the input is on a 16-bit
    // scale, so 1e-20 is far below anything audible.
    for m in mem {
        if m.abs() < 1e-20 {
            *m = 0.0;
        }
    }
}

/// Analysis and synthesis state, kept behind the `DenoiseState` box.
pub(crate) struct DenoiseFeatures {
    /// The last PITCH_BUF_SIZE filtered input samples, newest at the end.
    input_mem: [f32; INPUT_MEM],
    /// Ring buffer of the last CEPS_MEM cepstra; `mem_id` is the next slot.
    cepstral_mem: [[f32; NB_BANDS]; CEPS_MEM],
    mem_id: usize,
    mem_hp_x: [f32; 2],
    synthesis_mem: [f32; FRAME_SIZE],
    window_buf: [f32; WINDOW_SIZE],
    /// Spectrum of the current window (FREQ_SIZE bins, DC to Nyquist).
    x: [Cpx; FREQ_SIZE],
    /// Spectrum of the window one pitch period back.
    p: [Cpx; FREQ_SIZE],
    ex: [f32; NB_BANDS],
    ep: [f32; NB_BANDS],
    exp: [f32; NB_BANDS],
    features: [f32; NB_FEATURES],
    pitch_finder: PitchFinder,
    fft: RealFft,
}

impl DenoiseFeatures {
    /// Everything but the FFT (a plan and its scratch) from `o`. Never allocates.
    pub(crate) fn copy_state_from(&mut self, o: &DenoiseFeatures) {
        self.input_mem = o.input_mem;
        self.cepstral_mem = o.cepstral_mem;
        self.mem_id = o.mem_id;
        self.mem_hp_x = o.mem_hp_x;
        self.synthesis_mem = o.synthesis_mem;
        self.window_buf = o.window_buf;
        self.x = o.x;
        self.p = o.p;
        self.ex = o.ex;
        self.ep = o.ep;
        self.exp = o.exp;
        self.features = o.features;
        self.pitch_finder.clone_from(&o.pitch_finder);
    }

    pub(crate) fn new() -> DenoiseFeatures {
        DenoiseFeatures {
            input_mem: [0.0; INPUT_MEM],
            cepstral_mem: [[0.0; NB_BANDS]; CEPS_MEM],
            mem_id: 0,
            mem_hp_x: [0.0; 2],
            synthesis_mem: [0.0; FRAME_SIZE],
            window_buf: [0.0; WINDOW_SIZE],
            x: [Cpx::ZERO; FREQ_SIZE],
            p: [Cpx::ZERO; FREQ_SIZE],
            ex: [0.0; NB_BANDS],
            ep: [0.0; NB_BANDS],
            exp: [0.0; NB_BANDS],
            features: [0.0; NB_FEATURES],
            pitch_finder: PitchFinder::new(),
            fft: RealFft::new(WINDOW_SIZE),
        }
    }

    pub(crate) fn features(&self) -> &[f32] {
        &self.features
    }

    /// Shifts the input memory by one frame and appends `input` through the high-pass filter.
    pub(crate) fn shift_and_filter_input(&mut self, input: &[f32]) {
        assert!(input.len() == FRAME_SIZE);
        let new_idx = self.input_mem.len() - FRAME_SIZE;
        self.input_mem.copy_within(FRAME_SIZE.., 0);
        biquad_hp(&mut self.input_mem[new_idx..], &mut self.mem_hp_x, input);
    }

    /// Computes the features of the current frame; returns `true` if it is near silence.
    pub(crate) fn compute_frame_features(&mut self) -> bool {
        let mut ly = [0.0; NB_BANDS];
        let mut tmp = [0.0; NB_BANDS];

        transform_input(&mut self.fft, &self.input_mem, 0, &mut self.window_buf, &mut self.x, &mut self.ex);
        let pitch_idx = {
            let input = &self.input_mem[self.input_mem.len() - PITCH_BUF_SIZE..];
            self.pitch_finder.process(input).0
        };
        transform_input(&mut self.fft, &self.input_mem, pitch_idx, &mut self.window_buf, &mut self.p, &mut self.ep);

        compute_band_corr(&mut self.exp, &self.x, &self.p);
        for i in 0..NB_BANDS {
            self.exp[i] /= (0.001 + self.ex[i] * self.ep[i]).sqrt();
        }
        dct(&mut tmp, &self.exp);
        self.features[NB_BANDS + 2 * NB_DELTA_CEPS..NB_BANDS + 3 * NB_DELTA_CEPS]
            .copy_from_slice(&tmp[..NB_DELTA_CEPS]);

        self.features[NB_BANDS + 2 * NB_DELTA_CEPS] -= 1.3;
        self.features[NB_BANDS + 2 * NB_DELTA_CEPS + 1] -= 0.9;
        self.features[NB_BANDS + 3 * NB_DELTA_CEPS] = 0.01 * (pitch_idx as f32 - 300.0);
        let mut log_max = -2.0f32;
        let mut follow = -2.0f32;
        let mut e = 0.0;
        for i in 0..NB_BANDS {
            ly[i] = (1e-2 + self.ex[i]).log10().max(log_max - 7.0).max(follow - 1.5);
            log_max = log_max.max(ly[i]);
            follow = (follow - 1.5).max(ly[i]);
            e += self.ex[i];
        }

        if e < 0.04 {
            // No audio: leave the state alone.
            self.features = [0.0; NB_FEATURES];
            return true;
        }
        dct(&mut self.features, &ly);
        self.features[0] -= 12.0;
        self.features[1] -= 4.0;
        let ceps_0_idx = self.mem_id;
        let ceps_1_idx = (self.mem_id + CEPS_MEM - 1) % CEPS_MEM;
        let ceps_2_idx = (self.mem_id + CEPS_MEM - 2) % CEPS_MEM;

        self.cepstral_mem[ceps_0_idx].copy_from_slice(&self.features[..NB_BANDS]);
        self.mem_id += 1;

        let ceps_0 = &self.cepstral_mem[ceps_0_idx];
        let ceps_1 = &self.cepstral_mem[ceps_1_idx];
        let ceps_2 = &self.cepstral_mem[ceps_2_idx];
        for i in 0..NB_DELTA_CEPS {
            self.features[i] = ceps_0[i] + ceps_1[i] + ceps_2[i];
            self.features[NB_BANDS + i] = ceps_0[i] - ceps_2[i];
            self.features[NB_BANDS + NB_DELTA_CEPS + i] = ceps_0[i] - 2.0 * ceps_1[i] + ceps_2[i];
        }

        // Spectral variability.
        let mut spec_variability = 0.0;
        if self.mem_id == CEPS_MEM {
            self.mem_id = 0;
        }
        for i in 0..CEPS_MEM {
            let mut min_dist = 1e15f32;
            for j in 0..CEPS_MEM {
                let mut dist = 0.0;
                for k in 0..NB_BANDS {
                    let tmp = self.cepstral_mem[i][k] - self.cepstral_mem[j][k];
                    dist += tmp * tmp;
                }
                if j != i {
                    min_dist = min_dist.min(dist);
                }
            }
            spec_variability += min_dist;
        }
        self.features[NB_BANDS + 3 * NB_DELTA_CEPS + 1] = spec_variability / CEPS_MEM as f32 - 2.1;

        false
    }

    /// Attenuates frequencies that correlate poorly with the pitch-lagged signal.
    pub(crate) fn pitch_filter(&mut self, gain: &[f32; NB_BANDS]) {
        let mut r = [0.0; NB_BANDS];
        let mut rf = [0.0; FREQ_SIZE];
        for i in 0..NB_BANDS {
            r[i] = if self.exp[i] > gain[i] {
                1.0
            } else {
                let exp_sq = self.exp[i] * self.exp[i];
                let g_sq = gain[i] * gain[i];
                exp_sq * (1.0 - g_sq) / (0.001 + g_sq * (1.0 - exp_sq))
            };
            r[i] = r[i].clamp(0.0, 1.0).sqrt();
            r[i] *= (self.ex[i] / (1e-8 + self.ep[i])).sqrt();
        }
        interp_band_gain(&mut rf, &r);

        // easyfft's offset (real part of bin 0) and "frequency bins" 1..N/2 - 1: bins
        // N/2 - 1 and N/2 are left out, exactly as in nnnoiseless.
        self.x[0].re += self.p[0].re * rf[0];
        for k in 1..(WINDOW_SIZE - 1) / 2 {
            self.x[k].re += self.p[k].re * rf[k];
            self.x[k].im += self.p[k].im * rf[k];
        }

        let mut new_e = [0.0; NB_BANDS];
        compute_band_corr(&mut new_e, &self.x, &self.x);
        for i in 0..NB_BANDS {
            r[i] = (self.ex[i] / (1e-8 + new_e[i])).sqrt();
        }
        interp_band_gain(&mut rf, &r);
        scale_bins(&mut self.x, &rf);
    }

    pub(crate) fn apply_gain(&mut self, gain: &[f32; FREQ_SIZE]) {
        scale_bins(&mut self.x, gain);
    }

    /// Inverse transform, window and overlap-add one frame into `out`.
    pub(crate) fn frame_synthesis(&mut self, out: &mut [f32]) {
        self.fft.inverse(&self.x, &mut self.window_buf);
        // Undoes the doubled forward scale (wnorm, see transform_input).
        for x in &mut self.window_buf {
            *x /= 2.0;
        }
        apply_window_in_place(&mut self.window_buf);
        for i in 0..FRAME_SIZE {
            out[i] = self.window_buf[i] + self.synthesis_mem[i];
            self.synthesis_mem[i] = self.window_buf[FRAME_SIZE + i];
        }
    }
}

fn scale_bins(x: &mut [Cpx; FREQ_SIZE], g: &[f32; FREQ_SIZE]) {
    for (x, &g) in x.iter_mut().zip(g) {
        x.re *= g;
        x.im *= g;
    }
}

/// Windows the WINDOW_SIZE samples ending `lag` before the end of `input`, transforms them into
/// `x` (normalised like the C RNNoise forward transform) and puts the band energies in `ex`.
fn transform_input(
    fft: &mut RealFft,
    input: &[f32],
    lag: usize,
    window_buf: &mut [f32; WINDOW_SIZE],
    x: &mut [Cpx; FREQ_SIZE],
    ex: &mut [f32; NB_BANDS],
) {
    let input = &input[input.len() - (WINDOW_SIZE + lag)..];
    apply_window(window_buf, input);
    fft.forward(window_buf, x);

    // RNNoise scales its forward transform by 1/WINDOW_SIZE (1/960). This is
    // wnorm = 1/sum(w^2) = 1/480, twice that, as nnnoiseless 0.5.2 does; the /2 in
    // frame_synthesis undoes it on the way out. So the band energies the network
    // sees are 4x (+6 dB) RNNoise's. Kept as nnnoiseless ships it: changing it is a
    // listening decision.
    let norm = common().wnorm;
    for b in x.iter_mut() {
        b.re *= norm;
        b.im *= norm;
    }
    compute_band_corr(ex, x, x);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn high_pass_settles_to_zero_after_sound() {
        let (mut mem, mut out) = ([0.0f32; 2], [0.0f32; FRAME_SIZE]);
        let loud: Vec<f32> = (0..FRAME_SIZE).map(|i| ((i * 7919) % 4001) as f32 - 2000.0).collect();
        biquad_hp(&mut out, &mut mem, &loud);
        for _ in 0..200 {
            biquad_hp(&mut out, &mut mem, &[0.0; FRAME_SIZE]);
        }
        // Without the flush the state stalls at about 2e-41 for good.
        assert_eq!(mem, [0.0; 2]);
        assert!(out.iter().all(|&v| v == 0.0));
    }
}
