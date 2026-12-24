//! Persistent configuration (simple INI format, no dependencies).
//!
//! ```ini
//! [global]
//! client_name = BananaSplit
//! buffer_size = 128
//! force_buffer_size = false
//! create_cables = true
//! strips = 8          # strips in use, 1-8 (default 6); written when not the default
//! v_buses = 5         # V buses in use, 1-5 (default 3)
//! b_buses = 3         # B buses in use, 2-3 (default 2)
//!
//! [strip1]
//! name = Mic
//! gain_db = 0.0       # fader
//! trim_db = 0.0       # input gain (the GAIN knob), -24 .. +24
//! pan = 0.0           # -1 (left) .. 0 (centre) .. +1 (right)
//! mute = false
//! solo = false
//! mono = true
//! routes = B1
//! connect = @default
//!
//! [bus.V1]           # V1-V5, B1 (mic out), B2 (system out), B3; up to 2.8.24 V1-V3 were
//! name = Speakers     # called A1-A3, and those names are still read everywhere
//! gain_db = 0.0
//! trim_db = 0.0
//! pan = 0.0           # balance
//! mute = false
//! mono = false
//! connect = @default
//! routes = B1         # buses this bus feeds after its fader (never in a loop)
//! limit_db = -6.0     # brickwall limiter after the fader, -40 .. +12 (+12 / off = off)
//! cable = on          # a virtual microphone of this bus (default: B1, B2)
//!
//! [recorder]
//! folder = ~/Music/BananaSplit
//! format = mp3       # mp3 | wav16 | wav24 | wav32f
//! bitrate = 320       # kbit/s of MP3 takes: 128 | 160 | 192 | 224 | 256 | 320
//! mode = mix          # mix (one stereo file) | multi (one file per channel)
//! links = 1,V1        # channels feeding the recorder: 1-8, V1-V5, B1-B3 or none
//! play_to = V1        # buses the player plays recordings into
//! split = 60          # minutes per file; longer takes go on in _part2, _part3, ... (0 = off)
//!
//! [vban]
//! enabled = true
//! port = 6980
//!
//! [vban.in1]
//! on = true
//! name = Stream1
//! from = 192.168.1.20 # the sender's IPv4 address, or any
//! strip = 4           # the strip it is added to
//! buffer_ms = 10      # reserve kept in the jitter buffer
//!
//! [vban.out1]
//! on = true
//! name = Stream1
//! to = 192.168.1.20   # the receiver (a .255 address broadcasts)
//! port = 6980
//! source = B1         # 1-8 (a strip, after its fader) or V1-B3 (a bus)
//! format = int16      # int16 | int24 | int32 | float32
//! channels = 2        # 1 = mono (L+R)/2, 2 = stereo
//!
//! [gui]
//! theme = dark        # dark | light | auto (follow the desktop)
//! close_to_tray = true  # closing the window keeps BananaSplit running
//! zoom = 1.0          # 0.5 .. 2
//! window = 1780x1000  # size of the app window (written when it closes; empty = fit the screen)
//! scene = Live Room   # the scene loaded or saved last (shown in the GUI)
//! auto_update = false # install new versions by itself (default off: check only when asked)
//! sky_autopause = true  # Milky Way look: the sky pauses while the GPU is 60 % busy (written only when off)
//! device_levels = true  # each bus keeps its fader and limiter per output device (Linux; written only when off)
//! ```
//!
//! Every strip and bus also has `eq = on | off` and up to six bands,
//! `eq1` .. `eq6 = type freq_hz gain_db q [off]` (see [`crate::eq`]); a band
//! that is not written is the flat default.
//!
//! Every strip may have `passion = on|off X Y`, the Passion Fruit tone pad
//! (see [`crate::passion`]; not written while off at the centre).
//!
//! Every strip has `cable = on | off` too (its virtual output device, on by
//! default); a bus's `cable` is a virtual microphone with the bus's mix (on
//! by default for B1 and B2), so any channel can be a hardware or a virtual
//! one, or both.
//!
//! `connect` may be repeated. Each value is `@default` (the system's default
//! input device for a strip / default output device for a bus, as chosen in
//! the desktop's sound settings, and followed when it changes), `@physical`
//! (a physical capture / playback device, preferring the default one), or:
//!
//! * on Linux, a JACK port-name regular expression (`bananasplit
//!   --list-ports`). The first two matching ports are connected to L/R; a
//!   single (mono) port is connected to both.
//! * on Windows and macOS, part of a device's name (`bananasplit
//!   --list-devices`). A device's first two channels are used as L/R; a
//!   single (mono) channel is used for both.
//!
//! An empty `connect =` line clears the list.
//!
//! Parsing is strict: unknown sections/keys and bad values are errors with a
//! line number, so a typo can never be silently ignored. A file without a
//! `[recorder]` or `[vban]` section or EQ keys (written by an older BananaSplit)
//! loads with their defaults.

use crate::dynamics::{COMP, DENOISE, DUCK, DynSettings, GATE, GUARD, K_KEY, parse_hum};
use crate::engine::{BUS_IDS, Layout, NUM_BUSES, NUM_STRIPS, Shared, bus_index, clamp_db, clamp_pan, clamp_trim};
use crate::eq::{BANDS, Band, DEFAULT_BANDS, EqSettings};
use crate::error::{IoError, into_string};
use crate::limiter::{self, LIMIT_OFF_DB, parse_limit};
use crate::passion::PassionSettings;
use crate::recorder::{self, ALL_LINKS, Format, Mode, Settings};
use crate::vban::{self, FromAddr, NUM_IN, NUM_OUT, SampleFormat, VbanConfig};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;

/// The `connect` keyword for a physical capture / playback device.
pub const PHYSICAL: &str = "@physical";
/// The `connect` keyword for the system's default device, followed when it
/// changes.
pub const DEFAULT_DEVICE: &str = "@default";

/// What a `connect` value that is not a keyword means on this system.
#[cfg(not(any(windows, target_os = "macos")))]
const CONNECT_OTHER: &str = "a JACK port regex";
#[cfg(any(windows, target_os = "macos"))]
const CONNECT_OTHER: &str = "part of a device name";

/// The `connect` hint written at the top of a saved config.
#[cfg(not(any(windows, target_os = "macos")))]
const CONNECT_HINT: &str = "# connect = @default | @physical | <JACK port regex>   (may be repeated;\n\
                            #           `bananasplit --list-ports` shows the port names and a ready-made line)";
#[cfg(any(windows, target_os = "macos"))]
const CONNECT_HINT: &str = "# connect = @default | @physical | <part of a device name>   (may be repeated;\n\
                            #           `bananasplit --list-devices` shows the device names)";

/// A `connect` value: one of the `@` keywords, or anything else (a JACK port
/// regex on Linux, a device-name fragment on Windows and macOS).
///
/// # Errors
/// A message for a word starting with `@` that is not one of the keywords
/// (a config with it does not load).
pub fn check_connect(v: &str) -> Result<(), String> {
    if v.starts_with('@') && v != PHYSICAL && v != DEFAULT_DEVICE {
        return Err(format!(
            "unknown connect keyword {v:?} (expected {DEFAULT_DEVICE}, {PHYSICAL} or {CONNECT_OTHER})"
        ));
    }
    Ok(())
}

/// The `[recorder]` section: how and what to record, and where the player
/// plays to.
#[derive(Debug, Clone, PartialEq)]
pub struct RecorderConfig {
    /// Output folder (`folder`); `~/` is expanded when a take starts.
    pub folder: String,
    /// File format (`format`).
    pub format: Format,
    /// Bitrate of MP3 takes, kbit/s.
    pub kbps: u32,
    /// One stereo mix file or one file per channel (`mode`).
    pub mode: Mode,
    /// Minutes per file (0 = no time limit).
    pub split_minutes: u32,
    /// Linked channels, same bit layout as [`Shared::rec_links`]: bits 0-7
    /// are the strips, then V1 .. B3 (`links`).
    pub links: u16,
    /// Buses the player plays into (bit b = bus b).
    pub play_to: u8,
}

impl Default for RecorderConfig {
    fn default() -> Self {
        let s = Settings::default();
        RecorderConfig {
            folder: s.folder,
            format: s.format,
            kbps: s.kbps,
            mode: s.mode,
            split_minutes: s.split_minutes,
            links: 1 << NUM_STRIPS,
            play_to: 1, // V1
        }
    }
}

impl RecorderConfig {
    /// The part of this section the recorder takes: everything except
    /// `links` and `play_to`.
    pub fn settings(&self) -> Settings {
        Settings {
            folder: self.folder.clone(),
            format: self.format,
            kbps: self.kbps,
            mode: self.mode,
            split_minutes: self.split_minutes,
        }
    }

    /// Copy the recorder's settings into this section; `links` and `play_to`
    /// stay as they are.
    pub fn set_settings(&mut self, s: &Settings) {
        self.folder = s.folder.clone();
        self.format = s.format;
        self.kbps = s.kbps;
        self.mode = s.mode;
        self.split_minutes = s.split_minutes;
    }
}

/// One `[stripN]` section: an input channel.
#[derive(Debug, Clone, PartialEq)]
pub struct StripConfig {
    /// Display name (`name`).
    pub name: String,
    /// Fader, dB (`gain_db`), -60 .. +12.
    pub gain_db: f32,
    /// Input gain (the GAIN knob), dB (`trim_db`), -24 .. +24.
    pub trim_db: f32,
    /// Pan, -1 (left) .. +1 (right) (`pan`).
    pub pan: f32,
    /// Silences the strip without moving its fader (`mute`).
    pub mute: bool,
    /// Plays only the soloed strips; the others are silenced (`solo`).
    pub solo: bool,
    /// Left and right are mixed to mono (`mono`).
    pub mono: bool,
    /// Buses the strip feeds, one bit per bus (V1 = bit 0 .. B3 = bit 7)
    /// (`routes`).
    pub routes: u8,
    /// Devices or ports the strip takes its input from (`connect`, may be
    /// repeated); empty = none.
    pub connect: Vec<String>,
    /// Its virtual cable (an output device apps can play into).
    pub cable: bool,
    /// The EQ's on/off switch and its six bands (`eq`, `eq1` .. `eq6`).
    pub eq: EqSettings,
    /// Hum remover, noise suppressor, gate, compressor, ducker and clip guard.
    pub dynamics: DynSettings,
    /// The Passion Fruit tone pad (`passion = on|off X Y`).
    pub passion: PassionSettings,
}

/// One `[bus.ID]` section (V1-V5, B1-B3): an output bus.
#[derive(Debug, Clone, PartialEq)]
pub struct BusConfig {
    /// Display name (`name`).
    pub name: String,
    /// Fader, dB (`gain_db`), -60 .. +12.
    pub gain_db: f32,
    /// Input gain, dB (`trim_db`), -24 .. +24.
    pub trim_db: f32,
    /// Balance, -1 (left) .. +1 (right) (`pan`).
    pub pan: f32,
    /// Silences the bus without moving its fader (`mute`).
    pub mute: bool,
    /// Left and right are mixed to mono (`mono`).
    pub mono: bool,
    /// Buses this one feeds after its fader (bit d = bus d; never itself,
    /// never in a loop).
    pub routes: u8,
    /// Devices or ports the bus plays to (`connect`, may be repeated);
    /// empty = none.
    pub connect: Vec<String>,
    /// Its virtual cable (a microphone apps can record its mix from).
    pub cable: bool,
    /// The EQ's on/off switch and its six bands (`eq`, `eq1` .. `eq6`).
    pub eq: EqSettings,
    /// Brickwall limiter, dBFS ([`LIMIT_OFF_DB`] = off).
    pub limit_db: f32,
}

impl BusConfig {
    /// The B buses (B1 the mic out, B2 the system out, B3) have a virtual
    /// cable by default, the V buses not.
    pub fn default_cable(bus: usize) -> bool {
        bus >= crate::engine::NUM_PHYSICAL_BUSES
    }
}

/// A requested audio period: 0 (automatic) or a power of two from 16 to
/// 8192 frames. The config parser and the Audio Performance command use it.
#[must_use]
pub fn valid_buffer_size(n: u32) -> bool {
    n == 0 || (n.is_power_of_two() && (16..=8192).contains(&n))
}

