//! The recurrent network: one dense input layer, three GRUs and two dense outputs, with 8-bit
//! weights read straight from the embedded `weights.rnn`.

use super::NB_BANDS;

pub(crate) const MAX_NEURONS: usize = 128;
const INPUT_SIZE: usize = 42;
const WEIGHTS_SCALE: f32 = 1.0 / 256.0;

const TANSIG_TABLE: [f32; 201] = [
    0.000000, 0.039979, 0.079830, 0.119427, 0.158649, 0.197375, 0.235496, 0.272905, 0.309507, 0.345214, 0.379949,
    0.413644, 0.446244, 0.477700, 0.507977, 0.537050, 0.564900, 0.591519, 0.616909, 0.641077, 0.664037, 0.685809,
    0.706419, 0.725897, 0.744277, 0.761594, 0.777888, 0.793199, 0.807569, 0.821040, 0.833655, 0.845456, 0.856485,
    0.866784, 0.876393, 0.885352, 0.893698, 0.901468, 0.908698, 0.915420, 0.921669, 0.927473, 0.932862, 0.937863,
    0.942503, 0.946806, 0.950795, 0.954492, 0.957917, 0.961090, 0.964028, 0.966747, 0.969265, 0.971594, 0.973749,
    0.975743, 0.977587, 0.979293, 0.980869, 0.982327, 0.983675, 0.984921, 0.986072, 0.987136, 0.988119, 0.989027,
    0.989867, 0.990642, 0.991359, 0.992020, 0.992631, 0.993196, 0.993718, 0.994199, 0.994644, 0.995055, 0.995434,
    0.995784, 0.996108, 0.996407, 0.996682, 0.996937, 0.997172, 0.997389, 0.997590, 0.997775, 0.997946, 0.998104,
    0.998249, 0.998384, 0.998508, 0.998623, 0.998728, 0.998826, 0.998916, 0.999000, 0.999076, 0.999147, 0.999213,
    0.999273, 0.999329, 0.999381, 0.999428, 0.999472, 0.999513, 0.999550, 0.999585, 0.999617, 0.999646, 0.999673,
    0.999699, 0.999722, 0.999743, 0.999763, 0.999781, 0.999798, 0.999813, 0.999828, 0.999841, 0.999853, 0.999865,
    0.999875, 0.999885, 0.999893, 0.999902, 0.999909, 0.999916, 0.999923, 0.999929, 0.999934, 0.999939, 0.999944,
    0.999948, 0.999952, 0.999956, 0.999959, 0.999962, 0.999965, 0.999968, 0.999970, 0.999973, 0.999975, 0.999977,
    0.999978, 0.999980, 0.999982, 0.999983, 0.999984, 0.999986, 0.999987, 0.999988, 0.999989, 0.999990, 0.999990,
    0.999991, 0.999992, 0.999992, 0.999993, 0.999994, 0.999994, 0.999994, 0.999995, 0.999995, 0.999996, 0.999996,
    0.999996, 0.999997, 0.999997, 0.999997, 0.999997, 0.999997, 0.999998, 0.999998, 0.999998, 0.999998, 0.999998,
    0.999998, 0.999999, 0.999999, 0.999999, 0.999999, 0.999999, 0.999999, 0.999999, 0.999999, 0.999999, 0.999999,
    0.999999, 0.999999, 0.999999, 1.000000, 1.000000, 1.000000, 1.000000, 1.000000, 1.000000, 1.000000, 1.000000,
    1.000000, 1.000000, 1.000000,
];

fn tansig_approx(x: f32) -> f32 {
    // NaN and large inputs saturate, as in the original's reversed comparisons.
    if x.is_nan() || x >= 8.0 {
        return 1.0;
    }
    if x <= -8.0 {
        return -1.0;
    }
    let (mut x, sign) = if x < 0.0 { (-x, -1.0) } else { (x, 1.0) };
    let i = (0.5 + 25.0 * x).floor();
    x -= 0.04 * i;
    let y = TANSIG_TABLE[i as usize];
    let dy = 1.0 - y * y;
    let y = y + x * dy * (1.0 - y * x);
    sign * y
}

fn sigmoid_approx(x: f32) -> f32 {
    0.5 + 0.5 * tansig_approx(0.5 * x)
}

fn relu(x: f32) -> f32 {
    x.max(0.0)
}

#[derive(Clone, Copy)]
enum Activation {
    Tanh,
    Sigmoid,
    Relu,
}

impl Activation {
    fn from_byte(b: u8) -> Option<Activation> {
        match b {
            0 => Some(Activation::Tanh),
            1 => Some(Activation::Sigmoid),
            2 => Some(Activation::Relu),
            _ => None,
        }
    }

    #[inline]
    fn apply(self, x: f32) -> f32 {
        match self {
            Activation::Tanh => tansig_approx(x),
            Activation::Sigmoid => sigmoid_approx(x),
            Activation::Relu => relu(x),
        }
    }
}

