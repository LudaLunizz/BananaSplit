//! Real-time mixing engine.
//!
//! Signal flow (Voicemeeter Banana's topology, with up to 8 input strips and 8 buses):
//!
//! ```text
//!  strip input (L,R) + VBAN in ─► sanitize ─► [mono] ─► hum ─► denoise ─► gate ─► comp ─► EQ ─► passion ─► [insert] ─► gain × fader × pan, mute/solo ─► ducker ─► clip guard ─► meter ─┬─► route V1 ─┐
//!                                                                                                                                                                                      ├─► route V2  │
//!                                                                                                                                                                                      ├─► ...       ├─► bus sum ─►
//!                                                                                                                                                                                      └─► route B2 ─┘
//!  (+ player, on the buses it is routed to)
//!  (+ other buses routed here) ─► [mono] ─► EQ ─► gain × fader × balance, mute ─► limiter ─► meter ─┬─► out
//!                                                                                                  └─► other buses (sends)
//! ```
//!
//! A bus can feed other buses ("sends", e.g. B1 into V1 to hear the stream
//! mix): after its fader, like a strip. Buses are finished in an order where
//! every bus comes after the buses feeding it, so a send adds no latency
//! of its own; a send that would close a loop is never made. A bus with its
//! limiter on is late by the limiter's look-ahead (about 1.2 ms, see
//! [`crate::limiter`]), and so is everything it sends: a strip that reaches
//! a bus both straight and through a limited bus is heard twice, that far
//! apart.
//!
//! The input gain ("trim", the GAIN knob) and the pan / balance are applied
//! together with the fader as one ramped gain per side. The EQ is linear,
//! so this is the same as applying the input gain before it. At 0 dB and
//! centre they are exactly 1.0, so the signal is unchanged bit for bit.
//!
//! Recorder and VBAN out take strips after their fader and buses as they
//! leave the mixer (see [`crate::recorder`], [`crate::vban`]).
//!
//! Guarantees of [`Engine::process`]:
//! * **Sample-synchronous.** Every strip and every bus is computed in the same
//!   call for the same frame range, so a sample entering any strip at frame
//!   `k` leaves every bus at frame `k` of the same cycle. The engine adds
//!   **zero** samples of latency; total latency is only the audio server's
//!   period(s).
//! * **Real-time safe.** No allocation, no locks, no syscalls, no panics for
//!   any input. Parameters are read from atomics once per cycle.
//! * **Click-free.** Every gain change (fader, mute, solo, routing toggle) is
//!   ramped linearly across one cycle and lands exactly on its target on the
//!   last sample of that cycle.
//! * **Recorder tap.** With a recorder attached ([`Engine::attach_recorder`]),
//!   the post-fader strips and the finished buses of the same cycle are
//!   handed to it at the end of `process`, still with no allocation, locks
//!   or syscalls (see [`crate::recorder`]).
//! * **EQ.** Every strip and bus has a 6-band parametric EQ ([`crate::eq`]);
//!   off (the default) or flat, it leaves the signal bit for bit unchanged.
//! * **Limiter.** Every bus ends in a brickwall limiter ([`crate::limiter`]):
//!   nothing leaves it (device, cable, sends, recorder, VBAN) over its limit,
//!   whatever the fader says. Off (the default), it leaves the signal bit for
//!   bit unchanged.
//! * **Gate and compressor.** Every strip has both, before its EQ
//!   ([`crate::dynamics`]); their detectors read the level after the input
//!   gain. Off (the default), they leave the signal bit for bit unchanged.
//! * **Ducker and clip guard.** Every strip has both, after its fader
//!   ([`crate::dynamics::DuckRt`], [`crate::limiter`]). The ducker turns the
//!   strip down while its key strip (usually the microphone) sounds; it reads
//!   the key after that strip's fader and mute, in the same cycle, and every
//!   ducker reads its key before any strip is ducked, so the order of the
//!   strips never matters and nothing is late. The clip guard holds the strip
//!   under its ceiling before it reaches any bus. Off (the default), both
//!   leave the signal bit for bit unchanged.
//! * **Hum remover and noise suppressor.** Every strip has both, first in
//!   line ([`crate::cleanup`]). Off (the default), bit for bit unchanged.
//!   The noise suppressor works in 10 ms frames with a one-frame overlap: a
//!   strip with it on is the one exception to "zero latency", it reaches the
//!   buses 960 samples (20 ms) late.
//! * **Insert.** With inserts attached ([`Engine::attach_inserts`]), a
//!   strip can run one effect (a plug-in, see [`crate::insert`]) after its
//!   EQ and Passion Fruit pad. Such a strip applies its input gain just
//!   before the effect instead of with the fader; the effect's own latency
//!   is its own (the engine adds none and does not delay the other strips
//!   to match). A strip without one is bit for bit unchanged.
//! * **VBAN.** With VBAN attached ([`Engine::attach_vban`]), incoming network
//!   streams are added to their strips' inputs at the start of `process`
//!   and outgoing streams are fed at the end, through preallocated
//!   lock-free rings (see [`crate::vban`]).
//! * **Player.** With a player attached ([`Engine::attach_player`]), a
//!   recording being played back is added to the buses it is routed to,
//!   before their EQ and fader (see [`crate::player`]).
//! * **Sample rate.** The audio server's rate is [`Shared::sample_rate`];
//!   when it changes, the engine re-tunes its EQs and tells the recorder,
//!   VBAN and the player through their taps.
//! * **Meters.** Every strip and bus has two: after its fader
//!   ([`StripParams::peak`]) and at its input ([`StripParams::input_peak`],
//!   after mono and the input gain), which keeps showing what comes in while
//!   the channel is muted.

use crate::cleanup::CleanRt;
use crate::dynamics::{CG_CEILING, DuckRt, DynParams, DynRt, GUARD, K_KEY, duck_key_index};
use crate::eq::{EqParams, EqRt};
use crate::insert::{InsertTap, Slot};
use crate::limiter::{LimitParams, LimitRt, TruePeakRt};
use crate::passion::{PassionParams, PassionRt};
use crate::player::{PlayRt, PlayTap};
use crate::recorder::{RecRt, RecTap};
use crate::util::ramp;
use crate::vban::{VbanRt, VbanTap};
use std::array;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU16, AtomicU32, Ordering::Relaxed};

/// Number of input strips (shown as 1..8; index 0..7). How many of them are
/// in use is the config's [`crate::config::Layout`]; the others are silent.
pub const NUM_STRIPS: usize = 8;
/// Number of output buses (index 0..7 for V1..V5, B1..B3; see [`BUS_IDS`]).
pub const NUM_BUSES: usize = 8;
/// The buses as people see them: V1..V5 are mixes in the middle of the
/// line (inputs go into them, they feed B1/B2 and may also play to a device
/// of their own), B1 is the mic out (a virtual microphone for Discord, OBS,
/// ...), B2 the system out (the default output device) and B3 one more
/// virtual output. Any bus can have a device, a virtual cable, or both (its
/// `connect` lines and its `cable` decide). V4, V5 and B3 came in 2.9.34
/// with the layout (up to then: V1..V3, B1, B2).
pub const BUS_IDS: [&str; NUM_BUSES] = ["V1", "V2", "V3", "V4", "V5", "B1", "B2", "B3"];
/// The names up to 2.8.24 (A1..A3 for V1..V3). Still read everywhere a bus
/// is named (config, scenes, the API, recorder links, VBAN sources), and
/// still used where the system or other programs remember a name: JACK /
/// PipeWire port and cable node names (`BananaSplit:A1_L`,
/// `bananasplit_out_a1`) and the Splitter endpoints on Windows.
pub const LEGACY_BUS_IDS: [&str; NUM_BUSES] = ["A1", "A2", "A3", "A4", "A5", "B1", "B2", "B3"];
/// V1..V5: the buses before B1.
pub const NUM_PHYSICAL_BUSES: usize = 5;
/// Index of B1 (the mic out) and B2 (the system out) in [`BUS_IDS`].
pub const B1: usize = NUM_PHYSICAL_BUSES;
/// See [`B1`].
pub const B2: usize = NUM_PHYSICAL_BUSES + 1;

/// How many strips, V buses and B buses are in use (`[global]` `strips`,
/// `v_buses`, `b_buses`). The others are silent, hidden and get no virtual
/// cable or connection; their settings are kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    /// Strips in use, 1..=8: strips 1..=`strips`.
    pub strips: usize,
    /// V buses in use, 1..=5: V1..=V`v`.
    pub v: usize,
    /// B buses in use, 2..=3: B1..=B`b`.
    pub b: usize,
}

impl Layout {
    /// What every BananaSplit up to 2.9.33 had, and still the default.
    pub const CLASSIC: Layout = Layout { strips: 6, v: 3, b: 2 };
    /// The fewest of each.
    pub const MIN: Layout = Layout { strips: 1, v: 1, b: 2 };
    /// The most of each (Voicemeeter Potato's size).
    pub const MAX: Layout = Layout { strips: NUM_STRIPS, v: NUM_PHYSICAL_BUSES, b: NUM_BUSES - NUM_PHYSICAL_BUSES };

    /// Every count within [`Layout::MIN`] ..= [`Layout::MAX`]?
    pub fn valid(self) -> bool {
        (Self::MIN.strips..=Self::MAX.strips).contains(&self.strips)
            && (Self::MIN.v..=Self::MAX.v).contains(&self.v)
            && (Self::MIN.b..=Self::MAX.b).contains(&self.b)
    }

    /// Is channel `ch` (0..8 strips, then the buses) in use?
    pub fn has(self, ch: usize) -> bool {
        match ch.checked_sub(NUM_STRIPS) {
            None => ch < self.strips,
            Some(b) if b < NUM_PHYSICAL_BUSES => b < self.v,
            Some(b) => b - NUM_PHYSICAL_BUSES < self.b,
        }
    }

    /// The channels not in use, one bit per channel (see [`Shared::off`]).
    pub fn off(self) -> u16 {
        (0..NUM_STRIPS + NUM_BUSES).filter(|&c| !self.has(c)).fold(0, |m, c| m | 1 << c)
    }

    /// The layout an [`Layout::off`] mask was made from.
    pub fn from_off(off: u16) -> Layout {
        let used = |r: std::ops::Range<usize>| r.filter(|&c| off & (1 << c) == 0).count();
        let v0 = NUM_STRIPS;
        let b0 = NUM_STRIPS + NUM_PHYSICAL_BUSES;
        Layout { strips: used(0..v0), v: used(v0..b0), b: used(b0..NUM_STRIPS + NUM_BUSES) }
    }
}

/// The bus a name stands for: `V1`..`V3`, `B1`, `B2`, or the old `A1`..`A3`,
/// in any case.
pub fn bus_index(id: &str) -> Option<usize> {
    let id = id.trim();
    let at = |ids: &[&str; NUM_BUSES]| ids.iter().position(|b| b.eq_ignore_ascii_case(id));
    at(&BUS_IDS).or_else(|| at(&LEGACY_BUS_IDS))
}
/// Bit mask with every bus set.
pub const ALL_BUSES: u8 = u8::MAX >> (8 - NUM_BUSES);
/// Largest period the engine will process. JACK2 and PipeWire both cap at
/// 8192 by default; we allow twice that. Larger periods produce silence and
/// increment [`Shared::oversize_cycles`] instead of allocating.
pub const MAX_FRAMES: usize = 16384;
/// Lowest fader setting, dB (the lower end of [`clamp_db`]) on strips and buses.
pub const MIN_GAIN_DB: f32 = -60.0;
/// Highest fader setting, dB (the upper end of [`clamp_db`]) on strips and buses.
pub const MAX_GAIN_DB: f32 = 12.0;
/// Range of the input gain (the GAIN knob), applied with the fader.
pub const MIN_TRIM_DB: f32 = -24.0;
/// Highest input gain (GAIN knob), dB; see [`MIN_TRIM_DB`].
pub const MAX_TRIM_DB: f32 = 24.0;

/// f32 stored in an `AtomicU32`.
#[derive(Debug, Default)]
pub struct AtomicF32(AtomicU32);

impl AtomicF32 {
    /// A value holding `v`.
    pub fn new(v: f32) -> Self {
        Self(AtomicU32::new(v.to_bits()))
    }
    /// The current value. Lock-free, relaxed ordering; safe on the audio thread.
    #[inline]
    pub fn load(&self) -> f32 {
        f32::from_bits(self.0.load(Relaxed))
    }
    /// Replace the value with `v`. Lock-free, relaxed ordering; safe on the audio thread.
    #[inline]
    pub fn store(&self, v: f32) {
        self.0.store(v.to_bits(), Relaxed)
    }
}

/// Peak meter written by the audio thread, read-and-reset by the UI.
///
/// For non-negative finite f32 values the IEEE-754 bit pattern is monotonic
/// when read as u32, so `fetch_max` on the bits is a lock-free float max.
#[derive(Debug, Default)]
pub struct PeakMeter(AtomicU32);

impl PeakMeter {
    #[inline]
    fn push(&self, v: f32) {
        // Samples are sanitized before they are metered, but a huge finite
        // one times a gain can still overflow to infinity: that reads as
        // the loudest finite value.
        let v = if v.is_nan() { 0.0 } else { v.abs().min(f32::MAX) };
        self.0.fetch_max(v.to_bits(), Relaxed);
    }
    /// Returns the peak (linear) since the last call and resets it.
    pub fn take(&self) -> f32 {
        f32::from_bits(self.0.swap(0, Relaxed))
    }

    #[cfg(test)]
    pub(crate) fn push_for_test(&self, v: f32) {
        self.push(v);
    }
}

