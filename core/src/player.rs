//! Player: plays a recording back into the buses.
//!
//! A *take* is what one press of record produced: one stereo MP3 or WAV
//! file in `mix` mode, one per linked channel in `multi` mode, each possibly
//! split into `_part2`, `_part3` … files. [`scan`] groups the MP3 and WAV
//! files of the recorder folder into takes; files that were not made by
//! BananaSplit are takes of their own. Playing a multi-track take plays the
//! sum of its tracks, like the `mix` recording would have been.
//!
//! ```text
//!  player thread                                  audio thread (Engine::process)
//!  read MP3/WAV ─► decode ─► sum tracks ─► resample ─► SPSC ring ─► PlayRt::mix ─► buses (routes)
//! ```
//!
//! The audio thread only reads the preallocated ring and atomics: no
//! allocation, locks or system calls. Playback fades in and out over one
//! period (start, pause, stop, seek, and if the disk cannot keep up), and a
//! routing change is ramped like a strip's, so nothing clicks. Played
//! audio joins the buses before their EQ, gain and fader, so a bus that is
//! recorded or sent over VBAN carries it too.
//!
//! WAV support: PCM 8/16/24/32-bit and IEEE float 32/64-bit, plain or
//! `WAVE_FORMAT_EXTENSIBLE`, any number of channels (mono plays on both
//! sides, 5.1 is folded down to stereo with [`fold_51`], other counts play
//! their first two channels), any sample rate up to four times the mixer's
//! (resampled with the VBAN receiver's windowed-sinc resampler; at the
//! mixer's own rate the samples are played unchanged).
//!
//! MP3 support: MPEG-1, 2 and 2.5 Layer III, constant or variable bitrate,
//! after an ID3v2 tag and before ID3v1 or APE tags (see [`crate::mp3`]). A
//! file with a LAME tag (BananaSplit's own, LAME's, ffmpeg's) plays exactly
//! the samples that were encoded, so the parts of a take join without a gap
//! and the tracks of a multi-track take stay on the same sample.

use crate::engine::{MAX_FRAMES, NUM_BUSES};
use crate::mp3;
use crate::recorder::{NUM_SOURCES, stamp_day};
use crate::util::{lock, ramp};
use crate::vban::resample::{MAX_DOWN, Resampler};
use crate::vban::ring::Ring;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::{Acquire, Relaxed, Release};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Ring size in samples (stereo): 1.36 s at 48 kHz.
pub const RING_SAMPLES: usize = 1 << 17;
/// Frames buffered before playback starts or resumes (85 ms at 48 kHz).
pub const START_FRAMES: usize = 4096;
/// Frames read from the files at a time.
const CHUNK: usize = 4096;
/// The lowest sample rate played (the lowest VBAN rate, telephone audio).
pub const MIN_RATE: u32 = 8000;

// ===========================================================================
// Real-time side
// ===========================================================================

/// Shared between the player thread and the engine.
pub struct PlayTap {
    ring: Ring,
    /// Buses the player feeds (bit b = bus b, V1 = bit 0).
    pub routes: AtomicU8,
    /// The engine plays while this is set (pause = clear it).
    run: AtomicBool,
    /// The player has pushed the last sample of the take.
    eof: AtomicBool,
    /// Flush handshake: the player bumps `flush_req`; the engine empties
    /// the ring, zeroes `played` and copies the value to `flush_ack`.
    flush_req: AtomicU32,
    flush_ack: AtomicU32,
    /// Frames handed to the buses since the last flush.
    played: AtomicU64,
    /// The ring ran dry while playing (the disk could not keep up).
    underruns: AtomicU32,
    /// The engine is currently playing (not waiting for data, not paused).
    playing: AtomicBool,
    /// The engine's sample rate (0 = not known yet). Set by the engine;
    /// when it changes, the player converts the take to the new rate.
    pub rate: AtomicU32,
}

impl std::fmt::Debug for PlayTap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlayTap").field("routes", &self.routes).field("rate", &self.rate).finish_non_exhaustive()
    }
}

impl Default for PlayTap {
    fn default() -> PlayTap {
        PlayTap {
            ring: Ring::new(RING_SAMPLES),
            routes: AtomicU8::new(1),
            run: AtomicBool::new(false),
            eof: AtomicBool::new(false),
            flush_req: AtomicU32::new(0),
            flush_ack: AtomicU32::new(0),
            played: AtomicU64::new(0),
            underruns: AtomicU32::new(0),
            playing: AtomicBool::new(false),
            rate: AtomicU32::new(0),
        }
    }
}

impl PlayTap {
    /// A tap with an empty ring: stopped, routed to bus V1 only, engine
    /// sample rate not known yet.
    pub fn new() -> Arc<PlayTap> {
        Arc::new(PlayTap::default())
    }

    /// How many times the ring ran short while playing (the disk could not
    /// keep up), counted by the audio thread. Safe to call from any thread.
    pub fn underruns(&self) -> u32 {
        self.underruns.load(Relaxed)
    }

    // ---- for tests that drive the engine without the player thread ----

    #[doc(hidden)]
    pub fn test_push(&self, frames: &[f32]) -> bool {
        self.ring.push(frames)
    }

    #[doc(hidden)]
    pub fn test_run(&self, run: bool, eof: bool) {
        self.eof.store(eof, Release);
        self.run.store(run, Release);
    }

    #[doc(hidden)]
    pub fn test_flush(&self) {
        self.flush_req.fetch_add(1, Release);
    }

    #[doc(hidden)]
    pub fn test_played(&self) -> u64 {
        self.played.load(Relaxed)
    }
}

/// The engine's private player state.
#[derive(Debug, Default)]
pub struct PlayRt {
    playing: bool,
    flush_seen: u32,
    route_gain: [f32; NUM_BUSES],
}

impl PlayRt {
    #[inline]
    fn flushes(&mut self, tap: &PlayTap) {
        let req = tap.flush_req.load(Acquire);
        if req != self.flush_seen {
            tap.ring.consume(tap.ring.available());
            self.flush_seen = req;
            self.playing = false;
            tap.playing.store(false, Relaxed);
            tap.played.store(0, Relaxed);
            tap.flush_ack.store(req, Release);
        }
    }

    /// A cycle that was silenced without mixing.
    pub fn idle(&mut self, tap: &PlayTap) {
        self.flushes(tap);
    }

    /// Add this cycle's `n` frames of playback to the buses it is routed to.
    pub fn mix(&mut self, tap: &PlayTap, n: usize, out: &mut [[&mut [f32]; 2]; NUM_BUSES]) {
        let valid = n > 0 && n <= MAX_FRAMES && out.iter().all(|b| b[0].len() >= n && b[1].len() >= n);
        // A stop, seek or new take while playing: this cycle still plays what
        // the ring holds, fading out, and empties the ring after it. The
        // player writes nothing new until the flush is acknowledged.
        let fade_flush = valid && self.playing && tap.flush_req.load(Acquire) != self.flush_seen;
        if !fade_flush {
            self.flushes(tap);
        }
        if !valid {
            return;
        }
        let routes = tap.routes.load(Relaxed);
        let target: [f32; NUM_BUSES] = std::array::from_fn(|b| if routes & (1 << b) != 0 { 1.0 } else { 0.0 });
        // `eof` before `available`: once eof is seen, every sample of the
        // take is already visible, so a short ring really is the end.
        let eof = tap.eof.load(Acquire) && !fade_flush;
        let run = tap.run.load(Acquire) && !fade_flush;
        let avail = tap.ring.available() / 2;
        let fade_in = !self.playing;
        if !self.playing {
            if !run || avail == 0 || (avail < START_FRAMES.max(2 * n) && !eof) {
                self.route_gain = target;
                return;
            }
            self.playing = true;
            tap.playing.store(true, Relaxed);
        }
        let take = avail.min(n);
        let stopping = !run;
        // Less than two cycles left and more to come (the disk is not
        // keeping up): fade out now rather than stop dead next cycle.
        let under = !eof && avail < 2 * n;
        let fade_out = stopping || under;
        let ring = &tap.ring;
        for (b, bus) in out.iter_mut().enumerate() {
            let (r0, r1) = (self.route_gain[b], target[b]);
            if r0 == 0.0 && r1 == 0.0 {
                continue;
            }
            let [bl, br] = bus;
            for i in 0..take {
                let mut w = ramp(r0, r1, i, take);
                if fade_in {
                    w *= ramp(0.0, 1.0, i, take);
                }
                if fade_out {
                    w *= 1.0 - (i + 1) as f32 / take as f32;
                }
                bl[i] += ring.read(2 * i) * w;
                br[i] += ring.read(2 * i + 1) * w;
            }
        }
        self.route_gain = target;
        ring.consume(2 * take);
        tap.played.fetch_add(take as u64, Relaxed);
        if fade_out || take < n {
            self.playing = false;
            tap.playing.store(false, Relaxed);
            if under && !stopping {
                tap.underruns.fetch_add(1, Relaxed);
            }
        }
        if fade_flush {
            self.flushes(tap);
        }
    }
}

// ===========================================================================
// WAV files
// ===========================================================================

/// How the samples of a WAV file are stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleKind {
    /// Unsigned 8-bit PCM.
    U8,
    /// Signed 16-bit PCM.
    I16,
    /// Signed 24-bit PCM.
    I24,
    /// Signed 32-bit PCM.
    I32,
    /// 32-bit IEEE float.
    F32,
    /// 64-bit IEEE float.
    F64,
}

impl SampleKind {
    fn bytes(self) -> usize {
        match self {
            SampleKind::U8 => 1,
            SampleKind::I16 => 2,
            SampleKind::I24 => 3,
            SampleKind::I32 | SampleKind::F32 => 4,
            SampleKind::F64 => 8,
        }
    }

    /// Short text for the sample format, such as `24-bit` or `32-bit float`.
    pub fn label(self) -> &'static str {
        match self {
            SampleKind::U8 => "8-bit",
            SampleKind::I16 => "16-bit",
            SampleKind::I24 => "24-bit",
            SampleKind::I32 => "32-bit",
            SampleKind::F32 => "32-bit float",
            SampleKind::F64 => "64-bit float",
        }
    }

    #[inline]
    fn decode(self, b: &[u8]) -> f32 {
        let v = match self {
            SampleKind::U8 => (b[0] as f32 - 128.0) / 128.0,
            SampleKind::I16 => i16::from_le_bytes([b[0], b[1]]) as f32 / 32_768.0,
            SampleKind::I24 => (i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8) as f32 / 8_388_608.0,
            SampleKind::I32 => i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / 2_147_483_648.0,
            SampleKind::F32 => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            SampleKind::F64 => f64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]) as f32,
        };
        if v.is_finite() { v } else { 0.0 }
    }
}

/// A 5.1 frame in WAV channel order (L R C LFE Ls Rs) folded down to
/// stereo with the ITU-R BS.775 Table 2 equations, `Lo = L + 0.7071 C +
/// 0.7071 Ls` and `Ro` likewise. LFE is left out, as BS.775 Annex 7 says is
/// usual. The sum is scaled by `1 / (1 + 2 x 0.7071)` (-7.7 dB) so a
/// full-scale file cannot clip, which is also what FFmpeg's `-ac 2` does.
pub fn fold_51(f: [f32; 6]) -> (f32, f32) {
    const C: f32 = std::f32::consts::FRAC_1_SQRT_2;
    const K: f32 = 1.0 / (1.0 + 2.0 * C);
    let [l, r, c, _lfe, ls, rs] = f;
    (K * (l + C * c + C * ls), K * (r + C * c + C * rs))
}

/// What a WAV header says.
#[derive(Debug, Clone, PartialEq)]
pub struct WavInfo {
    /// Number of channels in the file (1 to 64).
    pub channels: u16,
    /// Sample rate of the file in Hz.
    pub sample_rate: u32,
    /// How each sample is stored.
    pub kind: SampleKind,
    /// Byte offset of the first audio sample from the start of the file.
    pub data_offset: u64,
    /// Length of the audio data in bytes, always a whole number of frames.
    pub data_bytes: u64,
}

impl WavInfo {
    /// Size of one frame (one sample of every channel) in bytes.
    pub fn block_align(&self) -> usize {
        self.channels as usize * self.kind.bytes()
    }

    /// Number of frames (samples per channel) in the audio data.
    pub fn frames(&self) -> u64 {
        self.data_bytes / self.block_align() as u64
    }
}

fn u16le(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}