/// The model bytes are signed 8-bit values; `include_bytes!` gives `u8`, so reinterpret each one.
#[inline(always)]
fn w(b: u8) -> f32 {
    b as i8 as f32
}

fn copy_i8(dst: &mut [f32], src: &[u8]) {
    for (x, &y) in dst.iter_mut().zip(src) {
        *x = w(y);
    }
}

/// `output[i] += sum_j data[j * stride + offset + i] * input[j]`.
fn mul_add(data: &[u8], stride: usize, offset: usize, output: &mut [f32], input: &[f32]) {
    for (col, &input) in data.chunks_exact(stride).zip(input) {
        for (&x, out) in col[offset..].iter().zip(&mut *output) {
            *out += w(x) * input;
        }
    }
}

struct DenseLayer {
    bias: &'static [u8],
    input_weights: &'static [u8],
    nb_inputs: usize,
    nb_neurons: usize,
    activation: Activation,
}

struct GruLayer {
    bias: &'static [u8],
    input_weights: &'static [u8],
    recurrent_weights: &'static [u8],
    nb_inputs: usize,
    nb_neurons: usize,
    activation: Activation,
}

impl DenseLayer {
    fn compute(&self, output: &mut [f32], input: &[f32]) {
        copy_i8(output, self.bias);
        mul_add(self.input_weights, self.nb_neurons, 0, output, input);
        for out in output.iter_mut() {
            *out = self.activation.apply(*out * WEIGHTS_SCALE);
        }
    }
}

impl GruLayer {
    fn compute(&self, state: &mut [f32], input: &[f32]) {
        let mut z = [0.0; MAX_NEURONS];
        let mut r = [0.0; MAX_NEURONS];
        let mut h = [0.0; MAX_NEURONS];
        let n = self.nb_neurons;
        let stride = 3 * n;

        // Update gate.
        copy_i8(&mut z[..n], &self.bias[..n]);
        mul_add(self.input_weights, stride, 0, &mut z[..n], input);
        mul_add(self.recurrent_weights, stride, 0, &mut z[..n], state);
        for z in z[..n].iter_mut() {
            *z = sigmoid_approx(WEIGHTS_SCALE * *z);
        }

        // Reset gate.
        copy_i8(&mut r[..n], &self.bias[n..2 * n]);
        mul_add(self.input_weights, stride, n, &mut r[..n], input);
        mul_add(self.recurrent_weights, stride, n, &mut r[..n], state);
        for (out, &s) in r[..n].iter_mut().zip(&*state) {
            *out = s * sigmoid_approx(WEIGHTS_SCALE * *out);
        }

        // Output.
        copy_i8(&mut h[..n], &self.bias[2 * n..]);
        mul_add(self.input_weights, stride, 2 * n, &mut h[..n], input);
        mul_add(self.recurrent_weights, stride, 2 * n, &mut h[..n], &r[..n]);
        for ((s, &z), &h) in state.iter_mut().zip(&z[..n]).zip(&h[..n]) {
            let h = self.activation.apply(WEIGHTS_SCALE * h);
            *s = z * *s + (1.0 - z) * h;
        }
    }
}

/// The parsed model: layer shapes plus slices into the embedded weight bytes.
pub(crate) struct RnnModel {
    input_dense: DenseLayer,
    vad_gru: GruLayer,
    noise_gru: GruLayer,
    denoise_gru: GruLayer,
    denoise_output: DenseLayer,
    vad_output: DenseLayer,
}

fn take(bytes: &'static [u8], len: usize) -> Option<(&'static [u8], &'static [u8])> {
    (bytes.len() >= len).then(|| bytes.split_at(len))
}

fn header(bytes: &'static [u8]) -> Option<(usize, usize, Activation, &'static [u8])> {
    let [inputs, neurons, act, rest @ ..] = bytes else { return None };
    // Sizes are signed bytes in the file; negative ones are corrupt.
    if *inputs > 127 || *neurons > 127 {
        return None;
    }
    Some((*inputs as usize, *neurons as usize, Activation::from_byte(*act)?, rest))
}

fn read_dense(bytes: &'static [u8]) -> Option<(DenseLayer, &'static [u8])> {
    let (nb_inputs, nb_neurons, activation, bytes) = header(bytes)?;
    let (input_weights, bytes) = take(bytes, nb_neurons * nb_inputs)?;
    let (bias, bytes) = take(bytes, nb_neurons)?;
    Some((DenseLayer { bias, input_weights, nb_inputs, nb_neurons, activation }, bytes))
}