/// Settings and meters of one input strip, shared between the control threads and the audio thread.
///
/// The audio thread reads the settings once per cycle and writes the meters.
#[derive(Debug, Default)]
pub struct StripParams {
    /// Fader, dB.
    pub gain_db: AtomicF32,
    /// Input gain (GAIN knob), dB.
    pub trim_db: AtomicF32,
    /// Pan / balance, -1 (left) .. 0 (centre) .. +1 (right).
    pub pan: AtomicF32,
    /// Silence the strip's output to the buses; its input meter keeps running.
    pub mute: AtomicBool,
    /// Solo: while any strip is soloed, every strip that is not soloed is silenced as if muted.
    pub solo: AtomicBool,
    /// Sum left and right to mono at the strip's input (both sides get the average).
    pub mono: AtomicBool,
    /// Bit `b` set => strip feeds bus `b` (V1 = bit 0 ... B3 = bit 7).
    pub routes: AtomicU8,
    /// Level after the fader (what the strip sends).
    pub peak: [PeakMeter; 2],
    /// Level at the input (after mono and the input gain, before EQ, pan
    /// and fader), also while the strip is muted or soloed out.
    pub input_peak: [PeakMeter; 2],
    /// The strip's 6-band EQ.
    pub eq: EqParams,
    /// Gate and compressor (before the EQ).
    pub dynamics: DynParams,
    /// The Passion Fruit tone pad (after the EQ).
    pub passion: PassionParams,
}

/// Settings and meters of one bus, shared between the control threads and the audio thread.
///
/// The audio thread reads the settings once per cycle and writes the meters.
#[derive(Debug, Default)]
pub struct BusParams {
    /// Fader, dB.
    pub gain_db: AtomicF32,
    /// Gain before the fader (GAIN knob), dB.
    pub trim_db: AtomicF32,
    /// Balance, -1 (left) .. 0 (centre) .. +1 (right).
    pub pan: AtomicF32,
    /// Silence the bus's output; its input meter keeps running.
    pub mute: AtomicBool,
    /// Sum left and right to mono at the bus's input (both sides get the average).
    pub mono: AtomicBool,
    /// Bit `d` set => this bus feeds bus `d` after its fader (its own bit
    /// is ignored, and so is a send that would close a loop).
    pub routes: AtomicU8,
    /// Level after the fader and the limiter (what leaves the bus).
    pub peak: [PeakMeter; 2],
    /// Level of the bus sum (after mono and the input gain, before EQ,
    /// balance and fader), also while the bus is muted.
    pub input_peak: [PeakMeter; 2],
    /// The bus's 6-band EQ.
    pub eq: EqParams,
    /// Brickwall limiter, the bus's last stage (after the fader).
    pub limit: LimitParams,
}

/// [`Shared::off`]: the channels not in use, one bit per channel.
#[derive(Debug)]
pub struct Off(AtomicU16);

impl Default for Off {
    fn default() -> Self {
        Off(AtomicU16::new(Layout::CLASSIC.off()))
    }
}

impl Off {
    /// The mask now. Lock-free; safe on the audio thread.
    #[inline]
    pub fn load(&self) -> u16 {
        self.0.load(Relaxed)
    }
    /// Set the mask (from a [`Layout::off`]).
    pub fn store(&self, off: u16) {
        self.0.store(off, Relaxed)
    }
}

/// State shared between the audio thread and the control/UI thread.
#[derive(Debug, Default)]
pub struct Shared {
    /// The input strips, index 0..7 (strips 1..8).
    pub strips: [StripParams; NUM_STRIPS],
    /// The output buses, index 0..7 in the order of [`BUS_IDS`] (V1..V5, B1..B3).
    pub buses: [BusParams; NUM_BUSES],
    /// Channels not in use (see [`Layout`]): bit 0..7 = strips 1..8, bit
    /// 8..15 = buses V1..B3. Such a strip is silent (and its solo counts
    /// for nothing), nothing reaches such a bus and it plays silence.
    /// It starts as [`Layout::CLASSIC`]; the apps set it from the config.
    pub off: Off,
    /// Incremented by the backend's xrun callback.
    pub xruns: AtomicU32,
    /// Cycles larger than MAX_FRAMES (output was silenced).
    pub oversize_cycles: AtomicU32,
    /// Audio cycles that panicked and were played as silence (see
    /// [`guard_cycle`]). Only grows.
    pub panics: AtomicU32,
    /// Channels linked to the recorder: bit 0..7 = strips 1..8,
    /// bit 8..15 = buses V1..B3 (see [`crate::recorder::source_id`]).
    pub rec_links: AtomicU16,
    /// The audio server's sample rate, 0 = not known yet. The backend sets
    /// it once the server runs the mixer, and again whenever it changes.
    pub sample_rate: AtomicU32,
    /// Cycles processed so far (wrapping): the backend waits for the first.
    pub cycles: AtomicU32,
    /// The Soundboard pads' player: a second player that joins the buses
    /// like the recorder's (every engine has it, no attach needed).
    pub pads: Arc<PlayTap>,
}

impl Shared {
    /// A new set of parameters at their defaults, ready to share between the threads.
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// EQ of channel `ch` (0..7 strips, 8..15 buses).
    pub fn eq(&self, ch: usize) -> &EqParams {
        if ch < NUM_STRIPS { &self.strips[ch].eq } else { &self.buses[ch - NUM_STRIPS].eq }
    }

    /// Switch the route from strip `strip` to bus `bus` on if it is off, off if it is on.
    ///
    /// # Panics
    ///
    /// Panics if `strip` is `NUM_STRIPS` or more. A `bus` from `NUM_BUSES` up is
    /// ignored (it would flip a bit that is no bus, or wrap round to another one).
    pub fn toggle_route(&self, strip: usize, bus: usize) {
        let routes = &self.strips[strip].routes;
        if bus < NUM_BUSES {
            routes.fetch_xor(1 << bus, Relaxed);
        }
    }

    /// The bus-to-bus sends, as set (own bits cleared).
    pub fn bus_routes(&self) -> [u8; NUM_BUSES] {
        array::from_fn(|b| self.buses[b].routes.load(Relaxed) & ALL_BUSES & !(1 << b))
    }

    /// What reaches bus `bus` now (see [`sources`]), from the channels in use.
    pub fn sources(&self, bus: usize) -> Sources {
        let off = self.off.load();
        let on = buses_on(off);
        let routes: [u8; NUM_STRIPS] =
            array::from_fn(|s| if off & (1 << s) == 0 { self.strips[s].routes.load(Relaxed) & on } else { 0 });
        let sends = self.bus_routes();
        sources(&routes, &array::from_fn(|b| if on & (1 << b) != 0 { sends[b] & on } else { 0 }), bus)
    }

    /// Would bus `from` feeding bus `to` close a loop (or is it the same bus)?
    pub fn send_loops(&self, from: usize, to: usize) -> bool {
        from == to || reach(&self.bus_routes(), to) & (1 << from) != 0
    }

    /// The recorder links of the channels in use: a hidden channel keeps its
    /// link for when it is shown again, but is neither recorded nor shown armed.
    pub fn rec_links_in_use(&self) -> u16 {
        self.rec_links.load(Relaxed) & !self.off.load()
    }

    /// Link/unlink recorder source `src` (0..7 strips, 8..15 buses).
    pub fn toggle_rec_link(&self, src: usize) {
        if src < NUM_STRIPS + NUM_BUSES {
            self.rec_links.fetch_xor(1 << src, Relaxed);
        }
    }
}

/// Panicking cycles in a row after which [`guard_cycle`] backs off.
pub const PANIC_RUN: u32 = 100;
/// While it backs off, [`guard_cycle`] tries one cycle in this many again.
pub const PANIC_PROBE: u32 = 1000;

thread_local! {
    /// Panicking cycles in a row on this thread (a cycle that goes through
    /// sets it to 0); while it backs off, the cycles it has skipped on top.
    /// A `const` cell with no destructor: reading it allocates nothing.
    static PANIC_RUN_NOW: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Run one audio cycle so that a panic in it does not end the audio thread
/// (or, in a JACK callback, abort the whole process): `true` if `cycle`
/// returned, `false` if it panicked. Then `panics` has gone up by one and the
/// caller must write silence to every output of this cycle, since `cycle` may
/// have left them half written.
///
/// On the normal path this is one `catch_unwind`: no allocation, no lock. The
/// panic path allocates (the panic message, its payload, the panic hook's
/// output), which is accepted for a cycle that is already lost.
///
/// A bug that panics in every cycle would print its message from the audio
/// thread hundreds of times a second. So after [`PANIC_RUN`] panicking cycles
/// in a row on a thread the guard backs off: it returns `false` without
/// running `cycle` (the caller writes silence as usual; `panics` does not
/// count these skipped cycles) and tries one cycle in [`PANIC_PROBE`] again.
/// The first cycle that goes through ends the back-off.
///
/// What is assumed about the state a panic leaves behind: the engine and its
/// taps hold plain numbers, buffers and single-producer rings whose indexes
/// are published (Release) only after the slots are written, and no lock is
/// held in a cycle. So a cycle cut short cannot break memory safety or leave a
/// lock poisoned; at worst some filter, gain or reader state is as far as the
/// cycle got (a click, a few frames missing in a recording or a stream), and
/// the next cycle runs from there. That is why the caller goes on with the
/// same state instead of rebuilding it (`AssertUnwindSafe`).
#[inline]
pub fn guard_cycle(panics: &AtomicU32, cycle: impl FnOnce()) -> bool {
    let run = PANIC_RUN_NOW.with(|r| r.get());
    if run >= PANIC_RUN && !(run - PANIC_RUN).is_multiple_of(PANIC_PROBE) {
        // backing off: this cycle is skipped (silence), not tried
        PANIC_RUN_NOW.with(|r| r.set(run + 1));
        return false;
    }
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(cycle)) {
        Ok(()) => {
            PANIC_RUN_NOW.with(|r| r.set(0));
            true
        }
        Err(payload) => {
            // Dropped here (freeing is no worse than the allocations the
            // panic already made); kept, a panic in every cycle would leak.
            drop(payload);
            panics.fetch_add(1, Relaxed);
            // a failed try while backing off starts the wait again
            PANIC_RUN_NOW.with(|r| r.set(if run >= PANIC_RUN { PANIC_RUN + 1 } else { run + 1 }));
            false
        }
    }
}

/// Linear gain for `db` decibels (0 dB is 1.0).
#[inline]
pub fn db_to_gain(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

/// Decibels for the linear gain `g`; a gain of 1e-6 or less (and so silence) gives -120 dB.
#[inline]
pub fn gain_to_db(g: f32) -> f32 {
    if g <= 1e-6 { -120.0 } else { 20.0 * g.log10() }
}

/// A fader setting in dB limited to [`MIN_GAIN_DB`]..[`MAX_GAIN_DB`]; NaN becomes 0 dB.
#[inline]
pub fn clamp_db(db: f32) -> f32 {
    if db.is_nan() { 0.0 } else { db.clamp(MIN_GAIN_DB, MAX_GAIN_DB) }
}

/// An input gain in dB limited to [`MIN_TRIM_DB`]..[`MAX_TRIM_DB`]; NaN becomes 0 dB.
#[inline]
pub fn clamp_trim(db: f32) -> f32 {
    if db.is_nan() { 0.0 } else { db.clamp(MIN_TRIM_DB, MAX_TRIM_DB) }
}

/// A pan or balance value limited to -1 (left)..+1 (right); NaN becomes 0 (centre).
#[inline]
pub fn clamp_pan(p: f32) -> f32 {
    if p.is_nan() { 0.0 } else { p.clamp(-1.0, 1.0) }
}

/// (left, right) gain of the pan / balance control: the side it moves away
/// from follows a cosine (-3 dB half way, silent at the end), the other side
/// stays at unity. Centre is exactly (1, 1).
#[inline]
pub fn pan_gains(p: f32) -> (f32, f32) {
    let p = clamp_pan(p);
    let fade = |x: f32| if x >= 1.0 { 0.0 } else { (x * std::f32::consts::FRAC_PI_2).cos().clamp(0.0, 1.0) };
    if p > 0.0 {
        (fade(p), 1.0)
    } else if p < 0.0 {
        (1.0, fade(-p))
    } else {
        (1.0, 1.0)
    }
}

/// Target gain of one side: fader × input gain × pan, or 0 when silenced.
#[inline]
fn side_gains(silenced: bool, fader_db: f32, trim_db: f32, pan: f32) -> [f32; 2] {
    if silenced {
        return [0.0, 0.0];
    }
    let g = db_to_gain(clamp_db(fader_db)) * db_to_gain(clamp_trim(trim_db));
    let (l, r) = pan_gains(pan);
    [g * l, g * r]
}

/// The largest sample the mixer takes in: +36 dBFS, far beyond any real
/// signal. A corrupt VBAN float of 1e35 is finite, and in the hum notches or
/// the suppressor it left state that never settled (the strip silent).
pub(crate) const MAX_SAMPLE: f32 = 64.0;

/// Replace NaN/inf (from a misbehaving client) with silence, and hold absurd
/// values to [`MAX_SAMPLE`], so that one bad application can never poison
/// every bus.
#[inline(always)]
pub(crate) fn sanitize(x: f32) -> f32 {
    if x.is_finite() { x.clamp(-MAX_SAMPLE, MAX_SAMPLE) } else { 0.0 }
}

/// The buses in use, one bit per bus, from a [`Shared::off`] mask.
#[inline]
pub fn buses_on(off: u16) -> u8 {
    !((off >> NUM_STRIPS) as u8) & ALL_BUSES
}

/// What reaches one bus, as channel bits: strips 1..8 are bits 0..7, bus
/// `b` is bit `NUM_STRIPS + b` (the channel numbers of the API).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Sources {
    /// Routed (a strip) or sent (a bus) straight into it.
    pub direct: u16,
    /// Reaching it only through other buses (e.g. strip 2 → V1 → B1).
    pub through: u16,
}

