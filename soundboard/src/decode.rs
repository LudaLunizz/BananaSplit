//! Reading a sound file into memory as stereo frames at the board's rate.
//!
//! Symphonia reads WAV, AIFF, CAF, FLAC, MP3 (and MP1/MP2), Ogg Vorbis,
//! AAC and ALAC in MP4/M4A, and ADPCM, in Rust. Anything it cannot read
//! (Opus, WMA, AC-3, the sound of a video file, ...) goes to FFmpeg when
//! `ffmpeg` is installed: it is run as a separate program that writes raw
//! samples to a pipe, so nothing of FFmpeg is linked in.

use bananasplit_core::vban::resample::Resampler;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

/// The rate every clip is converted to and the board sends at.
pub const RATE: u32 = 48_000;
/// Longest clip, in seconds (10 minutes take about 230 MB in memory).
pub const MAX_SECONDS: u32 = 600;

/// A decoded sound: stereo frames (`L R L R ...`) at [`RATE`].
#[derive(Debug, Clone, PartialEq)]
pub struct Clip {
    /// The samples, interleaved stereo.
    pub frames: Vec<f32>,
    /// Which decoder read it, for the pad editor.
    pub via: Via,
}

impl Clip {
    /// Length in frames.
    pub fn len(&self) -> usize {
        self.frames.len() / 2
    }

    /// Whether it has no frames.
    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    /// Length in seconds.
    pub fn seconds(&self) -> f32 {
        self.len() as f32 / RATE as f32
    }
}

/// Which decoder read a clip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Via {
    /// Symphonia, built in.
    Symphonia,
    /// The `ffmpeg` program.
    Ffmpeg,
}

/// Read `path` into a [`Clip`]: Symphonia first, FFmpeg if Symphonia cannot.
///
/// # Errors
/// Neither can read it, it has no sound, or it is longer than [`MAX_SECONDS`].
pub fn load(path: &Path) -> Result<Clip, String> {
    let sym = symphonia_load(path);
    let frames = match sym {
        Ok(f) => return finish(f, Via::Symphonia),
        Err(Fail::TooLong) => return Err(too_long()),
        Err(Fail::Io(e)) => return Err(e),
        Err(Fail::Unsupported(why)) => match ffmpeg_load(path) {
            Ok(f) => f,
            Err(FfFail::NotInstalled) => {
                return Err(format!("{why}; install FFmpeg to play this kind of file"));
            }
            Err(FfFail::Failed(e)) => return Err(format!("{why}; FFmpeg: {e}")),
            Err(FfFail::TooLong) => return Err(too_long()),
        },
    };
    finish(frames, Via::Ffmpeg)
}

fn too_long() -> String {
    format!("longer than {} minutes", MAX_SECONDS / 60)
}

fn finish(frames: Vec<f32>, via: Via) -> Result<Clip, String> {
    if frames.is_empty() {
        return Err("the file has no sound".into());
    }
    Ok(Clip { frames, via })
}

enum Fail {
    /// The file could not be opened.
    Io(String),
    /// Symphonia does not know the format or codec, or the file is broken.
    Unsupported(String),
    TooLong,
}

fn symphonia_load(path: &Path) -> Result<Vec<f32>, Fail> {
    // lint-allow(flattened-error): the text becomes the clip's error String and shown to the user
    let file = File::open(path).map_err(|e| Fail::Io(format!("{}: {e}", path.display())))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let unsupported = |what: &str, e: SymError| Fail::Unsupported(format!("{what}: {e}"));
    let mut format = symphonia::default::get_probe()
        .probe(&hint, mss, FormatOptions::default(), MetadataOptions::default())
        .map_err(|e| unsupported("unknown file type", e))?;
    let track = format.default_track(TrackType::Audio).ok_or_else(|| Fail::Unsupported("no audio track".into()))?;
    let track_id = track.id;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .ok_or_else(|| Fail::Unsupported("no audio track".into()))?;
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(params, &AudioDecoderOptions::default())
        .map_err(|e| unsupported("unknown audio codec", e))?;

    let mut conv = Converter::default();
    let mut buf: Vec<f32> = Vec::new();
    let mut decoded_any = false;
    loop {
        let packet = match format.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) => break,
            // A cut-off file ends here; keep what was read.
            Err(SymError::IoError(_)) if decoded_any => break,
            Err(e) => return Err(unsupported("cannot read the file", e)),
        };
        if packet.track_id != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(audio) => {
                let spec = audio.spec();
                let (rate, channels) = (spec.rate(), spec.channels().count());
                if rate == 0 || channels == 0 {
                    continue;
                }
                audio.copy_to_vec_interleaved(&mut buf);
                conv.push(&buf, channels, rate)?;
                decoded_any = true;
            }
            // One broken packet: skip it, as players do.
            Err(SymError::DecodeError(_)) => {}
            Err(e) => {
                if decoded_any {
                    break;
                }
                return Err(unsupported("cannot decode", e));
            }
        }
    }
    if !decoded_any {
        return Err(Fail::Unsupported("no sound could be decoded".into()));
    }
    Ok(conv.finish())
}

