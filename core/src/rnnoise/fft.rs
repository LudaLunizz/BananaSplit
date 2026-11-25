//! A small mixed-radix (2/3/4/5) FFT, replacing easyfft/rustfft in the original crate.
//!
//! Everything (twiddles, the stage plan and the scratch buffers) is set up in `new`; the
//! transforms themselves never allocate. Scaling follows rustfft/realfft: neither direction is
//! normalised, so a forward + inverse round trip multiplies by the length.

use std::f64::consts::PI;

/// A complex number, just enough of one for the FFT and the spectral gains.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Cpx {
    pub(crate) re: f32,
    pub(crate) im: f32,
}

impl Cpx {
    pub(crate) const ZERO: Cpx = Cpx { re: 0.0, im: 0.0 };

    #[inline(always)]
    pub(crate) const fn new(re: f32, im: f32) -> Cpx {
        Cpx { re, im }
    }

    #[inline(always)]
    fn add(self, o: Cpx) -> Cpx {
        Cpx::new(self.re + o.re, self.im + o.im)
    }

    #[inline(always)]
    fn sub(self, o: Cpx) -> Cpx {
        Cpx::new(self.re - o.re, self.im - o.im)
    }

    #[inline(always)]
    fn mul(self, o: Cpx) -> Cpx {
        Cpx::new(self.re * o.re - self.im * o.im, self.re * o.im + self.im * o.re)
    }

    #[inline(always)]
    fn scale(self, s: f32) -> Cpx {
        Cpx::new(self.re * s, self.im * s)
    }

    #[inline(always)]
    fn conj(self) -> Cpx {
        Cpx::new(self.re, -self.im)
    }

    /// Multiplies by -i.
    #[inline(always)]
    fn mul_neg_i(self) -> Cpx {
        Cpx::new(self.im, -self.re)
    }

    /// Multiplies by +i.
    #[inline(always)]
    fn mul_i(self) -> Cpx {
        Cpx::new(-self.im, self.re)
    }
}

/// `exp(sign * 2 pi i * num / den)`, computed in f64.
fn cis(sign: f64, num: usize, den: usize) -> Cpx {
    let a = sign * 2.0 * PI * num as f64 / den as f64;
    Cpx::new(a.cos() as f32, a.sin() as f32)
}

/// One Stockham pass: radix `radix` over sub-transforms of length `len`, with stride `stride`.
struct Stage {
    radix: usize,
    len: usize,
    stride: usize,
    /// Start of this stage's twiddles in `ComplexFft::twiddles`: `(radix - 1)` per `q`.
    tw: usize,
}

/// Forward complex FFT (`exp(-2 pi i k n / N)`, unnormalised) of a fixed length.
pub(crate) struct ComplexFft {
    n: usize,
    stages: Vec<Stage>,
    twiddles: Vec<Cpx>,
}

const C3: f32 = 0.866_025_4; // sin(2 pi / 3)
const C5_1: f32 = 0.309_017; // cos(2 pi / 5)
const C5_2: f32 = -0.809_017; // cos(4 pi / 5)
const S5_1: f32 = 0.951_056_5; // sin(2 pi / 5)
const S5_2: f32 = 0.587_785_24; // sin(4 pi / 5)

impl ComplexFft {
    /// Plans a transform of length `n`; `n` must factor into 2, 3 and 5.
    pub(crate) fn new(n: usize) -> ComplexFft {
        let mut radices = Vec::new();
        let mut rest = n;
        for p in [4, 2, 3, 5] {
            while rest.is_multiple_of(p) {
                radices.push(p);
                rest /= p;
            }
        }
        assert!(rest == 1, "FFT length {n} must factor into 2, 3 and 5");

        let mut stages = Vec::with_capacity(radices.len());
        let mut twiddles = Vec::new();
        let mut len = n;
        let mut stride = 1;
        for &radix in &radices {
            let m = len / radix;
            let tw = twiddles.len();
            for q in 0..m {
                for k in 1..radix {
                    twiddles.push(cis(-1.0, q * k, len));
                }
            }
            stages.push(Stage { radix, len, stride, tw });
            len = m;
            stride *= radix;
        }
        ComplexFft { n, stages, twiddles }
    }

    /// Transforms `data` in place; `work` is scratch of the same length.
    pub(crate) fn forward(&self, data: &mut [Cpx], work: &mut [Cpx]) {
        assert!(data.len() == self.n && work.len() == self.n);
        let mut x: &mut [Cpx] = data;
        let mut y: &mut [Cpx] = work;
        for st in &self.stages {
            self.stage(st, x, y);
            std::mem::swap(&mut x, &mut y);
        }
        // After an odd number of passes the result sits in the scratch buffer.
        if self.stages.len() % 2 == 1 {
            y.copy_from_slice(x);
        }
    }