/// What reaches bus `bus`, from the strips' routes and the buses' sends.
/// A send that would close a loop is never made, but one in `sends` is
/// harmless here: every bus is looked at once.
pub fn sources(strip_routes: &[u8; NUM_STRIPS], sends: &[u8; NUM_BUSES], bus: usize) -> Sources {
    let bit = 1u8 << bus;
    let sends: [u8; NUM_BUSES] = array::from_fn(|b| sends[b] & ALL_BUSES & !(1 << b));
    // the other buses whose sound gets to `bus`
    let feeders: u8 = (0..NUM_BUSES).filter(|&b| b != bus && reach(&sends, b) & bit != 0).fold(0, |m, b| m | 1 << b);
    let mut direct = 0u16;
    let mut any = 0u16;
    for (s, &r) in strip_routes.iter().enumerate() {
        if r & bit != 0 {
            direct |= 1 << s;
        }
        if r & (bit | feeders) != 0 {
            any |= 1 << s;
        }
    }
    for b in (0..NUM_BUSES).filter(|&b| b != bus) {
        if sends[b] & bit != 0 {
            direct |= 1 << (NUM_STRIPS + b);
        }
        if feeders & (1 << b) != 0 {
            any |= 1 << (NUM_STRIPS + b);
        }
    }
    Sources { direct, through: any & !direct }
}

/// The buses reachable from bus `from` through `sends` (itself included).
pub fn reach(sends: &[u8; NUM_BUSES], from: usize) -> u8 {
    let mut seen = 1u8 << from;
    let mut frontier = seen;
    while frontier != 0 {
        let mut next = 0u8;
        for (b, &s) in sends.iter().enumerate() {
            if frontier & (1 << b) != 0 {
                next |= s;
            }
        }
        next &= ALL_BUSES & !seen;
        seen |= next;
        frontier = next;
    }
    seen
}

/// This cycle's bus-to-bus sends, without loops: the sends still sounding
/// from the last cycle (`active`, which never loop), plus the `requested`
/// ones in bus order as long as they close no loop (the controls never set
/// one; two changes racing could). Returns those sends and an order in which
/// every bus comes after the buses feeding it.
pub(crate) fn bus_graph(
    requested: &[u8; NUM_BUSES],
    active: &[u8; NUM_BUSES],
) -> ([u8; NUM_BUSES], [usize; NUM_BUSES]) {
    let mut g = *active;
    for b in 0..NUM_BUSES {
        g[b] &= ALL_BUSES & !(1 << b);
        for d in 0..NUM_BUSES {
            if requested[b] & (1 << d) != 0 && d != b && g[b] & (1 << d) == 0 && reach(&g, d) & (1 << b) == 0 {
                g[b] |= 1 << d;
            }
        }
    }
    let mut order = [0usize; NUM_BUSES];
    let mut done = 0u8;
    for slot in order.iter_mut() {
        // A bus whose feeders are all done (always one: `g` has no loop).
        let ready = (0..NUM_BUSES)
            .find(|&c| done & (1 << c) == 0 && (0..NUM_BUSES).all(|s| done & (1 << s) != 0 || g[s] & (1 << c) == 0));
        let next = ready.or_else(|| (0..NUM_BUSES).find(|&c| done & (1 << c) == 0)).unwrap_or(0);
        *slot = next;
        done |= 1 << next;
    }
    (g, order)
}

/// Peak of the left and right input of a strip as its fader sees it: after
/// mono (sanitized like the mix).
#[inline]
fn input_peaks(l: &[f32], r: &[f32], mono: bool) -> (f32, f32) {
    let (mut pl, mut pr) = (0.0f32, 0.0f32);
    if mono {
        for (&a, &b) in l.iter().zip(r) {
            pl = pl.max((0.5 * (sanitize(a) + sanitize(b))).abs());
        }
        return (pl, pl);
    }
    for (&a, &b) in l.iter().zip(r) {
        pl = pl.max(sanitize(a).abs());
        pr = pr.max(sanitize(b).abs());
    }
    (pl, pr)
}

/// Bus `a` to read and bus `b` to add to (`a != b`).
#[inline]
fn two_buses<'a, 'b>(
    out: &'a mut [[&'b mut [f32]; 2]; NUM_BUSES],
    a: usize,
    b: usize,
) -> (&'a [&'b mut [f32]; 2], &'a mut [&'b mut [f32]; 2]) {
    if a < b {
        let (x, y) = out.split_at_mut(b);
        (&x[a], &mut y[0])
    } else {
        let (x, y) = out.split_at_mut(a);
        (&y[0], &mut x[b])
    }
}

/// The mixer itself: the audio thread's state, which turns the strip inputs into the bus outputs once per cycle.
///
/// It is owned by the audio thread. Everything the other threads change goes through the [`Shared`] it was built with.
pub struct Engine {
    shared: Arc<Shared>,
    /// Private copy of every input channel: `[strip][L/R][MAX_FRAMES]`.
    /// Copying first means input buffers can never alias output buffers
    /// (JACK may hand an input port the very buffer of the output it is
    /// connected to, e.g. if a user patches a bus back into a strip).
    scratch: Box<[f32]>,
    /// Per strip / bus: [left, right] gain of the last cycle.
    strip_gain: [[f32; 2]; NUM_STRIPS],
    route_gain: [[f32; NUM_BUSES]; NUM_STRIPS],
    bus_gain: [[f32; 2]; NUM_BUSES],
    /// Bus-to-bus sends of the last cycle: [from][to].
    send_gain: [[f32; NUM_BUSES]; NUM_BUSES],
    /// Strips first, then buses.
    eq: [EqRt; NUM_STRIPS + NUM_BUSES],
    dynamics: [DynRt; NUM_STRIPS],
    /// Hum remover and noise suppressor, before the dynamics.
    clean: [CleanRt; NUM_STRIPS],
    /// The Passion Fruit pads, after the EQ.
    passion: [PassionRt; NUM_STRIPS],
    limiters: [TruePeakRt; NUM_BUSES],
    /// Per strip: the ducker and the clip guard (after the fader).
    ducks: [DuckRt; NUM_STRIPS],
    guards: [LimitRt; NUM_STRIPS],
    /// Per strip, this cycle's ducker gains: `[strip][MAX_FRAMES]`.
    duck_gain: Box<[f32]>,
    /// The rate the EQs are tuned for.
    rate: u32,
    /// The rate last told to the taps (0 = none yet).
    tap_rate: u32,
    rec: Option<Arc<RecTap>>,
    rec_rt: RecRt,
    vban: Option<Arc<VbanTap>>,
    vban_rt: VbanRt,
    play: Option<Arc<PlayTap>>,
    play_rt: PlayRt,
    pads_rt: PlayRt,
    inserts: Option<Arc<InsertTap>>,
    /// Per strip: the insert it runs (see [`crate::insert`]).
    insert_rt: [Slot; NUM_STRIPS],
    /// Per strip: the input gain applied before the insert last cycle (1.0
    /// without an insert; the fader carries the input gain then).
    pre_gain: [f32; NUM_STRIPS],
    /// Bit s set: strip s ran an insert last cycle.
    had_insert: u8,
}

impl Engine {
    /// All gains start at 0 so the first cycle fades in instead of popping.
    pub fn new(shared: Arc<Shared>) -> Self {
        Self {
            shared,
            scratch: vec![0.0; NUM_STRIPS * 2 * MAX_FRAMES].into_boxed_slice(),
            strip_gain: [[0.0; 2]; NUM_STRIPS],
            route_gain: [[0.0; NUM_BUSES]; NUM_STRIPS],
            bus_gain: [[0.0; 2]; NUM_BUSES],
            send_gain: [[0.0; NUM_BUSES]; NUM_BUSES],
            eq: array::from_fn(|_| EqRt::new(48_000)),
            dynamics: array::from_fn(|_| DynRt::new(48_000)),
            clean: array::from_fn(|_| CleanRt::new(48_000)),
            passion: array::from_fn(|_| PassionRt::new(48_000)),
            limiters: array::from_fn(|_| TruePeakRt::new(48_000)),
            ducks: array::from_fn(|_| DuckRt::new(48_000)),
            guards: array::from_fn(|_| LimitRt::new(48_000)),
            duck_gain: vec![1.0; NUM_STRIPS * MAX_FRAMES].into_boxed_slice(),
            rate: 48_000,
            tap_rate: 0,
            rec: None,
            rec_rt: RecRt::default(),
            vban: None,
            vban_rt: VbanRt::default(),
            play: None,
            play_rt: PlayRt::default(),
            pads_rt: PlayRt::default(),
            inserts: None,
            insert_rt: array::from_fn(|_| None),
            pre_gain: [1.0; NUM_STRIPS],
            had_insert: 0,
        }
    }