/// The whole configuration: the `[global]`, `[stripN]`, `[bus.ID]`,
/// `[recorder]`, `[vban]` and `[gui]` sections.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// The JACK / audio client name (`client_name`): 1-32 characters of
    /// `A-Z a-z 0-9 - _`. The virtual cables are named after it.
    pub client_name: String,
    /// Requested period in frames (0 = don't request anything). On macOS:
    /// the IO buffer size BananaSplit asks every device it opens for, within
    /// the range the device allows. It is BananaSplit's own: other apps keep
    /// theirs.
    pub buffer_size: u32,
    /// Linux (JACK): call jack_set_buffer_size() if the server runs a larger
    /// period. Under JACK2 this changes the period for every client. Kept on
    /// the other systems so the file reads the same everywhere.
    pub force_buffer_size: bool,
    /// Linux (PipeWire): create virtual cables via `pactl`: the ones switched
    /// on with `cable` (by default one output device per strip and one
    /// virtual microphone per B bus). Kept on the other systems so the file
    /// reads the same everywhere; on Windows the cables are VB-Audio devices,
    /// on macOS devices of a driver of their own (BlackHole).
    pub create_cables: bool,
    /// How many strips and buses are in use (`strips`, `v_buses`, `b_buses`).
    pub layout: Layout,
    /// The eight strips, `strip1` .. `strip8`.
    pub strips: [StripConfig; NUM_STRIPS],
    /// The eight buses in the order V1..V5, B1..B3.
    pub buses: [BusConfig; NUM_BUSES],
    /// The `[recorder]` section.
    pub recorder: RecorderConfig,
    /// The `[vban]` section and its streams.
    pub vban: VbanConfig,
    /// The `[gui]` section.
    pub gui: GuiConfig,
}

/// Light or dark colours for the window (`theme`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Theme {
    /// Dark colours.
    Dark,
    /// Light colours.
    Light,
    /// Follow the desktop's light / dark setting.
    Auto,
}

impl Theme {
    /// The word used in the config file: `dark`, `light` or `auto`.
    pub fn as_str(self) -> &'static str {
        match self {
            Theme::Dark => "dark",
            Theme::Light => "light",
            Theme::Auto => "auto",
        }
    }

    /// Read `dark`, `light` or `auto` (any case, spaces around are ignored).
    ///
    /// # Errors
    /// A message when `v` is none of those.
    pub fn parse(v: &str) -> Result<Theme, String> {
        match v.trim().to_ascii_lowercase().as_str() {
            "dark" => Ok(Theme::Dark),
            "light" => Ok(Theme::Light),
            "auto" => Ok(Theme::Auto),
            _ => Err(format!("unknown theme {v:?} (expected dark, light or auto)")),
        }
    }
}

/// The page's theme set: its whole look, each with a dark and a light
/// version (`Theme` picks between those).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Look {
    /// The look BananaSplit had up to 2.9.0.
    #[default]
    Classic,
    /// Neutral greys, a flat console; colour only for what a channel is and does.
    Console,
    /// Glass panels in light colours over a moving Milky Way (from 2.9.15).
    MilkyWay,
    /// A theme file of `gui/themes/` by its file name (from 2.9.35). The page
    /// shows Classic for one it does not have.
    Other(String),
}

impl Look {
    /// The built-in looks, in the order they are offered.
    pub const ALL: [Look; 3] = [Look::Classic, Look::Console, Look::MilkyWay];

    /// The word used in the config file: `classic`, `console`, `milkyway` or a theme file's name.
    pub fn as_str(&self) -> &str {
        match self {
            Look::Classic => "classic",
            Look::Console => "console",
            Look::MilkyWay => "milkyway",
            Look::Other(id) => id,
        }
    }

    /// Read a look (any case, spaces around are ignored): a built-in one, or
    /// a theme file's name (1-32 of a-z, 0-9 and -).
    ///
    /// # Errors
    /// A message when `v` is neither.
    pub fn parse(v: &str) -> Result<Look, String> {
        let v = v.trim().to_ascii_lowercase();
        if let Some(l) = Look::ALL.into_iter().find(|l| l.as_str() == v) {
            return Ok(l);
        }
        let word = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
        if (1..=32).contains(&v.len()) && v.chars().all(word) && !v.starts_with('-') {
            return Ok(Look::Other(v));
        }
        Err(format!("unknown look {v:?} (expected classic, console, milkyway or a theme's name)"))
    }
}

/// Smallest GUI zoom factor.
pub const MIN_ZOOM: f32 = 0.5;
/// Largest GUI zoom factor.
pub const MAX_ZOOM: f32 = 2.0;

/// Settings of the graphical window (`[gui]`).
#[derive(Debug, Clone, PartialEq)]
pub struct GuiConfig {
    /// Light, dark or follow the desktop (`theme`).
    pub theme: Theme,
    /// The theme set. Written only when not Classic, so an older
    /// BananaSplit can still read the file.
    pub look: Look,
    /// Closing the window keeps BananaSplit running (in the tray, or
    /// minimized if there is no tray); off = closing it quits.
    pub close_to_tray: bool,
    /// Interface scale (`zoom`), [`MIN_ZOOM`] .. [`MAX_ZOOM`]; 1.0 = normal.
    pub zoom: f32,
    /// Size of the app window, as the user left it.
    pub window: Option<(u32, u32)>,
    /// The scene loaded or saved last ("" = none).
    pub scene: String,
    /// Check for new versions once a day and install them once they are
    /// two days old (off: only when the user asks). Written only when on,
    /// so an older BananaSplit can still read the file.
    pub auto_update: bool,
    /// The output device the user listens on (its client name, as in a
    /// bus's connections): the buses playing to it are marked on the page.
    /// `None` = not asked yet (the page asks once); `Some("")` = none.
    /// Written only once chosen, so an older BananaSplit can still read the file.
    pub listen: Option<String>,
    /// The Milky Way look's sky pauses by itself while the graphics card is
    /// busy (60 % or more). Written only when off, so an older BananaSplit
    /// can still read the file.
    pub sky_autopause: bool,
    /// Each bus keeps its fader and limiter per set of output devices and
    /// puts them back when that set comes back (Linux; off: only by hand).
    /// Written only when off, so an older BananaSplit can still read the file.
    pub device_levels: bool,
}

impl Default for GuiConfig {
    fn default() -> Self {
        GuiConfig {
            theme: Theme::Dark,
            look: Look::Classic,
            close_to_tray: true,
            zoom: 1.0,
            window: None,
            scene: String::new(),
            auto_update: false,
            listen: None,
            sky_autopause: true,
            device_levels: true,
        }
    }
}

/// `1780x1000` (or empty: none).
///
/// # Errors
/// A message when `v` is not `WIDTHxHEIGHT` in pixels, or the width is
/// outside 320 ..= 16384 or the height outside 240 ..= 16384.
pub fn parse_window_size(v: &str) -> Result<Option<(u32, u32)>, String> {
    let v = v.trim();
    if v.is_empty() {
        return Ok(None);
    }
    let bad = || format!("window size must look like 1780x1000, got {v:?}");
    let (w, h) = v.split_once(['x', 'X']).ok_or_else(bad)?;
    let (w, h): (u32, u32) = (w.trim().parse().map_err(|_| bad())?, h.trim().parse().map_err(|_| bad())?);
    if !(320..=16384).contains(&w) || !(240..=16384).contains(&h) {
        return Err(bad());
    }
    Ok(Some((w, h)))
}

/// The device the user listens on: a client name (or "" = none), one line,
/// at most 320 characters (as `op=dev` takes it).
///
/// # Errors
/// A message when `v` is longer than 320 characters or has a control character.
pub fn parse_listen(v: &str) -> Result<String, String> {
    let v = v.trim();
    if v.chars().count() > 320 || v.chars().any(char::is_control) {
        return Err("bad device name".into());
    }
    Ok(v.into())
}

/// A GUI zoom factor, [`MIN_ZOOM`] .. [`MAX_ZOOM`], rounded to 0.01.
///
/// # Errors
/// A message when `v` is not a number or is outside that range.
pub fn parse_zoom(v: &str) -> Result<f32, String> {
    let z: f32 = v.trim().parse().map_err(|_| format!("expected a number, got {v:?}"))?;
    if !z.is_finite() || !(MIN_ZOOM..=MAX_ZOOM).contains(&z) {
        return Err(format!("zoom must be {MIN_ZOOM} to {MAX_ZOOM}"));
    }
    Ok((z * 100.0).round() / 100.0)
}

impl Default for Config {
    fn default() -> Self {
        let strip = |name: &str, routes: u8, mono: bool, connect: &[&str]| StripConfig {
            name: name.into(),
            gain_db: 0.0,
            trim_db: 0.0,
            pan: 0.0,
            mute: false,
            solo: false,
            mono,
            routes,
            connect: connect.iter().map(|s| s.to_string()).collect(),
            cable: true,
            eq: EqSettings::default(),
            dynamics: DynSettings::default(),
            passion: PassionSettings::default(),
        };
        let bus = |name: &str, connect: &[&str], cable: bool| BusConfig {
            name: name.into(),
            gain_db: 0.0,
            trim_db: 0.0,
            pan: 0.0,
            mute: false,
            mono: false,
            routes: 0,
            connect: connect.iter().map(|s| s.to_string()).collect(),
            cable,
            eq: EqSettings::default(),
            limit_db: LIMIT_OFF_DB,
        };
        const B1: u8 = 1 << crate::engine::B1;
        const B2: u8 = 1 << crate::engine::B2;
        Config {
            client_name: "BananaSplit".into(),
            buffer_size: 128,
            force_buffer_size: false,
            create_cables: true,
            layout: Layout::CLASSIC,
            strips: [
                strip("Mic", B1, true, &[DEFAULT_DEVICE]),
                strip("Discord", B2, false, &[]),
                strip("Desktop", B2, false, &[]),
                strip("Game", B2, false, &[]),
                strip("Music", B2, false, &[]),
                strip("Aux", B2, false, &[]),
                strip("Aux 2", B2, false, &[]),
                strip("Aux 3", B2, false, &[]),
            ],
            // From 2.8.25, for new configs only: the inputs go to B2, the
            // system out on the default output device, and the mic to B1,
            // the mic out other apps record from. V1-V3 have no device and
            // no sends: they are for mixes in between (an input into V1, V1
            // into B2 and not B1: heard here, not on the stream).
            //
            // A saved file keeps what it had: strips always write `routes`
            // and every channel writes `connect`, so only these lines of a
            // file decide. Bus sends are written only when there are some,
            // so a default send here would turn up in every older file:
            // there is none. The cable defaults are as before (B1, B2 on).
            buses: [
                bus("Monitor", &[], false),
                bus("V2", &[], false),
                bus("V3", &[], false),
                bus("V4", &[], false),
                bus("V5", &[], false),
                bus("Mic out", &[], true),
                bus("System out", &[DEFAULT_DEVICE], true),
                bus("B3", &[], true),
            ],
            recorder: RecorderConfig::default(),
            vban: VbanConfig::default(),
            gui: GuiConfig::default(),
        }
    }
}

/// A config or scene text that could not be parsed.
#[derive(Debug)]
pub struct ParseError {
    /// The line, counted from 1, where it went wrong.
    pub line: usize,
    /// What is wrong with it.
    pub msg: String,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "line {}: {}", self.line, self.msg)
    }
}
impl std::error::Error for ParseError {}

/// Why a config file could not be loaded, saved or migrated.
#[derive(Debug)]
#[non_exhaustive]
pub enum ConfigError {
    /// The file or its folder could not be read, created, written or renamed.
    Io(IoError),
    /// The file was read, but what is in it is not a valid config.
    Parse {
        /// The file that was read.
        path: PathBuf,
        /// The first line that is wrong.
        source: ParseError,
    },
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConfigError::Io(e) => e.fmt(f),
            ConfigError::Parse { path, source } => write!(f, "{}: {source}", path.display()),
        }
    }
}

impl std::error::Error for ConfigError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ConfigError::Io(e) => Some(e),
            ConfigError::Parse { source, .. } => Some(source),
        }
    }
}

impl From<IoError> for ConfigError {
    fn from(e: IoError) -> ConfigError {
        ConfigError::Io(e)
    }
}

into_string!(ConfigError);

enum Section {
    None,
    Global,
    Gui,
    Strip(usize),
    Bus(usize),
    Recorder,
    Vban,
    VbanIn(usize),
    VbanOut(usize),
}

/// `eq`, `eq1` .. `eq6` keys of a strip or bus.
fn eq_key(eq: &mut EqSettings, k: &str, v: &str) -> Option<Result<(), String>> {
    if k == "eq" {
        return Some(parse_bool(v).map(|b| eq.on = b));
    }
    let n: usize = k.strip_prefix("eq")?.parse().ok()?;
    if !(1..=BANDS).contains(&n) {
        return Some(Err(format!("unknown key {k:?} (EQ bands are eq1..eq{BANDS})")));
    }
    Some(Band::parse(v).map(|b| eq.bands[n - 1] = b))
}