fn u32le(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

/// Parse the header of a RIFF/WAVE file.
///
/// # Errors
///
/// Returns a message when the file cannot be opened or read, is not a RIFF
/// WAVE file, is an RF64/BW64 file, has no format chunk or no audio data,
/// has a bad format chunk or block alignment, is compressed (not PCM or
/// float), uses an unsupported bit depth, has 0 or more than 64 channels,
/// or has sample rate 0.
pub fn read_wav_info(path: &Path) -> Result<WavInfo, String> {
    // lint-allow(flattened-error): the error type is String holding the operating system message
    let mut f = File::open(path).map_err(|e| e.to_string())?;
    // lint-allow(flattened-error): the error type is String holding the operating system message
    let len = f.metadata().map_err(|e| e.to_string())?.len();
    let mut head = [0u8; 12];
    f.read_exact(&mut head).map_err(|_| "not a WAV file (too short)".to_string())?;
    if &head[0..4] == b"RF64" || &head[0..4] == b"BW64" {
        return Err("64-bit WAV (RF64) is not supported".into());
    }
    if &head[0..4] != b"RIFF" || &head[8..12] != b"WAVE" {
        return Err("not a WAV file".into());
    }
    let mut pos = 12u64;
    let mut fmt: Option<(u16, SampleKind, u32)> = None;
    for _ in 0..64 {
        if pos + 8 > len {
            break;
        }
        // lint-allow(flattened-error): the error type is String holding the operating system message
        f.seek(SeekFrom::Start(pos)).map_err(|e| e.to_string())?;
        let mut ch = [0u8; 8];
        // lint-allow(flattened-error): the error type is String holding the operating system message
        f.read_exact(&mut ch).map_err(|e| e.to_string())?;
        let size = u32le(&ch, 4) as u64;
        let body = pos + 8;
        if &ch[0..4] == b"fmt " {
            if size < 16 {
                return Err("bad WAV format chunk".into());
            }
            let mut b = vec![0u8; size.min(64) as usize];
            f.read_exact(&mut b).map_err(|_| "bad WAV format chunk".to_string())?;
            let mut tag = u16le(&b, 0);
            let channels = u16le(&b, 2);
            let rate = u32le(&b, 4);
            let align = u16le(&b, 12);
            let bits = u16le(&b, 14);
            if tag == 0xFFFE {
                if b.len() < 26 {
                    return Err("bad WAV format chunk".into());
                }
                tag = u16le(&b, 24); // first two bytes of the sub-format GUID
            }
            let kind = match (tag, bits) {
                (1, 8) => SampleKind::U8,
                (1, 16) => SampleKind::I16,
                (1, 24) => SampleKind::I24,
                (1, 32) => SampleKind::I32,
                (3, 32) => SampleKind::F32,
                (3, 64) => SampleKind::F64,
                (1 | 3, _) => return Err(format!("{bits}-bit samples are not supported")),
                _ => return Err("compressed WAV files are not supported (only PCM and float)".into()),
            };
            if channels == 0 || channels > 64 {
                return Err(format!("{channels} channels is not supported"));
            }
            if rate == 0 {
                return Err("sample rate 0".into());
            }
            if align as usize != channels as usize * kind.bytes() {
                return Err("bad WAV block alignment".into());
            }
            fmt = Some((channels, kind, rate));
        } else if &ch[0..4] == b"data" {
            let (channels, kind, sample_rate) = fmt.ok_or("WAV data before its format chunk")?;
            let avail = len.saturating_sub(body);
            // 0 and 0xFFFFFFFF are what streaming writers leave behind.
            let bytes = if size == 0 || size == 0xFFFF_FFFF || size > avail { avail } else { size };
            let align = channels as u64 * kind.bytes() as u64;
            return Ok(WavInfo { channels, sample_rate, kind, data_offset: body, data_bytes: bytes - bytes % align });
        }
        pos = body + size + (size & 1);
    }
    Err(if fmt.is_some() { "WAV file has no audio data".into() } else { "WAV file has no format chunk".into() })
}

/// What a WAV or MP3 file's headers say.
#[derive(Debug, Clone, PartialEq)]
pub enum FileInfo {
    /// A WAV file.
    Wav(WavInfo),
    /// An MP3 file.
    Mp3(mp3::Info),
}

impl FileInfo {
    /// Read the headers of `path`, by its extension (`.wav` or `.mp3`).
    ///
    /// # Errors
    ///
    /// Returns a message when the file cannot be read or its headers are
    /// not valid or not supported; see [`read_wav_info`] for WAV files.
    pub fn read(path: &Path) -> Result<FileInfo, String> {
        let mp3 = path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("mp3"));
        if mp3 { mp3::probe(path).map(FileInfo::Mp3) } else { read_wav_info(path).map(FileInfo::Wav) }
    }

    /// Sample rate of the file in Hz.
    pub fn sample_rate(&self) -> u32 {
        match self {
            FileInfo::Wav(w) => w.sample_rate,
            FileInfo::Mp3(m) => m.sample_rate,
        }
    }

    /// Frames (samples per channel) the file plays.
    pub fn frames(&self) -> u64 {
        match self {
            FileInfo::Wav(w) => w.frames(),
            FileInfo::Mp3(m) => m.samples,
        }
    }

    /// `24-bit`, `MP3 320 kbit/s`, `MP3 VBR`.
    pub fn label(&self) -> String {
        match self {
            FileInfo::Wav(w) => w.kind.label().into(),
            FileInfo::Mp3(m) if m.vbr => "MP3 VBR".into(),
            FileInfo::Mp3(m) => format!("MP3 {} kbit/s", m.kbps),
        }
    }
}

/// An open part of a track.
enum Source {
    Wav(File),
    Mp3(Box<mp3::Reader>),
}

/// Reads one track (its parts one after another) as stereo f32 frames.
struct TrackReader {
    parts: Vec<(PathBuf, FileInfo)>,
    part: usize,
    src: Option<Source>,
    /// Frames left in the current part.
    left: u64,
    buf: Vec<u8>,
}

impl TrackReader {
    fn open(parts: &[(PathBuf, FileInfo)]) -> TrackReader {
        TrackReader { parts: parts.to_vec(), part: 0, src: None, left: 0, buf: Vec::new() }
    }

    /// Open part `k` at its frame `frame`.
    fn open_part(&mut self, k: usize, frame: u64) -> Result<(), String> {
        let (path, info) = &self.parts[k];
        let err = |e: String| format!("{}: {e}", path.display());
        self.src = Some(match info {
            FileInfo::Wav(w) => {
                // lint-allow(flattened-error): the error type is String, naming the file; an io::Error has no source
                let mut f = File::open(path).map_err(|e| err(e.to_string()))?;
                f.seek(SeekFrom::Start(w.data_offset + frame * w.block_align() as u64))
                    // lint-allow(flattened-error): the error type is String, naming the file; an io::Error has no source
                    .map_err(|e| err(e.to_string()))?;
                Source::Wav(f)
            }
            FileInfo::Mp3(m) => {
                let mut r = mp3::Reader::open(path, m).map_err(err)?;
                if frame > 0 {
                    r.seek(frame).map_err(err)?;
                }
                Source::Mp3(Box::new(r))
            }
        });
        self.part = k;
        // An MP3 whose length is an estimate (no frame count in it) plays to
        // its real end: the decoder says when that is.
        self.left = match info {
            FileInfo::Mp3(m) if !m.exact => u64::MAX,
            _ => info.frames() - frame,
        };
        Ok(())
    }

    /// Position at `frame` from the start of the track. A seek within the
    /// MP3 part already open keeps its reader: a VBR file's frame index is
    /// walked once (the waveform seeks thousands of times per track).
    fn seek(&mut self, mut frame: u64) -> Result<(), String> {
        let mut was = self.src.take();
        self.left = 0;
        for k in 0..self.parts.len() {
            let n = self.parts[k].1.frames();
            if frame < n || k + 1 == self.parts.len() {
                let frame = frame.min(n);
                if k == self.part
                    && let Some(Source::Mp3(r)) = was.as_mut()
                    && let FileInfo::Mp3(m) = &self.parts[k].1
                {
                    // lint-allow(flattened-error): the error type is String, naming the file; the decoder error has no source
                    r.seek(frame).map_err(|e| format!("{}: {e}", self.parts[k].0.display()))?;
                    self.left = if m.exact { n - frame } else { u64::MAX };
                    self.src = was;
                    return Ok(());
                }
                return self.open_part(k, frame);
            }
            frame -= n;
        }
        Ok(())
    }

    /// Append up to `max` stereo frames to `out` (L R L R …); returns how
    /// many were read (fewer only at the end of the track).
    fn read(&mut self, max: usize, out: &mut Vec<f32>) -> Result<usize, String> {
        let mut done = 0;
        while done < max {
            if self.left == 0 {
                if self.part + 1 >= self.parts.len() || self.src.is_none() {
                    break;
                }
                self.open_part(self.part + 1, 0)?;
                continue;
            }
            let n = (max - done).min(self.left as usize).min(CHUNK);
            let frames = match self.src.as_mut().ok_or("file not open")? {
                Source::Wav(f) => {
                    let FileInfo::Wav(info) = &self.parts[self.part].1 else { return Err("not a WAV file".into()) };
                    let align = info.block_align();
                    self.buf.resize(n * align, 0);
                    let mut got = 0;
                    while got < self.buf.len() {
                        match f.read(&mut self.buf[got..]) {
                            Ok(0) => break,
                            Ok(k) => got += k,
                            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                            Err(e) => return Err(e.to_string()),
                        }
                    }
                    let frames = got / align;
                    let (kind, bs, ch) = (info.kind, info.kind.bytes(), info.channels);
                    for fr in 0..frames {
                        let b = &self.buf[fr * align..];
                        let s = |c: usize| kind.decode(&b[c * bs..(c + 1) * bs]);
                        let (l, r) = match ch {
                            1 => (s(0), s(0)),
                            6 => fold_51([s(0), s(1), s(2), s(3), s(4), s(5)]),
                            _ => (s(0), s(1)),
                        };
                        out.push(l);
                        out.push(r);
                    }
                    frames
                }
                Source::Mp3(r) => {
                    let path = &self.parts[self.part].0;
                    // lint-allow(flattened-error): the error type is String, naming the file; the decoder error has no source
                    r.read(n, out).map_err(|e| format!("{}: {e}", path.display()))?
                }
            };
            done += frames;
            if frames < n && self.left == u64::MAX {
                // an MP3 of estimated length at its real end: on to the next part
                self.left = 0;
            } else if frames < n {
                // the file is shorter than its header said: still being written
                // (the last part), or cut short (a part that another follows:
                // play on into that one)
                self.left = 0;
                if self.part + 1 >= self.parts.len() {
                    self.part = self.parts.len();
                }
            } else if self.left != u64::MAX {
                // (an open-ended part does not count down: it ends where
                // the decoder says)
                self.left -= frames as u64;
            }
        }
        Ok(done)
    }
}

// ===========================================================================
// Takes
// ===========================================================================

/// One track of a take: a `mix` file, or one channel of a multi-track take,
/// in one or more part files.
#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    /// `mix`, `1-Mic`, `V1-Speakers` (`A1-…` up to 2.8.24), or the file name for other files.
    pub label: String,
    /// The files of the track in playing order (`_part2`, `_part3` … after
    /// the first), each with its header.
    pub parts: Vec<(PathBuf, FileInfo)>,
}

/// One take found by [`scan`]: its tracks and the totals of their files.
#[derive(Debug, Clone, PartialEq)]
pub struct TakeInfo {
    /// Unique within the folder: the time stamp (with `-k`) of a
    /// BananaSplit recording, else the file name without `.wav` or `.mp3`
    /// (with it, if both exist).
    pub key: String,
    /// `YYYY-MM-DD HH:MM:SS` of a BananaSplit recording.
    pub when: Option<String>,
    /// The tracks, the mix first, then strips, buses and other files.
    pub tracks: Vec<Track>,
    /// Sample rate in Hz of the first file; the player needs every file of
    /// the take to have the same one.
    pub sample_rate: u32,
    /// `24-bit`, `MP3 320 kbit/s`, … (of the first file).
    pub fmt: String,
    /// Length of the take in frames at `sample_rate` (its longest track).
    pub frames: u64,
    /// Total size in bytes of all the files of the take.
    pub bytes: u64,
    /// Modification time (seconds since 1970) of the newest file.
    pub mtime: u64,
}

impl TakeInfo {
    /// One WAV or MP3 file as a take of its own (a Soundboard pad's sound).
    ///
    /// # Errors
    ///
    /// Returns a message when the file cannot be read or is not a WAV or MP3 file.
    pub fn of_file(path: &Path) -> Result<TakeInfo, String> {
        let info = FileInfo::read(path)?;
        let meta = std::fs::metadata(path).map_err(|e| e.to_string())?; // lint-allow(flattened-error): the error type here is a String shown to the user
        let name = path.file_stem().and_then(|n| n.to_str()).unwrap_or("sound").to_string();
        Ok(TakeInfo {
            key: name.clone(),
            when: None,
            sample_rate: info.sample_rate(),
            fmt: info.label(),
            frames: info.frames(),
            bytes: meta.len(),
            mtime: meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs()),
            tracks: vec![Track { label: name, parts: vec![(path.to_path_buf(), info)] }],
        })
    }

    /// Length of the take in seconds (0 if the sample rate is 0).
    pub fn secs(&self) -> f64 {
        if self.sample_rate == 0 { 0.0 } else { self.frames as f64 / self.sample_rate as f64 }
    }

    /// `mix`, `3 tracks`, `1-Mic`, or the file name.
    pub fn label(&self) -> String {
        match self.tracks.as_slice() {
            [t] => t.label.clone(),
            ts => format!("{} tracks", ts.len()),
        }
    }
}

/// `YYYY-MM-DD_HH-MM-SS` (+ `Z`) + optional `-k`, then `_`: the time stamp of
/// a BananaSplit recording (see `Recorder::start`). Returns (key, rest).
fn split_stamp(base: &str) -> Option<(&str, &str)> {
    let b = base.as_bytes();
    if b.len() < 21 {
        return None;
    }
    let digit = |i: usize| b[i].is_ascii_digit();
    let shape = (0..4).all(digit)
        && b[4] == b'-'
        && (5..7).all(digit)
        && b[7] == b'-'
        && (8..10).all(digit)
        && b[10] == b'_'
        && (11..13).all(digit)
        && b[13] == b'-'
        && (14..16).all(digit)
        && b[16] == b'-'
        && (17..19).all(digit);
    if !shape {
        return None;
    }
    let mut i = 19;
    if b.get(i) == Some(&b'Z') {
        i += 1;
    }
    if b.get(i) == Some(&b'-') {
        let j = i + 1;
        let mut k = j;
        while k < b.len() && b[k].is_ascii_digit() {
            k += 1;
        }
        if k == j {
            return None;
        }
        i = k;
    }
    if b.get(i) != Some(&b'_') || i + 1 >= b.len() {
        return None;
    }
    Some((&base[..i], &base[i + 1..]))
}