    /// The server's sample rate (for the EQ and the dynamics). Call it before the engine
    /// goes live; later, set [`Shared::sample_rate`] instead (the engine
    /// follows it at the start of its next cycle).
    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        self.rate = sample_rate;
        for eq in &mut self.eq {
            eq.set_sample_rate(sample_rate);
        }
        for d in &mut self.dynamics {
            d.set_sample_rate(sample_rate);
        }
        for c in &mut self.clean {
            c.set_sample_rate(sample_rate);
        }
        for p in &mut self.passion {
            p.set_sample_rate(sample_rate);
        }
        for l in &mut self.limiters {
            l.set_sample_rate(sample_rate);
        }
        for d in &mut self.ducks {
            d.set_sample_rate(sample_rate);
        }
        for g in &mut self.guards {
            g.set_sample_rate(sample_rate);
        }
    }

    /// Follow [`Shared::sample_rate`]: re-tune the EQs and dynamics and tell the taps.
    /// No allocation, locks or system calls.
    #[inline]
    fn follow_rate(&mut self) {
        let sr = self.shared.sample_rate.load(Relaxed);
        if sr == 0 || sr == self.tap_rate {
            return;
        }
        if sr != self.rate {
            self.set_sample_rate(sr);
        }
        self.tap_rate = sr;
        if let Some(t) = self.rec.as_deref() {
            t.rate.store(sr, Relaxed);
        }
        if let Some(t) = self.vban.as_deref() {
            t.rate.store(sr, Relaxed);
        }
        if let Some(t) = self.play.as_deref() {
            t.rate.store(sr, Relaxed);
        }
        self.shared.pads.rate.store(sr, Relaxed);
    }

    /// Feed every cycle to a recorder (call before the engine goes live).
    pub fn attach_recorder(&mut self, tap: Arc<RecTap>) {
        self.rec = Some(tap);
    }

    /// Exchange audio with the VBAN threads (call before the engine goes live).
    pub fn attach_vban(&mut self, tap: Arc<VbanTap>) {
        self.vban = Some(tap);
    }

    /// Play recordings into the buses (call before the engine goes live).
    pub fn attach_player(&mut self, tap: Arc<PlayTap>) {
        self.play = Some(tap);
    }

    /// Run the strips' inserts handed over through `tap` (call before the
    /// engine goes live).
    pub fn attach_inserts(&mut self, tap: Arc<InsertTap>) {
        self.inserts = Some(tap);
    }

    /// The parameters this engine reads, as given to [`Engine::new`].
    pub fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }

    /// A cycle that produced silence without mixing: the recorder (if any)
    /// records `n` frames of silence for it; VBAN streams wait.
    #[inline]
    fn rec_skip(&mut self, n: usize) {
        if let Some(tap) = self.rec.as_deref() {
            self.rec_rt.skip(tap, self.shared.rec_links.load(Relaxed), n);
        }
        if let Some(tap) = self.vban.as_deref() {
            self.vban_rt.idle(tap);
        }
        if let Some(tap) = self.play.as_deref() {
            self.play_rt.idle(tap);
        }
        self.pads_rt.idle(&self.shared.pads);
    }

    #[inline]
    fn chan_mut(&mut self, strip: usize, ch: usize) -> &mut [f32] {
        let off = (strip * 2 + ch) * MAX_FRAMES;
        &mut self.scratch[off..off + MAX_FRAMES]
    }

    /// Copy one input channel for this cycle. Extra frames beyond
    /// MAX_FRAMES are ignored (that cycle will be silenced by `process`).
    ///
    /// `strip` is 0..5 and `ch` is 0 for left, 1 for right.
    ///
    /// # Panics
    ///
    /// Panics if `strip * 2 + ch` is 12 or more.
    #[inline]
    pub fn load_input(&mut self, strip: usize, ch: usize, src: &[f32]) {
        let n = src.len().min(MAX_FRAMES);
        self.chan_mut(strip, ch)[..n].copy_from_slice(&src[..n]);
    }

    /// Fill the first `n` frames (at most `MAX_FRAMES`) of one input channel for this cycle with silence, as the counterpart of [`Engine::load_input`] for a channel with no signal.
    ///
    /// `strip` is 0..5 and `ch` is 0 for left, 1 for right.
    ///
    /// # Panics
    ///
    /// Panics if `strip * 2 + ch` is 12 or more.
    #[inline]
    pub fn clear_input(&mut self, strip: usize, ch: usize, n: usize) {
        let n = n.min(MAX_FRAMES);
        self.chan_mut(strip, ch)[..n].fill(0.0);
    }

    /// Mix one cycle. Call `load_input`/`clear_input` for both sides of
    /// all [`NUM_STRIPS`] strips first. All output slices (both sides of
    /// the [`NUM_BUSES`] buses) must have the same length `n`, which must equal the
    /// length passed to the loaders.
    pub fn process(&mut self, out: &mut [[&mut [f32]; 2]; NUM_BUSES]) {
        self.shared.cycles.fetch_add(1, Relaxed);
        self.follow_rate();
        for bus in out.iter_mut() {
            for ch in bus.iter_mut() {
                ch.fill(0.0);
            }
        }
        let n = out[0][0].len();
        if n == 0 {
            self.rec_skip(0);
            return;
        }
        if n > MAX_FRAMES || out.iter().any(|b| b[0].len() != n || b[1].len() != n) {
            self.shared.oversize_cycles.fetch_add(1, Relaxed);
            self.rec_skip(n);
            return;
        }

        // ---- inserts: take what the control thread handed over -------------
        if let Some(tap) = self.inserts.as_deref() {
            tap.swap_in(&mut self.insert_rt);
        }

        // ---- VBAN in: network streams join their strips' inputs ------------
        if let Some(tap) = self.vban.as_deref() {
            self.vban_rt.pull(tap, n, &mut self.scratch, std::time::Instant::now());
        }

        let shared = &*self.shared;
        let off = shared.off.load();
        let bus_on = buses_on(off);
        let any_solo = shared.strips.iter().enumerate().any(|(s, p)| off & (1 << s) == 0 && p.solo.load(Relaxed));
        // Bit s set = strip s's scratch holds this cycle's post-fader signal
        // (a fully silent strip is skipped and its scratch still holds raw input).
        let mut live: u8 = 0;
        let mut route_targets = [[0.0f32; NUM_BUSES]; NUM_STRIPS];

        // ---- strips, up to and including the fader --------------------------
        for s in 0..NUM_STRIPS {
            let p = &shared.strips[s];
            let silenced = off & (1 << s) != 0 || p.mute.load(Relaxed) || (any_solo && !p.solo.load(Relaxed));
            let trim_db = p.trim_db.load();
            let trim = db_to_gain(clamp_trim(trim_db));
            // With an insert, the input gain goes before it (ramped like the
            // fader) and the fader carries only itself and the pan.
            let has_insert = self.insert_rt[s].is_some();
            let mut pre0 = self.pre_gain[s];
            let pre = if has_insert { trim } else { 1.0 };
            self.pre_gain[s] = pre;
            let target = side_gains(silenced, p.gain_db.load(), if has_insert { 0.0 } else { trim_db }, p.pan.load());
            let mut g0 = self.strip_gain[s];
            if has_insert != (self.had_insert & (1 << s) != 0) {
                // The insert came or went: the input gain moves between the
                // two at once, and the fader's ramp starts from the same
                // total gain, so the cycle stays one straight ramp (two
                // ramps going opposite ways would bulge in the middle).
                g0 = g0.map(|g| g * pre0 / pre);
                pre0 = pre;
                self.had_insert ^= 1 << s;
            }
            let routes = p.routes.load(Relaxed) & bus_on;
            let route_target: [f32; NUM_BUSES] = array::from_fn(|b| if routes & (1 << b) != 0 { 1.0 } else { 0.0 });
            route_targets[s] = route_target;
            self.strip_gain[s] = target;
            let mono = p.mono.load(Relaxed);
            let base = s * 2 * MAX_FRAMES;

            if g0 == [0.0; 2] && target == [0.0; 2] {
                // Fully silent for the whole cycle: routing, EQ and dynamics changes
                // are inaudible, so take them at once. The input is still
                // metered: a muted strip shows what comes in.
                let (l, r) = self.scratch[base..base + 2 * MAX_FRAMES].split_at(MAX_FRAMES);
                let (pl, pr) = input_peaks(&l[..n], &r[..n], mono);
                p.input_peak[0].push(pl * trim);
                p.input_peak[1].push(pr * trim);
                self.route_gain[s] = route_target;
                self.eq[s].reset(&p.eq);
                self.passion[s].reset(&p.passion);
                self.dynamics[s].reset(&p.dynamics);
                // The ducker keeps following its key while the strip is silent
                // (see the ducker loop), so unmuting under speech comes back ducked.
                self.guards[s].forget();
                p.dynamics.guard_gr.store(0.0);
                if off & (1 << s) == 0 {
                    self.clean[s].listen(&p.dynamics, &l[..n], &r[..n], mono);
                } else {
                    // hidden by the layout: no unmute to be ready for, so no suppressor running for nothing
                    self.clean[s].reset(&p.dynamics);
                }
                if let Some(ins) = self.insert_rt[s].as_mut() {
                    ins.idle(n, self.rate);
                }
                continue;
            }
            live |= 1 << s;

            let (l, r) = self.scratch[base..base + 2 * MAX_FRAMES].split_at_mut(MAX_FRAMES);
            let (l, r) = (&mut l[..n], &mut r[..n]);

            let (mut in_l, mut in_r) = (0.0f32, 0.0f32);
            for i in 0..n {
                let mut a = sanitize(l[i]);
                let mut b = sanitize(r[i]);
                if mono {
                    let m = 0.5 * (a + b);
                    a = m;
                    b = m;
                }
                l[i] = a;
                r[i] = b;
                in_l = in_l.max(a.abs());
                in_r = in_r.max(b.abs());
            }
            p.input_peak[0].push(in_l * trim);
            p.input_peak[1].push(in_r * trim);
            self.clean[s].process(&p.dynamics, l, r, mono);
            self.dynamics[s].process(&p.dynamics, l, r, trim);
            self.eq[s].process(&p.eq, l, r);
            self.passion[s].process(&p.passion, l, r);
            if pre0 != 1.0 || pre != 1.0 {
                for i in 0..n {
                    let g = ramp(pre0, pre, i, n);
                    l[i] *= g;
                    r[i] *= g;
                }
            }
            if let Some(ins) = self.insert_rt[s].as_mut() {
                ins.process(l, r, self.rate);
                // a plug-in may hand back NaN, inf or absurd levels
                for i in 0..n {
                    l[i] = sanitize(l[i]);
                    r[i] = sanitize(r[i]);
                }
            }
            for i in 0..n {
                l[i] *= ramp(g0[0], target[0], i, n);
                r[i] *= ramp(g0[1], target[1], i, n);
            }
        }

        // ---- duckers: every one reads its key before any strip is ducked ----
        let mut ducked: u8 = 0;
        for s in 0..NUM_STRIPS {
            let d = &shared.strips[s].dynamics;
            let k = duck_key_index(d.duck[K_KEY].load());
            let kb = k * 2 * MAX_FRAMES;
            let key = (k != s && live & (1 << k) != 0)
                .then(|| (&self.scratch[kb..kb + n], &self.scratch[kb + MAX_FRAMES..kb + MAX_FRAMES + n]));
            let g = &mut self.duck_gain[s * MAX_FRAMES..s * MAX_FRAMES + n];
            // A silent strip (muted, or another one soloed) keeps following its
            // key, so it does not come back at full level under speech.
            let ducks = self.ducks[s].gains(d, key, g);
            if live & (1 << s) == 0 {
                d.duck_gr.store(0.0);
            } else if ducks {
                ducked |= 1 << s;
            }
        }

        // ---- strips: ducker, clip guard, meter, then the buses ---------------
        for s in 0..NUM_STRIPS {
            if live & (1 << s) == 0 {
                continue;
            }
            let p = &shared.strips[s];
            let base = s * 2 * MAX_FRAMES;
            let (l, r) = self.scratch[base..base + 2 * MAX_FRAMES].split_at_mut(MAX_FRAMES);
            let (l, r) = (&mut l[..n], &mut r[..n]);
            if ducked & (1 << s) != 0 {
                let g = &self.duck_gain[s * MAX_FRAMES..s * MAX_FRAMES + n];
                for i in 0..n {
                    l[i] *= g[i];
                    r[i] *= g[i];
                }
            }
            let ceiling = p
                .dynamics
                .guard_on
                .load(Relaxed)
                .then(|| db_to_gain(GUARD[CG_CEILING].clamp(p.dynamics.guard[CG_CEILING].load())));
            if ceiling.is_some() || self.guards[s].engaged() {
                // (keeps the limiter's input within MAX_SAMPLE, like the rest of the strip)
                for i in 0..n {
                    l[i] = sanitize(l[i]);
                    r[i] = sanitize(r[i]);
                }
            }
            let shown = self.guards[s].process_to(ceiling, l, r);
            p.dynamics.guard_gr.store(shown);
            let mut pk_l = 0.0f32;
            let mut pk_r = 0.0f32;
            for i in 0..n {
                pk_l = pk_l.max(l[i].abs());
                pk_r = pk_r.max(r[i].abs());
            }
            p.peak[0].push(pk_l);
            p.peak[1].push(pk_r);

            let route_target = route_targets[s];
            for (b, bus) in out.iter_mut().enumerate() {
                let r0 = self.route_gain[s][b];
                let r1 = route_target[b];
                self.route_gain[s][b] = r1;
                if r0 == 0.0 && r1 == 0.0 {
                    continue;
                }
                let [bl, br] = bus;
                if r0 == 1.0 && r1 == 1.0 {
                    for i in 0..n {
                        bl[i] += l[i];
                        br[i] += r[i];
                    }
                } else {
                    for i in 0..n {
                        let w = ramp(r0, r1, i, n);
                        bl[i] += l[i] * w;
                        br[i] += r[i] * w;
                    }
                }
            }
        }

        // ---- player: a recording played back joins the buses ---------------
        if let Some(tap) = self.play.as_deref() {
            self.play_rt.mix(tap, n, out);
        }
        self.pads_rt.mix(&self.shared.pads, n, out);
        // a bus not in use plays silence (the player may have filled it)
        for (b, [l, r]) in out.iter_mut().enumerate() {
            if bus_on & (1 << b) == 0 {
                l[..n].fill(0.0);
                r[..n].fill(0.0);
            }
        }

        // ---- bus masters, then their sends to other buses ---------------------
        // Every bus is finished before the buses it feeds, so a send adds no
        // latency; sends are ramped over one cycle like strip routes.
        let requested = shared.bus_routes();
        let requested: [u8; NUM_BUSES] =
            array::from_fn(|b| if bus_on & (1 << b) != 0 { requested[b] & bus_on } else { 0 });
        let active: [u8; NUM_BUSES] =
            array::from_fn(|b| (0..NUM_BUSES).filter(|&d| self.send_gain[b][d] != 0.0).fold(0u8, |m, d| m | 1 << d));
        let (sends, order) = bus_graph(&requested, &active);
        for &b in &order {
            let p = &shared.buses[b];
            let trim_db = p.trim_db.load();
            let target = side_gains(p.mute.load(Relaxed), p.gain_db.load(), trim_db, p.pan.load());
            let trim = db_to_gain(clamp_trim(trim_db));
            let g0 = self.bus_gain[b];
            self.bus_gain[b] = target;
            let mono = p.mono.load(Relaxed);
            {
                let [bl, br] = &mut out[b];
                // The sum is sanitized again: loud strips can add up past
                // MAX_SAMPLE, and the bus EQ, its sends and the device get
                // only bounded samples.
                let (mut in_l, mut in_r) = (0.0f32, 0.0f32);
                if mono {
                    for i in 0..n {
                        let m = sanitize(0.5 * (bl[i] + br[i]));
                        bl[i] = m;
                        br[i] = m;
                        in_l = in_l.max(m.abs());
                    }
                    in_r = in_l;
                } else {
                    for i in 0..n {
                        let (a, c) = (sanitize(bl[i]), sanitize(br[i]));
                        bl[i] = a;
                        br[i] = c;
                        in_l = in_l.max(a.abs());
                        in_r = in_r.max(c.abs());
                    }
                }
                p.input_peak[0].push(in_l * trim);
                p.input_peak[1].push(in_r * trim);
                self.eq[NUM_STRIPS + b].process(&p.eq, bl, br);
                // (and once more after the bus EQ and fader, which can push it over too)
                for i in 0..n {
                    bl[i] = sanitize(bl[i] * ramp(g0[0], target[0], i, n));
                    br[i] = sanitize(br[i] * ramp(g0[1], target[1], i, n));
                }
                // last: the limiter, so nothing leaves the bus over its limit
                self.limiters[b].process(&p.limit, bl, br);
                let mut pk_l = 0.0f32;
                let mut pk_r = 0.0f32;
                for i in 0..n {
                    pk_l = pk_l.max(bl[i].abs());
                    pk_r = pk_r.max(br[i].abs());
                }
                p.peak[0].push(pk_l);
                p.peak[1].push(pk_r);
            }
            for d in 0..NUM_BUSES {
                let r0 = self.send_gain[b][d];
                let placed = sends[b] & (1 << d) != 0;
                let r1 = if placed && requested[b] & (1 << d) != 0 { 1.0 } else { 0.0 };
                if !placed {
                    // not this cycle (it would close a loop): stays off
                    self.send_gain[b][d] = 0.0;
                    continue;
                }
                self.send_gain[b][d] = r1;
                if r0 == 0.0 && r1 == 0.0 {
                    continue;
                }
                let (src, dst) = two_buses(out, b, d);
                let [sl, sr] = src;
                let [dl, dr] = dst;
                if r0 == 1.0 && r1 == 1.0 {
                    for i in 0..n {
                        dl[i] += sl[i];
                        dr[i] += sr[i];
                    }
                } else {
                    for i in 0..n {
                        let w = ramp(r0, r1, i, n);
                        dl[i] += sl[i] * w;
                        dr[i] += sr[i] * w;
                    }
                }
            }
        }

        // ---- recorder tap and VBAN out (same cycle, same frames) ----------
        let live: [bool; NUM_STRIPS] = array::from_fn(|s| live & (1 << s) != 0);
        if let Some(tap) = self.rec.as_deref() {
            let links = shared.rec_links.load(Relaxed);
            self.rec_rt.push(tap, links, n, self.tap_rate, &self.scratch, &live, out);
        }
        if let Some(tap) = self.vban.as_deref() {
            self.vban_rt.push(tap, n, &self.scratch, &live, out);
        }
    }
}