/// Turns decoded blocks of any channel count and rate into stereo frames
/// at [`RATE`]. The rate is taken from the first block.
#[derive(Default)]
struct Converter {
    rs: Option<Resampler>,
    stereo: Vec<f32>,
    out: Vec<f32>,
    /// Input frames pushed so far.
    in_frames: usize,
}

impl Converter {
    fn push(&mut self, samples: &[f32], channels: usize, rate: u32) -> Result<(), Fail> {
        to_stereo(samples, channels, &mut self.stereo);
        self.in_frames += self.stereo.len() / 2;
        if self.rs.is_none() && rate != RATE {
            if rate as f64 / RATE as f64 > bananasplit_core::vban::resample::MAX_DOWN {
                return Err(Fail::Unsupported(format!("sample rate {rate} Hz is above 192 kHz")));
            }
            self.rs = Some(Resampler::new(rate, RATE));
        }
        match &mut self.rs {
            Some(rs) => {
                let step = rs.nominal_step();
                rs.process(&self.stereo, step, &mut self.out);
            }
            None => self.out.extend_from_slice(&self.stereo),
        }
        if self.out.len() / 2 > (MAX_SECONDS * RATE) as usize {
            return Err(Fail::TooLong);
        }
        Ok(())
    }

    fn finish(mut self) -> Vec<f32> {
        if let Some(mut rs) = self.rs.take() {
            // Push the last input samples through the filter.
            let tail = vec![0.0; 2 * (rs.delay().ceil() as usize + 64)];
            let step = rs.nominal_step();
            rs.process(&tail, step, &mut self.out);
            // The filter's delay: drop it at the start, then keep as many
            // frames as the input lasts.
            let lead = (2 * (rs.delay() / step).round() as usize).min(self.out.len());
            self.out.drain(..lead);
            let want = (self.in_frames as f64 / step).round() as usize;
            self.out.truncate(2 * want);
        }
        let mut out = self.out;
        for s in &mut out {
            if !s.is_finite() {
                *s = 0.0;
            }
        }
        out
    }
}

/// `samples` with `channels` interleaved channels as stereo: mono goes to
/// both sides, 3 or more channels keep the first two.
fn to_stereo(samples: &[f32], channels: usize, out: &mut Vec<f32>) {
    out.clear();
    match channels {
        1 => out.extend(samples.iter().flat_map(|&s| [s, s])),
        2 => out.extend_from_slice(samples),
        n => {
            for f in samples.chunks_exact(n) {
                out.extend_from_slice(&f[..2]);
            }
        }
    }
}

enum FfFail {
    NotInstalled,
    Failed(String),
    TooLong,
}

fn ffmpeg_load(path: &Path) -> Result<Vec<f32>, FfFail> {
    let mut child = Command::new(ffmpeg_program())
        .args(["-nostdin", "-hide_banner", "-loglevel", "error", "-i"])
        .arg(path)
        .args(["-vn", "-f", "f32le", "-ac", "2", "-ar", &RATE.to_string(), "-t", &MAX_SECONDS.to_string(), "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        // lint-allow(flattened-error): the text becomes the clip's error String and shown to the user
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound { FfFail::NotInstalled } else { FfFail::Failed(e.to_string()) }
        })?;
    let mut bytes = Vec::new();
    let read = child.stdout.take().map(|mut o| o.read_to_end(&mut bytes));
    let mut err = String::new();
    if let Some(mut e) = child.stderr.take() {
        let _ = e.read_to_string(&mut err);
    }
    // lint-allow(flattened-error): the text becomes the clip's error String and shown to the user
    let status = child.wait().map_err(|e| FfFail::Failed(e.to_string()))?;
    if let Some(Err(e)) = read {
        return Err(FfFail::Failed(e.to_string()));
    }
    if !status.success() {
        let msg = err.lines().last().unwrap_or("it could not read the file").trim().to_string();
        return Err(FfFail::Failed(msg));
    }
    let frames: Vec<f32> = bytes.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
    if frames.len() / 2 >= (MAX_SECONDS * RATE) as usize {
        return Err(FfFail::TooLong);
    }
    Ok(frames.into_iter().map(|s| if s.is_finite() { s } else { 0.0 }).collect())
}