/// `gate`, `comp` and their settings on a strip.
fn dynamics_key(d: &mut DynSettings, k: &str, v: &str) -> Option<Result<(), String>> {
    match k {
        "gate" => return Some(parse_bool(v).map(|b| d.gate_on = b)),
        "comp" => return Some(parse_bool(v).map(|b| d.comp_on = b)),
        "hum" => return Some(parse_hum(v).map(|h| d.hum = h)),
        "denoise" => return Some(parse_bool(v).map(|b| d.denoise_on = b)),
        "duck" => return Some(parse_bool(v).map(|b| d.duck_on = b)),
        "clipguard" => return Some(parse_bool(v).map(|b| d.guard_on = b)),
        _ => {}
    }
    if let Some(i) = DUCK.iter().position(|s| s.key == k) {
        // the key is a strip number: whole, as the engine reads it
        return Some(DUCK[i].parse(v).map(|x| d.duck[i] = if i == K_KEY { x.round() } else { x }));
    }
    if let Some(i) = GUARD.iter().position(|s| s.key == k) {
        return Some(GUARD[i].parse(v).map(|x| d.guard[i] = x));
    }
    if let Some(i) = DENOISE.iter().position(|s| s.key == k) {
        return Some(DENOISE[i].parse(v).map(|x| d.denoise[i] = x));
    }
    if let Some(i) = GATE.iter().position(|s| s.key == k) {
        return Some(GATE[i].parse(v).map(|x| d.gate[i] = x));
    }
    let i = COMP.iter().position(|s| s.key == k)?;
    Some(COMP[i].parse(v).map(|x| d.comp[i] = x))
}

/// Only what differs from the defaults, so that a config or scene without
/// a gate or compressor still loads in BananaSplit 2.8.15 and older.
pub(crate) fn write_dynamics(o: &mut String, d: &DynSettings) {
    let def = DynSettings::default();
    let onoff = |b: bool| if b { "on" } else { "off" };
    if d.gate_on || d.gate != def.gate {
        let _ = writeln!(o, "gate = {}", onoff(d.gate_on));
        for (i, s) in GATE.iter().enumerate() {
            if d.gate[i] != s.def {
                let _ = writeln!(o, "{} = {}", s.key, d.gate[i]);
            }
        }
    }
    if d.comp_on || d.comp != def.comp {
        let _ = writeln!(o, "comp = {}", onoff(d.comp_on));
        for (i, s) in COMP.iter().enumerate() {
            if d.comp[i] != s.def {
                let _ = writeln!(o, "{} = {}", s.key, d.comp[i]);
            }
        }
    }
    // (only when set: a config without them still loads in 2.9.11 and older)
    if d.hum != 0 {
        let _ = writeln!(o, "hum = {}", d.hum);
    }
    if d.denoise_on || d.denoise != def.denoise {
        let _ = writeln!(o, "denoise = {}", onoff(d.denoise_on));
        for (i, s) in DENOISE.iter().enumerate() {
            if d.denoise[i] != s.def {
                let _ = writeln!(o, "{} = {}", s.key, d.denoise[i]);
            }
        }
    }
    // (only when set: a config without them still loads in 2.9.22 and older)
    if d.duck_on || d.duck != def.duck {
        let _ = writeln!(o, "duck = {}", onoff(d.duck_on));
        for (i, s) in DUCK.iter().enumerate() {
            if d.duck[i] != s.def {
                let _ = writeln!(o, "{} = {}", s.key, d.duck[i]);
            }
        }
    }
    if d.guard_on || d.guard != def.guard {
        let _ = writeln!(o, "clipguard = {}", onoff(d.guard_on));
        for (i, s) in GUARD.iter().enumerate() {
            if d.guard[i] != s.def {
                let _ = writeln!(o, "{} = {}", s.key, d.guard[i]);
            }
        }
    }
}

pub(crate) fn write_eq(o: &mut String, eq: &EqSettings) {
    let _ = writeln!(o, "eq = {}", if eq.on { "on" } else { "off" });
    for (i, b) in eq.bands.iter().enumerate() {
        if *b != DEFAULT_BANDS[i] {
            let _ = writeln!(o, "eq{} = {}", i + 1, b.to_config());
        }
    }
}

fn vban_slot(h: &str, prefix: &str, n: usize) -> Option<Result<usize, String>> {
    let k: usize =
        h.get(..prefix.len()).filter(|p| p.eq_ignore_ascii_case(prefix)).and(h.get(prefix.len()..))?.parse().ok()?;
    Some(if (1..=n).contains(&k) {
        Ok(k - 1)
    } else {
        Err(format!("unknown section [{h}] (VBAN streams are {prefix}1..{prefix}{n})"))
    })
}

fn parse_bool(v: &str) -> Result<bool, String> {
    match v.to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => Ok(true),
        "false" | "no" | "off" | "0" => Ok(false),
        _ => Err(format!("expected true/false, got {v:?}")),
    }
}

fn parse_num(v: &str) -> Result<f32, String> {
    let g: f32 = v.parse().map_err(|_| format!("expected a number, got {v:?}"))?;
    if !g.is_finite() {
        return Err(format!("expected a finite number, got {v:?}"));
    }
    Ok(g)
}

fn parse_gain(v: &str) -> Result<f32, String> {
    parse_num(v).map(clamp_db)
}

/// Input gain, dB (clamped to its range, rounded to 0.1 dB).
///
/// # Errors
/// A message when `v` is not a finite number.
pub fn parse_trim(v: &str) -> Result<f32, String> {
    parse_num(v).map(|g| (clamp_trim(g) * 10.0).round() / 10.0)
}

/// Pan / balance, -1 .. 1 (clamped, rounded to 0.01).
///
/// # Errors
/// A message when `v` is not a finite number.
pub fn parse_pan(v: &str) -> Result<f32, String> {
    parse_num(v).map(|p| (clamp_pan(p) * 100.0).round() / 100.0)
}

/// A comma-separated list of bus IDs (`V1`, `B1`, ...; the old `A1`-`A3` too)
/// or `none`, as a mask with one bit per bus (V1 = bit 0 .. B3 = bit 7).
///
/// # Errors
/// A message naming the first entry that is not a bus.
pub fn parse_routes(v: &str) -> Result<u8, String> {
    let mut mask = 0u8;
    for tok in v.split(',').map(str::trim).filter(|t| !t.is_empty()) {
        if tok.eq_ignore_ascii_case("none") {
            continue;
        }
        match bus_index(tok) {
            Some(i) => mask |= 1 << i,
            None => return Err(format!("unknown bus {tok:?} (expected V1-V5, B1-B3)")),
        }
    }
    Ok(mask)
}

/// A bus mask as written in the config file: the IDs separated by commas, or
/// `none`. The reverse of [`parse_routes`].
pub fn format_routes(mask: u8) -> String {
    let v: Vec<&str> = (0..NUM_BUSES).filter(|b| mask & (1 << b) != 0).map(|b| BUS_IDS[b]).collect();
    if v.is_empty() { "none".into() } else { v.join(",") }
}

/// An error on a line with a `#` after its value: the value runs to the end
/// of the line (names may contain `#`), so say where comments go.
fn with_comment_hint(raw: &str, msg: String) -> String {
    let tail = raw.find(['=', ']']).map_or("", |i| &raw[i + 1..]);
    if tail.contains(" #") || tail.contains("\t#") {
        format!("{msg} (a comment goes on a line of its own: a value runs to the end of its line)")
    } else {
        msg
    }
}

/// A count from `lo` to `hi` (`strips`, `v_buses`, `b_buses`).
fn parse_count(v: &str, lo: usize, hi: usize) -> Result<usize, String> {
    v.parse().ok().filter(|n| (lo..=hi).contains(n)).ok_or_else(|| format!("expected {lo} to {hi}, got {v:?}"))
}