// =========================================================================
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_reaches_a_bus() {
        const V1: usize = 0;
        const V2: usize = 1;
        let ch = |b: usize| 1u16 << (NUM_STRIPS + b);
        // strip 1 → V1, strip 2 → B2, strip 3 → V1 and B2; V1 → B2, V2 → V1
        let routes = [1 << V1, 1 << B2, 1 << V1 | 1 << B2, 0, 0, 0, 0, 0];
        let mut sends = [0u8; NUM_BUSES];
        sends[V1] = 1 << B2;
        sends[V2] = 1 << V1;
        let s = sources(&routes, &sends, B2);
        assert_eq!(s.direct, 0b10 | 0b100 | ch(V1), "strips 2, 3 and V1 go straight in");
        assert_eq!(s.through, 0b1 | ch(V2), "strip 1 and V2 only through V1");
        let s = sources(&routes, &sends, V1);
        assert_eq!(s.direct, 0b101 | ch(V2));
        assert_eq!(s.through, 0);
        assert_eq!(sources(&routes, &sends, B1), Sources::default(), "nothing reaches B1");
        // a bus's own bit and a loop in the sends don't confuse it
        let mut looped = sends;
        looped[B2] = 1 << V1 | 1 << B2;
        let s = sources(&routes, &looped, B2);
        assert_eq!(s.direct & ch(B2), 0, "not its own source");
        assert_eq!(s.direct, 0b110 | ch(V1));
    }

    const N: usize = 128;

    #[test]
    fn new_and_old_bus_names() {
        for (i, (v, a)) in BUS_IDS.iter().zip(LEGACY_BUS_IDS).enumerate() {
            assert_eq!(bus_index(v), Some(i));
            assert_eq!(bus_index(a), Some(i));
            assert_eq!(bus_index(&v.to_ascii_lowercase()), Some(i));
        }
        assert_eq!(bus_index(" v2 "), Some(1));
        assert_eq!(BUS_IDS, ["V1", "V2", "V3", "V4", "V5", "B1", "B2", "B3"]);
        for bad in ["", "A6", "V0", "V6", "B4", "1", "V1,B1"] {
            assert_eq!(bus_index(bad), None, "{bad}");
        }
    }

    struct Rig {
        eng: Engine,
        out: Vec<Vec<f32>>, // 10 channels
    }

    impl Rig {
        fn new() -> (Rig, Arc<Shared>) {
            let sh = Shared::new();
            sh.off.store(0); // every channel in use (the layout has a test of its own)
            (Rig { eng: Engine::new(sh.clone()), out: vec![vec![0.0; N]; NUM_BUSES * 2] }, sh)
        }

        /// inputs: closure (strip, ch, frame) -> sample
        fn run(&mut self, n: usize, f: impl Fn(usize, usize, usize) -> f32) {
            for s in 0..NUM_STRIPS {
                for c in 0..2 {
                    let v: Vec<f32> = (0..n).map(|i| f(s, c, i)).collect();
                    self.eng.load_input(s, c, &v);
                }
            }
            for o in &mut self.out {
                o.clear();
                o.resize(n, 7.0); // garbage: engine must overwrite
            }
            let mut it = self.out.iter_mut();
            let mut outs: [[&mut [f32]; 2]; NUM_BUSES] = array::from_fn(|_| {
                let l = it.next().unwrap().as_mut_slice();
                let r = it.next().unwrap().as_mut_slice();
                [l, r]
            });
            self.eng.process(&mut outs);
        }

        fn bus(&self, b: usize, ch: usize) -> &[f32] {
            &self.out[b * 2 + ch]
        }
    }

    fn approx(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    #[test]
    fn silent_with_no_routes() {
        let (mut rig, _sh) = Rig::new();
        rig.run(N, |_, _, _| 1.0);
        rig.run(N, |_, _, _| 1.0);
        for b in 0..NUM_BUSES {
            assert!(rig.bus(b, 0).iter().all(|&x| x == 0.0));
            assert!(rig.bus(b, 1).iter().all(|&x| x == 0.0));
        }
    }

    #[test]
    fn all_strips_are_sample_synchronous_on_every_bus() {
        let (mut rig, sh) = Rig::new();
        for s in 0..NUM_STRIPS {
            sh.strips[s].routes.store(ALL_BUSES, Relaxed);
        }
        rig.run(N, |_, _, _| 0.0); // settle ramps
        // Each strip gets a distinct-amplitude impulse at the SAME frame 37.
        // Amplitudes are powers of two so the sum identifies every strip.
        rig.run(N, |s, _, i| if i == 37 { (1u32 << s) as f32 / 64.0 } else { 0.0 });
        let expected: f32 = (0..NUM_STRIPS).map(|s| (1u32 << s) as f32 / 64.0).sum();
        for b in 0..NUM_BUSES {
            for ch in 0..2 {
                let o = rig.bus(b, ch);
                for (i, &x) in o.iter().enumerate() {
                    if i == 37 {
                        assert!(approx(x, expected), "bus {b} ch {ch}: {x}");
                    } else {
                        assert_eq!(x, 0.0, "bus {b} ch {ch} frame {i} leaked");
                    }
                }
            }
        }
    }

    #[test]
    fn zero_added_latency_impulse_at_frame_0_and_last() {
        let (mut rig, sh) = Rig::new();
        sh.strips[2].routes.store(1, Relaxed);
        rig.run(N, |_, _, _| 0.0);
        rig.run(N, |s, _, i| if s == 2 && (i == 0 || i == N - 1) { 0.5 } else { 0.0 });
        assert!(approx(rig.bus(0, 0)[0], 0.5));
        assert!(approx(rig.bus(0, 0)[N - 1], 0.5));
    }

    #[test]
    fn gain_ramps_then_settles_exactly() {
        let (mut rig, sh) = Rig::new();
        sh.strips[0].routes.store(1, Relaxed);
        sh.strips[0].gain_db.store(-6.0);
        rig.run(N, |_, _, _| 1.0); // ramp from 0
        let first = rig.bus(0, 0).to_vec();
        // monotonic ramp, no step bigger than one ramp increment
        for w in first.windows(2) {
            assert!(w[1] >= w[0]);
            assert!(w[1] - w[0] < 0.02);
        }
        let g = db_to_gain(-6.0);
        assert!(approx(*first.last().unwrap(), g));
        rig.run(N, |_, _, _| 1.0);
        assert!(rig.bus(0, 0).iter().all(|&x| approx(x, g)));
    }

    #[test]
    fn mute_and_solo() {
        let (mut rig, sh) = Rig::new();
        for s in 0..NUM_STRIPS {
            sh.strips[s].routes.store(1, Relaxed);
        }
        rig.run(N, |_, _, _| 0.0);
        // only strip 3 soloed -> bus = strip 3's signal
        sh.strips[3].solo.store(true, Relaxed);
        rig.run(N, |s, _, _| (s + 1) as f32 * 0.01);
        rig.run(N, |s, _, _| (s + 1) as f32 * 0.01);
        assert!(rig.bus(0, 0).iter().all(|&x| approx(x, 0.04)));
        // mute the soloed strip -> silence
        sh.strips[3].mute.store(true, Relaxed);
        rig.run(N, |s, _, _| (s + 1) as f32 * 0.01);
        rig.run(N, |s, _, _| (s + 1) as f32 * 0.01);
        assert!(rig.bus(0, 0).iter().all(|&x| x == 0.0));
        // unsolo -> everyone except muted strip 3
        sh.strips[3].solo.store(false, Relaxed);
        rig.run(N, |s, _, _| (s + 1) as f32 * 0.01);
        rig.run(N, |s, _, _| (s + 1) as f32 * 0.01);
        let all: f32 = (1..=NUM_STRIPS).map(|s| s as f32 * 0.01).sum();
        assert!(rig.bus(0, 0).iter().all(|&x| approx(x, all - 0.04)));
    }

    #[test]
    fn routing_is_per_bus() {
        let (mut rig, sh) = Rig::new();
        sh.strips[0].routes.store(1 << B1, Relaxed); // B1 only
        sh.strips[1].routes.store(0b00001, Relaxed); // V1 only
        rig.run(N, |_, _, _| 0.0);
        rig.run(N, |s, _, _| {
            if s == 0 {
                0.25
            } else if s == 1 {
                0.5
            } else {
                0.0
            }
        });
        assert!(rig.bus(0, 0).iter().all(|&x| approx(x, 0.5)));
        assert!(rig.bus(B1, 1).iter().all(|&x| approx(x, 0.25)));
        for b in [1, 2, 4] {
            assert!(rig.bus(b, 0).iter().all(|&x| x == 0.0));
        }
        // a bus that does not exist changes nothing (it must not wrap to another bit)
        let before = sh.strips[0].routes.load(Relaxed);
        sh.toggle_route(0, NUM_BUSES);
        sh.toggle_route(0, 8);
        assert_eq!(sh.strips[0].routes.load(Relaxed), before);
        // toggling a route ramps rather than stepping
        sh.toggle_route(0, 0);
        rig.run(N, |s, _, _| {
            if s == 0 {
                0.25
            } else if s == 1 {
                0.5
            } else {
                0.0
            }
        });
        let a1 = rig.bus(0, 0);
        assert!(a1[0] > 0.5 && a1[0] < 0.51);
        assert!(approx(a1[N - 1], 0.75));
    }

    #[test]
    fn strip_and_bus_mono() {
        let (mut rig, sh) = Rig::new();
        sh.strips[0].routes.store(0b00011, Relaxed);
        sh.strips[0].mono.store(true, Relaxed);
        rig.run(N, |_, _, _| 0.0);
        rig.run(N, |s, c, _| if s == 0 { if c == 0 { 1.0 } else { 0.0 } } else { 0.0 });
        assert!(rig.bus(0, 0).iter().all(|&x| approx(x, 0.5)));
        assert!(rig.bus(0, 1).iter().all(|&x| approx(x, 0.5)));

        sh.strips[0].mono.store(false, Relaxed);
        sh.buses[1].mono.store(true, Relaxed);
        rig.run(N, |s, c, _| if s == 0 && c == 1 { 0.8 } else { 0.0 });
        assert!(rig.bus(1, 0).iter().all(|&x| approx(x, 0.4)));
        assert!(rig.bus(1, 1).iter().all(|&x| approx(x, 0.4)));
    }

    #[test]
    fn bus_gain_and_mute() {
        let (mut rig, sh) = Rig::new();
        sh.strips[0].routes.store(1 << B2, Relaxed);
        sh.buses[B2].gain_db.store(6.0);
        rig.run(N, |_, _, _| 0.0);
        rig.run(N, |_, _, _| 0.1);
        rig.run(N, |_, _, _| 0.1);
        assert!(rig.bus(B2, 0).iter().all(|&x| approx(x, 0.1 * db_to_gain(6.0))));
        sh.buses[B2].mute.store(true, Relaxed);
        rig.run(N, |_, _, _| 0.1);
        rig.run(N, |_, _, _| 0.1);
        assert!(rig.bus(B2, 0).iter().all(|&x| x == 0.0));
    }

    #[test]
    fn nan_and_inf_are_silenced() {
        let (mut rig, sh) = Rig::new();
        sh.strips[0].routes.store(1, Relaxed);
        sh.strips[1].routes.store(1, Relaxed);
        rig.run(N, |_, _, _| 0.0);
        rig.run(N, |s, _, i| match (s, i % 3) {
            (0, 0) => f32::NAN,
            (0, 1) => f32::INFINITY,
            (0, _) => f32::NEG_INFINITY,
            (1, _) => 0.3,
            _ => 0.0,
        });
        assert!(rig.bus(0, 0).iter().all(|&x| approx(x, 0.3)));
    }

    #[test]
    fn the_loudest_input_through_two_full_shelves_stays_finite() {
        // issue #67 (a huge sample pushed past f32::MAX by the EQ) cannot
        // happen since sanitize() clamps to MAX_SAMPLE; this keeps the
        // loudest input through strip and bus EQ at +24 dB in check
        let (mut rig, sh) = Rig::new();
        sh.strips[0].routes.store(1, Relaxed); // V1
        sh.buses[0].routes.store(1 << B1, Relaxed); // V1 sends to B1
        let mut bands = crate::eq::DEFAULT_BANDS;
        bands[0].gain_db = crate::eq::MAX_GAIN_DB; // low shelf: +24 dB down to DC
        for ch in [0, NUM_STRIPS] {
            sh.eq(ch).store_bands(&bands);
            sh.eq(ch).on.store(true, Relaxed);
        }
        rig.run(N, |_, _, _| 0.0);
        for cycle in 0..8 {
            rig.run(N, |s, _, _| if s == 0 { MAX_SAMPLE } else { 0.0 });
            for b in 0..NUM_BUSES {
                for ch in 0..2 {
                    assert!(rig.bus(b, ch).iter().all(|x| x.is_finite()), "cycle {cycle} bus {b} ch {ch}");
                }
            }
        }
        // and normal audio comes straight back
        for _ in 0..200 {
            rig.run(N, |s, _, _| if s == 0 { 0.01 } else { 0.0 });
        }
        for b in [0, B1] {
            assert!(
                rig.bus(b, 0).iter().all(|x| x.is_finite() && x.abs() > 0.05),
                "bus {b}: {:?}",
                &rig.bus(b, 0)[..4]
            );
        }
    }

    #[test]
    fn gain_param_out_of_range_or_nan_is_clamped() {
        let (mut rig, sh) = Rig::new();
        sh.strips[0].routes.store(1, Relaxed);
        sh.strips[0].gain_db.store(f32::NAN);
        rig.run(N, |_, _, _| 0.0);
        rig.run(N, |_, _, _| 0.5);
        assert!(rig.bus(0, 0).iter().all(|&x| approx(x, 0.5)));
        sh.strips[0].gain_db.store(1000.0);
        rig.run(N, |_, _, _| 0.0);
        rig.run(N, |_, _, _| 0.01);
        assert!(rig.bus(0, 0).iter().all(|&x| approx(x, 0.01 * db_to_gain(MAX_GAIN_DB))));
    }

    /// A bug that panics in every cycle: the first [`PANIC_RUN`] cycles run
    /// (and panic), then only one cycle in [`PANIC_PROBE`] is tried, the rest
    /// are skipped and not counted; the first cycle that goes through ends it.
    #[test]
    fn a_cycle_that_panics_every_time_is_backed_off_and_retried() {
        /// `n` cycles that panic every time they run; how many of them ran.
        fn always_panic(panics: &AtomicU32, n: u32) -> u32 {
            let mut ran = 0;
            for _ in 0..n {
                let went_through = guard_cycle(panics, || {
                    ran += 1;
                    panic!("a bug in every cycle");
                });
                assert!(!went_through);
            }
            ran
        }
        let panics = AtomicU32::new(0);
        assert!(guard_cycle(&panics, || {})); // this thread starts clean
        assert_eq!(always_panic(&panics, PANIC_RUN), PANIC_RUN);
        assert_eq!(panics.load(Relaxed), PANIC_RUN);
        // the next cycle is the first try after the run; then PANIC_PROBE - 1 are skipped
        assert_eq!(always_panic(&panics, 1), 1);
        assert_eq!(always_panic(&panics, PANIC_PROBE - 1), 0);
        assert_eq!(always_panic(&panics, 1), 1); // the next try
        assert_eq!(panics.load(Relaxed), PANIC_RUN + 2);
        // the cause goes away: the skipped cycles stay skipped, the next try goes through
        for _ in 0..PANIC_PROBE - 1 {
            assert!(!guard_cycle(&panics, || unreachable!("skipped while backing off")));
        }
        assert!(guard_cycle(&panics, || {}));
        assert!(guard_cycle(&panics, || {})); // and it is normal again
        assert_eq!(panics.load(Relaxed), PANIC_RUN + 2);
    }

    /// A cycle that panics half way: the guard catches it, counts it, the
    /// caller silences the outputs, and the next cycle mixes as before.
    #[test]
    fn a_panicking_cycle_is_silenced_counted_and_survived() {
        let (mut rig, sh) = Rig::new();
        sh.strips[0].routes.store(1, Relaxed);
        rig.run(N, |_, _, _| 0.0); // the gains fade in
        rig.run(N, |_, _, _| 0.5);
        assert!(rig.bus(0, 0).iter().all(|&x| approx(x, 0.5)));

        // Silence the default hook's message for the panic the test makes.
        let hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let ran = guard_cycle(&sh.panics, || {
            rig.run(N, |_, _, _| 0.5);
            rig.out[0][0] = 3.0; // half written
            panic!("a bug in the cycle");
        });
        std::panic::set_hook(hook);
        assert!(!ran);
        assert_eq!(sh.panics.load(Relaxed), 1);
        // what the backends do when the guard says false
        for o in &mut rig.out {
            o.fill(0.0);
        }
        assert!(rig.out.iter().flatten().all(|&x| x == 0.0));

        let ran = guard_cycle(&sh.panics, || rig.run(N, |_, _, _| 0.5));
        assert!(ran);
        assert_eq!(sh.panics.load(Relaxed), 1);
        assert!(rig.bus(0, 0).iter().all(|&x| approx(x, 0.5)));
    }

    #[test]
    fn oversize_and_empty_cycles_do_not_panic() {
        let (mut rig, sh) = Rig::new();
        sh.strips[0].routes.store(1, Relaxed);
        rig.run(0, |_, _, _| 1.0);
        rig.run(MAX_FRAMES + 1, |_, _, _| 1.0);
        assert!(rig.bus(0, 0).iter().all(|&x| x == 0.0));
        assert_eq!(sh.oversize_cycles.load(Relaxed), 1);
        rig.run(MAX_FRAMES, |_, _, _| 1.0);
        rig.run(1, |_, _, _| 1.0);
        assert!(approx(rig.bus(0, 0)[0], 1.0));
    }

    #[test]
    fn varying_period_sizes() {
        let (mut rig, sh) = Rig::new();
        sh.strips[5].routes.store(0b00100, Relaxed);
        for &n in &[64usize, 128, 256, 32, 1024, 17] {
            rig.run(n, |_, _, _| 0.2);
        }
        assert!(rig.bus(2, 0).iter().all(|&x| approx(x, 0.2)));
        assert_eq!(rig.bus(2, 0).len(), 17);
    }

    #[test]
    fn meters_report_post_fader_peak() {
        let (mut rig, sh) = Rig::new();
        sh.strips[0].routes.store(1, Relaxed);
        sh.strips[0].gain_db.store(-20.0);
        rig.run(N, |_, _, _| 0.0);
        let _ = sh.strips[0].peak[0].take();
        rig.run(N, |_, c, i| if c == 0 && i == 5 { -1.0 } else { 0.0 });
        assert!(approx(sh.strips[0].peak[0].take(), 0.1));
        assert_eq!(sh.strips[0].peak[1].take(), 0.0);
        assert!(approx(sh.buses[0].peak[0].take(), 0.1));
        assert_eq!(sh.strips[0].peak[0].take(), 0.0, "take() resets");
    }

    #[test]
    fn input_gain_and_pan() {
        let (mut rig, sh) = Rig::new();
        sh.strips[0].routes.store(1, Relaxed);
        sh.strips[0].trim_db.store(6.0);
        sh.strips[0].gain_db.store(-6.0);
        rig.run(N, |_, _, _| 0.0);
        rig.run(N, |s, _, _| if s == 0 { 0.25 } else { 0.0 });
        let g = db_to_gain(6.0) * db_to_gain(-6.0);
        assert!(rig.bus(0, 0).iter().all(|&x| approx(x, 0.25 * g)));
        // half right: left at -3 dB, right untouched; ramped, not stepped
        sh.strips[0].pan.store(0.5);
        rig.run(N, |s, _, _| if s == 0 { 0.25 } else { 0.0 });
        let a = rig.bus(0, 0);
        assert!(a[0] > 0.25 * g * 0.99 && approx(a[N - 1], 0.25 * g * std::f32::consts::FRAC_1_SQRT_2));
        assert!(rig.bus(0, 1).iter().all(|&x| approx(x, 0.25 * g)));
        // hard left: right exactly silent
        sh.strips[0].pan.store(-1.0);
        rig.run(N, |s, _, _| if s == 0 { 0.25 } else { 0.0 });
        rig.run(N, |s, _, _| if s == 0 { 0.25 } else { 0.0 });
        assert!(rig.bus(0, 1).iter().all(|&x| x == 0.0));
        assert!(rig.bus(0, 0).iter().all(|&x| approx(x, 0.25 * g)));
        // bus balance and bus input gain
        sh.strips[0].pan.store(0.0);
        sh.buses[0].pan.store(1.0);
        sh.buses[0].trim_db.store(-6.0);
        rig.run(N, |s, _, _| if s == 0 { 0.25 } else { 0.0 });
        rig.run(N, |s, _, _| if s == 0 { 0.25 } else { 0.0 });
        assert!(rig.bus(0, 0).iter().all(|&x| x == 0.0));
        assert!(rig.bus(0, 1).iter().all(|&x| approx(x, 0.25 * g * db_to_gain(-6.0))));
        // out of range and NaN are clamped / ignored
        sh.buses[0].pan.store(f32::NAN);
        sh.buses[0].trim_db.store(f32::NAN);
        sh.strips[0].trim_db.store(1000.0);
        rig.run(N, |_, _, _| 0.0);
        rig.run(N, |s, _, _| if s == 0 { 0.001 } else { 0.0 });
        let g = db_to_gain(MAX_TRIM_DB) * db_to_gain(-6.0);
        assert!(
            rig.bus(0, 0).iter().all(|&x| approx(x, 0.001 * g)) && rig.bus(0, 1).iter().all(|&x| approx(x, 0.001 * g))
        );
    }

    #[test]
    fn centre_and_zero_gain_are_bit_exact() {
        assert_eq!(pan_gains(0.0), (1.0, 1.0));
        assert_eq!(pan_gains(-0.0), (1.0, 1.0));
        assert_eq!(pan_gains(1.0), (0.0, 1.0));
        assert_eq!(pan_gains(-1.0), (1.0, 0.0));
        assert_eq!(pan_gains(f32::NAN), (1.0, 1.0));
        assert_eq!(db_to_gain(0.0), 1.0);
        for db in [-60.0f32, -12.5, -0.1, 0.0, 3.3, 12.0] {
            assert_eq!(side_gains(false, db, 0.0, 0.0), [db_to_gain(db); 2]);
        }
        assert_eq!(side_gains(true, 0.0, 12.0, 0.3), [0.0; 2]);
    }

    #[test]
    fn player_joins_the_buses_before_their_fader() {
        use crate::player::{PlayTap, START_FRAMES};
        let (mut rig, sh) = Rig::new();
        let tap = PlayTap::new();
        rig.eng.attach_player(tap.clone());
        tap.routes.store(1 << B1, Relaxed); // B1
        sh.buses[B1].gain_db.store(-6.0);
        tap.test_push(&vec![0.5f32; 2 * (START_FRAMES + 4 * N)]);
        tap.test_run(true, false);
        rig.run(N, |_, _, _| 0.0); // bus gains ramp in
        rig.run(N, |_, _, _| 0.0);
        assert!(rig.bus(B1, 0).iter().all(|&x| approx(x, 0.5 * db_to_gain(-6.0))));
        assert!(rig.bus(0, 0).iter().all(|&x| x == 0.0));
        // a strip on the same bus adds to it
        sh.strips[1].routes.store(1 << B1, Relaxed);
        rig.run(N, |s, _, _| if s == 1 { 0.25 } else { 0.0 });
        rig.run(N, |s, _, _| if s == 1 { 0.25 } else { 0.0 });
        assert!(rig.bus(B1, 1).iter().all(|&x| approx(x, 0.75 * db_to_gain(-6.0))));
        // oversize cycles still honour a flush
        tap.test_flush();
        rig.run(MAX_FRAMES + 1, |_, _, _| 0.0);
        assert_eq!(tap.test_played(), 0);
    }

    #[test]
    fn soundboard_pads_join_the_buses_with_the_player() {
        use crate::player::{PlayTap, START_FRAMES};
        let (mut rig, sh) = Rig::new();
        let tap = PlayTap::new();
        rig.eng.attach_player(tap.clone());
        tap.routes.store(1 << B1, Relaxed);
        tap.test_push(&vec![0.25f32; 2 * (START_FRAMES + 4 * N)]);
        tap.test_run(true, false);
        // the pads' tap is in every engine, no attach needed
        sh.pads.routes.store(1 << B1, Relaxed);
        sh.pads.test_push(&vec![0.5f32; 2 * (START_FRAMES + 4 * N)]);
        sh.pads.test_run(true, false);
        rig.run(N, |_, _, _| 0.0);
        rig.run(N, |_, _, _| 0.0);
        assert!(rig.bus(B1, 0).iter().all(|&x| approx(x, 0.75)), "a pad plays on top of a take");
        assert!(rig.bus(0, 0).iter().all(|&x| x == 0.0));
        assert!(sh.pads.test_played() > 0);
    }

    #[test]
    fn input_meters_keep_showing_a_muted_channel() {
        let (mut rig, sh) = Rig::new();
        sh.strips[0].routes.store(0b00001, Relaxed);
        sh.strips[0].trim_db.store(6.0);
        sh.strips[0].mute.store(true, Relaxed);
        sh.strips[1].routes.store(0b00010, Relaxed);
        sh.buses[1].mute.store(true, Relaxed);
        rig.run(N, |_, _, _| 0.0);
        for s in &sh.strips {
            let _ = (s.peak[0].take(), s.input_peak[0].take());
        }
        rig.run(N, |s, c, _| match (s, c) {
            (0, 0) => 0.25,
            (0, _) => -0.125,
            (1, _) => 0.5,
            _ => 0.0,
        });
        // strip 1 is muted: nothing after its fader, its input still shows (x input gain)
        assert_eq!(sh.strips[0].peak[0].take(), 0.0);
        assert!(approx(sh.strips[0].input_peak[0].take(), 0.25 * db_to_gain(6.0)));
        assert!(approx(sh.strips[0].input_peak[1].take(), 0.125 * db_to_gain(6.0)));
        assert!(rig.bus(0, 0).iter().all(|&x| x == 0.0));
        // a strip that is soloed out shows its input too
        sh.strips[0].mute.store(false, Relaxed);
        sh.strips[2].solo.store(true, Relaxed);
        rig.run(N, |s, _, _| if s == 1 { 0.5 } else { 0.0 }); // ramps out
        let _ = sh.strips[1].peak[0].take();
        rig.run(N, |s, _, _| if s == 1 { 0.5 } else { 0.0 });
        assert_eq!(sh.strips[1].peak[0].take(), 0.0);
        assert!(approx(sh.strips[1].input_peak[0].take(), 0.5));
        // mono is metered as the fader sees it
        sh.strips[2].solo.store(false, Relaxed);
        sh.strips[3].mono.store(true, Relaxed);
        sh.strips[3].mute.store(true, Relaxed);
        rig.run(N, |s, c, _| if s == 3 && c == 0 { 0.8 } else { 0.0 });
        assert!(approx(sh.strips[3].input_peak[0].take(), 0.4) && approx(sh.strips[3].input_peak[1].take(), 0.4));
        // a muted bus shows what reaches it (x its input gain)
        sh.buses[1].trim_db.store(-6.0);
        rig.run(N, |s, _, _| if s == 1 { 0.5 } else { 0.0 });
        let _ = (sh.buses[1].peak[0].take(), sh.buses[1].input_peak[0].take());
        rig.run(N, |s, _, _| if s == 1 { 0.5 } else { 0.0 });
        assert!(rig.bus(1, 0).iter().all(|&x| x == 0.0));
        assert_eq!(sh.buses[1].peak[0].take(), 0.0);
        assert!(approx(sh.buses[1].input_peak[0].take(), 0.5 * db_to_gain(-6.0)));
        // NaN and infinity never reach a meter as such
        rig.run(N, |s, _, i| if s == 3 { if i % 2 == 0 { f32::NAN } else { f32::INFINITY } } else { 0.0 });
        assert_eq!(sh.strips[3].input_peak[0].take(), 0.0);
    }

    #[test]
    fn a_bus_feeds_another_after_its_fader_in_the_same_cycle() {
        let (mut rig, sh) = Rig::new();
        sh.strips[0].routes.store(1 << B1, Relaxed); // strip 1 -> B1
        sh.strips[1].routes.store(0b00001, Relaxed); // strip 2 -> V1
        sh.buses[B1].gain_db.store(-6.0); // B1 fader
        sh.buses[B1].routes.store(0b00001, Relaxed); // B1 -> V1
        rig.run(N, |_, _, _| 0.0);
        rig.run(N, |_, _, _| 0.0);
        rig.run(N, |s, _, i| {
            if i == 37 {
                if s == 0 {
                    0.5
                } else if s == 1 {
                    0.25
                } else {
                    0.0
                }
            } else {
                0.0
            }
        });
        let g = db_to_gain(-6.0);
        for c in 0..2 {
            for (i, &x) in rig.bus(0, c).iter().enumerate() {
                let want = if i == 37 { 0.25 + 0.5 * g } else { 0.0 };
                assert!(approx(x, want), "V1 ch {c} frame {i}: {x}");
            }
            assert!(approx(rig.bus(B1, c)[37], 0.5 * g));
        }
        // the receiving bus's own fader applies on top
        sh.buses[0].gain_db.store(-12.0);
        rig.run(N, |s, _, _| if s == 0 { 0.5 } else { 0.0 });
        rig.run(N, |s, _, _| if s == 0 { 0.5 } else { 0.0 });
        assert!(rig.bus(0, 0).iter().all(|&x| approx(x, 0.5 * g * db_to_gain(-12.0))));
        // muting B1 silences what it sends (ramped)
        sh.buses[B1].mute.store(true, Relaxed);
        rig.run(N, |s, _, _| if s == 0 { 0.5 } else { 0.0 });
        let a1 = rig.bus(0, 0).to_vec();
        assert!(a1[0] > 0.0 && a1[N - 1] == 0.0);
        rig.run(N, |s, _, _| if s == 0 { 0.5 } else { 0.0 });
        assert!(rig.bus(0, 0).iter().all(|&x| x == 0.0));
        // a bus earlier in the list can be fed by a later one and feed another
        sh.buses[B1].mute.store(false, Relaxed);
        sh.buses[0].gain_db.store(0.0);
        sh.buses[B1].routes.store(0, Relaxed);
        sh.buses[B2].routes.store(0b00100, Relaxed); // B2 -> V3
        sh.buses[2].routes.store(0b00010, Relaxed); // V3 -> V2
        sh.strips[2].routes.store(1 << B2, Relaxed); // strip 3 -> B2
        rig.run(N, |s, _, _| if s == 2 { 0.1 } else { 0.0 });
        rig.run(N, |s, _, _| if s == 2 { 0.1 } else { 0.0 });
        assert!(rig.bus(1, 1).iter().all(|&x| approx(x, 0.1)), "B2 -> V3 -> V2");
        assert!(rig.bus(2, 0).iter().all(|&x| approx(x, 0.1)));
        assert!(rig.bus(0, 0).iter().all(|&x| x == 0.0), "the B1 send ramped out");
    }

    #[test]
    fn bus_sends_never_make_a_loop() {
        let sh = Shared::new();
        sh.buses[0].routes.store(1 << B1, Relaxed); // V1 -> B1
        sh.buses[B1].routes.store(1 << B2, Relaxed); // B1 -> B2
        assert!(sh.send_loops(B2, 0), "B2 -> V1 would close V1 -> B1 -> B2 -> V1");
        assert!(sh.send_loops(B1, B1), "a bus into itself");
        assert!(!sh.send_loops(0, B2), "V1 -> B2 is a shortcut, not a loop");
        assert!(!sh.send_loops(1, 0));
        assert_eq!(reach(&sh.bus_routes(), 0), 1 | 1 << B1 | 1 << B2);
        // even if a loop is asked for (two changes racing), the engine keeps
        // it open: no feedback, everything stays finite
        let (mut rig, sh) = Rig::new();
        sh.strips[0].routes.store(0b00001, Relaxed);
        sh.buses[0].routes.store(1 << B1, Relaxed); // V1 -> B1
        sh.buses[B1].routes.store(0b00001, Relaxed); // B1 -> V1 (loop)
        sh.buses[0].routes.fetch_or(1, Relaxed); // its own bit is ignored
        for _ in 0..50 {
            rig.run(N, |s, _, _| if s == 0 { 0.5 } else { 0.0 });
        }
        assert!(rig.bus(0, 0).iter().all(|&x| approx(x, 0.5)), "V1 gets strip 1 once");
        assert!(rig.bus(B1, 0).iter().all(|&x| approx(x, 0.5)), "B1 gets V1");
        // turning the first send off lets the other one in, a cycle later
        sh.buses[0].routes.store(0, Relaxed);
        for _ in 0..3 {
            rig.run(N, |s, _, _| if s == 0 { 0.5 } else { 0.0 });
        }
        assert!(rig.bus(B1, 0).iter().all(|&x| x == 0.0));
        assert!(rig.bus(0, 0).iter().all(|&x| approx(x, 0.5)));
        sh.strips[0].routes.store(1 << B1, Relaxed); // strip 1 -> B1 -> V1
        for _ in 0..3 {
            rig.run(N, |s, _, _| if s == 0 { 0.5 } else { 0.0 });
        }
        assert!(rig.bus(0, 0).iter().all(|&x| approx(x, 0.5)) && rig.bus(B1, 0).iter().all(|&x| approx(x, 0.5)));
    }

    #[test]
    fn channels_not_in_use_are_silent_and_reach_nothing() {
        let (mut rig, sh) = Rig::new();
        sh.off.store(Layout::CLASSIC.off());
        const V4: usize = 3;
        // strip 1 and strip 7 (not in use) go to V1, V4 (not in use) and B1;
        // a solo on strip 7 silences nobody; V4 would send to B2
        sh.strips[0].routes.store(1 | 1 << V4 | 1 << B1, Relaxed);
        sh.strips[6].routes.store(1 | 1 << B1, Relaxed);
        sh.strips[6].solo.store(true, Relaxed);
        sh.buses[V4].routes.store(1 << B2, Relaxed);
        let play = crate::player::PlayTap::new();
        rig.eng.attach_player(play.clone());
        for _ in 0..3 {
            rig.run(N, |s, _, _| [0.25, 0., 0., 0., 0., 0., 0.5, 0.][s]);
        }
        assert!(rig.bus(0, 0).iter().all(|&x| approx(x, 0.25)), "only strip 1 on V1");
        assert!(rig.bus(B1, 0).iter().all(|&x| approx(x, 0.25)), "and on B1");
        assert!(rig.bus(V4, 0).iter().chain(rig.bus(B2, 0)).all(|&x| x == 0.0), "V4 not in use: nothing");
        assert_eq!(sh.sources(0).direct, 1, "the page sees strip 1 only");
        assert_eq!(Layout::from_off(Layout::CLASSIC.off()), Layout::CLASSIC);
        assert_eq!(Layout::MAX.off(), 0);
        assert!(Layout::CLASSIC.valid() && Layout::MAX.valid() && !Layout { b: 1, ..Layout::MIN }.valid());
        // all in use again: strip 7 and V4 sound
        sh.off.store(Layout::MAX.off());
        for _ in 0..3 {
            rig.run(N, |s, _, _| [0.25, 0., 0., 0., 0., 0., 0.5, 0.][s]);
        }
        assert!(rig.bus(0, 0).iter().all(|&x| approx(x, 0.5)), "strip 7 soloed: only it on V1");
        assert!(rig.bus(B2, 0).iter().all(|&x| x == 0.0), "strip 1 soloed out, so V4 is silent too");
    }

    #[test]
    fn bus_graph_orders_feeders_first_and_keeps_ramping_sends() {
        let none = [0u8; NUM_BUSES];
        let b1 = 1u8 << B1;
        let (g, order) = bus_graph(&[0, 0, 0, 0, 0, 0b00001, b1, 0], &none); // B1 -> V1, B2 -> B1
        assert_eq!(g, [0, 0, 0, 0, 0, 0b00001, b1, 0]);
        let pos = |b: usize| order.iter().position(|&x| x == b).unwrap();
        assert!(pos(B2) < pos(B1) && pos(B1) < pos(0));
        let mut sorted = order;
        sorted.sort();
        assert_eq!(sorted, [0, 1, 2, 3, 4, 5, 6, 7]);
        // a send still ramping out (active) wins over a new one that would loop
        let (g, _) = bus_graph(&[0, 0, 0, 0, 0, 0b00001, 0, 0], &[b1, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(g, [b1, 0, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn the_engine_follows_the_servers_sample_rate() {
        let (mut rig, sh) = Rig::new();
        let rec = crate::recorder::RecTap::new();
        let play = crate::player::PlayTap::new();
        let vban = crate::vban::VbanTap::new();
        rig.eng.attach_recorder(rec.clone());
        rig.eng.attach_player(play.clone());
        rig.eng.attach_vban(vban.clone());
        rig.run(N, |_, _, _| 0.0);
        assert_eq!(sh.cycles.load(Relaxed), 1);
        assert_eq!((rec.rate.load(Relaxed), play.rate.load(Relaxed), vban.rate.load(Relaxed)), (0, 0, 0));
        sh.sample_rate.store(96_000, Relaxed);
        rig.run(N, |_, _, _| 0.0);
        assert_eq!(
            (rec.rate.load(Relaxed), play.rate.load(Relaxed), vban.rate.load(Relaxed)),
            (96_000, 96_000, 96_000)
        );
        assert_eq!(rig.eng.rate, 96_000);
        rig.run(0, |_, _, _| 0.0); // empty and oversize cycles count too
        assert_eq!(sh.cycles.load(Relaxed), 3);
    }

    #[test]
    fn the_gate_and_compressor_sit_after_the_input_gain_and_before_the_fader() {
        use crate::dynamics::{C_KNEE, C_THRESHOLD};
        let (mut rig, sh) = Rig::new();
        sh.strips[0].routes.store(1, Relaxed);
        let d = &sh.strips[0].dynamics;
        d.comp_on.store(true, Relaxed);
        d.comp[C_THRESHOLD].store(-20.0);
        d.comp[C_KNEE].store(0.0);
        sh.strips[0].trim_db.store(6.0);
        sh.strips[0].gain_db.store(-6.0);
        // -14 dB in, +6 input gain = -8 dB at the detector: 12 over at 3:1 -> -8 dB
        let x = db_to_gain(-14.0);
        for _ in 0..400 {
            rig.run(N, |s, _, _| if s == 0 { x } else { 0.0 });
        }
        let want = x * db_to_gain(-8.0);
        assert!(rig.bus(0, 0).iter().all(|&v| (v - want).abs() < want * 0.01), "{} vs {want}", rig.bus(0, 0)[0]);
        assert!((d.comp_gr.load() + 8.0).abs() < 0.05);
        // the input meter still shows what comes in
        let _ = sh.strips[0].input_peak[0].take();
        rig.run(N, |s, _, _| if s == 0 { x } else { 0.0 });
        assert!(approx(sh.strips[0].input_peak[0].take(), x * db_to_gain(6.0)));
        // a gate that is on keeps a muted strip's background closed when it comes back
        d.comp_on.store(false, Relaxed);
        d.gate_on.store(true, Relaxed);
        sh.strips[0].mute.store(true, Relaxed);
        for _ in 0..3 {
            rig.run(N, |s, _, _| if s == 0 { 0.001 } else { 0.0 });
        }
        sh.strips[0].mute.store(false, Relaxed);
        rig.run(N, |s, _, _| if s == 0 { 0.001 } else { 0.0 });
        assert!(rig.bus(0, 0).iter().all(|&v| v.abs() < 0.001 * 0.001), "{}", rig.bus(0, 0)[N - 1]);
    }

    #[test]
    fn the_mic_ducks_the_music_on_every_bus_and_a_muted_mic_does_not() {
        use crate::dynamics::{K_ATTACK, K_DEPTH, K_KEY, K_RELEASE};
        let (mut rig, sh) = Rig::new();
        // strip 1 = mic (to B1), strip 2 = music (to B1 and B2), ducked by strip 1
        sh.strips[0].routes.store(1 << B1, Relaxed);
        sh.strips[1].routes.store(1 << B1 | 1 << B2, Relaxed);
        let d = &sh.strips[1].dynamics;
        d.duck_on.store(true, Relaxed);
        d.duck[K_KEY].store(1.0);
        d.duck[K_DEPTH].store(-20.0);
        d.duck[K_ATTACK].store(5.0);
        d.duck[K_RELEASE].store(20.0);
        let music = 0.25;
        let voice = 0.1; // -20 dBFS, over the -40 dB threshold
        for _ in 0..200 {
            rig.run(N, |s, _, _| if s == 1 { music } else { 0.0 });
        }
        assert!(rig.bus(B2, 0).iter().all(|&v| v == music), "no voice: untouched");
        for _ in 0..400 {
            rig.run(N, |s, _, _| match s {
                0 => voice,
                1 => music,
                _ => 0.0,
            });
        }
        let ducked = music * db_to_gain(-20.0);
        assert!(rig.bus(B2, 0).iter().all(|&v| (v - ducked).abs() < ducked * 0.01), "B2 {}", rig.bus(B2, 0)[0]);
        assert!(rig.bus(B1, 0).iter().all(|&v| (v - (ducked + voice)).abs() < 1e-3), "B1 {}", rig.bus(B1, 0)[0]);
        assert!((d.duck_gr.load() + 20.0).abs() < 0.05);
        // the strip's own meter shows what it sends (ducked)
        let _ = sh.strips[1].peak[0].take();
        rig.run(N, |s, _, _| if s < 2 { [voice, music][s] } else { 0.0 });
        assert!((sh.strips[1].peak[0].take() - ducked).abs() < ducked * 0.01);
        // the mic muted: the music comes back although the voice still comes in
        sh.strips[0].mute.store(true, Relaxed);
        for _ in 0..800 {
            rig.run(N, |s, _, _| if s < 2 { [voice, music][s] } else { 0.0 });
        }
        assert!(rig.bus(B2, 0).iter().all(|&v| v == music), "{}", rig.bus(B2, 0)[0]);
    }

    #[test]
    fn a_muted_ducked_strip_comes_back_ducked_under_speech() {
        use crate::dynamics::{K_ATTACK, K_DEPTH, K_KEY};
        let (mut rig, sh) = Rig::new();
        sh.strips[0].routes.store(1 << B1, Relaxed);
        sh.strips[1].routes.store(1 << B2, Relaxed);
        let d = &sh.strips[1].dynamics;
        d.duck_on.store(true, Relaxed);
        d.duck[K_KEY].store(1.0);
        d.duck[K_DEPTH].store(-20.0);
        d.duck[K_ATTACK].store(5.0);
        let (voice, music) = (0.1f32, 0.25f32);
        let input = |s: usize, _: usize, _: usize| match s {
            0 => voice,
            1 => music,
            _ => 0.0,
        };
        for _ in 0..400 {
            rig.run(N, input);
        }
        // mute the music while the voice goes on, then unmute it
        sh.strips[1].mute.store(true, Relaxed);
        for _ in 0..8 {
            rig.run(N, input);
        }
        sh.strips[1].mute.store(false, Relaxed);
        for _ in 0..8 {
            rig.run(N, input); // the fader ramp opens
        }
        let ducked = music * db_to_gain(-20.0);
        assert!(rig.bus(B2, 0).iter().all(|&v| (v - ducked).abs() < ducked * 0.01), "{}", rig.bus(B2, 0)[0]);
        // the first cycle after unmuting is already ducked, no swell of music
        sh.strips[1].mute.store(true, Relaxed);
        for _ in 0..8 {
            rig.run(N, input);
        }
        sh.strips[1].mute.store(false, Relaxed);
        rig.run(N, input);
        let first = rig.bus(B2, 0).iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!(first <= ducked * 1.05, "swell {first} vs {ducked}");
    }

    #[test]
    fn two_strips_ducking_each_other_do_not_depend_on_their_order() {
        use crate::dynamics::{K_ATTACK, K_DEPTH, K_KEY};
        // strip 1 keyed by strip 2 and strip 2 by strip 1, both loud: both
        // must read the other's signal before ducking, so both end at -20 dB
        let (mut rig, sh) = Rig::new();
        for (s, key) in [(0usize, 2.0f32), (1, 1.0)] {
            sh.strips[s].routes.store(1 << s, Relaxed);
            let d = &sh.strips[s].dynamics;
            d.duck_on.store(true, Relaxed);
            d.duck[K_KEY].store(key);
            d.duck[K_DEPTH].store(-20.0);
            d.duck[K_ATTACK].store(5.0);
        }
        for _ in 0..400 {
            rig.run(N, |s, _, _| if s < 2 { 0.5 } else { 0.0 });
        }
        let want = 0.5 * db_to_gain(-20.0);
        for b in 0..2 {
            assert!(rig.bus(b, 0).iter().all(|&v| (v - want).abs() < want * 0.01), "bus {b}: {}", rig.bus(b, 0)[0]);
        }
    }

    #[test]
    fn a_strip_never_ducks_itself_and_off_is_bit_exact() {
        use crate::dynamics::K_KEY;
        let (mut rig, sh) = Rig::new();
        sh.strips[2].routes.store(1, Relaxed);
        let d = &sh.strips[2].dynamics;
        d.duck_on.store(true, Relaxed);
        d.duck[K_KEY].store(3.0); // itself
        d.guard_on.store(false, Relaxed);
        for _ in 0..50 {
            rig.run(N, |s, _, i| if s == 2 { ((i as f32) * 0.37).sin() * 0.8 } else { 0.0 });
        }
        for (i, &v) in rig.bus(0, 0).iter().enumerate() {
            assert_eq!(v, ((i as f32) * 0.37).sin() * 0.8);
        }
    }

    #[test]
    fn the_clip_guard_holds_a_hot_strip_under_its_ceiling_on_every_bus() {
        use crate::dynamics::CG_CEILING;
        let (mut rig, sh) = Rig::new();
        sh.strips[0].routes.store(ALL_BUSES, Relaxed);
        sh.strips[0].gain_db.store(12.0); // fader at the top: 0.9 in becomes 3.6
        let d = &sh.strips[0].dynamics;
        d.guard_on.store(true, Relaxed);
        d.guard[CG_CEILING].store(-1.0);
        let c = db_to_gain(-1.0);
        for k in 0..200 {
            rig.run(N, |s, _, i| if s == 0 { ((i + k * N) as f32 * 0.05).sin() * 0.9 } else { 0.0 });
            if k > 0 {
                for b in 0..NUM_BUSES {
                    let pk = rig.bus(b, 0).iter().fold(0.0f32, |m, v| m.max(v.abs()));
                    assert!(pk <= c + 1e-6, "bus {b}: {pk} over {c}");
                }
            }
        }
        assert!(d.guard_gr.load() > 10.0, "{}", d.guard_gr.load());
        assert!(sh.strips[0].peak[0].take() <= c + 1e-6);
        // off again: the strip comes back to bit for bit after its glide
        d.guard_on.store(false, Relaxed);
        sh.strips[0].gain_db.store(0.0);
        for _ in 0..200 {
            rig.run(N, |s, _, _| if s == 0 { 0.3 } else { 0.0 });
        }
        assert!(rig.bus(0, 0).iter().all(|&v| v == 0.3), "{}", rig.bus(0, 0)[0]);
    }

    #[test]
    fn db_conversions() {
        assert!(approx(db_to_gain(0.0), 1.0));
        assert!((db_to_gain(-6.0206) - 0.5).abs() < 1e-4);
        assert!((gain_to_db(0.5) + 6.0206).abs() < 1e-3);
        assert_eq!(gain_to_db(0.0), -120.0);
    }

    #[test]
    fn bus_limiter_holds_whatever_the_fader_and_sends_do() {
        use crate::limiter::LIMIT_OFF_DB;
        let (mut rig, sh) = Rig::new();
        // every strip into V1 at +12 dB with +24 dB input gain, V2 (fader
        // +12) sends into V1 too; V1 limited at -6 dB, V2 at -20 dB
        for s in 0..NUM_STRIPS {
            sh.strips[s].routes.store(0b11, Relaxed);
            sh.strips[s].gain_db.store(MAX_GAIN_DB);
            sh.strips[s].trim_db.store(MAX_TRIM_DB);
        }
        for b in 0..2 {
            sh.buses[b].gain_db.store(MAX_GAIN_DB);
            sh.buses[b].trim_db.store(MAX_TRIM_DB);
        }
        sh.buses[1].routes.store(0b1, Relaxed);
        sh.buses[0].limit.store(-6.0);
        sh.buses[1].limit.store(-20.0);
        let (c1, c2) = (db_to_gain(-6.0), db_to_gain(-20.0));
        for k in 0..40 {
            rig.run(N, |s, c, i| (((i * 7 + s * 13 + c * 5 + k) % 23) as f32 - 11.0) * 0.5);
            for c in 0..2 {
                assert!(rig.bus(0, c).iter().all(|x| x.abs() <= c1), "V1 cycle {k}");
                assert!(rig.bus(1, c).iter().all(|x| x.abs() <= c2), "V2 cycle {k}");
            }
            let pk = sh.buses[0].peak[0].take();
            assert!(pk <= c1, "meter {pk}");
        }
        assert!(sh.buses[0].limit.gr.load() > 20.0);
        // V3 has no limit: same input, far over full scale, untouched
        sh.strips[0].routes.store(0b100, Relaxed);
        sh.buses[2].gain_db.store(MAX_GAIN_DB);
        rig.run(N, |_, _, _| 2.0);
        rig.run(N, |_, _, _| 2.0);
        assert_eq!(sh.buses[2].limit.load(), LIMIT_OFF_DB);
        assert!(rig.bus(2, 0).iter().all(|&x| x > 2.0), "{}", rig.bus(2, 0)[0]);
    }

    /// An insert that halves the signal and remembers the largest sample it was given.
    struct Probe(Arc<AtomicU32>, f32);
    impl crate::insert::Insert for Probe {
        fn process(&mut self, l: &mut [f32], r: &mut [f32], _rate: u32) {
            let mut m = 0.0f32;
            for x in l.iter_mut().chain(r.iter_mut()) {
                m = m.max(x.abs());
                *x *= self.1;
            }
            self.0.store(m.to_bits(), Relaxed);
        }
    }

    #[test]
    fn insert_runs_after_the_input_gain_and_before_the_fader() {
        let (mut rig, sh) = Rig::new();
        let tap = InsertTap::new();
        rig.eng.attach_inserts(tap.clone());
        sh.strips[0].routes.store(1, Relaxed);
        sh.strips[0].trim_db.store(20.0 * 2f32.log10()); // input gain x2
        sh.strips[0].gain_db.store(20.0 * 0.5f32.log10()); // fader x0.5
        for _ in 0..3 {
            rig.run(N, |s, _, _| if s == 0 { 0.25 } else { 0.0 });
        }
        assert!((rig.bus(0, 0)[N - 1] - 0.25).abs() < 1e-6, "{}", rig.bus(0, 0)[N - 1]);

        let seen = Arc::new(AtomicU32::new(0));
        assert!(tap.offer(0, Some(Box::new(Probe(seen.clone(), 0.5)))).is_ok());
        rig.run(N, |s, _, _| if s == 0 { 0.25 } else { 0.0 });
        // the hand-over cycle: input gain ramps in before the insert, out of the fader
        let b = rig.bus(0, 0);
        assert!(b.iter().all(|x| x.is_finite() && *x > 0.0), "no gap or jump to silence");
        assert!(tap.take_retired(0).unwrap().is_none());
        for _ in 0..2 {
            rig.run(N, |s, _, _| if s == 0 { 0.25 } else { 0.0 });
        }
        // the insert sees the input gain (0.25 x 2) ...
        assert!((f32::from_bits(seen.load(Relaxed)) - 0.5).abs() < 1e-6);
        // ... and the fader comes after it: 0.5 halved, then x0.5
        assert!(rig.bus(0, 0).iter().all(|x| (x - 0.125).abs() < 1e-6), "{}", rig.bus(0, 0)[0]);
        // other strips' inserts: none, strip 2 unchanged
        assert!(tap.take_retired(1).is_none());

        // out again: back to the plain path
        assert!(tap.offer(0, None).is_ok());
        rig.run(N, |s, _, _| if s == 0 { 0.25 } else { 0.0 });
        assert!(tap.take_retired(0).unwrap().is_some());
        rig.run(N, |s, _, _| if s == 0 { 0.25 } else { 0.0 });
        assert!(rig.bus(0, 0).iter().all(|x| (x - 0.25).abs() < 1e-6), "{}", rig.bus(0, 0)[0]);
    }

    #[test]
    fn insert_hand_over_ramps_the_input_gain() {
        // input gain x4 moving from the fader to before the insert: with a
        // unity insert the output never leaves the line between the two ends
        let (mut rig, sh) = Rig::new();
        let tap = InsertTap::new();
        rig.eng.attach_inserts(tap.clone());
        sh.strips[1].routes.store(1, Relaxed);
        sh.strips[1].trim_db.store(20.0 * 4f32.log10());
        for _ in 0..3 {
            rig.run(N, |s, _, _| if s == 1 { 0.1 } else { 0.0 });
        }
        let seen = Arc::new(AtomicU32::new(0));
        assert!(tap.offer(1, Some(Box::new(Probe(seen, 1.0)))).is_ok());
        rig.run(N, |s, _, _| if s == 1 { 0.1 } else { 0.0 });
        assert!(rig.bus(0, 0).iter().all(|x| (x - 0.4).abs() < 1e-5), "{:?}", &rig.bus(0, 0)[..4]);
        rig.run(N, |s, _, _| if s == 1 { 0.1 } else { 0.0 });
        // and back out, the same
        assert!(tap.take_retired(1).is_some());
        assert!(tap.offer(1, None).is_ok());
        rig.run(N, |s, _, _| if s == 1 { 0.1 } else { 0.0 });
        assert!(rig.bus(0, 0).iter().all(|x| (x - 0.4).abs() < 1e-5), "{:?}", &rig.bus(0, 0)[..4]);
        // an input gain move with the insert in: one ramp, no bulge
        assert!(tap.take_retired(1).is_some());
        assert!(tap.offer(1, Some(Box::new(Probe(Arc::new(AtomicU32::new(0)), 1.0)))).is_ok());
        rig.run(N, |s, _, _| if s == 1 { 0.1 } else { 0.0 });
        sh.strips[1].trim_db.store(0.0);
        rig.run(N, |s, _, _| if s == 1 { 0.1 } else { 0.0 });
        let b = rig.bus(0, 0);
        assert!(b.windows(2).all(|w| w[1] <= w[0] + 1e-7), "falls steadily");
        assert!((b[N - 1] - 0.1).abs() < 1e-6);
    }

    #[test]
    fn insert_output_is_sanitized() {
        struct Bad;
        impl crate::insert::Insert for Bad {
            fn process(&mut self, l: &mut [f32], r: &mut [f32], _rate: u32) {
                l.fill(f32::NAN);
                r.fill(1e30);
            }
        }
        let (mut rig, sh) = Rig::new();
        let tap = InsertTap::new();
        rig.eng.attach_inserts(tap.clone());
        sh.strips[0].routes.store(1, Relaxed);
        assert!(tap.offer(0, Some(Box::new(Bad))).is_ok());
        for _ in 0..3 {
            rig.run(N, |_, _, _| 0.5);
        }
        assert!(rig.bus(0, 0).iter().all(|&x| x == 0.0));
        assert!(rig.bus(0, 1).iter().all(|&x| x.is_finite() && x <= MAX_SAMPLE));
    }

    #[test]
    fn insert_is_not_run_while_the_strip_is_silent() {
        let (mut rig, sh) = Rig::new();
        let tap = InsertTap::new();
        rig.eng.attach_inserts(tap.clone());
        sh.strips[0].routes.store(1, Relaxed);
        sh.strips[0].mute.store(true, Relaxed);
        struct Idle(Arc<AtomicU32>);
        impl crate::insert::Insert for Idle {
            fn process(&mut self, _l: &mut [f32], _r: &mut [f32], _rate: u32) {
                panic!("run while the strip is silent");
            }
            fn idle(&mut self, _frames: usize, _rate: u32) {
                self.0.fetch_add(1, Relaxed);
            }
        }
        let idles = Arc::new(AtomicU32::new(0));
        assert!(tap.offer(0, Some(Box::new(Idle(idles.clone())))).is_ok());
        for _ in 0..3 {
            rig.run(N, |_, _, _| 0.5);
        }
        // not run, but told each silent cycle (to take in settings)
        assert_eq!(idles.load(Relaxed), 3);
        assert_eq!(sh.panics.load(Relaxed), 0);
    }
}