/// The FFmpeg program: `BANANASPLIT_FFMPEG` if set, else `ffmpeg` on the
/// PATH, else (macOS) where Homebrew or MacPorts put it: an app started from
/// the Finder or the Dock gets only /usr/bin:/bin:/usr/sbin:/sbin as its PATH.
fn ffmpeg_program() -> std::ffi::OsString {
    pick_ffmpeg(std::env::var_os("BANANASPLIT_FFMPEG"), std::env::var_os("PATH"), FFMPEG_ELSEWHERE, |p| p.is_file())
}

/// Where FFmpeg is looked for when it is not on the PATH.
#[cfg(target_os = "macos")]
const FFMPEG_ELSEWHERE: &[&str] = &["/opt/homebrew/bin/ffmpeg", "/usr/local/bin/ffmpeg", "/opt/local/bin/ffmpeg"];
#[cfg(not(target_os = "macos"))]
const FFMPEG_ELSEWHERE: &[&str] = &[];

/// `ffmpeg_program`'s choice, with the environment and the file test passed in.
fn pick_ffmpeg(
    set: Option<std::ffi::OsString>,
    path: Option<std::ffi::OsString>,
    elsewhere: &[&str],
    is_file: impl Fn(&Path) -> bool,
) -> std::ffi::OsString {
    if let Some(p) = set.filter(|v| !v.is_empty()) {
        return p;
    }
    let exe = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
    let on_path = path.is_some_and(|p| std::env::split_paths(&p).any(|d| is_file(&d.join(exe))));
    if !on_path && let Some(found) = elsewhere.iter().find(|c| is_file(Path::new(c))) {
        return (*found).into();
    }
    "ffmpeg".into()
}