fn read_gru(bytes: &'static [u8]) -> Option<(GruLayer, &'static [u8])> {
    let (nb_inputs, nb_neurons, activation, bytes) = header(bytes)?;
    let (input_weights, bytes) = take(bytes, 3 * nb_neurons * nb_inputs)?;
    let (recurrent_weights, bytes) = take(bytes, 3 * nb_neurons * nb_neurons)?;
    let (bias, bytes) = take(bytes, 3 * nb_neurons)?;
    Some((GruLayer { bias, input_weights, recurrent_weights, nb_inputs, nb_neurons, activation }, bytes))
}

impl RnnModel {
    /// Parses a model in the nnnoiseless format (layers concatenated, each `<inputs> <neurons>
    /// <activation>` then weights, recurrent weights for GRUs, and bias).
    pub(crate) fn from_static_bytes(bytes: &'static [u8]) -> Option<RnnModel> {
        let (input_dense, bytes) = read_dense(bytes)?;
        let (vad_gru, bytes) = read_gru(bytes)?;
        let (noise_gru, bytes) = read_gru(bytes)?;
        let (denoise_gru, bytes) = read_gru(bytes)?;
        let (denoise_output, bytes) = read_dense(bytes)?;
        let (vad_output, bytes) = read_dense(bytes)?;
        if !bytes.is_empty() {
            return None;
        }
        let shapes_ok = input_dense.nb_inputs == INPUT_SIZE
            && denoise_output.nb_neurons == NB_BANDS
            && vad_output.nb_neurons == 1
            && input_dense.nb_neurons == vad_gru.nb_inputs
            && vad_gru.nb_neurons == vad_output.nb_inputs
            && INPUT_SIZE + input_dense.nb_neurons + vad_gru.nb_neurons == noise_gru.nb_inputs
            && INPUT_SIZE + vad_gru.nb_neurons + noise_gru.nb_neurons == denoise_gru.nb_inputs
            && denoise_gru.nb_neurons == denoise_output.nb_inputs;
        // The fixed-size state and scratch arrays below need every layer to fit.
        let fits = [input_dense.nb_neurons, vad_gru.nb_neurons, noise_gru.nb_neurons, denoise_gru.nb_neurons]
            .iter()
            .all(|&n| n <= MAX_NEURONS);
        if !shapes_ok || !fits {
            return None;
        }
        Some(RnnModel { input_dense, vad_gru, noise_gru, denoise_gru, denoise_output, vad_output })
    }
}

/// The network plus its recurrent state.
pub(crate) struct RnnState {
    model: RnnModel,
    vad_gru_state: [f32; MAX_NEURONS],
    noise_gru_state: [f32; MAX_NEURONS],
    denoise_gru_state: [f32; MAX_NEURONS],
}

impl RnnState {
    /// The GRU states of `o` (the model is the same built-in one).
    pub(crate) fn copy_state_from(&mut self, o: &RnnState) {
        self.vad_gru_state = o.vad_gru_state;
        self.noise_gru_state = o.noise_gru_state;
        self.denoise_gru_state = o.denoise_gru_state;
    }

    pub(crate) fn new(model: RnnModel) -> RnnState {
        RnnState {
            model,
            vad_gru_state: [0.0; MAX_NEURONS],
            noise_gru_state: [0.0; MAX_NEURONS],
            denoise_gru_state: [0.0; MAX_NEURONS],
        }
    }

    /// Runs one frame of `features` (42 values) through the network, writing the 22 band
    /// `gains` and the voice-activity probability `vad` (1 value).
    pub(crate) fn compute(&mut self, gains: &mut [f32], vad: &mut [f32], input: &[f32]) {
        assert_eq!(input.len(), INPUT_SIZE);

        let mut buf = [0.0; MAX_NEURONS * 3];
        let mut denoise_buf = [0.0; MAX_NEURONS * 3];
        let model = &self.model;
        let n_in = model.input_dense.nb_neurons;
        let n_vad = model.vad_gru.nb_neurons;
        let n_noise = model.noise_gru.nb_neurons;
        let vad_state = &mut self.vad_gru_state[..n_vad];
        let noise_state = &mut self.noise_gru_state[..n_noise];
        let denoise_state = &mut self.denoise_gru_state[..model.denoise_gru.nb_neurons];

        model.input_dense.compute(&mut buf[..n_in], input);
        model.vad_gru.compute(vad_state, &buf[..n_in]);
        model.vad_output.compute(vad, vad_state);

        copy(&mut buf[n_in..], vad_state);
        copy(&mut buf[n_in + n_vad..], input);
        model.noise_gru.compute(noise_state, &buf);

        copy(&mut denoise_buf, vad_state);
        copy(&mut denoise_buf[n_vad..], noise_state);
        copy(&mut denoise_buf[n_vad + n_noise..], input);
        model.denoise_gru.compute(denoise_state, &denoise_buf);
        model.denoise_output.compute(gains, denoise_state);
    }
}

fn copy(dst: &mut [f32], src: &[f32]) {
    for (x, y) in dst.iter_mut().zip(src) {
        *x = *y;
    }
}
