// RNNoise noise suppression, ported from the Rust crate nnnoiseless 0.5.2
// (https://github.com/jneem/nnnoiseless), itself derived from Xiph's RNNoise
// (https://github.com/xiph/rnnoise).
//
// Changes from nnnoiseless 0.5.2: only the inference path is kept (no training, C API, dasp or
// command-line parts, no custom models); the FFT is our own mixed-radix FFT (fft.rs) instead of
// easyfft/rustfft; there are no crate dependencies at all (std only, OnceLock instead of
// once_cell, no unsafe); and `process_frame` never allocates (all buffers, FFT twiddles and
// scratch live in the state or in tables set up by `DenoiseState::new`). Results match the
// original up to floating-point rounding in the FFT.
//
// The original licence (also in COPYING next to this file):
//
// Copyright (c) 2020, Joe Neeman
// Copyright (c) 2017, Mozilla
// Copyright (c) 2007-2017, Jean-Marc Valin
// Copyright (c) 2005-2017, Xiph.Org Foundation
// Copyright (c) 2003-2004, Mark Borgerding
//
// Redistribution and use in source and binary forms, with or without
// modification, are permitted provided that the following conditions
// are met:
//
// - Redistributions of source code must retain the above copyright
// notice, this list of conditions and the following disclaimer.
//
// - Redistributions in binary form must reproduce the above copyright
// notice, this list of conditions and the following disclaimer in the
// documentation and/or other materials provided with the distribution.
//
// - Neither the name of the Xiph.Org Foundation nor the names of its
// contributors may be used to endorse or promote products derived from
// this software without specific prior written permission.
//
// THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
// ``AS IS'' AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
// LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR
// A PARTICULAR PURPOSE ARE DISCLAIMED.  IN NO EVENT SHALL THE FOUNDATION
// OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
// SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT
// LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
// DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY
// THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
// (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
// OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

//! RNNoise voice denoiser (a dependency-free port of nnnoiseless 0.5.2).
//!
//! [`DenoiseState`] takes 48 kHz mono audio in frames of [`FRAME_SIZE`] samples on a 16-bit
//! scale and returns the denoised frame plus a voice-activity probability. Only
//! [`DenoiseState::new`] allocates; [`DenoiseState::process_frame`] is safe for the audio thread.

use std::sync::OnceLock;

mod features;
mod fft;
mod pitch;
mod rnn;

use fft::Cpx;

const FRAME_SIZE_SHIFT: usize = 2;
/// Samples per [`DenoiseState::process_frame`] call: 10 ms at 48 kHz.
pub const FRAME_SIZE: usize = 120 << FRAME_SIZE_SHIFT;
const WINDOW_SIZE: usize = 2 * FRAME_SIZE;
const FREQ_SIZE: usize = FRAME_SIZE + 1;

const PITCH_MIN_PERIOD: usize = 60;
const PITCH_MAX_PERIOD: usize = 768;
const PITCH_FRAME_SIZE: usize = 960;
const PITCH_BUF_SIZE: usize = PITCH_MAX_PERIOD + PITCH_FRAME_SIZE;

const NB_BANDS: usize = 22;
const CEPS_MEM: usize = 8;
const NB_DELTA_CEPS: usize = 6;
const NB_FEATURES: usize = NB_BANDS + 3 * NB_DELTA_CEPS + 2;
const EBAND_5MS: [usize; NB_BANDS] = [
    // 0  200 400 600 800  1k 1.2 1.4 1.6  2k 2.4 2.8 3.2  4k 4.8 5.6 6.8  8k 9.6 12k 15.6 20k
    0, 1, 2, 3, 4, 5, 6, 7, 8, 10, 12, 14, 16, 20, 24, 28, 34, 40, 48, 60, 78, 100,
];

/// The trained model shipped with nnnoiseless 0.5.2.
static WEIGHTS: &[u8] = include_bytes!("weights.rnn");