/// Whether `ffmpeg` can be started, for the window's status line.
pub fn ffmpeg_available() -> bool {
    Command::new(ffmpeg_program())
        .arg("-version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// File extensions the file picker offers (Symphonia's and FFmpeg's common ones).
pub const EXTENSIONS: &[&str] = &[
    "wav", "wave", "aif", "aiff", "aifc", "caf", "flac", "mp3", "mp2", "mp1", "ogg", "oga", "m4a", "mp4", "m4b", "aac",
    "alac", "mka", "webm", "opus", "wma", "ac3", "eac3", "amr", "ape", "wv", "dts", "mkv", "mov", "3gp",
];

/// Whether `path` looks like a sound file, by its extension.
pub fn is_audio(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

#[cfg(test)]
mod tests {

    #[test]
    fn ffmpeg_is_found_off_the_path() {
        use std::ffi::OsString;
        let brew = "/opt/homebrew/bin/ffmpeg";
        let only_brew = |p: &Path| p == Path::new(brew);
        let finder_path = Some(OsString::from("/usr/bin:/bin:/usr/sbin:/sbin"));
        // the variable wins
        assert_eq!(pick_ffmpeg(Some("/x/ff".into()), finder_path.clone(), &[brew], only_brew), "/x/ff");
        // an empty variable is no variable
        assert_eq!(pick_ffmpeg(Some("".into()), finder_path.clone(), &[brew], only_brew), brew);
        // not on the PATH: the first place that has it
        assert_eq!(pick_ffmpeg(None, finder_path.clone(), &["/nope/ffmpeg", brew], only_brew), brew);
        // on the PATH: the PATH's, by name
        let on_path = |p: &Path| p.parent() == Some(Path::new("/usr/bin")) || p == Path::new(brew);
        if !cfg!(windows) {
            assert_eq!(pick_ffmpeg(None, finder_path.clone(), &[brew], on_path), "ffmpeg");
        }
        // nowhere: the name, so the error says FFmpeg is not installed
        assert_eq!(pick_ffmpeg(None, finder_path, &[brew], |_| false), "ffmpeg");
        assert_eq!(pick_ffmpeg(None, None, &[], |_| false), "ffmpeg");
    }
    use super::*;
    use bananasplit_core::scratch::Scratch;
    use std::io::Write;

    /// A 16-bit PCM WAV file with `frames` frames of a 440 Hz tone.
    fn wav(path: &Path, rate: u32, channels: u16, frames: u32) {
        let data_len = frames * channels as u32 * 2;
        let mut f = File::create(path).unwrap();
        let mut h = Vec::new();
        h.extend_from_slice(b"RIFF");
        h.extend_from_slice(&(36 + data_len).to_le_bytes());
        h.extend_from_slice(b"WAVEfmt ");
        h.extend_from_slice(&16u32.to_le_bytes());
        h.extend_from_slice(&1u16.to_le_bytes());
        h.extend_from_slice(&channels.to_le_bytes());
        h.extend_from_slice(&rate.to_le_bytes());
        h.extend_from_slice(&(rate * channels as u32 * 2).to_le_bytes());
        h.extend_from_slice(&(channels * 2).to_le_bytes());
        h.extend_from_slice(&16u16.to_le_bytes());
        h.extend_from_slice(b"data");
        h.extend_from_slice(&data_len.to_le_bytes());
        for i in 0..frames {
            let s = ((i as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin() * 16_000.0) as i16;
            for _ in 0..channels {
                h.extend_from_slice(&s.to_le_bytes());
            }
        }
        f.write_all(&h).unwrap();
    }

    #[test]
    fn a_48k_stereo_wav_is_read_as_is() {
        let dir = Scratch::new("decode");
        let p = dir.join("a.wav");
        wav(&p, 48_000, 2, 4800);
        let c = load(&p).unwrap();
        assert_eq!(c.via, Via::Symphonia);
        assert_eq!(c.len(), 4800);
        assert!(
            (c.frames[2 * 10] - (10.0 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 16_000.0 / 32_768.0).abs()
                < 1e-3
        );
    }

    #[test]
    fn mono_44k1_becomes_stereo_48k_of_the_same_length() {
        let dir = Scratch::new("decode");
        let p = dir.join("b.wav");
        wav(&p, 44_100, 1, 44_100);
        let c = load(&p).unwrap();
        assert!((c.len() as i64 - 48_000).abs() <= 2, "{} frames", c.len());
        let (l, r) = (c.frames[2 * 1000], c.frames[2 * 1000 + 1]);
        assert_eq!(l, r, "mono goes to both sides");
        let peak = c.frames.iter().fold(0f32, |m, s| m.max(s.abs()));
        assert!((peak - 16_000.0 / 32_768.0).abs() < 0.02, "peak {peak}");
    }

    #[test]
    fn not_a_sound_file_is_an_error() {
        let dir = Scratch::new("decode");
        let p = dir.join("c.wav");
        std::fs::write(&p, b"this is not audio at all, just text").unwrap();
        // With or without FFmpeg, it fails with a message.
        assert!(load(&p).is_err());
        assert!(load(&dir.join("missing.wav")).unwrap_err().contains("missing.wav"));
    }

    #[test]
    fn ffmpeg_reads_what_symphonia_cannot() {
        let dir = Scratch::new("decode");
        if !ffmpeg_available() {
            eprintln!("skipped: ffmpeg is not installed");
            return;
        }
        let src = dir.join("d.wav");
        wav(&src, 48_000, 2, 9600);
        let opus = dir.join("d.opus");
        let ok = Command::new("ffmpeg")
            .args(["-nostdin", "-loglevel", "error", "-y", "-i"])
            .arg(&src)
            .args(["-c:a", "libopus"])
            .arg(&opus)
            .status()
            .is_ok_and(|s| s.success());
        if !ok {
            eprintln!("skipped: this ffmpeg cannot write Opus");
            return;
        }
        let c = load(&opus).unwrap();
        assert_eq!(c.via, Via::Ffmpeg);
        assert!((c.len() as i64 - 9600).abs() < 1000, "{} frames", c.len());
    }

    #[test]
    fn extensions_are_matched_without_case() {
        assert!(is_audio(Path::new("x/BOOM.MP3")));
        assert!(is_audio(Path::new("y.opus")));
        assert!(!is_audio(Path::new("notes.txt")));
        assert!(!is_audio(Path::new("noext")));
    }

    #[test]
    fn channels_fold_to_stereo() {
        let mut out = Vec::new();
        to_stereo(&[1.0, 2.0], 1, &mut out);
        assert_eq!(out, [1.0, 1.0, 2.0, 2.0]);
        to_stereo(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0], 3, &mut out);
        assert_eq!(out, [1.0, 2.0, 4.0, 5.0]);
    }
}