fn valid_client_name(v: &str) -> bool {
    !v.is_empty() && v.len() <= 32 && v.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

impl Config {
    /// Read a config (or scene) from its INI text. A missing section or key
    /// keeps its default. Bus sends are checked for loops.
    ///
    /// # Errors
    /// A [`ParseError`] with the line number of the first unknown section or
    /// key, bad value, key outside a section, or bus send that feeds the bus
    /// itself or makes a loop.
    pub fn parse(text: &str) -> Result<Config, ParseError> {
        // a file saved by an editor that starts it with a byte order mark
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut cfg = Config::default();
        let mut sec = Section::None;
        let mut legacy_bus = false; // the bus section is headed by its 2.8.24 ID ([bus.A1])
        // A `connect` list from the file replaces the default list the first
        // time it is seen in a section, then appends.
        let mut strip_seen = [false; NUM_STRIPS];
        let mut bus_seen = [false; NUM_BUSES];
        // Line of each bus's `routes` (to point at it if they make a loop).
        let mut send_line = [0usize; NUM_BUSES];
        // `bitrate` came with MP3 (2.8.4): a [recorder] without it was
        // written by an older BananaSplit
        let mut bitrate_seen = false;

        for (idx, raw) in text.lines().enumerate() {
            let line_no = idx + 1;
            let err = |msg: String| ParseError { line: line_no, msg: with_comment_hint(raw, msg) };
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            if let Some(h) = line.strip_prefix('[') {
                let h = h.strip_suffix(']').ok_or_else(|| err("missing ']'".into()))?.trim();
                sec = if h.eq_ignore_ascii_case("global") {
                    Section::Global
                } else if h.eq_ignore_ascii_case("gui") {
                    Section::Gui
                } else if h.eq_ignore_ascii_case("recorder") {
                    Section::Recorder
                } else if h.eq_ignore_ascii_case("vban") {
                    Section::Vban
                } else if let Some(r) = vban_slot(h, "vban.in", NUM_IN) {
                    Section::VbanIn(r.map_err(err)?)
                } else if let Some(r) = vban_slot(h, "vban.out", NUM_OUT) {
                    Section::VbanOut(r.map_err(err)?)
                } else if let Some(n) = h.strip_prefix("strip") {
                    match n.parse::<usize>() {
                        Ok(i) if (1..=NUM_STRIPS).contains(&i) => Section::Strip(i - 1),
                        _ => return Err(err(format!("unknown section [{h}] (strips are strip1..strip{NUM_STRIPS})"))),
                    }
                } else if let Some(id) = h.strip_prefix("bus.") {
                    match bus_index(id) {
                        Some(i) => {
                            legacy_bus = i < 3 && id.eq_ignore_ascii_case(crate::engine::LEGACY_BUS_IDS[i]);
                            Section::Bus(i)
                        }
                        None => {
                            return Err(err(format!(
                                "unknown section [{h}] (buses are bus.V1..bus.V5, bus.B1..bus.B3)"
                            )));
                        }
                    }
                } else {
                    return Err(err(format!("unknown section [{h}]")));
                };
                continue;
            }
            let (k, v) = line.split_once('=').ok_or_else(|| err("expected key = value".into()))?;
            let (k, v) = (k.trim(), v.trim());
            match sec {
                Section::None => return Err(err("key outside of a section".into())),
                Section::Global => match k {
                    "client_name" => {
                        if !valid_client_name(v) {
                            return Err(err("client_name must be 1-32 chars of [A-Za-z0-9_-]".into()));
                        }
                        cfg.client_name = v.into();
                    }
                    "buffer_size" => {
                        let n: u32 = v.parse().map_err(|_| err(format!("bad buffer_size {v:?}")))?;
                        if !valid_buffer_size(n) {
                            return Err(err("buffer_size must be 0 or a power of two in 16..=8192".into()));
                        }
                        cfg.buffer_size = n;
                    }
                    "force_buffer_size" => cfg.force_buffer_size = parse_bool(v).map_err(err)?,
                    "create_cables" => cfg.create_cables = parse_bool(v).map_err(err)?,
                    "strips" => {
                        cfg.layout.strips = parse_count(v, Layout::MIN.strips, Layout::MAX.strips).map_err(err)?
                    }
                    "v_buses" => cfg.layout.v = parse_count(v, Layout::MIN.v, Layout::MAX.v).map_err(err)?,
                    "b_buses" => cfg.layout.b = parse_count(v, Layout::MIN.b, Layout::MAX.b).map_err(err)?,
                    _ => return Err(err(format!("unknown key {k:?} in [global]"))),
                },
                Section::Gui => match k {
                    "theme" => cfg.gui.theme = Theme::parse(v).map_err(err)?,
                    "look" => cfg.gui.look = Look::parse(v).map_err(err)?,
                    "close_to_tray" => cfg.gui.close_to_tray = parse_bool(v).map_err(err)?,
                    "zoom" => cfg.gui.zoom = parse_zoom(v).map_err(err)?,
                    "window" => cfg.gui.window = parse_window_size(v).map_err(err)?,
                    "scene" => {
                        if !v.is_empty() {
                            // lint-allow(flattened-error): ParseError carries only the text shown to the user
                            crate::scenes::validate_name(v).map_err(|e| err(e.to_string()))?;
                        }
                        cfg.gui.scene = v.into();
                    }
                    "auto_update" => cfg.gui.auto_update = parse_bool(v).map_err(err)?,
                    "listen" => cfg.gui.listen = Some(parse_listen(v).map_err(err)?),
                    "sky_autopause" => cfg.gui.sky_autopause = parse_bool(v).map_err(err)?,
                    "device_levels" => cfg.gui.device_levels = parse_bool(v).map_err(err)?,
                    _ => return Err(err(format!("unknown key {k:?} in [gui]"))),
                },
                Section::Strip(i) => {
                    let s = &mut cfg.strips[i];
                    match k {
                        "name" => s.name = v.into(),
                        "gain_db" => s.gain_db = parse_gain(v).map_err(err)?,
                        "trim_db" => s.trim_db = parse_trim(v).map_err(err)?,
                        "pan" => s.pan = parse_pan(v).map_err(err)?,
                        "mute" => s.mute = parse_bool(v).map_err(err)?,
                        "solo" => s.solo = parse_bool(v).map_err(err)?,
                        "mono" => s.mono = parse_bool(v).map_err(err)?,
                        "routes" => s.routes = parse_routes(v).map_err(err)?,
                        "cable" => s.cable = parse_bool(v).map_err(err)?,
                        "passion" => s.passion = PassionSettings::parse(v).map_err(err)?,
                        "connect" => {
                            check_connect(v).map_err(err)?;
                            if !strip_seen[i] {
                                s.connect.clear();
                                strip_seen[i] = true;
                            }
                            if v.is_empty() { s.connect.clear() } else { s.connect.push(v.into()) }
                        }
                        _ => match eq_key(&mut s.eq, k, v).or_else(|| dynamics_key(&mut s.dynamics, k, v)) {
                            Some(r) => r.map_err(err)?,
                            None => return Err(err(format!("unknown key {k:?} in [strip{}]", i + 1))),
                        },
                    }
                }
                Section::Bus(i) => {
                    let b = &mut cfg.buses[i];
                    match k {
                        // A bus still named by its old ID (2.8.24 named A3 "A3"
                        // by default) takes the new one; real names stay. Only
                        // in a 2.8.24 file ([bus.A3]): a bus named "A1" since
                        // ([bus.V1]) keeps the name it was given.
                        "name" if legacy_bus && v.eq_ignore_ascii_case(crate::engine::LEGACY_BUS_IDS[i]) => {
                            b.name = BUS_IDS[i].into()
                        }
                        "name" => b.name = v.into(),
                        "gain_db" => b.gain_db = parse_gain(v).map_err(err)?,
                        "trim_db" => b.trim_db = parse_trim(v).map_err(err)?,
                        "pan" => b.pan = parse_pan(v).map_err(err)?,
                        "mute" => b.mute = parse_bool(v).map_err(err)?,
                        "mono" => b.mono = parse_bool(v).map_err(err)?,
                        "limit_db" => b.limit_db = parse_limit(v).map_err(err)?,
                        "routes" => {
                            let r = parse_routes(v).map_err(err)?;
                            if r & (1 << i) != 0 {
                                return Err(err(format!("bus {} cannot feed itself", BUS_IDS[i])));
                            }
                            b.routes = r;
                            send_line[i] = line_no;
                        }
                        "cable" => b.cable = parse_bool(v).map_err(err)?,
                        "connect" => {
                            check_connect(v).map_err(err)?;
                            if !bus_seen[i] {
                                b.connect.clear();
                                bus_seen[i] = true;
                            }
                            if v.is_empty() { b.connect.clear() } else { b.connect.push(v.into()) }
                        }
                        _ => match eq_key(&mut b.eq, k, v) {
                            Some(r) => r.map_err(err)?,
                            None => return Err(err(format!("unknown key {k:?} in [bus.{}]", BUS_IDS[i]))),
                        },
                    }
                }
                Section::Recorder => {
                    let r = &mut cfg.recorder;
                    match k {
                        "folder" => {
                            recorder::validate_folder(v).map_err(err)?;
                            r.folder = v.into();
                        }
                        "format" => r.format = Format::parse(v).map_err(err)?,
                        "bitrate" => {
                            r.kbps = recorder::parse_kbps(v).map_err(err)?;
                            bitrate_seen = true;
                        }
                        "mode" => r.mode = Mode::parse(v).map_err(err)?,
                        "links" => r.links = recorder::parse_links(v).map_err(err)?,
                        "play_to" => r.play_to = parse_routes(v).map_err(err)?,
                        "split" => r.split_minutes = recorder::parse_split(v).map_err(err)?,
                        _ => return Err(err(format!("unknown key {k:?} in [recorder]"))),
                    }
                }
                Section::Vban => match k {
                    "enabled" => cfg.vban.enabled = parse_bool(v).map_err(err)?,
                    "port" => cfg.vban.port = vban::parse_port(v).map_err(err)?,
                    _ => return Err(err(format!("unknown key {k:?} in [vban]"))),
                },
                Section::VbanIn(i) => {
                    let s = &mut cfg.vban.ins[i];
                    match k {
                        "on" => s.on = parse_bool(v).map_err(err)?,
                        "name" => {
                            vban::proto::validate_name(v).map_err(err)?;
                            s.name = v.into();
                        }
                        "from" => s.from = FromAddr::parse(v).map_err(err)?,
                        "strip" => s.strip = vban::parse_strip(v).map_err(err)?,
                        "buffer_ms" => s.buffer_ms = vban::parse_buffer_ms(v).map_err(err)?,
                        _ => return Err(err(format!("unknown key {k:?} in [vban.in{}]", i + 1))),
                    }
                }
                Section::VbanOut(i) => {
                    let s = &mut cfg.vban.outs[i];
                    match k {
                        "on" => s.on = parse_bool(v).map_err(err)?,
                        "name" => {
                            vban::proto::validate_name(v).map_err(err)?;
                            s.name = v.into();
                        }
                        "to" => s.to = vban::parse_to(v).map_err(err)?,
                        "port" => s.port = vban::parse_port(v).map_err(err)?,
                        "source" => s.source = vban::parse_source(v).map_err(err)?,
                        "format" => s.format = SampleFormat::parse_send(v).map_err(err)?,
                        "channels" => s.channels = vban::parse_channels(v).map_err(err)?,
                        _ => return Err(err(format!("unknown key {k:?} in [vban.out{}]", i + 1))),
                    }
                }
            }
        }
        // Up to 2.8.3 every config said `format = wav24`, the default then
        // (MP3 did not exist): those record MP3 now, the new default. A WAV
        // format chosen since (written with a bitrate), or 16-bit or
        // 32-bit float chosen before, stays.
        if !bitrate_seen && cfg.recorder.format == Format::Wav24 {
            cfg.recorder.format = Format::Mp3;
        }
        // Bus sends must not make a loop (a bus would hear itself).
        let sends: [u8; NUM_BUSES] = std::array::from_fn(|b| cfg.buses[b].routes);
        for (b, &from) in BUS_IDS.iter().enumerate() {
            for (d, &to) in BUS_IDS.iter().enumerate() {
                if sends[b] & (1 << d) != 0 && crate::engine::reach(&sends, d) & (1 << b) != 0 {
                    return Err(ParseError {
                        line: send_line[b],
                        msg: format!("bus {from} feeding {to} makes a loop ({to} already reaches {from})"),
                    });
                }
            }
        }
        Ok(cfg)
    }

    /// The config as INI text, ready to be saved. Comments in an earlier
    /// file are not kept. [`Config::parse`] reads it back.
    pub fn to_ini(&self) -> String {
        let mut o = String::new();
        let _ = writeln!(o, "# BananaSplit configuration — written by BananaSplit; comments are not preserved.");
        let _ = writeln!(o, "{CONNECT_HINT}");
        let _ = writeln!(o, "# eq = on | off;  eq1 .. eq6 = type freq_hz gain_db q [off], type = bell | lowshelf |");
        let _ = writeln!(o, "#           highshelf | lowcut | highcut | notch. A band not written here is flat:");
        let _ = writeln!(o, "#           lowshelf 100, bell 250 / 600 / 1500 / 4000, highshelf 10000, all +0 dB");
        let _ = writeln!(o, "# cable = on | off: the channel's virtual cable (written when it differs from the");
        let _ = writeln!(o, "#           default: on for the strips and the B buses, off for the V buses)");
        let _ = writeln!(o, "# routes on a bus = the other buses it feeds after its fader (never in a loop)");
        let _ = writeln!(o, "# gate = on | off;  gate_threshold (dB, -50), gate_range (dB, -80), gate_attack (ms, 1),");
        let _ = writeln!(o, "#           gate_hold (ms, 100), gate_release (ms, 200)");
        let _ = writeln!(o, "# comp = on | off;  comp_threshold (dB, -18), comp_ratio (3), comp_knee (dB, 6),");
        let _ = writeln!(o, "#           comp_attack (ms, 10), comp_release (ms, 150), comp_makeup (dB, 0)");
        let _ = writeln!(o, "# hum = off | 50 | 60: hum remover, notches on the mains frequency and its harmonics");
        let _ = writeln!(o, "# denoise = on | off;  denoise_amount (%, 100): RNNoise noise suppressor (48 kHz only,");
        let _ = writeln!(o, "#           the strip runs 20 ms later while it is on)");
        let _ = writeln!(o, "# duck = on | off;  duck_key (strip 1-8 whose sound turns this one down, 1),");
        let _ = writeln!(o, "#           duck_threshold (dB, -40), duck_depth (dB, -15), duck_attack (ms, 30),");
        let _ = writeln!(o, "#           duck_hold (ms, 300), duck_release (ms, 800)");
        let _ = writeln!(o, "# clipguard = on | off;  clipguard_ceiling (dBFS, -1): nothing leaves the strip above it");
        let _ = writeln!(o, "#           (strips only; a setting not written here has the default in brackets)");
        let _ = writeln!(o, "\n[global]");
        let _ = writeln!(o, "client_name = {}", self.client_name);
        let _ = writeln!(o, "buffer_size = {}", self.buffer_size);
        let _ = writeln!(o, "force_buffer_size = {}", self.force_buffer_size);
        let _ = writeln!(o, "create_cables = {}", self.create_cables);
        // (only when changed, so that BananaSplit 2.9.33 can still read the file)
        let l = self.layout;
        for (key, n, classic) in [
            ("strips", l.strips, Layout::CLASSIC.strips),
            ("v_buses", l.v, Layout::CLASSIC.v),
            ("b_buses", l.b, Layout::CLASSIC.b),
        ] {
            if n != classic {
                let _ = writeln!(o, "{key} = {n}");
            }
        }
        let g = &self.gui;
        let _ = writeln!(o, "\n[gui]");
        let _ = writeln!(o, "theme = {}", g.theme.as_str());
        if g.look != Look::Classic {
            let _ = writeln!(o, "look = {}", g.look.as_str());
        }
        let _ = writeln!(o, "close_to_tray = {}", g.close_to_tray);
        let _ = writeln!(o, "zoom = {}", g.zoom);
        let _ = writeln!(o, "window = {}", g.window.map_or(String::new(), |(w, h)| format!("{w}x{h}")));
        let _ = writeln!(o, "scene = {}", g.scene);
        if g.auto_update {
            let _ = writeln!(o, "auto_update = true");
        }
        if let Some(l) = &g.listen {
            let _ = writeln!(o, "listen = {l}");
        }
        if !g.sky_autopause {
            let _ = writeln!(o, "sky_autopause = false");
        }
        if !g.device_levels {
            let _ = writeln!(o, "device_levels = false");
        }
        // A channel that came with the layout is written while it is in use
        // (the same reason).
        let written = |ch: usize| Layout::CLASSIC.has(ch) || l.has(ch);
        for (i, s) in self.strips.iter().enumerate().filter(|&(i, _)| written(i)) {
            let _ = writeln!(o, "\n[strip{}]", i + 1);
            let _ = writeln!(o, "name = {}", s.name);
            let _ = writeln!(o, "gain_db = {}", s.gain_db);
            let _ = writeln!(o, "trim_db = {}", s.trim_db);
            let _ = writeln!(o, "pan = {}", s.pan);
            let _ = writeln!(o, "mute = {}", s.mute);
            let _ = writeln!(o, "solo = {}", s.solo);
            let _ = writeln!(o, "mono = {}", s.mono);
            let _ = writeln!(o, "routes = {}", format_routes(s.routes));
            if s.connect.is_empty() {
                let _ = writeln!(o, "connect =");
            }
            for c in &s.connect {
                let _ = writeln!(o, "connect = {c}");
            }
            if !s.cable {
                let _ = writeln!(o, "cable = off");
            }
            write_eq(&mut o, &s.eq);
            write_dynamics(&mut o, &s.dynamics);
            if s.passion != PassionSettings::default() {
                let _ = writeln!(o, "passion = {}", s.passion.to_config());
            }
        }
        for (i, b) in self.buses.iter().enumerate().filter(|&(i, _)| written(NUM_STRIPS + i)) {
            let _ = writeln!(o, "\n[bus.{}]", BUS_IDS[i]);
            let _ = writeln!(o, "name = {}", b.name);
            let _ = writeln!(o, "gain_db = {}", b.gain_db);
            let _ = writeln!(o, "trim_db = {}", b.trim_db);
            let _ = writeln!(o, "pan = {}", b.pan);
            let _ = writeln!(o, "mute = {}", b.mute);
            let _ = writeln!(o, "mono = {}", b.mono);
            // (only when used, so that BananaSplit 2.6 can still read the file)
            if b.routes != 0 {
                let _ = writeln!(o, "routes = {}", format_routes(b.routes));
            }
            // (only when on, for the same reason)
            if !limiter::is_off(b.limit_db) {
                let _ = writeln!(o, "limit_db = {}", b.limit_db);
            }
            if b.connect.is_empty() {
                let _ = writeln!(o, "connect =");
            }
            for c in &b.connect {
                let _ = writeln!(o, "connect = {c}");
            }
            if b.cable != BusConfig::default_cable(i) {
                let _ = writeln!(o, "cable = {}", if b.cable { "on" } else { "off" });
            }
            write_eq(&mut o, &b.eq);
        }
        let r = &self.recorder;
        let _ = writeln!(o, "\n[recorder]");
        let _ = writeln!(o, "# links: 1-8 = strips, V1-V5 / B1-B3 = buses; mode = mix | multi");
        let _ = writeln!(
            o,
            "# format = mp3 | wav16 | wav24 | wav32f; bitrate = kbit/s of MP3: 128 | 160 | 192 | 224 | 256 | 320"
        );
        let _ = writeln!(o, "# split = minutes per file: a longer take goes on in _part2, ... (0 = off)");
        let _ = writeln!(o, "folder = {}", r.folder);
        let _ = writeln!(o, "format = {}", r.format.as_str());
        let _ = writeln!(o, "bitrate = {}", r.kbps);
        let _ = writeln!(o, "mode = {}", r.mode.as_str());
        let _ = writeln!(o, "links = {}", recorder::format_links(r.links));
        let _ = writeln!(o, "play_to = {}", format_routes(r.play_to));
        let _ = writeln!(o, "split = {}", r.split_minutes);
        let v = &self.vban;
        let _ = writeln!(o, "\n[vban]");
        let _ = writeln!(o, "# Network audio, compatible with Voicemeeter's VBAN. Streams (up to 8 each way):");
        let _ =
            writeln!(o, "#   [vban.in1] .. [vban.in8]:   on, name, from = <sender IPv4> | any, strip = 1-8, buffer_ms");
        let _ =
            writeln!(o, "#   [vban.out1] .. [vban.out8]: on, name, to = <receiver IPv4>, port, source = 1-8 | V1-B3,");
        let _ =
            writeln!(o, "#                               format = int16 | int24 | int32 | float32, channels = 1 | 2");
        let _ = writeln!(o, "enabled = {}", v.enabled);
        let _ = writeln!(o, "port = {}", v.port);
        for (i, s) in v.ins.iter().enumerate() {
            if *s == vban::InStream::default_for(i) {
                continue;
            }
            let _ = writeln!(o, "\n[vban.in{}]", i + 1);
            let _ = writeln!(o, "on = {}", s.on);
            let _ = writeln!(o, "name = {}", s.name);
            let _ = writeln!(o, "from = {}", s.from);
            let _ = writeln!(o, "strip = {}", s.strip + 1);
            let _ = writeln!(o, "buffer_ms = {}", s.buffer_ms);
        }
        for (i, s) in v.outs.iter().enumerate() {
            if *s == vban::OutStream::default_for(i) {
                continue;
            }
            let _ = writeln!(o, "\n[vban.out{}]", i + 1);
            let _ = writeln!(o, "on = {}", s.on);
            let _ = writeln!(o, "name = {}", s.name);
            let _ = writeln!(o, "to = {}", s.to.map_or(String::new(), |ip| ip.to_string()));
            let _ = writeln!(o, "port = {}", s.port);
            let _ = writeln!(o, "source = {}", recorder::source_id(s.source));
            let _ = writeln!(o, "format = {}", s.format.as_str());
            let _ = writeln!(o, "channels = {}", s.channels);
        }
        o
    }

    /// Push mixer parameters into the shared real-time state.
    pub fn apply(&self, sh: &Shared) {
        for (s, p) in self.strips.iter().zip(&sh.strips) {
            p.gain_db.store(clamp_db(s.gain_db));
            p.trim_db.store(clamp_trim(s.trim_db));
            p.pan.store(clamp_pan(s.pan));
            p.mute.store(s.mute, Relaxed);
            p.solo.store(s.solo, Relaxed);
            p.mono.store(s.mono, Relaxed);
            p.routes.store(s.routes & crate::engine::ALL_BUSES, Relaxed);
            p.eq.apply(&s.eq);
            p.dynamics.apply(&s.dynamics);
            p.passion.apply(&s.passion);
        }
        for (i, (b, p)) in self.buses.iter().zip(&sh.buses).enumerate() {
            p.gain_db.store(clamp_db(b.gain_db));
            p.trim_db.store(clamp_trim(b.trim_db));
            p.pan.store(clamp_pan(b.pan));
            p.mute.store(b.mute, Relaxed);
            p.mono.store(b.mono, Relaxed);
            p.routes.store(b.routes & crate::engine::ALL_BUSES & !(1 << i), Relaxed);
            p.eq.apply(&b.eq);
            p.limit.store(b.limit_db);
        }
        sh.rec_links.store(self.recorder.links & ALL_LINKS, Relaxed);
    }

    /// Pull current mixer parameters back from the shared state.
    pub fn capture(&mut self, sh: &Shared) {
        for (s, p) in self.strips.iter_mut().zip(&sh.strips) {
            s.gain_db = p.gain_db.load();
            s.trim_db = p.trim_db.load();
            s.pan = p.pan.load();
            s.mute = p.mute.load(Relaxed);
            s.solo = p.solo.load(Relaxed);
            s.mono = p.mono.load(Relaxed);
            s.routes = p.routes.load(Relaxed);
            s.eq = p.eq.settings();
            s.dynamics = p.dynamics.settings();
            s.passion = p.passion.settings();
        }
        // only sends the engine can play: a saved file always loads again
        let sends = crate::engine::bus_graph(&sh.bus_routes(), &[0; NUM_BUSES]).0;
        for (i, (b, p)) in self.buses.iter_mut().zip(&sh.buses).enumerate() {
            b.gain_db = p.gain_db.load();
            b.trim_db = p.trim_db.load();
            b.pan = p.pan.load();
            b.mute = p.mute.load(Relaxed);
            b.mono = p.mono.load(Relaxed);
            b.routes = sends[i];
            b.eq = p.eq.settings();
            b.limit_db = p.limit.load();
        }
        self.recorder.links = sh.rec_links.load(Relaxed) & ALL_LINKS;
    }

    /// Where the config is kept: `bananasplit/bananasplit.ini` in the
    /// user's config folder.
    pub fn default_path() -> PathBuf {
        config_home().join("bananasplit").join("bananasplit.ini")
    }

    /// Where versions up to 2.4, still called vmix, kept the config.
    pub fn legacy_path() -> PathBuf {
        config_home().join("vmix").join("vmix.ini")
    }

    /// First start after the rename from vmix: if `path` does not exist yet
    /// and the old `legacy` file does, write its settings to `path`. The old
    /// file is left alone, so vmix 2.4 still starts with it. The old default
    /// JACK name "vmix" becomes "BananaSplit" (which renames the virtual
    /// cables too); a name the user picked is kept. Returns a note for the
    /// user when something was copied.
    ///
    /// # Errors
    /// [`ConfigError::Io`] when the old file cannot be read or the new one
    /// cannot be written; [`ConfigError::Parse`] when the old file is not a
    /// valid config.
    pub fn migrate_legacy(path: &Path, legacy: &Path) -> Result<Option<String>, ConfigError> {
        if path.exists() {
            return Ok(None);
        }
        let text = match std::fs::read_to_string(legacy) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(IoError::new(legacy, e).into()),
        };
        let mut cfg =
            Config::parse(&text).map_err(|source| ConfigError::Parse { path: legacy.to_path_buf(), source })?;
        let renamed = cfg.client_name == LEGACY_CLIENT_NAME;
        if renamed {
            cfg.client_name = Config::default().client_name;
        }
        cfg.save(path)?;
        let mut note = format!("copied the vmix settings from {} to {}", legacy.display(), path.display());
        if renamed {
            note.push_str(&format!(
                "; the virtual cables are now called {}-In1 … and {}-Out-B1 …, so pick them again in your apps",
                cfg.client_name, cfg.client_name
            ));
        }
        Ok(Some(note))
    }

    /// Load from `path`; if it does not exist, write the defaults there.
    ///
    /// # Errors
    /// [`ConfigError::Io`] when the file cannot be read (or the defaults
    /// cannot be written); [`ConfigError::Parse`] when it is not a valid
    /// config.
    pub fn load_or_create(path: &Path) -> Result<Config, ConfigError> {
        match std::fs::read_to_string(path) {
            Ok(text) => Config::parse_file(path, &text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let cfg = Config::default();
                cfg.save(path)?;
                Ok(cfg)
            }
            Err(e) => Err(IoError::new(path, e).into()),
        }
    }

    /// Load from `path`, or the defaults if it does not exist. Never writes.
    ///
    /// # Errors
    /// [`ConfigError::Io`] when the file exists but cannot be read;
    /// [`ConfigError::Parse`] when it is not a valid config.
    pub fn load_or_default(path: &Path) -> Result<Config, ConfigError> {
        match std::fs::read_to_string(path) {
            Ok(text) => Config::parse_file(path, &text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(IoError::new(path, e).into()),
        }
    }

    /// [`Config::parse`] for the text of `path`, naming the file in the error.
    fn parse_file(path: &Path, text: &str) -> Result<Config, ConfigError> {
        Config::parse(text).map_err(|source| ConfigError::Parse { path: path.to_path_buf(), source })
    }

    /// Atomic save (write temp file, then rename).
    ///
    /// # Errors
    /// [`ConfigError::Io`] when the folder cannot be created or the file
    /// cannot be written.
    pub fn save(&self, path: &Path) -> Result<(), ConfigError> {
        if let Some(dir) = path.parent()
            && !dir.as_os_str().is_empty()
        {
            std::fs::create_dir_all(dir).map_err(|e| IoError::new(dir, e))?;
        }
        Ok(write_replacing(path, &self.to_ini())?)
    }
}

/// Write `text` to `path` all at once: into a temporary file next to it,
/// renamed over it. A symlink (a config kept with the dotfiles) stays a
/// link, and the file it points at is written; the file keeps its
/// permissions (`chmod 600`).
///
/// # Errors
/// The temporary file cannot be written, or cannot be renamed over `path`.
pub fn write_replacing(path: &Path, text: &str) -> Result<(), IoError> {
    let target = real_file(path);
    let mut tmp = target.clone().into_os_string();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    // Written and synced before the rename, so a power cut cannot leave the
    // new name pointing at an empty file; a failed write (a full disk) leaves
    // no `.tmp` file behind.
    let written = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        std::io::Write::write_all(&mut f, text.as_bytes())?;
        f.sync_all()
    })();
    if let Err(e) = written {
        // lint-allow(drop-call-result): best effort cleanup, the write error is returned
        let _ = std::fs::remove_file(&tmp);
        return Err(IoError::new(&tmp, e));
    }
    if let Ok(m) = std::fs::metadata(&target) {
        // lint-allow(drop-call-result): keeping the old permissions is best effort
        let _ = std::fs::set_permissions(&tmp, m.permissions());
    }
    std::fs::rename(&tmp, &target).map_err(|e| {
        // lint-allow(drop-call-result): best effort cleanup, the rename error is returned
        let _ = std::fs::remove_file(&tmp);
        IoError::new(&target, e)
    })
}