/// Correlation between two spectra, aggregated into the NB_BANDS triangular bands.
fn compute_band_corr(out: &mut [f32; NB_BANDS], x: &[Cpx], p: &[Cpx]) {
    *out = [0.0; NB_BANDS];
    for i in 0..NB_BANDS - 1 {
        let band_size = (EBAND_5MS[i + 1] - EBAND_5MS[i]) << FRAME_SIZE_SHIFT;
        for j in 0..band_size {
            let frac = j as f32 / band_size as f32;
            let idx = (EBAND_5MS[i] << FRAME_SIZE_SHIFT) + j;
            let corr = x[idx].re * p[idx].re + x[idx].im * p[idx].im;
            out[i] += (1.0 - frac) * corr;
            out[i + 1] += frac * corr;
        }
    }
    out[0] *= 2.0;
    out[NB_BANDS - 1] *= 2.0;
}

/// Spreads per-band gains back over the FFT bins (bins past the last band get 0).
fn interp_band_gain(out: &mut [f32; FREQ_SIZE], band_e: &[f32; NB_BANDS]) {
    *out = [0.0; FREQ_SIZE];
    for i in 0..NB_BANDS - 1 {
        let band_size = (EBAND_5MS[i + 1] - EBAND_5MS[i]) << FRAME_SIZE_SHIFT;
        for j in 0..band_size {
            let frac = j as f32 / band_size as f32;
            let idx = (EBAND_5MS[i] << FRAME_SIZE_SHIFT) + j;
            out[idx] = (1.0 - frac) * band_e[i] + frac * band_e[i + 1];
        }
    }
}

/// Tables shared by every state, built once by [`DenoiseState::new`].
struct CommonState {
    window: [f32; WINDOW_SIZE],
    dct_table: [f32; NB_BANDS * NB_BANDS],
    wnorm: f32,
}

static COMMON: OnceLock<CommonState> = OnceLock::new();

fn init_common() -> CommonState {
    let pi = std::f64::consts::PI;
    let mut window = [0.0; WINDOW_SIZE];
    for i in 0..FRAME_SIZE {
        let sin = (0.5 * pi * (i as f64 + 0.5) / FRAME_SIZE as f64).sin();
        window[i] = (0.5 * pi * sin * sin).sin() as f32;
        window[WINDOW_SIZE - i - 1] = (0.5 * pi * sin * sin).sin() as f32;
    }
    let wnorm = 1_f32 / window.iter().map(|x| x * x).sum::<f32>();

    let mut dct_table = [0.0; NB_BANDS * NB_BANDS];
    for i in 0..NB_BANDS {
        for j in 0..NB_BANDS {
            dct_table[i * NB_BANDS + j] = ((i as f64 + 0.5) * j as f64 * pi / NB_BANDS as f64).cos() as f32;
            if j == 0 {
                dct_table[i * NB_BANDS + j] *= 0.5f32.sqrt();
            }
        }
    }
    CommonState { window, dct_table, wnorm }
}

/// The shared tables. `DenoiseState::new` initialises them, so on the audio thread this is
/// only an atomic load.
fn common() -> &'static CommonState {
    COMMON.get_or_init(init_common)
}

/// Brute-force DCT of size NB_BANDS.
fn dct(out: &mut [f32], x: &[f32; NB_BANDS]) {
    let c = common();
    for i in 0..NB_BANDS {
        let mut sum = 0.0;
        for j in 0..NB_BANDS {
            sum += x[j] * c.dct_table[j * NB_BANDS + i];
        }
        out[i] = (sum as f64 * (2.0 / NB_BANDS as f64).sqrt()) as f32;
    }
}

fn apply_window(output: &mut [f32; WINDOW_SIZE], input: &[f32]) {
    let c = common();
    for ((x, &y), &w) in output.iter_mut().zip(input).zip(&c.window) {
        *x = y * w;
    }
}

fn apply_window_in_place(xs: &mut [f32; WINDOW_SIZE]) {
    let c = common();
    for (x, &w) in xs.iter_mut().zip(&c.window) {
        *x *= w;
    }
}