/// `name_part3` -> (`name`, 3); anything else is part 1.
fn split_part(stem: &str) -> (&str, u32) {
    if let Some(p) = stem.rfind("_part")
        && let Ok(n) = stem[p + 5..].parse::<u32>()
        && n >= 2
        && !stem[p + 5..].starts_with('+')
    {
        return (&stem[..p], n);
    }
    (stem, 1)
}

/// Order of a track label: the mix, then strips 1-6, then buses, then others.
fn label_rank(label: &str) -> (usize, String) {
    if label == "mix" {
        return (0, String::new());
    }
    let id = label.split('-').next().unwrap_or("");
    match crate::recorder::source_index(id) {
        Some(i) => (1 + i, label.to_string()),
        None => (1 + NUM_SOURCES, label.to_string()),
    }
}

fn stamp_text(key: &str) -> Option<String> {
    let b = key.as_bytes();
    if b.len() < 19 {
        return None;
    }
    Some(format!("{} {}:{}:{}", &key[..10], &key[11..13], &key[14..16], &key[17..19]))
}

/// Header cache for [`scan`]: (path, size, mtime) -> header. It also
/// remembers the last full scan for [`scan_changed`].
#[derive(Default)]
pub struct ScanCache {
    headers: HashMap<PathBuf, (u64, u64, Result<FileInfo, String>)>,
    last: Option<LastScan>,
}

/// What [`scan_changed`] compares against: the folder, its signature, when
/// it was scanned, and whether a file in it was still being written.
struct LastScan {
    folder: PathBuf,
    sig: Vec<(PathBuf, SystemTime)>,
    at: Instant,
    live: bool,
}

/// [`scan_changed`] scans in full at least this often, even when no folder
/// changed (a file edited in place does not touch its folder).
const FULL_RESCAN: Duration = Duration::from_secs(60);

/// A file changed less than this long ago may still be growing (a
/// recording), so its take is rescanned every time.
const LIVE_SECS: u64 = 120;

/// The modification times of `folder` and its day folders: a file added,
/// removed or renamed in any of them changes one of these.
fn folder_sig(folder: &Path) -> Option<Vec<(PathBuf, SystemTime)>> {
    let mut sig = vec![(folder.to_path_buf(), std::fs::metadata(folder).ok()?.modified().ok()?)];
    // lint-allow(swallowed-error): an unreadable folder means no cache, so a full scan runs
    for e in std::fs::read_dir(folder).ok()?.flatten() {
        let name = e.file_name();
        let day = name.to_str().is_some_and(|n| n.len() == 10 && stamp_day(n).is_some());
        if day && e.file_type().is_ok_and(|t| t.is_dir()) {
            // (the folder's own times: on Windows the parent's listing
            // carries a copy that NTFS updates late)
            let path = e.path();
            // lint-allow(swallowed-error): an unreadable folder means no cache, so a full scan runs
            let mtime = std::fs::metadata(&path).ok()?.modified().ok()?;
            sig.push((path, mtime));
        }
    }
    sig.sort_unstable();
    Some(sig)
}

/// Like [`scan`], but `None` when nothing can have changed since the last
/// call with this cache: the same folder, no folder or day folder modified,
/// no file still being written, and the last full scan less than a minute
/// ago. `force` always scans (a recording finished, the folder changed).
pub fn scan_changed(folder: &Path, cache: &mut ScanCache, force: bool) -> Option<Vec<TakeInfo>> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    scan_changed_at(folder, cache, force, now)
}

/// [`scan_changed`] with the time now (seconds since 1970) given.
fn scan_changed_at(folder: &Path, cache: &mut ScanCache, force: bool, now: u64) -> Option<Vec<TakeInfo>> {
    let sig = folder_sig(folder);
    if !force
        && let (Some(sig), Some(last)) = (&sig, &cache.last)
        && last.folder == folder
        && last.sig == *sig
        && !last.live
        && last.at.elapsed() < FULL_RESCAN
    {
        return None;
    }
    let at = Instant::now();
    let takes = scan(folder, cache);
    let live = takes.iter().any(|t| t.mtime + LIVE_SECS >= now);
    cache.last = sig.map(|sig| LastScan { folder: folder.to_path_buf(), sig, at, live });
    Some(takes)
}

/// One take while scanning: its time, label -> parts (part number, file,
/// header), total bytes, newest modification time.
type Group = (Option<String>, HashMap<String, Vec<(u32, PathBuf, FileInfo)>>, u64, u64);

/// The takes in `folder` and its day folders (`YYYY-MM-DD`), oldest first
/// (TAKE 1 is the first): other MP3 and WAV files by date, then
/// BananaSplit's recordings by their time stamp. A take that ran past
/// midnight has parts in two day folders and is still one take. Files
/// whose header cannot be read are skipped. `cache` avoids re-reading
/// headers of files that did not change.
pub fn scan(folder: &Path, cache: &mut ScanCache) -> Vec<TakeInfo> {
    let Ok(dir) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut entries = Vec::new();
    for e in dir.flatten() {
        let name = e.file_name();
        let day = name.to_str().is_some_and(|n| n.len() == 10 && stamp_day(n).is_some());
        if day && e.file_type().is_ok_and(|t| t.is_dir()) {
            entries.extend(std::fs::read_dir(e.path()).into_iter().flat_map(|d| d.flatten()));
        } else {
            entries.push(e);
        }
    }
    // grouped by key and extension: `x.wav` and `x.mp3` are two takes
    let mut groups: HashMap<(String, &'static str), Group> = HashMap::new();
    let mut seen = HashSet::new();
    for e in entries {
        let path = e.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue };
        // (bytes: the last four of a name in another script can start
        // inside a character, and slicing the text there panics)
        let b = name.as_bytes();
        let ext = if b.len() < 5 || name.starts_with('.') {
            continue;
        } else if b[b.len() - 4..].eq_ignore_ascii_case(b".wav") {
            "wav"
        } else if b[b.len() - 4..].eq_ignore_ascii_case(b".mp3") {
            "mp3"
        } else {
            continue;
        };
        // lint-allow(swallowed-error): a file that vanished since the listing is skipped
        let Ok(meta) = e.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        let mtime = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
        let size = meta.len();
        // the header is read again when the file changed: by the nanosecond,
        // not the second (a finished take's header is rewritten without a
        // change of size, and a scan between the last data and that rewrite,
        // in the same second, kept the stale header for good)
        let stamp =
            meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as u64);
        seen.insert(path.clone());
        let fresh = cache.headers.get(&path).is_some_and(|(s, m, _)| *s == size && *m == stamp);
        if !fresh {
            cache.headers.insert(path.clone(), (size, stamp, FileInfo::read(&path)));
        }
        let Some((_, _, Ok(info))) = cache.headers.get(&path) else { continue };
        let stem = &name[..name.len() - 4];
        let (base, part) = split_part(stem);
        let (key, label) = match split_stamp(base) {
            Some((k, l)) => (k.to_string(), l.to_string()),
            // a file of its own: one in a day folder is not the same take as
            // a file of that name in the folder itself (they played as one,
            // one after the other, at twice the length)
            None => match path.parent().filter(|p| *p != folder).and_then(|p| p.file_name()).and_then(|d| d.to_str()) {
                Some(day) => (format!("{day}/{base}"), base.to_string()),
                None => (base.to_string(), base.to_string()),
            },
        };
        let when = split_stamp(base).and_then(|(k, _)| stamp_text(k));
        let g = groups.entry((key, ext)).or_insert_with(|| (when, HashMap::new(), 0, 0));
        g.1.entry(label).or_default().push((part, path, info.clone()));
        g.2 += size;
        g.3 = g.3.max(mtime);
    }
    cache.headers.retain(|p, _| seen.contains(p));
    // A key that has files of both kinds: the MP3 take is `<key>.mp3`, and
    // other files are labelled with their extension.
    let both: HashSet<String> = groups
        .keys()
        .filter(|(k, e)| *e == "mp3" && groups.contains_key(&(k.clone(), "wav")))
        .map(|(k, _)| k.clone())
        .collect();
    let groups: Vec<(String, Group)> = groups
        .into_iter()
        .map(|((key, ext), mut g)| {
            if !both.contains(&key) {
                return (key, g);
            }
            if g.0.is_none() {
                g.1 = g.1.into_iter().map(|(l, p)| (format!("{l}.{ext}"), p)).collect();
            }
            (if ext == "mp3" { format!("{key}.mp3") } else { key }, g)
        })
        .collect();
    let mut takes: Vec<TakeInfo> = groups
        .into_iter()
        .filter_map(|(key, (when, labels, bytes, mtime))| {
            let mut tracks: Vec<Track> = labels
                .into_iter()
                .map(|(label, mut parts)| {
                    parts.sort_by_key(|(n, _, _)| *n);
                    Track { label, parts: parts.into_iter().map(|(_, p, i)| (p, i)).collect() }
                })
                .collect();
            tracks.sort_by_key(|t| label_rank(&t.label));
            let first = tracks.first()?.parts.first()?.1.clone();
            let frames = tracks.iter().map(|t| t.parts.iter().map(|(_, i)| i.frames()).sum::<u64>()).max().unwrap_or(0);
            Some(TakeInfo {
                key,
                when,
                tracks,
                sample_rate: first.sample_rate(),
                fmt: first.label(),
                frames,
                bytes,
                mtime,
            })
        })
        .collect();
    order_takes(&mut takes);
    takes
}

/// Seconds since 1970 of a key's `YYYY-MM-DD_HH-MM-SS` read as if it were
/// UTC (it is the local time it was recorded at).
fn naive_secs(key: &str) -> Option<i64> {
    let n = |r: std::ops::Range<usize>| key.get(r)?.parse::<i64>().ok();
    let (y, m, d) = (n(0..4)?, n(5..7)?, n(8..10)?);
    let (h, mi, s) = (n(11..13)?, n(14..16)?, n(17..19)?);
    // days from the civil date (H. Hinnant's algorithm)
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    Some(days * 86_400 + h * 3600 + mi * 60 + s)
}

/// The `k` of a key `<stamp>-k` (a second take in the same second, or a
/// take continued at a new rate); 1 without.
fn stamp_suffix(key: &str) -> u32 {
    let rest = key.get(19..).unwrap_or("");
    let rest = rest.strip_prefix('Z').unwrap_or(rest);
    rest.strip_prefix('-').and_then(|d| d.parse().ok()).unwrap_or(1)
}

/// Takes further apart than this (by their stamps) are separate sessions.
const SESSION_GAP: i64 = 2 * 3600;

/// Oldest first, as a total order (the sort may panic on anything less):
/// other files by date; then recordings by their time stamp, `-k` as a
/// number (`-10` after `-2`).
///
/// A stamp is local time without its offset from UTC, so when the clocks go
/// back (the end of summer time) the takes of the hour that comes twice
/// sorted among each other. One recorder makes takes one after another:
/// within a session, each take's offset is estimated from its files (it
/// started at their modification time minus its length) and, if the
/// offsets of the session tell of a clock change (two values at most an
/// hour apart), the takes are ordered by their time in UTC. Files whose
/// times say nothing (copied without them, so they are hours off) keep the
/// stamp order.
fn order_takes(takes: &mut Vec<TakeInfo>) {
    let (mut recs, mut out): (Vec<TakeInfo>, Vec<TakeInfo>) = takes.drain(..).partition(|t| t.when.is_some());
    out.sort_by_cached_key(|t| (t.mtime, t.key.clone()));
    let naive = |t: &TakeInfo| naive_secs(&t.key).unwrap_or(0);
    recs.sort_by_cached_key(|t| (naive(t), stamp_suffix(&t.key), t.key.clone()));
    let mut i = 0;
    while i < recs.len() {
        let mut j = i + 1;
        while j < recs.len() && naive(&recs[j]) - naive(&recs[j - 1]) <= SESSION_GAP {
            j += 1;
        }
        let session = &mut recs[i..j];
        // the offset from UTC each take was recorded at, to 15 minutes
        let offset = |t: &TakeInfo| {
            let started = t.mtime as i64 - t.secs().round() as i64;
            ((naive(t) - started) as f64 / 900.0).round() as i64 * 900
        };
        let mut seen: Vec<i64> = session.iter().map(offset).collect();
        seen.sort_unstable();
        seen.dedup();
        let clock_change = seen.len() == 2 && seen[1] - seen[0] <= 3600 && seen.iter().all(|o| o.abs() <= 15 * 3600);
        if clock_change {
            session.sort_by_cached_key(|t| (naive(t) - offset(t), stamp_suffix(&t.key), t.key.clone()));
        }
        i = j;
    }
    out.extend(recs);
    *takes = out;
}