/// The file `path` names, through symlinks (also one whose file does not
/// exist yet).
fn real_file(path: &Path) -> PathBuf {
    let mut p = path.to_path_buf();
    for _ in 0..16 {
        match std::fs::read_link(&p) {
            Ok(to) => p = if to.is_absolute() { to } else { p.parent().unwrap_or(Path::new("")).join(to) },
            Err(_) => break,
        }
    }
    p
}

/// The JACK name vmix (this program before 2.5) used by default.
pub const LEGACY_CLIENT_NAME: &str = "vmix";

/// Where the `bananasplit` config folder goes: on Linux `$XDG_CONFIG_HOME`,
/// else `~/.config`.
#[cfg(not(any(windows, target_os = "macos")))]
fn config_home() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// `%APPDATA%` on Windows (the folder gets `bananasplit`).
#[cfg(windows)]
fn config_home() -> PathBuf {
    std::env::var_os("APPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join("AppData").join("Roaming")))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// `~/Library/Application Support` on macOS (the folder gets `bananasplit`).
#[cfg(target_os = "macos")]
fn config_home() -> PathBuf {
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(|h| PathBuf::from(h).join("Library").join("Application Support"))
        .unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(test)]
mod tests {

    #[cfg(unix)]
    #[test]
    fn saving_keeps_a_symlink_and_the_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let scratch = crate::scratch::Scratch::new("cfg-link");
        let d = scratch.path();
        std::fs::create_dir_all(d.join("dotfiles")).unwrap();
        std::fs::create_dir_all(d.join("cfg")).unwrap();
        let real = d.join("dotfiles/bananasplit.ini");
        let link = d.join("cfg/bananasplit.ini");
        let mut c = Config::default();
        c.save(&real).unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::os::unix::fs::symlink("../dotfiles/bananasplit.ini", &link).unwrap();
        c.strips[0].name = "Saved through the link".into();
        c.save(&link).unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink(), "still a link");
        assert_eq!(Config::load_or_default(&real).unwrap().strips[0].name, "Saved through the link");
        assert_eq!(std::fs::metadata(&real).unwrap().permissions().mode() & 0o777, 0o600);
        // a link whose file is not there yet: the file is made where it points
        std::fs::remove_file(&real).unwrap();
        c.save(&link).unwrap();
        assert!(real.is_file() && std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert!(!d.join("cfg/bananasplit.ini.tmp").exists() && !d.join("dotfiles/bananasplit.ini.tmp").exists());
    }

    #[test]
    fn automatic_updates_are_off_unless_switched_on() {
        assert!(!Config::default().gui.auto_update);
        assert!(!Config::parse("[gui]\ntheme = dark\n").unwrap().gui.auto_update);
        let mut c = Config::default();
        c.gui.auto_update = true;
        let text = c.to_ini();
        assert!(text.contains("\nscene = \nauto_update = true\n"), "{text}");
        assert_eq!(Config::parse(&text).unwrap(), c);
        assert!(!Config::parse("[gui]\nauto_update = off\n").unwrap().gui.auto_update);
        assert!(Config::parse("[gui]\nauto_update = sometimes\n").is_err());
    }

    #[test]
    fn a_file_with_a_byte_order_mark_loads() {
        let c = Config::parse("\u{feff}[global]\nbuffer_size = 256\n").unwrap();
        assert_eq!(c.buffer_size, 256);
    }

    #[test]
    fn a_comment_after_a_value_is_explained() {
        let e = Config::parse("[global]\nbuffer_size = 128   # period\n").unwrap_err();
        assert!(e.msg.contains("a comment goes on a line of its own"), "{e:?}");
        let e = Config::parse("[vban.in1]   # incoming\n").unwrap_err();
        assert!(e.msg.contains("a comment goes on a line of its own"), "{e:?}");
        // a name may contain '#'
        assert_eq!(Config::parse("[strip1]\nname = Mic #2\n").unwrap().strips[0].name, "Mic #2");
        let e = Config::parse("[global]\nbuffer_size = 12x\n").unwrap_err();
        assert!(!e.msg.contains("comment"), "{e:?}");
    }
    use super::*;
    use crate::engine::{B1, B2};

    #[test]
    fn default_round_trips() {
        let c = Config::default();
        assert_eq!(Config::parse(&c.to_ini()).unwrap(), c);
    }

    #[test]
    #[expect(clippy::field_reassign_with_default, reason = "changes one field at a time, as the app does")]
    fn modified_round_trips() {
        let mut c = Config::default();
        c.client_name = "mix_2".into();
        c.buffer_size = 64;
        c.strips[4].gain_db = -12.5;
        c.strips[4].routes = 0b10101;
        c.strips[4].connect = vec!["^Firefox:output_F[LR]$".into(), "a{1,2}".into()];
        c.strips[0].connect.clear();
        c.buses[2].mono = true;
        c.buses[2].connect = vec!["^USB Audio:playback_F[LR]$".into()];
        c.recorder.folder = "/srv/rec dir/BananaSplit".into();
        c.recorder.format = Format::Wav32f;
        c.recorder.mode = Mode::Multi;
        c.recorder.links = 0b110_0010_0001;
        assert_eq!(Config::parse(&c.to_ini()).unwrap(), c);
        c.recorder.links = 0;
        assert_eq!(Config::parse(&c.to_ini()).unwrap(), c);
        // EQ
        c.strips[0].eq.on = true;
        c.strips[0].eq.bands[0] = Band { on: true, kind: crate::eq::Kind::LowCut, freq: 80.0, gain_db: 0.0, q: 0.71 };
        c.strips[0].eq.bands[4].gain_db = 3.5;
        c.buses[1].eq.bands[5] = Band { on: false, ..c.buses[1].eq.bands[5] };
        c.buses[B2].eq.on = true;
        assert_eq!(Config::parse(&c.to_ini()).unwrap(), c);
        // VBAN
        c.vban.enabled = true;
        c.vban.port = 6990;
        c.vban.ins[0] = vban::InStream {
            on: true,
            name: "Voicemeeter Out".into(),
            from: FromAddr::Ip([192, 168, 1, 20].into()),
            strip: 3,
            buffer_ms: 0,
        };
        c.vban.ins[7].from = FromAddr::Any;
        c.vban.outs[2] = vban::OutStream {
            on: true,
            name: "Mix".into(),
            to: Some([192, 168, 1, 255].into()),
            port: 6981,
            source: 0,
            format: SampleFormat::F32,
            channels: 1,
        };
        c.vban.outs[3].to = Some([10, 0, 0, 1].into());
        let text = c.to_ini();
        assert_eq!(Config::parse(&text).unwrap(), c);
        assert_eq!(text.matches("\n[vban.").count(), 4, "only streams that differ from the defaults are written");
    }

    #[test]
    fn input_gain_pan_player_and_gui() {
        let mut c = Config::default();
        c.strips[1].trim_db = 6.5;
        c.strips[1].pan = -0.35;
        c.buses[B2].trim_db = -24.0;
        c.buses[B2].pan = 1.0;
        c.recorder.play_to = 1 | 1 << B1;
        c.gui = GuiConfig {
            theme: Theme::Auto,
            look: Look::Classic,
            close_to_tray: false,
            zoom: 1.25,
            window: Some((1600, 900)),
            scene: "Live Room 06".into(),
            auto_update: false,
            listen: None,
            sky_autopause: true,
            device_levels: false,
        };
        let text = c.to_ini();
        assert_eq!(Config::parse(&text).unwrap(), c);
        assert!(text.contains(
            "\n[gui]\ntheme = auto\nclose_to_tray = false\nzoom = 1.25\nwindow = 1600x900\nscene = Live Room 06\n"
        ));
        // Classic is not written (older versions refuse unknown keys); another look is
        c.gui.look = Look::Console;
        let text = c.to_ini();
        assert_eq!(Config::parse(&text).unwrap(), c);
        assert!(text.contains("\n[gui]\ntheme = auto\nlook = console\nclose_to_tray = false\n"));
        let mut m = c.clone();
        m.gui.look = Look::MilkyWay;
        assert!(m.to_ini().contains("\nlook = milkyway\n"));
        assert_eq!(Config::parse(&m.to_ini()).unwrap(), m);
        assert_eq!(Look::parse(" Milkyway ").unwrap(), Look::MilkyWay);
        assert_eq!(Look::parse("StinkyWay").unwrap(), Look::Other("stinkyway".into()));
        for bad in ["", "-x", "a b", "a/b", "a\"b", &"x".repeat(33)] {
            assert!(Look::parse(bad).is_err(), "{bad:?}");
        }
        m.gui.look = Look::Other("stinkyway".into());
        assert!(m.to_ini().contains("\nlook = stinkyway\n"));
        assert_eq!(Config::parse(&m.to_ini()).unwrap(), m);
        assert!(!text.contains("auto_update"), "off (the default) is not written: an older BananaSplit reads the file");
        assert!(!text.contains("listen"), "not asked yet: not written");
        assert!(
            !text.contains("sky_autopause"),
            "on (the default) is not written: an older BananaSplit reads the file"
        );
        let mut s = c.clone();
        s.gui.sky_autopause = false;
        assert!(s.to_ini().contains("\nsky_autopause = false\n"));
        assert_eq!(Config::parse(&s.to_ini()).unwrap(), s);
        // the device the user listens on: kept as written, "" = none chosen
        for l in ["Starship/Matisse HD Audio Controller Analog Stereo", ""] {
            let mut d = c.clone();
            d.gui.listen = Some(l.into());
            let t = d.to_ini();
            assert!(t.contains(&format!("\nlisten = {l}\n")) || (l.is_empty() && t.contains("\nlisten =")), "{t}");
            assert_eq!(Config::parse(&t).unwrap().gui.listen.as_deref(), Some(l));
        }
        assert_eq!(Config::parse("[gui]\nwindow =\n").unwrap().gui.window, None);
        assert!(Config::parse("[gui]\nwindow = 10x10\n").is_err());
        assert!(text.contains("play_to = V1,B1\n"));
        // clamped and rounded like the GUI does it
        let c = Config::parse("[strip1]\ntrim_db = 99\npan = -3\n[bus.A2]\ntrim_db = 3.04\npan = 0.123\n").unwrap();
        assert_eq!((c.strips[0].trim_db, c.strips[0].pan), (crate::engine::MAX_TRIM_DB, -1.0));
        assert_eq!((c.buses[1].trim_db, c.buses[1].pan), (3.0, 0.12));
        for bad in [
            "[strip1]\npan = left\n",
            "[strip1]\ntrim_db = nan\n",
            "[gui]\ntheme = blue\n",
            "[gui]\nlook = fancy theme\n",
            "[gui]\nzoom = 3\n",
            "[gui]\nzoom = x\n",
            "[gui]\nscene = ../x\n",
            "[gui]\nwidth = 3\n",
            "[recorder]\nplay_to = C1\n",
        ] {
            assert!(Config::parse(bad).is_err(), "{bad}");
        }
        // a 2.5 config (none of these keys) loads with the defaults
        let old = Config::parse("[global]\nclient_name = BananaSplit\n[strip1]\ngain_db = -3\n").unwrap();
        assert_eq!((old.strips[0].trim_db, old.strips[0].pan, old.recorder.play_to), (0.0, 0.0, 1));
        assert_eq!(old.gui, GuiConfig::default());
        assert_eq!(GuiConfig::default().theme, Theme::Dark);
        // apply / capture carry them
        let sh = Shared::new();
        let mut c = Config::default();
        c.strips[5].trim_db = -4.5;
        c.buses[0].pan = -0.5;
        c.apply(&sh);
        assert_eq!((sh.strips[5].trim_db.load(), sh.buses[0].pan.load()), (-4.5, -0.5));
        let mut d = Config::default();
        d.capture(&sh);
        assert_eq!(c, d);
    }

    #[test]
    fn gate_and_compressor_round_trip() {
        use crate::dynamics::{C_MAKEUP, C_RATIO, G_HOLD, G_THRESHOLD};
        let mut c = Config::default();
        assert_eq!(c.to_ini().matches("\ngate = ").count(), 0);
        c.strips[0].dynamics.gate_on = true;
        c.strips[0].dynamics.gate[G_THRESHOLD] = -35.5;
        c.strips[0].dynamics.gate[G_HOLD] = 250.0;
        c.strips[3].dynamics.comp_on = true;
        c.strips[3].dynamics.comp[C_RATIO] = 8.0;
        c.strips[3].dynamics.comp[C_MAKEUP] = 4.5;
        let text = c.to_ini();
        assert_eq!(Config::parse(&text).unwrap(), c);
        assert!(text.contains("\ngate = on\ngate_threshold = -35.5\ngate_hold = 250\n"), "{text}");
        assert!(text.contains("\ncomp = on\ncomp_ratio = 8\ncomp_makeup = 4.5\n"), "{text}");
        assert_eq!(
            text.matches("\ngate = ").count() + text.matches("\ncomp = ").count(),
            2,
            "defaults are not written"
        );
        // pushed into the mixer and read back
        let sh = crate::engine::Shared::new();
        c.apply(&sh);
        assert!(sh.strips[0].dynamics.gate_on.load(Relaxed));
        let mut back = Config::default();
        back.capture(&sh);
        assert_eq!(back.strips[3].dynamics, c.strips[3].dynamics);
        // errors name the key and the line
        let e = Config::parse("[strip1]\ncomp_ratio = 50\n").unwrap_err();
        assert!(e.line == 2 && e.msg.contains("comp_ratio") && e.msg.contains("out of range"), "{e}");
        assert!(Config::parse("[strip1]\ngate = maybe\n").is_err());
        assert!(Config::parse("[bus.A1]\ngate = on\n").unwrap_err().msg.contains("gate"), "strips only");
    }

    #[test]
    fn duck_and_clipguard_round_trip() {
        use crate::dynamics::{CG_CEILING, K_DEPTH, K_KEY};
        let mut c = Config::default();
        assert!(
            !c.to_ini().contains("\nduck = ") && !c.to_ini().contains("\nclipguard = "),
            "defaults are not written"
        );
        c.strips[1].dynamics.duck_on = true;
        c.strips[1].dynamics.duck[K_KEY] = 1.0;
        c.strips[1].dynamics.duck[K_DEPTH] = -20.0;
        c.strips[0].dynamics.guard_on = true;
        c.strips[0].dynamics.guard[CG_CEILING] = -3.0;
        let text = c.to_ini();
        assert!(text.contains("\nduck = on\nduck_depth = -20\n"), "{text}");
        assert!(text.contains("\nclipguard = on\nclipguard_ceiling = -3\n"), "{text}");
        let back = Config::parse(&text).unwrap();
        assert_eq!(back.strips[1].dynamics, c.strips[1].dynamics);
        assert_eq!(back.strips[0].dynamics, c.strips[0].dynamics);
        assert!(Config::parse("[strip1]\nduck_key = 9\n").unwrap_err().msg.contains("out of range"));
        assert_eq!(Config::parse("[strip1]\nduck_key = 2.6\n").unwrap().strips[0].dynamics.duck[K_KEY], 3.0);
        assert!(Config::parse("[strip1]\nclipguard_ceiling = 1\n").unwrap_err().msg.contains("out of range"));
    }

    #[test]
    fn hum_and_denoise_round_trip() {
        let mut c = Config::default();
        assert!(!c.to_ini().contains("\nhum = ") && !c.to_ini().contains("\ndenoise = "), "defaults are not written");
        c.strips[0].dynamics.hum = 50;
        c.strips[0].dynamics.denoise_on = true;
        c.strips[0].dynamics.denoise[crate::dynamics::D_AMOUNT] = 85.0;
        c.strips[2].dynamics.hum = 60;
        let text = c.to_ini();
        assert_eq!(Config::parse(&text).unwrap(), c);
        assert!(text.contains("\nhum = 50\ndenoise = on\ndenoise_amount = 85\n"), "{text}");
        let sh = crate::engine::Shared::new();
        c.apply(&sh);
        let mut back = Config::default();
        back.capture(&sh);
        assert_eq!(back.strips[0].dynamics, c.strips[0].dynamics);
        assert_eq!(back.strips[2].dynamics.hum, 60);
        assert!(Config::parse("[strip1]\nhum = 55\n").unwrap_err().msg.contains("hum"));
        assert!(Config::parse("[strip1]\nhum = off\n").is_ok());
        assert!(Config::parse("[strip1]\ndenoise_amount = 101\n").unwrap_err().msg.contains("out of range"));
    }

    #[test]
    fn passion_round_trip() {
        let mut c = Config::default();
        assert!(!c.to_ini().contains("\npassion = "), "the default is not written");
        c.strips[1].passion = PassionSettings { on: true, x: -0.3, y: 0.45 };
        let text = c.to_ini();
        assert!(text.contains("\npassion = on -0.30 0.45\n"), "{text}");
        assert_eq!(Config::parse(&text).unwrap(), c);
        let sh = crate::engine::Shared::new();
        c.apply(&sh);
        let mut back = Config::default();
        back.capture(&sh);
        assert_eq!(back.strips[1].passion, c.strips[1].passion);
        assert!(Config::parse("[strip1]\npassion = on 1\n").unwrap_err().msg.contains("passion"));
    }

    #[test]
    fn eq_and_vban_errors() {
        let e = Config::parse("[strip2]\neq7 = bell 1000 0 1\n").unwrap_err();
        assert!(e.line == 2 && e.msg.contains("eq7"), "{e}");
        assert!(Config::parse("[bus.A1]\neq1 = bell 1000 0\n").is_err());
        assert!(Config::parse("[bus.A1]\neq = maybe\n").is_err());
        assert!(Config::parse("[strip1]\neqx = 1\n").unwrap_err().msg.contains("eqx"));
        let c = Config::parse("[strip3]\neq = on\neq2 = notch 50 0 10\n").unwrap();
        assert!(c.strips[2].eq.on && c.strips[2].eq.bands[1].kind == crate::eq::Kind::Notch);
        assert_eq!(Config::parse("[vban.in9]\n").unwrap_err().line, 1);
        assert!(Config::parse("[vban.out0]\n").is_err());
        assert!(Config::parse("[vban]\nport = 0\n").is_err());
        assert!(Config::parse("[vban.in1]\nname = 0123456789abcdefg\n").is_err());
        assert!(Config::parse("[vban.in1]\nfrom = 192.168.1.300\n").is_err());
        assert!(Config::parse("[vban.in1]\nstrip = 9\n").is_err());
        assert!(Config::parse("[vban.in1]\nbuffer_ms = 500\n").is_err());
        assert!(Config::parse("[vban.out1]\nsource = B4\n").is_err());
        assert!(Config::parse("[vban.out1]\nformat = mp3\n").is_err());
        assert!(Config::parse("[vban.out1]\nchannels = 8\n").is_err());
        assert!(Config::parse("[vban.out1]\nto = any\n").is_err());
        assert!(Config::parse("[vban.out1]\nvolume = 1\n").unwrap_err().msg.contains("volume"));
        let c = Config::parse(
            "[VBAN]\nenabled = yes\n[vban.IN2]\non = 1\nfrom = any\n[vban.out8]\nsource = a2\nformat = 24\n",
        )
        .unwrap();
        assert!(c.vban.enabled && c.vban.ins[1].on && c.vban.ins[1].from == FromAddr::Any);
        assert_eq!((c.vban.outs[7].source, c.vban.outs[7].format), (NUM_STRIPS + 1, SampleFormat::I24));
        // older files (no EQ, no [vban]) load with the defaults
        let old = Config::parse("[global]\nclient_name = BananaSplit\n[strip1]\nname = Mic\n").unwrap();
        assert_eq!((&old.strips[0].eq, &old.vban), (&EqSettings::default(), &VbanConfig::default()));
    }

    #[test]
    fn recorder_section() {
        // a config written before the recorder existed still loads
        let old = "[global]\nclient_name = BananaSplit\n[strip1]\nname = Mic\n";
        assert_eq!(Config::parse(old).unwrap().recorder, RecorderConfig::default());
        let c = Config::parse("[Recorder]\nfolder = ~/rec\nformat = wav16\nmode = multi\nlinks = 2, b1\n").unwrap();
        assert_eq!(c.recorder.folder, "~/rec");
        assert_eq!(c.recorder.format, Format::Wav16);
        assert_eq!(c.recorder.mode, Mode::Multi);
        assert_eq!(c.recorder.links, 0b10 | 1 << (NUM_STRIPS + B1));
        let e = Config::parse("[recorder]\nformat = flac\n").unwrap_err();
        assert_eq!(e.line, 2);
        let c = Config::parse("[recorder]\nformat = mp3\nbitrate = 192\n").unwrap();
        assert_eq!((c.recorder.format, c.recorder.kbps), (Format::Mp3, 192));
        let e = Config::parse("[recorder]\nformat = mp3\nbitrate = 300\n").unwrap_err();
        assert!(e.line == 3 && e.msg.contains("300"), "{e:?}");
        assert!(Config::parse("[recorder]\nmode = stereo\n").is_err());
        assert!(Config::parse("[recorder]\nlinks = 1,C9\n").unwrap_err().msg.contains("C9"));
        assert!(Config::parse("[recorder]\nfolder =\n").is_err());
        assert!(Config::parse("[recorder]\ngain = 1\n").unwrap_err().msg.contains("gain"));
    }

    /// 2.8.3 and older wrote `format = wav24`, their default, into every
    /// config: those record MP3 now. A format chosen since (saved with a
    /// bitrate), or 16-bit or 32-bit float, stays.
    #[test]
    fn old_default_wav24_becomes_mp3() {
        let users = "[recorder]\n# links: 1-6 = strips, A1-A3 / B1-B2 = buses; mode = mix | multi\n\
                     folder = /media/x/voicerecs\nformat = wav24\nmode = mix\nlinks = B2\nplay_to = A1\n";
        let c = Config::parse(users).unwrap();
        assert_eq!((c.recorder.format, c.recorder.kbps), (Format::Mp3, 320));
        assert_eq!(c.recorder.links, 1 << (NUM_STRIPS + B2));
        for (text, want) in [
            ("[recorder]\nformat = wav24\nsplit = 60\n", Format::Mp3),
            ("[recorder]\nformat = wav24\nbitrate = 320\n", Format::Wav24),
            ("[recorder]\nformat = wav16\n", Format::Wav16),
            ("[recorder]\nformat = wav32f\n", Format::Wav32f),
            ("[recorder]\nfolder = ~/x\n", Format::Mp3),
        ] {
            assert_eq!(Config::parse(text).unwrap().recorder.format, want, "{text:?}");
        }
        // a 24-bit choice saved by this version survives a save and load
        let mut c = Config::default();
        c.recorder.format = Format::Wav24;
        c.recorder.kbps = 256;
        let back = Config::parse(&c.to_ini()).unwrap();
        assert_eq!((back.recorder.format, back.recorder.kbps), (Format::Wav24, 256));
        assert_eq!(Config::parse(&Config::default().to_ini()).unwrap().recorder.format, Format::Mp3);
    }

    #[test]
    fn a_buffer_size_is_automatic_or_a_power_of_two_in_range() {
        for n in [0, 16, 128, 512, 8192] {
            assert!(valid_buffer_size(n), "{n}");
        }
        for n in [1, 15, 17, 100, 16384] {
            assert!(!valid_buffer_size(n), "{n}");
        }
    }

    #[test]
    fn strict_errors_have_line_numbers() {
        let e = Config::parse("[global]\nbuffer_size = 100\n").unwrap_err();
        assert_eq!(e.line, 2);
        let e = Config::parse("[strip9]\n").unwrap_err();
        assert_eq!(e.line, 1);
        let e = Config::parse("[strip1]\nroutes = A1,C3\n").unwrap_err();
        assert!(e.msg.contains("C3"));
        let e = Config::parse("[bus.A1]\nvolume = 3\n").unwrap_err();
        assert!(e.msg.contains("volume"));
        assert!(Config::parse("gain_db = 1\n").is_err());
        assert!(Config::parse("[global]\nclient_name = bad name\n").is_err());
        assert!(Config::parse("[strip1]\ngain_db = inf\n").is_err());
        let e = Config::parse("[strip1]\nconnect = @defualt\n").unwrap_err();
        assert!(e.line == 2 && e.msg.contains("@defualt"), "{e}");
        assert!(Config::parse("[bus.A2]\nconnect = @mic\n").is_err());
    }

    #[test]
    fn connect_keywords() {
        let c = Config::parse("[strip1]\nconnect = @physical\nconnect = @default\n[bus.A1]\nconnect = @physical\n")
            .unwrap();
        assert_eq!(c.strips[0].connect, [PHYSICAL, DEFAULT_DEVICE]);
        assert_eq!(c.buses[0].connect, [PHYSICAL]);
        // the default config picks the desktop's default devices: the mic
        // on strip 1, the output on B2 (system out); V1-V3 have none
        let d = Config::default();
        assert_eq!(d.strips[0].connect, [DEFAULT_DEVICE]);
        assert_eq!(d.buses[B2].connect, [DEFAULT_DEVICE]);
        assert!(d.buses[..3].iter().all(|b| b.connect.is_empty() && b.routes == 0));
    }

    /// A file written by 2.8.24 (bus sections and every bus name in the old
    /// A1-A3 form) loads to exactly what the same file says with V1-V3, and
    /// keeps its own devices, sends and cables: the new defaults (B2 on the
    /// default output, no device on V1) change nothing in it.
    #[test]
    fn a_bus_named_by_its_old_id_takes_the_new_one() {
        let c =
            Config::parse("[bus.A3]\nname = A3\n[bus.A1]\nname = Speakers\n[bus.A2]\nname = a2\n[bus.B1]\nname = B1\n")
                .unwrap();
        assert_eq!(c.buses[2].name, "V3");
        assert_eq!(c.buses[1].name, "V2", "any case");
        assert_eq!(c.buses[0].name, "Speakers", "a real name stays");
        assert_eq!(c.buses[B1].name, "B1", "B buses keep their IDs");
        // named A1 by the user since 2.8.25: the name stays, also through a save
        let mut c = Config::default();
        c.buses[0].name = "A1".into();
        c.buses[2].name = "a3".into();
        let back = Config::parse(&c.to_ini()).unwrap();
        assert_eq!((back.buses[0].name.as_str(), back.buses[2].name.as_str()), ("A1", "a3"));
    }

    #[test]
    fn a_2_8_24_file_loads_unchanged() {
        let old = "[strip1]\nname = Mic\nroutes = B1\nconnect = @default\n\
                   [strip2]\nname = Discord\nroutes = A1\nconnect =\n\
                   [strip5]\nname = Music\nroutes = A1,A3\nconnect =\n\
                   [bus.A1]\nname = Speakers\nconnect = @default\ncable = on\n\
                   [bus.A2]\nname = Headphones\nroutes = B1\nconnect =\n\
                   [bus.A3]\nname = Spare\nconnect =\n\
                   [bus.B1]\nname = Virtual B1\nroutes = A3\nconnect =\n\
                   [bus.B2]\nname = Virtual B2\nconnect =\n\
                   [recorder]\nlinks = 1,A1,B2\nplay_to = A2\n\
                   [vban.out1]\nsource = A3\n";
        let new = old.replace("A1", "V1").replace("A2", "V2").replace("A3", "V3");
        let (a, b) = (Config::parse(old).unwrap(), Config::parse(&new).unwrap());
        assert_eq!(a, b);
        assert_eq!(a.strips[1].routes, 0b00001);
        assert_eq!(a.strips[4].routes, 0b00101);
        assert_eq!(a.buses.each_ref().map(|b| b.routes), [0, 1 << B1, 0, 0, 0, 0b00100, 0, 0]);
        assert_eq!(
            a.buses.each_ref().map(|b| b.cable),
            [true, false, false, false, false, true, true, true],
            "B2 keeps its cable by default"
        );
        assert_eq!(a.buses[0].connect, [DEFAULT_DEVICE]);
        assert!(a.buses[B2].connect.is_empty(), "B2 keeps no device: the file says so");
        assert_eq!((a.recorder.links, a.recorder.play_to), (1 | 1 << NUM_STRIPS | 1 << (NUM_STRIPS + B2), 0b00010));
        assert_eq!(a.vban.outs[0].source, NUM_STRIPS + 2);
        // and it is saved with the new names, which load back the same
        let text = a.to_ini();
        assert!(
            text.contains("[bus.V1]\n") && !text.contains("[bus.A1]") && text.contains("routes = V1,V3\n"),
            "{text}"
        );
        assert_eq!(Config::parse(&text).unwrap(), a);
    }

    #[test]
    fn the_layout_and_its_channels_are_written_only_when_used() {
        // the classic layout writes what 2.9.33 wrote: no new key, no new section
        let c = Config::default();
        let text = c.to_ini();
        for new in ["strips =", "v_buses", "b_buses", "[strip7]", "[strip8]", "[bus.V4]", "[bus.V5]", "[bus.B3]"] {
            assert!(!text.contains(new), "{new} in\n{text}");
        }
        assert_eq!(text.matches("\n[strip").count() + text.matches("\n[bus.").count(), 11);
        // Potato size: every channel, and back
        let mut big = c.clone();
        big.layout = Layout::MAX;
        big.strips[7].name = "Synth".into();
        big.buses[4].routes = 1 << B2; // V5 -> B2
        big.buses[7].connect = vec!["@physical".into()];
        let text = big.to_ini();
        assert!(text.contains("strips = 8\nv_buses = 5\nb_buses = 3\n"), "{text}");
        assert!(text.contains("[strip8]\nname = Synth\n") && text.contains("[bus.V5]") && text.contains("[bus.B3]"));
        assert_eq!(Config::parse(&text).unwrap(), big);
        // fewer strips: strip 6 and V3 stay written (2.9.33 reads them), strip 7 not
        let mut small = c.clone();
        small.layout = Layout { strips: 4, v: 1, b: 2 };
        let text = small.to_ini();
        assert!(text.contains("strips = 4\nv_buses = 1\n") && !text.contains("b_buses"), "{text}");
        assert!(text.contains("[strip6]") && text.contains("[bus.V3]") && !text.contains("[strip7]"));
        assert_eq!(Config::parse(&text).unwrap(), small);
        for bad in
            ["strips = 0", "strips = 9", "v_buses = 0", "v_buses = 6", "b_buses = 1", "b_buses = 4", "strips = x"]
        {
            assert!(Config::parse(&format!("[global]\n{bad}\n")).is_err(), "{bad}");
        }
    }

    #[test]
    fn load_or_default_never_writes() {
        let scratch = crate::scratch::Scratch::new("cfg-nowrite");
        let path = scratch.join("sub").join("bananasplit.ini");
        assert_eq!(Config::load_or_default(&path).unwrap(), Config::default());
        assert!(!path.exists() && !path.parent().unwrap().exists());
    }

    #[test]
    fn bus_sends_and_cables() {
        let mut c = Config::default();
        assert_eq!(
            c.buses.iter().map(|b| b.cable).collect::<Vec<_>>(),
            [false, false, false, false, false, true, true, true]
        );
        assert!(c.strips.iter().all(|s| s.cable));
        let text = c.to_ini();
        assert!(
            !text.contains("\ncable =")
                && !text.contains(
                    "[bus.V1]\nname = Monitor\ngain_db = 0\ntrim_db = 0\npan = 0\nmute = false\nmono = false\nroutes"
                ),
            "defaults are not written (2.6 can read the file)"
        );
        c.buses[B1].routes = 0b00001; // B1 -> A1
        c.buses[B2].routes = 1 << B1; // B2 -> B1
        c.buses[0].cable = true;
        c.buses[B2].cable = false;
        c.strips[2].cable = false;
        let text = c.to_ini();
        assert!(text.contains("routes = V1\nconnect =\n") && text.contains("cable = off"), "{text}");
        assert_eq!(Config::parse(&text).unwrap(), c);
        // apply / capture
        let sh = Shared::new();
        c.apply(&sh);
        assert_eq!(sh.bus_routes(), [0, 0, 0, 0, 0, 0b00001, 1 << B1, 0]);
        let mut d = Config::default();
        d.capture(&sh);
        assert_eq!(d.buses[B1].routes, 0b00001);
        // errors: itself, a loop (pointing at the line that closes it), a bad id
        assert!(Config::parse("[bus.A2]\nroutes = A2\n").unwrap_err().msg.contains("itself"));
        let e = Config::parse("[bus.A1]\nroutes = B1\n[bus.B1]\nroutes = B2\n[bus.B2]\nroutes = A1\n").unwrap_err();
        assert!(e.msg.contains("loop") && e.line == 2, "{e}");
        assert!(Config::parse("[bus.A1]\nroutes = C1\n").is_err());
        assert!(Config::parse("[bus.A1]\ncable = maybe\n").is_err());
        assert!(Config::parse("[strip1]\ncable = off\n").is_ok_and(|c| !c.strips[0].cable));
    }

    #[test]
    fn gains_are_clamped_and_routes_parse() {
        let c = Config::parse("[strip2]\ngain_db = 99\nroutes = b2, a1 ,none\n").unwrap();
        assert_eq!(c.strips[1].gain_db, crate::engine::MAX_GAIN_DB);
        assert_eq!(c.strips[1].routes, 1 << B2 | 1);
        assert_eq!(parse_routes("").unwrap(), 0);
        assert_eq!(format_routes(0), "none");
    }

    #[test]
    fn apply_and_capture() {
        let sh = Shared::new();
        let mut c = Config::default();
        c.strips[3].gain_db = -3.0;
        c.strips[3].solo = true;
        c.buses[B2].mute = true;
        c.recorder.links = 0b100_0000_1000;
        c.strips[1].eq.on = true;
        c.strips[1].eq.bands[3].gain_db = -6.0;
        c.buses[2].eq.bands[0].kind = crate::eq::Kind::LowCut;
        c.buses[B1].limit_db = -6.5;
        c.apply(&sh);
        assert_eq!(sh.buses[B1].limit.load(), -6.5);
        assert_eq!(sh.rec_links.load(Relaxed), 0b100_0000_1000);
        let mut d = Config::default();
        d.capture(&sh);
        assert_eq!(c, d);
    }

    #[test]
    fn bus_limit_round_trip() {
        let mut c = Config::default();
        assert!(c.buses.iter().all(|b| b.limit_db == LIMIT_OFF_DB));
        // off writes nothing (older versions can still read the file)
        assert!(!c.to_ini().contains("limit_db"));
        c.buses[1].limit_db = -12.0;
        let text = c.to_ini();
        assert_eq!(text.matches("limit_db = ").count(), 1);
        assert_eq!(Config::parse(&text).unwrap(), c);
        let p = Config::parse("[bus.B1]\nlimit_db = -99\n[bus.V2]\nlimit_db = off\n").unwrap();
        assert_eq!((p.buses[B1].limit_db, p.buses[1].limit_db), (crate::limiter::LIMIT_MIN_DB, LIMIT_OFF_DB));
        assert!(Config::parse("[bus.B1]\nlimit_db = loud\n").is_err());
        assert!(Config::parse("[strip1]\nlimit_db = -6\n").is_err());
    }

    #[test]
    fn save_and_load() {
        let scratch = crate::scratch::Scratch::new("cfg-save");
        let path = scratch.join("sub").join("bananasplit.ini");
        let c = Config::load_or_create(&path).unwrap();
        assert_eq!(c, Config::default());
        let mut c2 = c.clone();
        c2.strips[0].name = "Voice".into();
        c2.save(&path).unwrap();
        assert_eq!(Config::load_or_create(&path).unwrap(), c2);
    }

    /// A write that fails half way (here: /dev/full, "no space left") leaves
    /// neither a `.tmp` file nor a changed target; a good write leaves none either.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_failed_write_leaves_no_temporary_file() {
        let scratch = crate::scratch::Scratch::new("cfg-full");
        let dir = scratch.path();
        let path = dir.join("x.ini");
        write_replacing(&path, "old\n").unwrap();
        assert!(!dir.join("x.ini.tmp").exists());
        // the temporary name is a link to /dev/full: opening works, writing does not
        std::os::unix::fs::symlink("/dev/full", dir.join("x.ini.tmp")).unwrap();
        assert!(write_replacing(&path, "new\n").is_err());
        assert!(std::fs::symlink_metadata(dir.join("x.ini.tmp")).is_err(), "the .tmp file was left behind");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "old\n");
    }

    #[test]
    fn migrates_the_vmix_config_once() {
        let scratch = crate::scratch::Scratch::new("cfg-migrate");
        let dir = scratch.path();
        let legacy = dir.join("vmix").join("vmix.ini");
        let path = dir.join("bananasplit").join("bananasplit.ini");
        // nothing to copy
        assert_eq!(Config::migrate_legacy(&path, &legacy).unwrap(), None);
        assert!(!path.exists());
        // the old default name is replaced, everything else is kept
        let mut old = Config { client_name: "vmix".into(), ..Config::default() };
        old.strips[0].name = "Yeti".into();
        old.recorder.folder = "~/Music/vmix".into();
        old.save(&legacy).unwrap();
        let note = Config::migrate_legacy(&path, &legacy).unwrap().unwrap();
        assert!(note.contains("BananaSplit-In1"), "{note}");
        let new = Config::load_or_default(&path).unwrap();
        assert_eq!(new.client_name, "BananaSplit");
        assert_eq!(new.strips[0].name, "Yeti");
        assert_eq!(new.recorder.folder, "~/Music/vmix");
        assert!(legacy.exists(), "the old file must stay for vmix 2.4");
        // never twice: the new file wins from now on
        assert_eq!(Config::migrate_legacy(&path, &legacy).unwrap(), None);
        // a name the user chose is kept
        std::fs::remove_file(&path).unwrap();
        old.client_name = "studio".into();
        old.save(&legacy).unwrap();
        let note = Config::migrate_legacy(&path, &legacy).unwrap().unwrap();
        assert!(!note.contains("pick them again"), "{note}");
        assert_eq!(Config::load_or_default(&path).unwrap().client_name, "studio");
    }

    #[test]
    fn load_errors_say_which_kind_and_which_file() {
        let scratch = crate::scratch::Scratch::new("cfg-errors");
        let dir = scratch.path();

        // a bad file: Parse, with the line and the file name in the text
        let bad = dir.join("bad.ini");
        std::fs::write(&bad, "[global]\nnot a setting\n").unwrap();
        for e in [Config::load_or_default(&bad).unwrap_err(), Config::load_or_create(&bad).unwrap_err()] {
            let ConfigError::Parse { path, source } = &e else { panic!("{e:?}") };
            assert_eq!(path, &bad);
            assert_eq!(source.line, 2);
            assert_eq!(e.to_string(), format!("{}: {source}", bad.display()));
            assert!(std::error::Error::source(&e).is_some());
        }

        // a folder where the file should be: Io, not NotFound
        let folder = dir.join("is-a-folder.ini");
        std::fs::create_dir(&folder).unwrap();
        let e = Config::load_or_default(&folder).unwrap_err();
        assert!(matches!(&e, ConfigError::Io(io) if io.path() == folder), "{e:?}");

        // a file where a folder should be: save fails with Io on that folder
        let blocker = dir.join("blocker");
        std::fs::write(&blocker, "x").unwrap();
        let e = Config::default().save(&blocker.join("sub").join("x.ini")).unwrap_err();
        assert!(matches!(e, ConfigError::Io(_)), "{e:?}");

        // the message still converts to the String the apps show
        let shown: String = Config::load_or_default(&bad).unwrap_err().into();
        assert!(shown.starts_with(&bad.display().to_string()), "{shown}");
    }
}