/// One RNNoise denoiser: feature state, network state and all scratch memory.
///
/// Large (tens of kilobytes), so it is handed out boxed. Feed it consecutive frames of one
/// mono 48 kHz stream; it is `Send`, so it can be built on a control thread and moved to the
/// audio thread.
pub struct DenoiseState {
    /// Most recent gains that we applied.
    lastg: [f32; NB_BANDS],
    rnn: rnn::RnnState,
    feat: features::DenoiseFeatures,
}

impl DenoiseState {
    /// Builds a denoiser with the built-in model. This allocates (and builds the shared tables
    /// on first use); [`DenoiseState::process_frame`] afterwards does not.
    pub fn new() -> Box<DenoiseState> {
        common();
        let model = rnn::RnnModel::from_static_bytes(WEIGHTS).expect("embedded weights.rnn is a valid model");
        Box::new(DenoiseState {
            lastg: [0.0; NB_BANDS],
            rnn: rnn::RnnState::new(model),
            feat: features::DenoiseFeatures::new(),
        })
    }

    /// Denoises one frame of [`FRAME_SIZE`] samples from `input` into `output`, both on a
    /// 16-bit scale (about -32768.0..32767.0, not -1.0..1.0), and returns the probability (0..1)
    /// that the frame holds voice.
    ///
    /// The output lags the input by one frame (overlap-add), and the very first output holds
    /// fade-in artefacts. Never allocates.
    ///
    /// # Panics
    ///
    /// If `input` is not exactly [`FRAME_SIZE`] samples or `output` is shorter.
    pub fn process_frame(&mut self, output: &mut [f32], input: &[f32]) -> f32 {
        let mut g = [0.0; NB_BANDS];
        let mut gf = [1.0; FREQ_SIZE];
        let mut vad_prob = [0.0];

        self.feat.shift_and_filter_input(input);
        let silence = self.feat.compute_frame_features();
        if !silence {
            self.rnn.compute(&mut g, &mut vad_prob, self.feat.features());
            self.feat.pitch_filter(&g);
            for i in 0..NB_BANDS {
                g[i] = g[i].max(0.6 * self.lastg[i]);
                self.lastg[i] = g[i];
            }
            interp_band_gain(&mut gf, &g);
            self.feat.apply_gain(&gf);
        }

        self.feat.frame_synthesis(output);
        vad_prob[0]
    }

    /// Become a copy of `o`'s memory (its history, not its scratch), as if it
    /// had heard the same frames. Never allocates.
    pub fn copy_state_from(&mut self, o: &DenoiseState) {
        self.lastg = o.lastg;
        self.rnn.copy_state_from(&o.rnn);
        self.feat.copy_state_from(&o.feat);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_send<T: Send>() {}

    #[test]
    fn state_is_send() {
        assert_send::<DenoiseState>();
    }

    #[test]
    fn model_parses() {
        assert!(rnn::RnnModel::from_static_bytes(WEIGHTS).is_some());
        assert!(rnn::RnnModel::from_static_bytes(&WEIGHTS[..WEIGHTS.len() - 1]).is_none());
    }

    #[test]
    fn silence_stays_silent() {
        let mut st = DenoiseState::new();
        let mut out = [1.0; FRAME_SIZE];
        for _ in 0..10 {
            let vad = st.process_frame(&mut out, &[0.0; FRAME_SIZE]);
            assert_eq!(vad, 0.0);
            assert!(out.iter().all(|&x| x == 0.0));
        }
    }

    #[test]
    fn sine_passes_with_finite_output() {
        let mut st = DenoiseState::new();
        let mut out = [0.0; FRAME_SIZE];
        let mut energy = 0.0f64;
        for f in 0..100 {
            let input: [f32; FRAME_SIZE] = std::array::from_fn(|i| {
                let t = (f * FRAME_SIZE + i) as f32 / 48_000.0;
                (t * 440.0 * std::f32::consts::TAU).sin() * 10_000.0
            });
            let vad = st.process_frame(&mut out, &input);
            assert!((0.0..=1.0).contains(&vad));
            assert!(out.iter().all(|x| x.is_finite()));
            energy += out.iter().map(|&x| (x as f64).powi(2)).sum::<f64>();
        }
        assert!(energy > 0.0);
    }
}