    fn stage(&self, st: &Stage, x: &[Cpx], y: &mut [Cpx]) {
        // Input: `radix` blocks of `m` runs of `stride` values; output: `m` chunks of `radix`
        // runs. Slicing everything to exactly `s` long up front lets the inner loops run
        // without bounds checks.
        let s = st.stride;
        let m = st.len / st.radix;
        let sm = s * m;
        let tw = &self.twiddles[st.tw..st.tw + m * (st.radix - 1)];
        let run = |block: usize, q: usize| &x[block * sm + q * s..][..s];
        match st.radix {
            2 => {
                for (q, yq) in y.chunks_exact_mut(2 * s).enumerate() {
                    let w1 = tw[q];
                    let (a0, a1) = (run(0, q), run(1, q));
                    let (y0, y1) = yq.split_at_mut(s);
                    let y1 = &mut y1[..s];
                    for j in 0..s {
                        y0[j] = a0[j].add(a1[j]);
                        y1[j] = a0[j].sub(a1[j]).mul(w1);
                    }
                }
            }
            3 => {
                for (q, yq) in y.chunks_exact_mut(3 * s).enumerate() {
                    let (w1, w2) = (tw[2 * q], tw[2 * q + 1]);
                    let (a0, a1, a2) = (run(0, q), run(1, q), run(2, q));
                    let (y0, rest) = yq.split_at_mut(s);
                    let (y1, y2) = rest.split_at_mut(s);
                    let y2 = &mut y2[..s];
                    for j in 0..s {
                        let t1 = a1[j].add(a2[j]);
                        let t2 = a1[j].sub(a2[j]).scale(C3).mul_neg_i();
                        let m1 = a0[j].sub(t1.scale(0.5));
                        y0[j] = a0[j].add(t1);
                        y1[j] = m1.add(t2).mul(w1);
                        y2[j] = m1.sub(t2).mul(w2);
                    }
                }
            }
            4 => {
                for (q, yq) in y.chunks_exact_mut(4 * s).enumerate() {
                    let (w1, w2, w3) = (tw[3 * q], tw[3 * q + 1], tw[3 * q + 2]);
                    let (a0, a1, a2, a3) = (run(0, q), run(1, q), run(2, q), run(3, q));
                    let (y0, rest) = yq.split_at_mut(s);
                    let (y1, rest) = rest.split_at_mut(s);
                    let (y2, y3) = rest.split_at_mut(s);
                    let y3 = &mut y3[..s];
                    for j in 0..s {
                        let t0 = a0[j].add(a2[j]);
                        let t1 = a0[j].sub(a2[j]);
                        let t2 = a1[j].add(a3[j]);
                        let t3 = a1[j].sub(a3[j]).mul_neg_i();
                        y0[j] = t0.add(t2);
                        y1[j] = t1.add(t3).mul(w1);
                        y2[j] = t0.sub(t2).mul(w2);
                        y3[j] = t1.sub(t3).mul(w3);
                    }
                }
            }
            5 => {
                for (q, yq) in y.chunks_exact_mut(5 * s).enumerate() {
                    let w = &tw[4 * q..4 * q + 4];
                    let (a0, a1, a2, a3, a4) = (run(0, q), run(1, q), run(2, q), run(3, q), run(4, q));
                    let (y0, rest) = yq.split_at_mut(s);
                    let (y1, rest) = rest.split_at_mut(s);
                    let (y2, rest) = rest.split_at_mut(s);
                    let (y3, y4) = rest.split_at_mut(s);
                    let y4 = &mut y4[..s];
                    for j in 0..s {
                        let t1 = a1[j].add(a4[j]);
                        let t2 = a2[j].add(a3[j]);
                        let t3 = a1[j].sub(a4[j]);
                        let t4 = a2[j].sub(a3[j]);
                        let m1 = a0[j].add(t1.scale(C5_1)).add(t2.scale(C5_2));
                        let m2 = a0[j].add(t1.scale(C5_2)).add(t2.scale(C5_1));
                        let n1 = t3.scale(S5_1).add(t4.scale(S5_2)).mul_neg_i();
                        let n2 = t3.scale(S5_2).sub(t4.scale(S5_1)).mul_neg_i();
                        y0[j] = a0[j].add(t1).add(t2);
                        y1[j] = m1.add(n1).mul(w[0]);
                        y2[j] = m2.add(n2).mul(w[1]);
                        y3[j] = m2.sub(n2).mul(w[2]);
                        y4[j] = m1.sub(n1).mul(w[3]);
                    }
                }
            }
            _ => unreachable!("radix {} is not planned", st.radix),
        }
    }
}

/// Real FFT of even length `N` through a complex FFT of length `N / 2`, with the same
/// conventions as realfft: the forward output has `N / 2 + 1` bins with zero imaginary parts at
/// DC and Nyquist, and the inverse ignores those two imaginary parts.
pub(crate) struct RealFft {
    half: ComplexFft,
    /// `exp(-2 pi i k / N)` for `k` in `0..=N / 2`.
    post: Vec<Cpx>,
    buf: Vec<Cpx>,
    work: Vec<Cpx>,
}