/// The sum of a take's tracks, `buckets` peak values in percent of full
/// scale (0..=100; anything audible is at least 1). Short takes are read
/// completely; long ones are sampled (`4096` frames at the middle of every
/// bucket), which is plenty for a picture.
///
/// # Errors
///
/// Returns a message (with the file path) when a file of the take cannot be
/// opened, positioned or read.
pub fn overview(take: &TakeInfo, buckets: usize) -> Result<Vec<u8>, String> {
    let buckets = buckets.clamp(1, 4096);
    let total = take.frames;
    let mut peaks = vec![0.0f32; buckets];
    if total == 0 {
        return Ok(vec![0; buckets]);
    }
    let mut readers: Vec<TrackReader> = take.tracks.iter().map(|t| TrackReader::open(&t.parts)).collect();
    let full = total.saturating_mul(take.tracks.len() as u64) <= 4_000_000;
    let mut buf = Vec::with_capacity(2 * CHUNK);
    let mut sum = vec![0.0f32; 2 * CHUNK];
    let bucket_of = |frame: u64| ((frame as u128 * buckets as u128 / total as u128) as usize).min(buckets - 1);
    let window = |b: usize| -> (u64, usize) {
        if full {
            (0, 0)
        } else {
            let mid = (b as u64 * total + total / 2) / buckets as u64;
            let len = 4096u64.min(total);
            (mid.saturating_sub(len / 2).min(total - len), len as usize)
        }
    };
    let ranges: Vec<(u64, usize)> = if full { vec![(0, total as usize)] } else { (0..buckets).map(window).collect() };
    for (start, len) in ranges {
        for r in &mut readers {
            r.seek(start)?;
        }
        let mut pos = 0usize;
        while pos < len {
            let want = (len - pos).min(CHUNK);
            sum[..2 * want].fill(0.0);
            let mut got_max = 0;
            for r in &mut readers {
                buf.clear();
                let got = r.read(want, &mut buf)?;
                got_max = got_max.max(got);
                for (s, v) in sum.iter_mut().zip(&buf) {
                    *s += v;
                }
            }
            if got_max == 0 {
                break;
            }
            for i in 0..got_max {
                let b = if full { bucket_of(start + (pos + i) as u64) } else { bucket_of(start + len as u64 / 2) };
                let v = sum[2 * i].abs().max(sum[2 * i + 1].abs());
                if v > peaks[b] {
                    peaks[b] = v;
                }
            }
            pos += got_max;
        }
    }
    Ok(peaks.iter().map(|&p| if p < 1e-4 { 0 } else { (p.min(1.0) * 100.0).round().max(1.0) as u8 }).collect())
}

// ===========================================================================
// Player thread
// ===========================================================================

/// What the player is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayState {
    /// Nothing plays: no take is loaded, or it is loaded and waiting at its start or the point it was seeked to.
    Stopped,
    /// The loaded take is playing.
    Playing,
    /// The loaded take is held at its current position.
    Paused,
}

impl PlayState {
    /// The state as lowercase text: `stopped`, `playing` or `paused`.
    pub fn as_str(self) -> &'static str {
        match self {
            PlayState::Stopped => "stopped",
            PlayState::Playing => "playing",
            PlayState::Paused => "paused",
        }
    }
}

/// What the UIs show.
#[derive(Debug, Clone, PartialEq)]
pub struct PlayStatus {
    /// Whether the player is stopped, playing or paused.
    pub state: PlayState,
    /// Key of the loaded take.
    pub take: Option<String>,
    /// Playback position in seconds from the start of the take.
    pub pos: f64,
    /// Length of the loaded take in seconds (0 with no take).
    pub dur: f64,
    /// How many times the disk could not keep up (see [`PlayTap::underruns`]).
    pub underruns: u32,
    /// The last error (a file that could not be read), cleared when a take is loaded.
    pub error: Option<String>,
}

enum Cmd {
    Load(Box<TakeInfo>, f64, bool),
    Pause,
    Resume,
    Stop,
    Seek(f64),
    Exit,
}

struct Shared {
    status: PlayStatus,
    /// Output frame at which the ring's flush happened (position base).
    base: u64,
}

/// Player control. Thread-safe; used by the GUI thread.
pub struct Player {
    tap: Arc<PlayTap>,
    rate: u32,
    shared: Arc<Mutex<Shared>>,
    tx: Mutex<Option<mpsc::Sender<Cmd>>>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Player {
    /// Start the player thread. `rate` is the mixer's sample rate.
    ///
    /// If the thread cannot be started, the player is still returned and
    /// every command on it fails.
    pub fn new(tap: Arc<PlayTap>, rate: u32) -> Player {
        let shared = Arc::new(Mutex::new(Shared {
            status: PlayStatus { state: PlayState::Stopped, take: None, pos: 0.0, dur: 0.0, underruns: 0, error: None },
            base: 0,
        }));
        let (tx, rx) = mpsc::channel();
        let (t2, s2) = (tap.clone(), shared.clone());
        let thread = match std::thread::Builder::new()
            .name("bs-player".into())
            .spawn(move || player_thread(&t2, rate, &s2, &rx))
        {
            Ok(t) => Some(t),
            Err(e) => {
                eprintln!("bananasplit: cannot start the player thread: {e}");
                None
            }
        };
        Player {
            tap,
            rate: rate.max(1),
            shared,
            tx: Mutex::new(thread.as_ref().map(|_| tx)),
            thread: Mutex::new(thread),
        }
    }

    /// The tap shared with the engine's audio thread.
    pub fn tap(&self) -> &Arc<PlayTap> {
        &self.tap
    }

    /// The mixer's sample rate: the engine's once it runs, else the one
    /// given to [`Player::new`].
    pub fn rate(&self) -> u32 {
        match self.tap.rate.load(Relaxed) {
            0 => self.rate,
            r => r,
        }
    }

    fn send(&self, c: Cmd) -> Result<(), String> {
        lock(&self.tx).as_ref().ok_or("the player is not running")?.send(c).map_err(|_| "the player has stopped".into())
    }

    /// Load `take` and play it from `from` seconds (or only load it, stopped
    /// there: `resume` then plays it).
    ///
    /// # Errors
    ///
    /// Returns a message when the take's sample rate is more than four times
    /// the mixer's or below [`MIN_RATE`], when its files have different
    /// sample rates, or when the player thread is not running. A file that
    /// cannot be opened is not reported here but in [`PlayStatus::error`].
    pub fn play(&self, take: &TakeInfo, from: f64, start: bool) -> Result<(), String> {
        let (fs, rate) = (take.sample_rate, self.rate());
        if fs as f64 > rate as f64 * MAX_DOWN {
            return Err(format!("{} Hz is more than four times the mixer's {rate} Hz", fs));
        }
        // Below that, a header that is wrong (or a file that is not audio)
        // would make every block of the file millions of frames long.
        if fs < MIN_RATE {
            return Err(format!("{fs} Hz is below {MIN_RATE} Hz, the lowest sample rate the player plays"));
        }
        if take.tracks.iter().flat_map(|t| &t.parts).any(|(_, i)| i.sample_rate() != fs) {
            return Err("the tracks of this take have different sample rates".into());
        }
        self.send(Cmd::Load(Box::new(take.clone()), from.max(0.0), start))
    }

    /// Hold the loaded take at its current position.
    ///
    /// # Errors
    ///
    /// Returns a message when the player thread is not running.
    pub fn pause(&self) -> Result<(), String> {
        self.send(Cmd::Pause)
    }

    /// Play the loaded take from where it is (paused or stopped).
    ///
    /// # Errors
    ///
    /// Returns a message when the player thread is not running.
    pub fn resume(&self) -> Result<(), String> {
        self.send(Cmd::Resume)
    }

    /// Stop playback and go back to the start of the loaded take.
    ///
    /// # Errors
    ///
    /// Returns a message when the player thread is not running.
    pub fn stop(&self) -> Result<(), String> {
        self.send(Cmd::Stop)
    }

    /// Move the loaded take to `secs` seconds from its start (negative
    /// values count as 0, values past the end as the end). It keeps playing
    /// or stays paused or stopped as it was.
    ///
    /// # Errors
    ///
    /// Returns a message when the player thread is not running.
    pub fn seek(&self, secs: f64) -> Result<(), String> {
        self.send(Cmd::Seek(secs.max(0.0)))
    }

    /// Buses playback goes to (bit b = bus b).
    pub fn set_routes(&self, mask: u8) {
        self.tap.routes.store(mask & ((1 << NUM_BUSES) - 1) as u8, Relaxed);
    }

    /// Playback to bus `b` on or off; the other buses stay as they are (also
    /// when another thread changes one at the same time).
    pub fn set_route(&self, b: usize, on: bool) {
        if b < NUM_BUSES {
            if on {
                self.tap.routes.fetch_or(1 << b, Relaxed);
            } else {
                self.tap.routes.fetch_and(!(1 << b), Relaxed);
            }
        }
    }

    /// The buses playback goes to (bit b = bus b, V1 = bit 0).
    pub fn routes(&self) -> u8 {
        self.tap.routes.load(Relaxed)
    }

    /// A snapshot of the player: state, take, position in seconds and errors.
    pub fn status(&self) -> PlayStatus {
        let g = lock(&self.shared);
        let mut s = g.status.clone();
        if s.take.is_some() {
            // Until the engine has emptied the ring after a seek or stop,
            // `played` still counts the old position.
            let flushing = self.tap.flush_req.load(Acquire) != self.tap.flush_ack.load(Acquire);
            let played = if flushing { 0 } else { self.tap.played.load(Relaxed) };
            s.pos = ((g.base + played) as f64 / self.rate() as f64).min(s.dur);
        }
        s.underruns = self.tap.underruns();
        s
    }

    /// Stop the player thread and wait for it to end. Later commands fail.
    /// Also done when the player is dropped.
    pub fn shutdown(&self) {
        if let Some(tx) = lock(&self.tx).take() {
            let _ = tx.send(Cmd::Exit);
        }
        if let Some(h) = lock(&self.thread).take() {
            let _ = h.join();
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// The take being fed into the ring.
struct Feed {
    readers: Vec<TrackReader>,
    resampler: Option<Resampler>,
    step: f64,
    tracks_buf: Vec<f32>,
    sum: Vec<f32>,
    out: Vec<f32>,
    /// Output samples waiting for room in the ring.
    pending: Vec<f32>,
    done: bool,
}

impl Feed {
    fn new(take: &TakeInfo, rate: u32) -> Feed {
        let resampler = (take.sample_rate != rate).then(|| Resampler::new(take.sample_rate, rate));
        let step = resampler.as_ref().map_or(1.0, Resampler::nominal_step);
        Feed {
            readers: take.tracks.iter().map(|t| TrackReader::open(&t.parts)).collect(),
            resampler,
            step,
            tracks_buf: Vec::with_capacity(2 * CHUNK),
            sum: Vec::with_capacity(2 * CHUNK),
            out: Vec::with_capacity(4 * CHUNK),
            pending: Vec::new(),
            done: false,
        }
    }

    /// Position every track at input frame `frame`.
    fn seek(&mut self, frame: u64) -> Result<(), String> {
        // The feed is reset first and every track is tried: one that fails to
        // seek must not leave the others (and the audio already read) behind.
        if let Some(rs) = &mut self.resampler {
            rs.reset();
        }
        self.pending.clear();
        self.done = false;
        let mut result = Ok(());
        for r in &mut self.readers {
            if let Err(e) = r.seek(frame) {
                result = result.and(Err(e));
            }
        }
        result
    }

    /// Move as much as fits into the ring; returns false once the take has
    /// been completely written.
    fn pump(&mut self, ring: &Ring) -> Result<bool, String> {
        loop {
            if !self.pending.is_empty() {
                let n = self.pending.len().min(ring.free()) & !1;
                for (i, &v) in self.pending[..n].iter().enumerate() {
                    ring.write(i, v);
                }
                ring.publish(n);
                self.pending.drain(..n);
                if !self.pending.is_empty() {
                    return Ok(true);
                }
            }
            if self.done {
                return Ok(false);
            }
            if ring.free() < 2 * CHUNK {
                return Ok(true);
            }
            self.sum.clear();
            self.sum.resize(2 * CHUNK, 0.0);
            let mut got = 0;
            for r in &mut self.readers {
                self.tracks_buf.clear();
                let n = r.read(CHUNK, &mut self.tracks_buf)?;
                got = got.max(n);
                for (s, v) in self.sum.iter_mut().zip(&self.tracks_buf) {
                    *s += v;
                }
            }
            self.sum.truncate(2 * got);
            let end = got < CHUNK;
            match &mut self.resampler {
                None => self.pending.extend_from_slice(&self.sum),
                Some(rs) => {
                    self.out.clear();
                    rs.process(&self.sum, self.step, &mut self.out);
                    if end {
                        // push the kernel's tail out with silence
                        let tail = vec![0.0f32; 2 * (rs.delay().ceil() as usize + 2)];
                        rs.process(&tail, self.step, &mut self.out);
                    }
                    self.pending.extend_from_slice(&self.out);
                }
            }
            if end {
                self.done = true;
            }
        }
    }
}

/// Seconds -> frames at the mixer's rate.
fn secs_to_out(s: f64, rate: u32) -> u64 {
    (s * rate as f64).round().max(0.0) as u64
}

fn player_thread(tap: &PlayTap, rate: u32, shared: &Mutex<Shared>, rx: &mpsc::Receiver<Cmd>) {
    let mut rate = rate.max(1);
    let mut feed: Option<Feed> = None;
    let mut take: Option<TakeInfo> = None;
    // Flush in progress: wait for the engine before writing to the ring.
    let mut flush_wait: Option<(u32, Instant)> = None;
    let mut eof_sent = false;
    let set = |f: &dyn Fn(&mut Shared)| f(&mut lock(shared));

    // Empty the ring through the engine; positions restart at `base`.
    let flush = |base: u64, flush_wait: &mut Option<(u32, Instant)>| {
        tap.run.store(false, Release);
        tap.eof.store(false, Release);
        let req = tap.flush_req.load(Relaxed).wrapping_add(1);
        tap.flush_req.store(req, Release);
        *flush_wait = Some((req, Instant::now()));
        lock(shared).base = base;
    };

    loop {
        // The audio server changed its sample rate: convert the take to the
        // new rate from where it is, so it keeps playing at its own speed.
        let r = tap.rate.load(Relaxed);
        if r != 0 && r != rate {
            let played = if flush_wait.is_some() { 0 } else { tap.played.load(Relaxed) };
            let pos = (lock(shared).base + played) as f64 / rate as f64;
            rate = r;
            if let Some(t) = &take {
                let pos = pos.min(t.secs());
                let mut f = Feed::new(t, rate);
                let res = f.seek((pos * t.sample_rate as f64) as u64);
                flush(secs_to_out(pos, rate), &mut flush_wait);
                eof_sent = false;
                match res {
                    Ok(()) => feed = Some(f),
                    Err(e) => {
                        feed = None;
                        take = None;
                        set(&|s| {
                            s.status.state = PlayState::Stopped;
                            s.status.take = None;
                            s.status.error = Some(e.clone());
                        });
                    }
                }
            }
        }

        let idle = feed.is_none() || flush_wait.is_some();
        let cmd = match rx.recv_timeout(Duration::from_millis(if idle { 20 } else { 5 })) {
            Ok(c) => Some(c),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            Err(mpsc::RecvTimeoutError::Disconnected) => Some(Cmd::Exit),
        };
        match cmd {
            Some(Cmd::Exit) => {
                tap.run.store(false, Release);
                return;
            }
            Some(Cmd::Load(t, from, start)) => {
                let from = from.min(t.secs());
                let mut f = Feed::new(&t, rate);
                let res = f.seek((from * t.sample_rate as f64) as u64);
                flush(secs_to_out(from, rate), &mut flush_wait);
                eof_sent = false;
                set(&|s| {
                    s.status.take = Some(t.key.clone());
                    s.status.dur = t.secs();
                    s.status.pos = from;
                    s.status.error = None;
                    s.status.state = if start { PlayState::Playing } else { PlayState::Stopped };
                });
                match res {
                    Ok(()) => {
                        feed = Some(f);
                        take = Some(*t);
                    }
                    Err(e) => {
                        feed = None;
                        take = None;
                        set(&|s| {
                            s.status.state = PlayState::Stopped;
                            s.status.take = None;
                            s.status.error = Some(e.clone());
                        });
                    }
                }
            }
            Some(Cmd::Pause) => {
                tap.run.store(false, Release);
                set(&|s| {
                    if s.status.state == PlayState::Playing {
                        s.status.state = PlayState::Paused;
                    }
                });
            }
            Some(Cmd::Resume) => {
                let st = lock(shared).status.state;
                if st != PlayState::Playing && feed.is_some() {
                    lock(shared).status.state = PlayState::Playing;
                    if flush_wait.is_none() {
                        tap.run.store(true, Release);
                    }
                }
            }
            Some(Cmd::Stop) => {
                if let (Some(f), Some(t)) = (&mut feed, &take) {
                    let res = f.seek(0);
                    flush(0, &mut flush_wait);
                    eof_sent = false;
                    let dur = t.secs();
                    set(&|s| {
                        s.status.state = PlayState::Stopped;
                        s.status.pos = 0.0;
                        s.status.dur = dur;
                        if let Err(e) = &res {
                            s.status.error = Some(e.clone());
                        }
                    });
                }
            }
            Some(Cmd::Seek(secs)) => {
                if let (Some(f), Some(t)) = (&mut feed, &take) {
                    let secs = secs.min(t.secs());
                    let res = f.seek((secs * t.sample_rate as f64) as u64);
                    flush(secs_to_out(secs, rate), &mut flush_wait);
                    eof_sent = false;
                    if let Err(e) = res {
                        set(&|s| s.status.error = Some(e.clone()));
                    }
                }
            }
            None => {}
        }

        // The engine acknowledged the flush: the ring is ours again.
        if let Some((req, at)) = flush_wait {
            if tap.flush_ack.load(Acquire) == req {
                flush_wait = None;
                if lock(shared).status.state == PlayState::Playing {
                    tap.run.store(true, Release);
                }
            } else if at.elapsed() > Duration::from_secs(2) {
                // The engine is not running cycles; keep waiting, quietly.
                flush_wait = Some((req, Instant::now()));
            }
            continue;
        }

        let Some(f) = &mut feed else { continue };
        let state = lock(shared).status.state;
        if state == PlayState::Stopped {
            continue;
        }
        match f.pump(&tap.ring) {
            Ok(true) => {}
            Ok(false) => {
                if !eof_sent {
                    tap.eof.store(true, Release);
                    eof_sent = true;
                }
                // Played to the end: back to the start, stopped.
                if tap.ring.available() == 0 && !tap.playing.load(Relaxed) && state == PlayState::Playing {
                    let res = f.seek(0);
                    flush(0, &mut flush_wait);
                    eof_sent = false;
                    set(&|s| {
                        s.status.state = PlayState::Stopped;
                        s.status.pos = 0.0;
                        if let Err(e) = &res {
                            s.status.error = Some(e.clone());
                        }
                    });
                }
            }
            Err(e) => {
                tap.run.store(false, Release);
                set(&|s| {
                    s.status.state = PlayState::Stopped;
                    s.status.error = Some(e.clone());
                });
                feed = None;
                take = None;
                flush(0, &mut flush_wait);
                set(&|s| s.status.take = None);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recorder::{Format, wav_header};
    use std::io::Write;

    fn tmpdir(tag: &str) -> crate::scratch::Scratch {
        crate::scratch::Scratch::new(&format!("player-{tag}"))
    }

    #[test]
    fn a_single_file_is_a_take_of_its_own() {
        let scratch = tmpdir("single");
        let path = scratch.path().join("Air horn.wav");
        write_wav(&path, Format::Wav16, 44_100, 4410, |_| (0.1, 0.1));
        let t = TakeInfo::of_file(&path).unwrap();
        assert_eq!((t.key.as_str(), t.sample_rate, t.frames), ("Air horn", 44_100, 4410));
        assert_eq!(t.tracks.len(), 1);
        assert!(TakeInfo::of_file(&scratch.path().join("missing.wav")).is_err());
        let text = scratch.path().join("notes.txt");
        std::fs::write(&text, "not audio").unwrap();
        assert!(TakeInfo::of_file(&text).is_err());
    }

    /// A WAV file with `frames` stereo frames from `f(frame) -> (l, r)`.
    fn write_wav(path: &Path, format: Format, rate: u32, frames: usize, f: impl Fn(usize) -> (f32, f32)) {
        let bps = match format {
            Format::Wav16 => 2,
            Format::Wav24 => 3,
            Format::Wav32f => 4,
            Format::Mp3 => panic!("write_wav writes WAV"),
        };
        let mut data = Vec::new();
        for i in 0..frames {
            let (l, r) = f(i);
            for x in [l, r] {
                match format {
                    Format::Wav16 => data.extend_from_slice(&((x * 32767.0).round() as i16).to_le_bytes()),
                    Format::Wav24 => data.extend_from_slice(&((x * 8_388_607.0).round() as i32).to_le_bytes()[..3]),
                    Format::Wav32f | Format::Mp3 => data.extend_from_slice(&x.to_le_bytes()),
                }
            }
        }
        assert_eq!(data.len(), frames * 2 * bps);
        let mut file = File::create(path).unwrap();
        file.write_all(&wav_header(format, rate, data.len() as u32)).unwrap();
        file.write_all(&data).unwrap();
    }

    /// A hand-made WAV: `fmt` body + data.
    fn raw_wav(path: &Path, fmt: &[u8], data: &[u8], extra_before_data: &[u8]) {
        let mut v = Vec::new();
        v.extend_from_slice(b"RIFF");
        v.extend_from_slice(&0u32.to_le_bytes());
        v.extend_from_slice(b"WAVE");
        v.extend_from_slice(b"fmt ");
        v.extend_from_slice(&(fmt.len() as u32).to_le_bytes());
        v.extend_from_slice(fmt);
        v.extend_from_slice(extra_before_data);
        v.extend_from_slice(b"data");
        v.extend_from_slice(&(data.len() as u32).to_le_bytes());
        v.extend_from_slice(data);
        std::fs::write(path, v).unwrap();
    }

    fn fmt(tag: u16, ch: u16, rate: u32, bits: u16) -> Vec<u8> {
        let align = ch * bits / 8;
        let mut v = Vec::new();
        v.extend_from_slice(&tag.to_le_bytes());
        v.extend_from_slice(&ch.to_le_bytes());
        v.extend_from_slice(&rate.to_le_bytes());
        v.extend_from_slice(&(rate * align as u32).to_le_bytes());
        v.extend_from_slice(&align.to_le_bytes());
        v.extend_from_slice(&bits.to_le_bytes());
        v
    }

    fn read_all(info_path: &Path) -> Vec<f32> {
        let info = FileInfo::read(info_path).unwrap();
        let mut r = TrackReader::open(&[(info_path.to_path_buf(), info)]);
        r.seek(0).unwrap();
        let mut out = Vec::new();
        while r.read(1000, &mut out).unwrap() > 0 {}
        out
    }

    #[test]
    fn reads_our_own_formats_exactly() {
        let scratch = tmpdir("own");
        let d = scratch.path();
        for (fmtk, tol) in [(Format::Wav16, 1.0 / 32767.0), (Format::Wav24, 1.0 / 8_388_607.0), (Format::Wav32f, 0.0)] {
            let p = d.join(format!("{}.wav", fmtk.as_str()));
            write_wav(&p, fmtk, 44_100, 1000, |i| ((i as f32 / 1000.0) - 0.5, -0.25));
            let info = read_wav_info(&p).unwrap();
            assert_eq!((info.channels, info.sample_rate, info.frames()), (2, 44_100, 1000));
            let v = read_all(&p);
            assert_eq!(v.len(), 2000);
            for i in 0..1000 {
                assert!((v[2 * i] - ((i as f32 / 1000.0) - 0.5)).abs() <= tol * 1.01, "{fmtk:?} {i}");
                assert!((v[2 * i + 1] + 0.25).abs() <= tol * 1.01);
            }
        }
    }

    #[test]
    fn reads_other_wav_flavours() {
        let scratch = tmpdir("flavours");
        let d = scratch.path();
        // mono 8-bit, an odd-sized LIST chunk before the data
        let p = d.join("u8.wav");
        raw_wav(&p, &fmt(1, 1, 8000, 8), &[0, 128, 255], b"LIST\x03\x00\x00\x00abc\x00");
        let v = read_all(&p);
        assert_eq!(v, vec![-1.0, -1.0, 0.0, 0.0, 127.0 / 128.0, 127.0 / 128.0]);
        // 4-channel 32-bit int: first two used
        let p = d.join("i32.wav");
        let mut data = Vec::new();
        for x in [i32::MIN, i32::MAX, 0, 5] {
            data.extend_from_slice(&x.to_le_bytes());
        }
        raw_wav(&p, &fmt(1, 4, 48000, 32), &data, b"");
        assert_eq!(read_all(&p), vec![-1.0, 1.0]);
        // 5.1 float: folded down, LFE left out, full scale everywhere stays at 1
        let p = d.join("51.wav");
        let mut data = Vec::new();
        for x in [1.0f32, 0.0, 0.5, 1.0, 0.0, 0.25, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0] {
            data.extend_from_slice(&x.to_le_bytes());
        }
        raw_wav(&p, &fmt(3, 6, 48000, 32), &data, b"");
        let v = read_all(&p);
        let (c, k) = (std::f32::consts::FRAC_1_SQRT_2, 1.0 / (1.0 + std::f32::consts::SQRT_2));
        let want = [k * (1.0 + 0.5 * c), k * (0.5 * c + 0.25 * c), 1.0, 1.0];
        assert_eq!(v.len(), 4);
        for (a, b) in v.iter().zip(want) {
            assert!((a - b).abs() < 1e-4, "{v:?}");
        }
        // float64, extensible
        let p = d.join("f64.wav");
        let mut f = fmt(0xFFFE, 2, 96000, 64);
        f.extend_from_slice(&22u16.to_le_bytes());
        f.extend_from_slice(&64u16.to_le_bytes());
        f.extend_from_slice(&3u32.to_le_bytes());
        f.extend_from_slice(&3u16.to_le_bytes()); // KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
        f.extend_from_slice(&[0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xAA, 0, 0x38, 0x9B, 0x71]);
        let mut data = Vec::new();
        for x in [0.5f64, -0.125, f64::NAN, 1.0] {
            data.extend_from_slice(&x.to_le_bytes());
        }
        raw_wav(&p, &f, &data, b"");
        assert_eq!(read_wav_info(&p).unwrap().kind, SampleKind::F64);
        assert_eq!(read_all(&p), vec![0.5, -0.125, 0.0, 1.0]);
        // a data size the writer never filled in (0): the rest of the file
        let p = d.join("streamed.wav");
        let mut v = Vec::new();
        for x in [1000i16, -1000, 2000, -2000] {
            v.extend_from_slice(&x.to_le_bytes());
        }
        raw_wav(&p, &fmt(1, 2, 48000, 16), &v, b"");
        let mut bytes = std::fs::read(&p).unwrap();
        let n = bytes.len();
        bytes[n - 12..n - 8].copy_from_slice(&0u32.to_le_bytes());
        std::fs::write(&p, &bytes).unwrap();
        assert_eq!(read_wav_info(&p).unwrap().frames(), 2);
        // rejections
        let p = d.join("bad.wav");
        raw_wav(&p, &fmt(85, 2, 48000, 16), &[0; 8], b"");
        assert!(read_wav_info(&p).unwrap_err().contains("compressed"));
        raw_wav(&p, &fmt(1, 2, 48000, 12), &[0; 8], b"");
        assert!(read_wav_info(&p).is_err());
        std::fs::write(&p, b"RIFF\0\0\0\0AVI LIST").unwrap();
        assert!(read_wav_info(&p).unwrap_err().contains("not a WAV"));
        std::fs::write(&p, b"RF64\0\0\0\0WAVE").unwrap();
        assert!(read_wav_info(&p).unwrap_err().contains("RF64"));
        std::fs::write(&p, b"RIFF").unwrap();
        assert!(read_wav_info(&p).is_err());
    }

    #[test]
    fn names_split_into_takes_tracks_and_parts() {
        assert_eq!(split_stamp("2026-10-21_14-03-05_mix"), Some(("2026-10-21_14-03-05", "mix")));
        assert_eq!(split_stamp("2026-10-21_14-03-05-2_1-Mic"), Some(("2026-10-21_14-03-05-2", "1-Mic")));
        assert_eq!(split_stamp("2026-10-21_14-03-05Z_A1-Speakers"), Some(("2026-10-21_14-03-05Z", "A1-Speakers")));
        assert_eq!(split_stamp("2026-10-21_14-03-05"), None);
        assert_eq!(split_stamp("2026-10-21_14-03-05_"), None);
        assert_eq!(split_stamp("2026-10-21_14-03-05-_x"), None);
        assert_eq!(split_stamp("my song"), None);
        assert_eq!(split_part("a_mix_part3"), ("a_mix", 3));
        assert_eq!(split_part("a_mix_part1"), ("a_mix_part1", 1));
        assert_eq!(split_part("a_mix_partx"), ("a_mix_partx", 1));
        assert_eq!(split_part("a_mix"), ("a_mix", 1));
        assert_eq!(stamp_text("2026-10-21_14-03-05-2").unwrap(), "2026-10-21 14:03:05");
    }

    #[test]
    fn scan_groups_files() {
        let scratch = tmpdir("scan");
        let d = scratch.path();
        let w = |name: &str, frames: usize| write_wav(&d.join(name), Format::Wav16, 48000, frames, |_| (0.1, 0.1));
        w("2026-10-21_14-03-05_mix.wav", 100);
        w("2026-10-21_14-03-05_mix_part2.wav", 50);
        w("2026-10-21_09-00-00_A1-Speakers.wav", 10);
        w("2026-10-21_09-00-00_1-Mic.wav", 10);
        w("2026-10-21_09-00-00_mix.wav", 10); // not ours, but fine
        w("Song.WAV", 7);
        std::fs::write(d.join("broken.wav"), b"nope").unwrap();
        std::fs::write(d.join("notes.txt"), b"x").unwrap();
        let mut cache = ScanCache::default();
        let t = scan(d, &mut cache);
        let keys: Vec<&str> = t.iter().map(|t| t.key.as_str()).collect();
        assert_eq!(keys, ["Song", "2026-10-21_09-00-00", "2026-10-21_14-03-05"], "{t:?}");
        assert_eq!(t[1].tracks.iter().map(|t| t.label.as_str()).collect::<Vec<_>>(), ["mix", "1-Mic", "A1-Speakers"]);
        assert_eq!(t[1].label(), "3 tracks");
        assert_eq!(t[2].label(), "mix");
        assert_eq!(t[2].tracks[0].parts.len(), 2);
        assert_eq!(t[2].frames, 150);
        assert_eq!(t[2].when.as_deref(), Some("2026-10-21 14:03:05"));
        assert_eq!(t[0].when, None);
        assert_eq!(t[0].label(), "Song");
        // cached: same result, and a removed file disappears
        assert_eq!(scan(d, &mut cache), t);
        std::fs::remove_file(d.join("Song.WAV")).unwrap();
        assert_eq!(scan(d, &mut cache).len(), 2);
        assert!(scan(&d.join("missing"), &mut cache).is_empty());
    }

    #[test]
    fn scan_changed_skips_unchanged_folders() {
        let scratch = tmpdir("scanchanged");
        let d = scratch.path();
        let day = d.join("2026-10-21");
        std::fs::create_dir_all(&day).unwrap();
        // (folder times can be as coarse as a timer tick, so changes wait)
        let w = |p: PathBuf| {
            std::thread::sleep(Duration::from_millis(50));
            write_wav(&p, Format::Wav16, 48000, 10, |_| (0.1, 0.1));
        };
        // an hour from now, every file is old enough to be finished
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
        let scan_changed = |d: &Path, c: &mut ScanCache, force| scan_changed_at(d, c, force, now + 3600);
        w(day.join("2026-10-21_09-00-00_mix.wav"));
        w(d.join("Song.wav"));
        let mut cache = ScanCache::default();
        assert_eq!(scan_changed(d, &mut cache, false).unwrap().len(), 2);
        // nothing changed: no rescan, unless forced
        let before = cache.last.as_ref().map(|l| (l.sig.clone(), l.live));
        let again = scan_changed(d, &mut cache, false).map(|t| t.len());
        let after = cache.last.as_ref().map(|l| (l.sig.clone(), l.live));
        assert_eq!(again, None, "rescanned: {before:?} -> {after:?}");
        assert_eq!(scan_changed(d, &mut cache, true).unwrap().len(), 2);
        assert_eq!(scan_changed(d, &mut cache, false), None);
        // a new file in a day folder is noticed
        w(day.join("2026-10-21_10-00-00_mix.wav"));
        assert_eq!(scan_changed(d, &mut cache, false).unwrap().len(), 3);
        assert_eq!(scan_changed(d, &mut cache, false), None);
        // a removed file in the main folder too
        std::thread::sleep(Duration::from_millis(50));
        std::fs::remove_file(d.join("Song.wav")).unwrap();
        assert_eq!(scan_changed(d, &mut cache, false).unwrap().len(), 2);
        // another folder is always scanned
        assert_eq!(scan_changed(&d.join("missing"), &mut cache, false), Some(Vec::new()));
        assert_eq!(scan_changed(&d.join("missing"), &mut cache, false), Some(Vec::new()));
        assert_eq!(scan_changed(d, &mut cache, false).unwrap().len(), 2);
        // a file written just now may still grow: rescanned every time
        w(day.join("2026-10-21_11-00-00_mix.wav"));
        assert_eq!(scan_changed_at(d, &mut cache, false, now).unwrap().len(), 3);
        assert_eq!(scan_changed_at(d, &mut cache, false, now).unwrap().len(), 3);
    }

    #[test]
    fn scan_reads_the_day_folders() {
        let scratch = tmpdir("days");
        let d = scratch.path();
        let w = |name: &str, frames: usize| {
            let p = d.join(name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            write_wav(&p, Format::Wav16, 48000, frames, |_| (0.1, 0.1));
        };
        w("2026-10-20_12-00-00_mix.wav", 10); // from before the day folders
        w("2026-10-28/2026-10-28_23-30-00_mix.wav", 100);
        w("2026-10-29/2026-10-28_23-30-00_mix_part2.wav", 50);
        w("2026-10-29/2026-10-29_08-00-00_mix.wav", 20);
        w("other/2026-10-29_09-00-00_mix.wav", 20); // not a day folder
        let t = scan(d, &mut ScanCache::default());
        let keys: Vec<&str> = t.iter().map(|t| t.key.as_str()).collect();
        assert_eq!(keys, ["2026-10-20_12-00-00", "2026-10-28_23-30-00", "2026-10-29_08-00-00"], "{t:?}");
        let parts: Vec<&Path> = t[1].tracks[0].parts.iter().map(|(p, _)| p.strip_prefix(d).unwrap()).collect();
        assert_eq!(
            parts,
            [
                Path::new("2026-10-28/2026-10-28_23-30-00_mix.wav"),
                Path::new("2026-10-29/2026-10-28_23-30-00_mix_part2.wav")
            ]
        );
        assert_eq!(t[1].frames, 150);
    }

    /// A file of its own (no time stamp) in a day folder and one of the same
    /// name in the folder itself are two takes, each its own length.
    /// A file whose header is rewritten without a change of size, within the
    /// same second (a take being finished), is read again.
    #[test]
    fn a_header_rewritten_in_the_same_second_is_read_again() {
        let scratch = tmpdir("header-cache");
        let d = scratch.path();
        let p = d.join("2026-10-21_14-03-05_mix.wav");
        write_wav(&p, Format::Wav16, 48000, 100, |_| (0.1, 0.1));
        let mut cache = ScanCache::default();
        assert_eq!(scan(d, &mut cache)[0].frames, 100);
        // the same size, the header now says 40 frames
        std::thread::sleep(std::time::Duration::from_millis(30));
        let mut bytes = std::fs::read(&p).unwrap();
        bytes[40..44].copy_from_slice(&(40u32 * 4).to_le_bytes());
        std::fs::write(&p, &bytes).unwrap();
        // (whole seconds alike, as in the race: put the old second back)
        let t = std::fs::metadata(&p).unwrap().modified().unwrap();
        let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(t.duration_since(UNIX_EPOCH).unwrap().as_secs());
        std::fs::File::options()
            .write(true)
            .open(&p)
            .unwrap()
            .set_modified(t + std::time::Duration::from_millis(500))
            .unwrap();
        assert_eq!(scan(d, &mut cache)[0].frames, 40, "the new header, not the cached one");
    }

    #[test]
    fn same_named_files_in_two_folders_are_two_takes() {
        let scratch = tmpdir("same-name");
        let d = scratch.path();
        for name in ["Song.wav", "2026-10-21/Song.wav"] {
            let p = d.join(name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            write_wav(&p, Format::Wav16, 48000, 10, |_| (0.1, 0.1));
        }
        let t = scan(d, &mut ScanCache::default());
        let mut keys: Vec<&str> = t.iter().map(|t| t.key.as_str()).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["2026-10-21/Song", "Song"], "{t:?}");
        assert!(t.iter().all(|t| t.frames == 10 && t.tracks[0].parts.len() == 1), "not one take twice as long");
    }

    #[test]
    fn takes_are_in_the_order_they_were_recorded() {
        assert_eq!(naive_secs("2026-10-25_00-00-00_mix"), Some(1_792_886_400));
        assert_eq!(naive_secs("2024-02-29_23-59-59-2_mix"), Some(1_709_251_199));
        assert_eq!((stamp_suffix("2026-10-25_00-00-00"), stamp_suffix("2026-10-25_00-00-00-10")), (1, 10));
        let scratch = tmpdir("order");
        let d = scratch.path();
        // a 1 s take named `stamp`, whose file was last written at `utc_end`
        // (a stamp read as UTC), or now (copied without its times)
        let take = |stamp: &str, utc_end: Option<&str>| {
            let p = d.join(format!("{stamp}_mix.wav"));
            write_wav(&p, Format::Wav16, 48000, 48000, |_| (0.1, 0.1));
            if let Some(e) = utc_end {
                let secs = naive_secs(e).unwrap() as u64;
                let f = std::fs::File::options().write(true).open(&p).unwrap();
                f.set_modified(UNIX_EPOCH + Duration::from_secs(secs)).unwrap();
            }
        };
        let keys = || scan(d, &mut ScanCache::default()).into_iter().map(|t| t.key).collect::<Vec<_>>();
        let empty = || {
            crate::util::scrub_dir(d);
            std::fs::create_dir_all(d).unwrap();
        };
        // three takes in one second: -10 after -2
        take("2026-10-21_10-00-00", None);
        take("2026-10-21_10-00-00-2", None);
        take("2026-10-21_10-00-00-10", None);
        assert_eq!(keys(), ["2026-10-21_10-00-00", "2026-10-21_10-00-00-2", "2026-10-21_10-00-00-10"]);
        empty();
        // The night summer time ends in Brussels (2026-10-25: 03:00 CEST is
        // 02:00 CET): 01:30 and 02:50 are CEST (UTC+2), then 02:10 CET (UTC+1).
        take("2026-10-25_01-30-00", Some("2026-10-24_23-30-01"));
        take("2026-10-25_02-50-00", Some("2026-10-25_00-50-01"));
        take("2026-10-25_02-10-00", Some("2026-10-25_01-10-01"));
        take("2026-10-25_04-00-00", Some("2026-10-25_03-00-01"));
        assert_eq!(
            keys(),
            ["2026-10-25_01-30-00", "2026-10-25_02-50-00", "2026-10-25_02-10-00", "2026-10-25_04-00-00"]
        );
        // copied without their times (all "now"): the stamps decide
        empty();
        for s in ["2026-10-25_01-30-00", "2026-10-25_02-50-00", "2026-10-25_02-10-00"] {
            take(s, None);
        }
        assert_eq!(keys(), ["2026-10-25_01-30-00", "2026-10-25_02-10-00", "2026-10-25_02-50-00"]);
        // an ordinary evening at UTC+2: the stamps decide
        empty();
        take("2026-07-01_20-00-00", Some("2026-07-01_18-00-01"));
        take("2026-07-01_20-30-00", Some("2026-07-01_18-30-01"));
        assert_eq!(keys(), ["2026-07-01_20-00-00", "2026-07-01_20-30-00"]);
    }

    #[test]
    fn a_channel_called_part2_stays_one_track() {
        // what the recorder names the files of a channel "Guitar part2"
        // whose take went on past 4 GiB
        let scratch = tmpdir("part2");
        let d = scratch.path();
        let label = crate::recorder::source_label(0, "Guitar part2");
        for f in [format!("S_{label}.wav"), format!("S_{label}_part2.wav")] {
            write_wav(&d.join(f.replace('S', "2026-10-21_14-03-05")), Format::Wav16, 48000, 10, |_| (0.1, 0.1));
        }
        let t = scan(d, &mut ScanCache::default());
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].tracks.len(), 1, "{:?}", t[0].tracks);
        assert_eq!((t[0].tracks[0].label.as_str(), t[0].tracks[0].parts.len()), ("1-Guitar-part2", 2));
    }

    #[test]
    fn scan_takes_names_in_any_script() {
        // A name whose last four bytes start inside a character (a folder
        // `録音`, a file `Größe`) used to panic the scan, and with it the
        // thread that keeps the take list up to date, for good.
        let scratch = tmpdir("scan-utf8");
        let d = scratch.path();
        std::fs::create_dir_all(d.join("録音")).unwrap();
        std::fs::write(d.join("Größe"), b"x").unwrap();
        std::fs::write(d.join("新建文件夹.txt"), b"x").unwrap();
        write_wav(&d.join("Bässe.wav"), Format::Wav16, 48000, 10, |_| (0.1, 0.1));
        write_wav(&d.join("2026-10-21_14-03-05_1-Gitarre ä.wav"), Format::Wav16, 48000, 10, |_| (0.1, 0.1));
        let t = scan(d, &mut ScanCache::default());
        let keys: Vec<&str> = t.iter().map(|t| t.key.as_str()).collect();
        assert_eq!(keys, ["Bässe", "2026-10-21_14-03-05"], "{t:?}");
        assert_eq!(t[1].tracks[0].label, "1-Gitarre ä");
    }

    #[test]
    fn overview_shows_where_it_is_loud() {
        let scratch = tmpdir("overview");
        let d = scratch.path();
        // first half silent, second half at -6 dBFS
        write_wav(&d.join("x.wav"), Format::Wav32f, 48000, 48000, |i| if i < 24000 { (0.0, 0.0) } else { (0.5, -0.5) });
        let t = scan(d, &mut ScanCache::default());
        let o = overview(&t[0], 10).unwrap();
        assert_eq!(o, [0, 0, 0, 0, 0, 50, 50, 50, 50, 50]);
    }

    /// An MP3 file as the recorder writes it, from `f(frame) -> (l, r)`.
    fn write_mp3(path: &Path, rate: u32, frames: usize, f: impl Fn(usize) -> (f32, f32)) {
        let mut e = crate::mp3::enc::Encoder::new(rate, 320).unwrap();
        let lr: Vec<f32> = (0..frames)
            .flat_map(|i| {
                let (l, r) = f(i);
                [l, r]
            })
            .collect();
        let mut body = Vec::new();
        e.encode(&lr, &mut body);
        e.finish(&mut body);
        std::fs::write(path, [e.info_frame(), body].concat()).unwrap();
    }

    fn tone(i: usize, rate: u32) -> f32 {
        (0.5 * (2.0 * std::f64::consts::PI * 997.0 * i as f64 / f64::from(rate)).sin()) as f32
    }

    /// The parts of an MP3 track read as one: every frame of each, in
    /// order, and a seek lands on the same sample anywhere.
    #[test]
    fn an_mp3_of_estimated_length_plays_to_its_end() {
        use crate::mp3::enc::Encoder;
        let scratch = tmpdir("mp3-estimate");
        let d = scratch.path();
        let lr: Vec<f32> = (0..48_000).flat_map(|i| [tone(i, 48000), -tone(i, 48000)]).collect();
        let mut e = Encoder::new(48000, 320).unwrap();
        let mut body = Vec::new();
        e.encode(&lr, &mut body);
        e.finish(&mut body);
        // no Info frame: the length is not exact
        let p = d.join("raw.mp3");
        std::fs::write(&p, &body).unwrap();
        let mut info = FileInfo::read(&p).unwrap();
        let FileInfo::Mp3(m) = &mut info else { panic!("an mp3") };
        assert!(!m.exact);
        let decoded = m.samples;
        m.samples /= 2; // an estimate far too short
        let mut r = TrackReader::open(&[(p, info)]);
        r.seek(0).unwrap();
        let mut all = Vec::new();
        while r.read(1000, &mut all).unwrap() > 0 {}
        assert_eq!(all.len() as u64, 2 * decoded, "played to the file's end, not the estimate");
        // as the first of two parts: the second plays after it
        let (p, info) = r.parts[0].clone();
        let mut r = TrackReader::open(&[(p.clone(), info.clone()), (p, info)]);
        r.seek(0).unwrap();
        let mut both = Vec::new();
        while r.read(1000, &mut both).unwrap() > 0 {}
        assert_eq!(both.len() as u64, 4 * decoded, "the next part follows");
    }

    /// Seeks within an open VBR part walk its headers once, not once per
    /// seek, and land where a fresh reader does.
    #[test]
    fn seeks_in_one_vbr_part_walk_it_once() {
        use crate::mp3::enc::Encoder;
        let scratch = tmpdir("vbr-walk-once");
        let d = scratch.path();
        let lr: Vec<f32> = (0..48_000).flat_map(|i| [tone(i, 48000), -tone(i, 48000)]).collect();
        let mut body = Vec::new();
        for kbps in [128, 320] {
            let mut e = Encoder::new(48000, kbps).unwrap();
            e.encode(&lr, &mut body);
            e.finish(&mut body);
        }
        let p = d.join("vbr.mp3");
        std::fs::write(&p, &body).unwrap();
        let info = FileInfo::read(&p).unwrap();
        assert!(matches!(&info, FileInfo::Mp3(m) if m.vbr));
        let read_at = |r: &mut TrackReader, at: u64| {
            r.seek(at).unwrap();
            let mut got = Vec::new();
            while got.len() < 2000 && r.read(1000 - got.len() / 2, &mut got).unwrap() > 0 {}
            got
        };
        let before = crate::mp3::INDEX_WALKS.with(std::cell::Cell::get);
        let mut r = TrackReader::open(&[(p.clone(), info.clone())]);
        let mut seen = Vec::new();
        for at in [50_000, 70_000, 10_000, 60_000] {
            seen.push(read_at(&mut r, at));
        }
        assert_eq!(crate::mp3::INDEX_WALKS.with(std::cell::Cell::get) - before, 1, "one walk for four seeks");
        for (at, got) in [50_000, 70_000, 10_000, 60_000].into_iter().zip(seen) {
            let mut fresh = TrackReader::open(&[(p.clone(), info.clone())]);
            assert!(read_at(&mut fresh, at) == got, "the same samples at {at}");
        }
    }

    /// A part cut short (its header says more) does not end the take when
    /// another part follows; the last part may still be written, and ends it.
    #[test]
    fn a_cut_part_plays_on_into_the_next() {
        let scratch = tmpdir("cut-part");
        let d = scratch.path();
        let (p1, p2) = (d.join("a_mix.wav"), d.join("a_mix_part2.wav"));
        write_wav(&p1, Format::Wav16, 48000, 100, |_| (0.1, 0.1));
        write_wav(&p2, Format::Wav16, 48000, 100, |_| (0.2, 0.2));
        let (i1, i2) = (FileInfo::read(&p1).unwrap(), FileInfo::read(&p2).unwrap());
        // 100 frames of 4 bytes and a 44-byte header: cut to 60 frames
        let f = File::options().write(true).open(&p1).unwrap();
        let cut = f.metadata().unwrap().len() - 40 * 4;
        f.set_len(cut).unwrap();
        let mut r = TrackReader::open(&[(p1.clone(), i1.clone()), (p2, i2)]);
        r.seek(0).unwrap();
        let mut all = Vec::new();
        while r.read(30, &mut all).unwrap() > 0 {}
        assert_eq!(all.len(), 2 * (60 + 100), "the second part follows the cut one");
        let mut r = TrackReader::open(&[(p1, i1)]);
        r.seek(0).unwrap();
        let mut one = Vec::new();
        while r.read(30, &mut one).unwrap() > 0 {}
        assert_eq!(one.len(), 2 * 60, "the last part ends where its file does");
    }

    #[test]
    fn reads_mp3_parts_as_one_track() {
        use crate::mp3::enc::{Encoder, PREROLL, TAIL};
        let scratch = tmpdir("mp3-parts");
        let d = scratch.path();
        let lens = [30_000usize, 30_000, 12_345];
        let at: usize = lens.iter().sum();
        let lr: Vec<f32> = (0..at).flat_map(|i| [tone(i, 48000), -tone(i, 48000)]).collect();
        // the parts as the recorder writes them: each starts with the end of
        // the one before and ends with the start of the next
        let mut parts = Vec::new();
        let mut start = 0usize;
        for (k, &n) in lens.iter().enumerate() {
            let p = d.join(format!(
                "2026-01-01_00-00-00_mix{}.mp3",
                if k == 0 { String::new() } else { format!("_part{}", k + 1) }
            ));
            let mut e = Encoder::new(48000, 320).unwrap();
            let mut body = Vec::new();
            if start > 0 {
                e.preroll(&lr[2 * start.saturating_sub(PREROLL)..2 * start], &mut body);
            }
            e.encode(&lr[2 * start..2 * (start + n)], &mut body);
            let end = start + n;
            if end < at {
                e.encode_tail(&lr[2 * end..2 * (end + TAIL).min(2 * at)], &mut body);
            }
            e.finish(&mut body);
            std::fs::write(&p, [e.info_frame(), body].concat()).unwrap();
            parts.push((p.clone(), FileInfo::read(&p).unwrap()));
            start = end;
        }
        assert!(matches!(&parts[0].1, FileInfo::Mp3(m) if m.exact && m.samples == 30_000));
        assert_eq!(parts[0].1.label(), "MP3 320 kbit/s");
        let mut r = TrackReader::open(&parts);
        r.seek(0).unwrap();
        let mut all = Vec::new();
        while r.read(1000, &mut all).unwrap() > 0 {}
        assert_eq!(all.len(), 2 * at);
        // close to the tone everywhere, also where the parts meet
        for (i, v) in all.chunks(2).enumerate().skip(2000).take(at - 4000) {
            assert!((v[0] - tone(i, 48000)).abs() < 0.002 && (v[1] + tone(i, 48000)).abs() < 0.002, "frame {i}");
        }
        for pos in [0u64, 1, 29_999, 30_000, 30_001, 59_000, 60_500, at as u64 - 1] {
            r.seek(pos).unwrap();
            let mut got = Vec::new();
            while got.len() < 2 * 2000 && r.read(2000 - got.len() / 2, &mut got).unwrap() > 0 {}
            let want = &all[2 * pos as usize..(2 * (pos as usize + 2000)).min(all.len())];
            assert_eq!(&got[..], want, "seek to {pos}");
        }
    }

    #[test]
    fn scan_lists_mp3_takes_and_keeps_same_named_files_apart() {
        let scratch = tmpdir("scan-mp3");
        let d = scratch.path();
        let m = |name: &str, n: usize| write_mp3(&d.join(name), 48000, n, |_| (0.1, 0.1));
        m("2026-10-21_14-03-05_mix.mp3", 48000);
        m("2026-10-21_14-03-05_mix_part2.mp3", 4800);
        m("2026-10-21_15-00-00_1-Mic.mp3", 960);
        m("2026-10-21_15-00-00_A1-Out.mp3", 960);
        m("Record at noon.mp3", 1000);
        write_wav(&d.join("Record at noon.wav"), Format::Wav16, 48000, 2000, |_| (0.1, 0.1));
        std::fs::write(d.join("broken.mp3"), b"ID3 not really").unwrap();
        let t = scan(d, &mut ScanCache::default());
        let keys: Vec<&str> = t.iter().map(|t| t.key.as_str()).collect();
        assert_eq!(keys.len(), 4, "{keys:?}");
        let rec = t.iter().find(|t| t.key == "2026-10-21_14-03-05").unwrap();
        assert_eq!((rec.frames, rec.tracks[0].parts.len(), rec.fmt.as_str()), (52_800, 2, "MP3 320 kbit/s"));
        let multi = t.iter().find(|t| t.key == "2026-10-21_15-00-00").unwrap();
        assert_eq!(multi.label(), "2 tracks");
        let wav = t.iter().find(|t| t.key == "Record at noon").unwrap();
        let mp3 = t.iter().find(|t| t.key == "Record at noon.mp3").unwrap();
        assert_eq!((wav.frames, wav.label()), (2000, "Record at noon.wav".to_string()));
        assert_eq!((mp3.frames, mp3.label()), (1000, "Record at noon.mp3".to_string()));
    }

    /// An MP3 take at the mixer's rate plays exactly what its files decode to.
    #[test]
    fn plays_an_mp3_take_exactly() {
        let scratch = tmpdir("play-mp3");
        let d = scratch.path();
        let n = 20_000;
        write_mp3(&d.join("2026-01-01_00-00-00_mix.mp3"), 48000, n, |i| (tone(i, 48000), 0.25));
        let takes = scan(d, &mut ScanCache::default());
        let want = read_all(&d.join("2026-01-01_00-00-00_mix.mp3"));
        assert_eq!(want.len(), 2 * n);
        let o = overview(&takes[0], 10).unwrap();
        assert!(o.iter().all(|&p| (49..=51).contains(&p)), "{o:?}");
        let tap = PlayTap::new();
        let p = Player::new(tap.clone(), 48000);
        p.play(&takes[0], 0.0, true).unwrap();
        let mut rt = PlayRt::default();
        let mut b = Bus::new();
        let mut got: Vec<f32> = Vec::new();
        let t0 = Instant::now();
        loop {
            b.run(&mut rt, &tap, 256);
            got.extend_from_slice(&b.out[0]);
            let first = got.iter().position(|&x| x != 0.0);
            if first.is_some_and(|f| got.len() >= f + n + 512) || t0.elapsed() > Duration::from_secs(10) {
                break;
            }
            std::thread::sleep(Duration::from_micros(300));
        }
        // after the first (faded-in) cycle, sample for sample what the file holds
        let first = got.iter().position(|&x| x != 0.0).expect("nothing played");
        for k in 256..n {
            assert_eq!(got[first + k], want[2 * k], "frame {k}");
        }
        assert!(got[first + n..].iter().all(|&x| x == 0.0), "played past the end");
        p.shutdown();
    }

    // ---- the real-time side ----

    struct Bus {
        out: Vec<Vec<f32>>,
    }

    impl Bus {
        fn new() -> Bus {
            Bus { out: vec![vec![0.0; 256]; NUM_BUSES * 2] }
        }
        fn run(&mut self, rt: &mut PlayRt, tap: &PlayTap, n: usize) {
            for o in &mut self.out {
                o.clear();
                o.resize(n, 0.0);
            }
            let mut it = self.out.iter_mut();
            let mut outs: [[&mut [f32]; 2]; NUM_BUSES] = std::array::from_fn(|_| {
                let l = it.next().unwrap().as_mut_slice();
                let r = it.next().unwrap().as_mut_slice();
                [l, r]
            });
            rt.mix(tap, n, &mut outs);
        }
    }

    #[test]
    fn rt_waits_fades_plays_routes_and_stops() {
        let tap = PlayTap::new();
        let mut rt = PlayRt::default();
        let mut b = Bus::new();
        let frames: Vec<f32> = (0..2 * 20_000).map(|i| if i % 2 == 0 { 0.5 } else { -0.25 }).collect();
        // nothing until running and START_FRAMES are buffered
        tap.test_push(&frames[..2 * 1000]);
        tap.test_run(true, false);
        b.run(&mut rt, &tap, 128);
        assert!(b.out.iter().all(|o| o.iter().all(|&x| x == 0.0)));
        assert_eq!(tap.test_played(), 0);
        tap.test_push(&frames[2 * 1000..2 * 8000]);
        // first cycle fades in on V1 (the default route)
        b.run(&mut rt, &tap, 128);
        assert!(b.out[0][0] > 0.0 && b.out[0][0] < 0.01);
        assert_eq!(b.out[0][127], 0.5);
        assert_eq!(b.out[1][127], -0.25);
        assert!(b.out[2..].iter().all(|o| o.iter().all(|&x| x == 0.0)));
        // steady
        b.run(&mut rt, &tap, 128);
        assert!(b.out[0].iter().all(|&x| x == 0.5));
        // route to B1 as well: ramps in over the cycle
        tap.routes.store(0b01001, Relaxed);
        b.run(&mut rt, &tap, 128);
        assert!(b.out[6][0] > 0.0 && b.out[6][0] < 0.01 && b.out[6][127] == 0.5);
        assert_eq!(tap.test_played(), 3 * 128);
        // pause: one faded cycle, then silence and no consumption
        tap.test_run(false, false);
        b.run(&mut rt, &tap, 128);
        assert!(b.out[0][0] > 0.49 && b.out[0][127] == 0.0);
        let played = tap.test_played();
        b.run(&mut rt, &tap, 128);
        assert!(b.out[0].iter().all(|&x| x == 0.0));
        assert_eq!(tap.test_played(), played);
        // resume
        tap.test_run(true, false);
        b.run(&mut rt, &tap, 128);
        assert!(b.out[0][0] < 0.01 && b.out[0][127] == 0.5);
        // flush while playing (stop, seek, another take): one faded cycle,
        // then the ring is empty and the count zero
        tap.test_flush();
        b.run(&mut rt, &tap, 128);
        assert!(b.out[0][0] > 0.49 && b.out[0][126] > 0.0 && b.out[0][127] == 0.0);
        assert!((1..128).all(|i| b.out[0][i] <= b.out[0][i - 1]), "a monotonic fade");
        assert_eq!(tap.test_played(), 0);
        assert_eq!(tap.ring.available(), 0);
        assert_eq!(tap.flush_ack.load(Relaxed), tap.flush_req.load(Relaxed));
        assert!(!tap.playing.load(Relaxed));
        b.run(&mut rt, &tap, 128);
        assert!(b.out[0].iter().all(|&x| x == 0.0));
        // flush while not playing: nothing to fade, acknowledged at once
        tap.test_push(&frames[..2 * 500]);
        tap.test_run(false, false);
        tap.test_flush();
        b.run(&mut rt, &tap, 128);
        assert!(b.out[0].iter().all(|&x| x == 0.0));
        assert_eq!(tap.ring.available(), 0);
        assert_eq!(tap.flush_ack.load(Relaxed), tap.flush_req.load(Relaxed));
    }

    #[test]
    fn rt_underrun_and_end() {
        let tap = PlayTap::new();
        let mut rt = PlayRt::default();
        let mut b = Bus::new();
        // START_FRAMES + 100 frames, more promised
        let frames = vec![0.5f32; 2 * (START_FRAMES + 100)];
        tap.test_push(&frames);
        tap.test_run(true, false);
        for _ in 0..START_FRAMES / 128 - 1 {
            b.run(&mut rt, &tap, 128);
            assert!(b.out[0][127] == 0.5);
        }
        assert_eq!(tap.underruns(), 0);
        // 228 frames left, less than two cycles: this cycle fades out (an
        // underrun), so the next one does not stop dead
        b.run(&mut rt, &tap, 128);
        assert_eq!(tap.underruns(), 1);
        assert!(b.out[0][0] > 0.49 && b.out[0][127] == 0.0);
        assert!(!tap.playing.load(Relaxed));
        // 100 frames left: not enough to start again
        b.run(&mut rt, &tap, 128);
        assert!(b.out[0].iter().all(|&x| x == 0.0));
        assert_eq!(tap.ring.available(), 2 * 100);
        // the end of the take: plays the rest at full level after the
        // fade-in, then stops; no underrun
        tap.test_run(true, true);
        b.run(&mut rt, &tap, 128);
        assert!(b.out[0][0] > 0.0 && b.out[0][0] < 0.01);
        assert_eq!(b.out[0][99], 0.5);
        assert_eq!(b.out[0][100], 0.0);
        assert_eq!(tap.underruns(), 1);
        assert!(!tap.playing.load(Relaxed));
        assert_eq!(tap.ring.available(), 0);
        // playing on into the end of a take: the last samples are not faded
        let mut rt = PlayRt::default();
        tap.test_push(&frames[..2 * (START_FRAMES + 50)]);
        tap.test_run(true, false);
        for _ in 0..START_FRAMES / 128 - 1 {
            b.run(&mut rt, &tap, 128);
        }
        tap.test_run(true, true);
        b.run(&mut rt, &tap, 128);
        assert!(b.out[0].iter().all(|&x| x == 0.5));
        b.run(&mut rt, &tap, 128);
        assert!(b.out[0][..50].iter().all(|&x| x == 0.5) && b.out[0][50..].iter().all(|&x| x == 0.0));
        assert_eq!(tap.underruns(), 1);
    }

    #[test]
    fn refuses_sample_rates_it_cannot_play() {
        let scratch = tmpdir("rates");
        let d = scratch.path();
        write_wav(&d.join("low.wav"), Format::Wav16, 1, 100, |_| (0.1, 0.1));
        write_wav(&d.join("high.wav"), Format::Wav16, 384_000, 100, |_| (0.1, 0.1));
        write_wav(&d.join("ok.wav"), Format::Wav16, 8000, 100, |_| (0.1, 0.1));
        let takes = scan(d, &mut ScanCache::default());
        let p = Player::new(PlayTap::new(), 48000);
        let find = |k: &str| takes.iter().find(|t| t.key.contains(k)).unwrap();
        assert!(p.play(find("low"), 0.0, true).unwrap_err().contains("below 8000 Hz"));
        assert!(p.play(find("high"), 0.0, true).unwrap_err().contains("more than four times"));
        assert!(p.play(find("ok"), 0.0, true).is_ok());
        p.shutdown();
    }

    #[test]
    fn plays_a_take_from_disk_bit_exact_and_resampled() {
        // feed the bus at the audio thread's pace (256 frames at 48 kHz); any
        // faster and a slow machine's decoder falls behind and underruns
        const CYCLE: Duration = Duration::from_micros(5333);
        let scratch = tmpdir("play");
        let d = scratch.path();
        // 32-bit float at the mixer's rate: what comes out is what is in the file
        write_wav(&d.join("2026-01-01_00-00-00_mix.wav"), Format::Wav32f, 48000, 30_000, |i| {
            (((i % 100) as f32 - 50.0) / 100.0, 0.25)
        });
        let takes = scan(d, &mut ScanCache::default());
        let tap = PlayTap::new();
        let p = Player::new(tap.clone(), 48000);
        p.play(&takes[0], 0.0, true).unwrap();
        let mut rt = PlayRt::default();
        let mut b = Bus::new();
        let file = |i: usize| ((i % 100) as f32 - 50.0) / 100.0;
        let mut got: Vec<f32> = Vec::new();
        let t0 = Instant::now();
        loop {
            b.run(&mut rt, &tap, 256);
            got.extend_from_slice(&b.out[0]);
            let first = got.iter().position(|&x| x != 0.0);
            if first.is_some_and(|f| got.len() >= f + 30_000 + 512) || t0.elapsed() > Duration::from_secs(10) {
                break;
            }
            std::thread::sleep(CYCLE);
        }
        // Playback starts on a cycle boundary with file frame 0 (-0.5, faded
        // in); after that first cycle every sample is exactly the file's.
        let first = got.iter().position(|&x| x != 0.0).expect("nothing played");
        assert_eq!(first % 256, 0);
        assert_eq!(got[first], file(0) / 256.0);
        for (k, &x) in got[first + 256..first + 30_000].iter().enumerate() {
            assert_eq!(x, file(k + 256), "file frame {}", k + 256);
        }
        assert!(got[first + 30_000..].iter().all(|&x| x == 0.0), "played past the end");
        // played to the end -> stopped, back at 0
        let t0 = Instant::now();
        while p.status().state != PlayState::Stopped && t0.elapsed() < Duration::from_secs(5) {
            b.run(&mut rt, &tap, 256);
            std::thread::sleep(Duration::from_millis(2));
        }
        let st = p.status();
        assert_eq!((st.state, st.pos, st.underruns), (PlayState::Stopped, 0.0, 0), "{st:?}");
        assert!((st.dur - 30_000.0 / 48_000.0).abs() < 1e-9);

        // 44.1 kHz file at 48 kHz: a 1 kHz sine stays a 1 kHz sine of the same level
        write_wav(&d.join("2026-01-01_00-00-01_mix.wav"), Format::Wav24, 44100, 44100, |i| {
            let v = 0.5 * (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / 44100.0).sin();
            (v, v)
        });
        let takes = scan(d, &mut ScanCache::default());
        p.play(&takes[1], 0.25, true).unwrap();
        let mut got = Vec::new();
        let t0 = Instant::now();
        while got.len() < 24_000 && t0.elapsed() < Duration::from_secs(10) {
            b.run(&mut rt, &tap, 256);
            if b.out[0].iter().any(|&x| x != 0.0) || !got.is_empty() {
                got.extend_from_slice(&b.out[0]);
            }
            std::thread::sleep(CYCLE);
        }
        assert_eq!(tap.underruns(), 0, "the player fell behind");
        let mid = &got[4800..4800 + 4800];
        let peak = mid.iter().fold(0.0f32, |m, &x| m.max(x.abs()));
        assert!((peak - 0.5).abs() < 0.01, "peak {peak}");
        let crossings = mid.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
        assert!((99..=101).contains(&crossings), "{crossings} cycles in 0.1 s");
        // position counts from the seek point
        let pos = p.status().pos;
        assert!(pos > 0.25 && pos < 1.0, "{pos}");
        // seek, pause, stop
        p.seek(0.9).unwrap();
        let t0 = Instant::now();
        while p.status().pos < 0.9 && t0.elapsed() < Duration::from_secs(5) {
            b.run(&mut rt, &tap, 256);
            std::thread::sleep(CYCLE);
        }
        assert!(p.status().pos >= 0.9);
        p.pause().unwrap();
        std::thread::sleep(Duration::from_millis(50));
        b.run(&mut rt, &tap, 256);
        b.run(&mut rt, &tap, 256);
        assert!(b.out[0].iter().all(|&x| x == 0.0));
        assert_eq!(p.status().state, PlayState::Paused);
        p.stop().unwrap();
        std::thread::sleep(Duration::from_millis(50));
        b.run(&mut rt, &tap, 256);
        let st = p.status();
        assert_eq!((st.state, st.pos), (PlayState::Stopped, 0.0));
        // a file that disappeared is an error, not a hang
        p.play(&takes[0], 0.0, true).unwrap();
        std::fs::remove_dir_all(d).unwrap();
        // (the reader already has the file open; the take still plays)
        let too_fast = TakeInfo { sample_rate: 400_000, ..takes[0].clone() };
        assert!(p.play(&too_fast, 0.0, true).unwrap_err().contains("four times"));
        p.shutdown();
    }
}