impl RealFft {
    /// Plans a real transform of length `n` (even, `n / 2` factoring into 2, 3 and 5).
    pub(crate) fn new(n: usize) -> RealFft {
        assert!(n.is_multiple_of(2));
        let m = n / 2;
        RealFft {
            half: ComplexFft::new(m),
            post: (0..=m).map(|k| cis(-1.0, k, n)).collect(),
            buf: vec![Cpx::ZERO; m],
            work: vec![Cpx::ZERO; m],
        }
    }

    /// Forward transform: `input` has length `N`, `output` length `N / 2 + 1`.
    pub(crate) fn forward(&mut self, input: &[f32], output: &mut [Cpx]) {
        let m = self.buf.len();
        assert!(input.len() == 2 * m && output.len() == m + 1);
        for (z, &[re, im]) in self.buf.iter_mut().zip(input.as_chunks::<2>().0) {
            *z = Cpx::new(re, im);
        }
        self.half.forward(&mut self.buf, &mut self.work);

        let z = &self.buf;
        output[0] = Cpx::new(z[0].re + z[0].im, 0.0);
        output[m] = Cpx::new(z[0].re - z[0].im, 0.0);
        for k in 1..m {
            let a = z[k];
            let b = z[m - k].conj();
            let even = a.add(b).scale(0.5);
            // (a - b) / (2i)
            let odd = a.sub(b).mul_neg_i().scale(0.5);
            output[k] = even.add(self.post[k].mul(odd));
        }
    }

    /// Inverse transform (unnormalised): `input` has length `N / 2 + 1`, `output` length `N`.
    pub(crate) fn inverse(&mut self, input: &[Cpx], output: &mut [f32]) {
        let m = self.buf.len();
        assert!(input.len() == m + 1 && output.len() == 2 * m);
        let dc = Cpx::new(input[0].re, 0.0);
        let nyquist = Cpx::new(input[m].re, 0.0);
        for k in 0..m {
            let a = if k == 0 { dc } else { input[k] };
            let b = if k == 0 { nyquist } else { input[m - k] }.conj();
            let even = a.add(b);
            let odd = a.sub(b).mul(self.post[k].conj());
            // Inverse through the forward transform: conj in, conj out.
            self.buf[k] = even.add(odd.mul_i()).conj();
        }
        self.half.forward(&mut self.buf, &mut self.work);
        for (pair, z) in output.as_chunks_mut::<2>().0.iter_mut().zip(&self.buf) {
            pair[0] = z.re;
            pair[1] = -z.im;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn naive_dft(x: &[Cpx], sign: f64) -> Vec<Cpx> {
        let n = x.len();
        (0..n)
            .map(|k| {
                let (mut re, mut im) = (0.0f64, 0.0f64);
                for (t, v) in x.iter().enumerate() {
                    let a = sign * 2.0 * PI * ((k * t) % n) as f64 / n as f64;
                    re += v.re as f64 * a.cos() - v.im as f64 * a.sin();
                    im += v.re as f64 * a.sin() + v.im as f64 * a.cos();
                }
                Cpx::new(re as f32, im as f32)
            })
            .collect()
    }

    fn test_signal(n: usize) -> Vec<f32> {
        (0..n).map(|i| ((i * 7919 % 1009) as f32 / 1009.0 - 0.5) * 3.0 + (i as f32 * 0.05).sin()).collect()
    }

    #[test]
    fn complex_matches_naive_dft() {
        for n in [1, 2, 3, 4, 5, 8, 15, 30, 60, 120, 480, 960] {
            let sig = test_signal(2 * n);
            let x: Vec<Cpx> = sig.as_chunks::<2>().0.iter().map(|&[re, im]| Cpx::new(re, im)).collect();
            let want = naive_dft(&x, -1.0);
            let mut got = x.clone();
            let mut work = vec![Cpx::ZERO; n];
            ComplexFft::new(n).forward(&mut got, &mut work);
            for (g, w) in got.iter().zip(&want) {
                assert!((g.re - w.re).abs() < 1e-3 && (g.im - w.im).abs() < 1e-3, "n={n}: {g:?} vs {w:?}");
            }
        }
    }

    #[test]
    fn real_forward_and_inverse_match_naive() {
        let n = 960;
        let sig = test_signal(n);
        let x: Vec<Cpx> = sig.iter().map(|&r| Cpx::new(r, 0.0)).collect();
        let want = naive_dft(&x, -1.0);
        let mut fft = RealFft::new(n);
        let mut spec = vec![Cpx::ZERO; n / 2 + 1];
        fft.forward(&sig, &mut spec);
        for (g, w) in spec.iter().zip(&want) {
            assert!((g.re - w.re).abs() < 1e-3 && (g.im - w.im).abs() < 1e-3);
        }
        assert_eq!(spec[0].im, 0.0);
        assert_eq!(spec[n / 2].im, 0.0);

        // Unnormalised inverse: round trip gives n times the input.
        let mut back = vec![0.0; n];
        fft.inverse(&spec, &mut back);
        for (b, s) in back.iter().zip(&sig) {
            assert!((b / n as f32 - s).abs() < 1e-5);
        }
    }
}
