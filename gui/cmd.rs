//! `POST /api/cmd`, as a typed command: [`Cmd::parse`] reads and checks the form
//! (it needs no mixer, so its rules are tested on their own) and says what is
//! asked; `apply` (in `apply.rs`) does it. A refusal is an [`ApiError`].
//!
//! The checks run in the order a request is read, so a request with several
//! faults gets the same message it always did.

use super::MAX_NAME;
use super::api::ApiError;
use bananasplit::config::{
    Look, Theme, check_connect, parse_listen, parse_pan, parse_trim, parse_zoom, valid_buffer_size,
};
use bananasplit::dynamics::{COMP, DENOISE, DUCK, GATE, GUARD, K_KEY};
use bananasplit::engine::{Layout, NUM_BUSES, NUM_STRIPS, clamp_db};
use bananasplit::eq::{self, BANDS, Kind};
use bananasplit::limiter;
use bananasplit::recorder::{self, Format, Mode, NUM_SOURCES};
use bananasplit::scenes;
use bananasplit::vban::{self, FromAddr, NUM_IN, NUM_OUT, SampleFormat};
use std::net::Ipv4Addr;

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub fn url_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' => {
                let (h, l) = (hex(*b.get(i + 1)?)?, hex(*b.get(i + 2)?)?);
                out.push(h << 4 | l);
                i += 2;
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8(out).ok()
}

/// `application/x-www-form-urlencoded` body -> key/value pairs.
pub fn parse_form(body: &str) -> Result<Vec<(String, String)>, String> {
    body.split('&')
        .filter(|kv| !kv.is_empty())
        .map(|kv| {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            match (url_decode(k), url_decode(v)) {
                (Some(k), Some(v)) => Ok((k, v)),
                _ => Err("malformed form data".to_string()),
            }
        })
        .collect()
}

/// What `op=soundboard` with a `pad` does there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SbAct {
    /// Press the pad.
    Play,
    /// Give the pad this sound file, a WAV or MP3 (`file=` the path; empty empties the pad).
    File(String),
    /// Set the pad's icon (`icon=` the text; empty clears it).
    Icon(String),
}

/// The fields of one `POST /api/cmd`. `get` and `req` are also what a
/// `gui_platform::command` reads its own fields with.
#[derive(Debug, PartialEq)]
pub struct Form(Vec<(String, String)>);

impl Form {
    /// The fields of a query string or a form body.
    pub fn parse(body: &str) -> Result<Form, String> {
        parse_form(body).map(Form)
    }

    pub fn get(&self, k: &str) -> Option<&str> {
        self.0.iter().find(|(key, _)| key == k).map(|(_, v)| v.as_str())
    }
    /// Every field, in order (for an op only one system has).
    #[allow(dead_code, reason = "only Linux reads its op's fields this way")]
    pub fn fields(&self) -> Vec<(String, String)> {
        self.0.clone()
    }

    pub fn req(&self, k: &str) -> Result<&str, String> {
        self.get(k).ok_or_else(|| format!("missing {k:?}"))
    }
    fn flag(&self) -> Result<bool, String> {
        match self.req("v")? {
            "1" | "true" | "on" => Ok(true),
            "0" | "false" | "off" => Ok(false),
            v => Err(format!("expected 0 or 1, got {v:?}")),
        }
    }
    fn ch(&self) -> Result<usize, String> {
        self.req("ch")?.parse::<usize>().ok().filter(|&c| c < NUM_SOURCES).ok_or_else(|| "bad channel".into())
    }
    /// `ch`, which must be an input strip (the dynamics are on strips only).
    fn strip(&self) -> Result<usize, String> {
        let c = self.ch()?;
        if c < NUM_STRIPS { Ok(c) } else { Err("this is on the input strips only".into()) }
    }
    /// `bus`: one of the buses.
    fn bus(&self) -> Result<usize, String> {
        self.req("bus")?.parse().ok().filter(|&b| b < NUM_BUSES).ok_or_else(|| "bad bus".to_string())
    }
    fn index(&self, k: &str, n: usize) -> Result<usize, String> {
        self.req(k)?.parse::<usize>().ok().filter(|&i| i < n).ok_or_else(|| format!("bad {k}"))
    }
    fn bool_of(&self, k: &str) -> Result<Option<bool>, String> {
        match self.get(k) {
            None => Ok(None),
            Some("1" | "true" | "on") => Ok(Some(true)),
            Some("0" | "false" | "off") => Ok(Some(false)),
            Some(v) => Err(format!("{k}: expected 0 or 1, got {v:?}")),
        }
    }
    fn num_of(&self, k: &str, what: &str, lo: f32, hi: f32) -> Result<Option<f32>, String> {
        let Some(v) = self.get(k) else { return Ok(None) };
        let x: f32 = v.trim().parse().map_err(|_| format!("{what} must be a number"))?;
        if !x.is_finite() || x < lo || x > hi {
            return Err(format!("{what} must be {lo} to {hi}"));
        }
        Ok(Some(x))
    }
}

/// `on`, `name` and the other fields of a VBAN stream form, checked.
fn vban_name(f: &Form) -> Result<Option<String>, String> {
    f.get("name")
        .map(|v| {
            let v = v.trim();
            vban::proto::validate_name(v).map(|_| v.to_string())
        })
        .transpose()
}

/// Which of a strip's gate, compressor, noise suppressor, ducker or clip
/// guard settings (an index into `GATE`, `COMP`, `DENOISE`, `DUCK` or `GUARD`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DynSetting {
    Gate(usize),
    Comp(usize),
    Denoise(usize),
    Duck(usize),
    Guard(usize),
}

/// What a scene command does with the named scene.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SceneAct {
    Load,
    Save,
    Delete,
}

/// What an update command asks for. An unknown or missing action is only
/// refused once it is known there is an updater, as it always was.
#[derive(Debug, Clone, PartialEq)]
pub enum UpdateAct {
    Check,
    Install,
    Restart,
    Page,
    Unknown(String),
    Missing,
}

/// One command of the page (or another client), checked: channels are in range
/// (0..7 strips, 8..15 buses), numbers are numbers, names are names.
#[derive(Debug, PartialEq)]
pub enum Cmd {
    /// A channel's output gain in dB, to 0.1 and within the fader's range.
    Gain {
        ch: usize,
        db: f32,
    },
    /// A channel's input gain.
    Trim {
        ch: usize,
        db: f32,
    },
    Pan {
        ch: usize,
        pan: f32,
    },
    /// A bus's limiter, dBFS (`LIMIT_OFF_DB` = off); `bus` is 0..4.
    Limit {
        bus: usize,
        db: f32,
    },
    Mute {
        ch: usize,
        on: bool,
    },
    Mono {
        ch: usize,
        on: bool,
    },
    /// (An input strip: buses have no solo.)
    Solo {
        strip: usize,
        on: bool,
    },
    Route {
        ch: usize,
        bus: usize,
        on: bool,
    },
    // ---- what a channel is connected to (the main loop does it) ----
    Cable {
        ch: usize,
        on: bool,
    },
    Dev {
        ch: usize,
        client: String,
        on: bool,
    },
    DevDefault {
        ch: usize,
        on: bool,
    },
    DevPattern {
        ch: usize,
        pattern: String,
    },
    DevNone {
        ch: usize,
    },
    Stream {
        rec: bool,
        id: u32,
        ch: Option<usize>,
    },
    // ---- recording ----
    Link {
        ch: usize,
        on: bool,
    },
    Rec {
        on: bool,
    },
    RecSet {
        mode: Option<Mode>,
        format: Option<Format>,
        kbps: Option<u32>,
        folder: Option<String>,
    },
    Name {
        ch: usize,
        name: String,
    },
    /// How many strips, V buses and B buses are in use (a count not given stays).
    Layout {
        strips: Option<usize>,
        v: Option<usize>,
        b: Option<usize>,
    },
    // ---- EQ, gate and compressor ----
    Eq {
        ch: usize,
        on: bool,
    },
    Band {
        ch: usize,
        band: usize,
        on: Option<bool>,
        kind: Option<Kind>,
        freq: Option<f32>,
        gain_db: Option<f32>,
        q: Option<f32>,
    },
    EqReset {
        ch: usize,
    },
    /// The Passion Fruit pad of an input strip; only the given fields change.
    Passion {
        strip: usize,
        on: Option<bool>,
        x: Option<f32>,
        y: Option<f32>,
    },
    Gate {
        strip: usize,
        on: bool,
    },
    Comp {
        strip: usize,
        on: bool,
    },
    /// Hum remover: mains frequency 50 or 60 Hz, 0 = off.
    Hum {
        strip: usize,
        hz: u16,
    },
    /// Noise suppressor on or off.
    Denoise {
        strip: usize,
        on: bool,
    },
    /// Ducker on or off.
    Duck {
        strip: usize,
        on: bool,
    },
    /// Clip guard on or off.
    ClipGuard {
        strip: usize,
        on: bool,
    },
    /// A setting, clamped to its range.
    DynSet {
        strip: usize,
        setting: DynSetting,
        value: f32,
    },
    DynReset {
        strip: usize,
    },
    // ---- VBAN ----
    Vban {
        on: bool,
    },
    VbanPort {
        port: u16,
    },
    VbanIn {
        slot: usize,
        name: Option<String>,
        from: Option<FromAddr>,
        strip: Option<usize>,
        buffer_ms: Option<u32>,
        on: Option<bool>,
    },
    VbanOut {
        slot: usize,
        name: Option<String>,
        to: Option<Option<Ipv4Addr>>,
        port: Option<u16>,
        source: Option<usize>,
        format: Option<SampleFormat>,
        channels: Option<u8>,
        on: Option<bool>,
    },
    // ---- player ----
    Play {
        from: Option<f64>,
        key: Option<String>,
    },
    Take {
        key: String,
    },
    Pause,
    Stop,
    Seek {
        to: f64,
    },
    PlayTo {
        bus: usize,
        on: bool,
    },
    OpenFolder,
    // ---- scenes ----
    Scene {
        name: String,
        act: SceneAct,
    },
    // ---- app settings ----
    Theme(Theme),
    /// The theme set (`look`).
    Look(Look),
    CloseToTray(bool),
    /// The Milky Way sky: paused by hand (`skypause`), or moving again.
    SkyPause(bool),
    /// The sky's automatic pause while the GPU is busy (`skyauto`).
    SkyAutopause(bool),
    /// The buses' levels follow the output device (on) or move only by hand.
    DeviceLevels(bool),
    /// A page has the sky on screen (`skyseen`, every 2 s while it has).
    SkySeen,
    Zoom(f32),
    /// The output device the user listens on ("" = none).
    Listen(String),
    Autostart(bool),
    Install,
    AutoUpdate(bool),
    Update(UpdateAct),
    /// Bring the window up (the launch's activation token, printable ASCII only).
    Show {
        token: String,
    },
    /// Save the settings now. `buffer` also sets the requested audio period
    /// (frames, 0 = automatic); it is used at the next audio start.
    Save {
        buffer: Option<u32>,
    },
    Reconnect,
    Quit,
    // ---- MIDI ----
    /// Learning on or off.
    MidiLearn(bool),
    /// The ports by name (`None`: unchanged, `""`: none).
    MidiPort {
        input: Option<String>,
        output: Option<String>,
    },
    MidiBind(super::midi::Binding),
    MidiUnbind(super::midi::Src),
    /// Open the touch deck in the browser, with the token.
    Deck,
    /// Open the page about BananaSplit's source and credits in the browser
    /// (a fixed address, [`super::SOURCE_PAGE`]; the menu item "Source and credits…").
    Source,
    /// Soundboard pad `pad` (1-9, the pads in the recorder card): play it,
    /// or with `act` give it a sound file or set its icon.
    Soundboard {
        pad: u8,
        act: SbAct,
    },
    /// An op only one system has (`gui_platform::command` knows it, or nobody does).
    Platform {
        op: String,
        form: Form,
    },
}

impl Cmd {
    /// Read one `POST /api/cmd` body.
    pub fn parse(body: &str) -> Result<Cmd, ApiError> {
        let f = Form(parse_form(body)?);
        let op = f.req("op")?;
        Ok(match op {
            "gain" => {
                let ch = f.ch()?;
                let v: f32 = f.req("v")?.trim().parse().map_err(|_| "gain must be a number")?;
                if !v.is_finite() {
                    return Err("gain must be finite".into());
                }
                Cmd::Gain { ch, db: clamp_db((v * 10.0).round() / 10.0) }
            }
            "trim" => Cmd::Trim { ch: f.ch()?, db: parse_trim(f.req("v")?)? },
            "pan" => Cmd::Pan { ch: f.ch()?, pan: parse_pan(f.req("v")?)? },
            "limit" => {
                let ch = f.ch()?;
                if ch < NUM_STRIPS {
                    return Err("only buses have a limiter".into());
                }
                Cmd::Limit { bus: ch - NUM_STRIPS, db: limiter::parse_limit(f.req("v")?)? }
            }
            "mute" => Cmd::Mute { ch: f.ch()?, on: f.flag()? },
            "mono" => Cmd::Mono { ch: f.ch()?, on: f.flag()? },
            "solo" => {
                let strip = f.ch()?;
                if strip >= NUM_STRIPS {
                    return Err("buses have no solo".into());
                }
                Cmd::Solo { strip, on: f.flag()? }
            }
            "route" => {
                let ch = f.ch()?;
                let bus = f.bus()?;
                Cmd::Route { ch, bus, on: f.flag()? }
            }
            "cable" => Cmd::Cable { ch: f.ch()?, on: f.flag()? },
            "dev" => {
                let client = f.req("client")?.to_string();
                if client.is_empty() || client.chars().count() > 320 || client.chars().any(char::is_control) {
                    return Err("bad client name".into());
                }
                // Windows and macOS save the name as given: a word such as
                // `@foo` would make a config that no longer loads
                check_connect(&client)?;
                Cmd::Dev { ch: f.ch()?, client, on: f.flag()? }
            }
            "devdefault" => Cmd::DevDefault { ch: f.ch()?, on: f.flag()? },
            "devpattern" => Cmd::DevPattern { ch: f.ch()?, pattern: f.req("pattern")?.to_string() },
            "devnone" => Cmd::DevNone { ch: f.ch()? },
            "stream" => {
                let rec = match f.req("kind")? {
                    "play" => false,
                    "rec" => true,
                    k => return Err(format!("unknown stream kind {k:?}").into()),
                };
                let id: u32 = f.req("id")?.parse().map_err(|_| "bad stream id")?;
                let ch = match f.get("ch") {
                    None | Some("" | "none") => None,
                    Some(_) => Some(f.ch()?),
                };
                Cmd::Stream { rec, id, ch }
            }
            "link" => Cmd::Link { ch: f.ch()?, on: f.flag()? },
            "rec" => Cmd::Rec { on: f.flag()? },
            "recset" => {
                let mode = f.get("mode").map(Mode::parse).transpose()?;
                let format = f.get("format").map(Format::parse).transpose()?;
                let kbps = f.get("kbps").map(recorder::parse_kbps).transpose()?;
                let folder = f.get("folder").map(|d| d.trim().to_string());
                Cmd::RecSet { mode, format, kbps, folder }
            }
            "name" => {
                let ch = f.ch()?;
                let v = f.req("v")?.trim();
                if v.is_empty() || v.chars().count() > MAX_NAME || v.chars().any(char::is_control) {
                    return Err(format!("names are 1-{MAX_NAME} characters").into());
                }
                Cmd::Name { ch, name: v.to_string() }
            }
            "layout" => {
                let count = |k: &str, lo: usize, hi: usize| -> Result<Option<usize>, String> {
                    f.get(k)
                        .map(|v| v.parse().ok().filter(|n| (lo..=hi).contains(n)).ok_or(format!("{k} is {lo} to {hi}")))
                        .transpose()
                };
                let (lo, hi) = (Layout::MIN, Layout::MAX);
                Cmd::Layout {
                    strips: count("strips", lo.strips, hi.strips)?,
                    v: count("v", lo.v, hi.v)?,
                    b: count("b", lo.b, hi.b)?,
                }
            }
            "eq" => Cmd::Eq { ch: f.ch()?, on: f.flag()? },
            "band" => {
                let ch = f.ch()?;
                let band = f.index("band", BANDS)?;
                let on = f.bool_of("on")?;
                let kind = f.get("type").map(Kind::parse).transpose()?;
                let freq = f.num_of("f", "frequency", eq::MIN_FREQ, eq::MAX_FREQ)?.map(eq::round_freq);
                let gain_db = f.num_of("g", "gain", eq::MIN_GAIN_DB, eq::MAX_GAIN_DB)?.map(eq::round_gain);
                let q = f.num_of("q", "Q", eq::MIN_Q, eq::MAX_Q)?.map(eq::round_q);
                Cmd::Band { ch, band, on, kind, freq, gain_db, q }
            }
            "eqreset" => Cmd::EqReset { ch: f.ch()? },
            "passion" => Cmd::Passion {
                strip: f.strip()?,
                on: f.bool_of("on")?,
                x: f.num_of("x", "x", -1.0, 1.0)?,
                y: f.num_of("y", "y", -1.0, 1.0)?,
            },
            "gate" => Cmd::Gate { strip: f.strip()?, on: f.flag()? },
            "comp" => Cmd::Comp { strip: f.strip()?, on: f.flag()? },
            "hum" => Cmd::Hum { strip: f.strip()?, hz: bananasplit::dynamics::parse_hum(f.req("v")?)? },
            "denoise" => Cmd::Denoise { strip: f.strip()?, on: f.flag()? },
            "duck" => Cmd::Duck { strip: f.strip()?, on: f.flag()? },
            "clipguard" => Cmd::ClipGuard { strip: f.strip()?, on: f.flag()? },
            "dynset" => {
                let strip = f.strip()?;
                let key = f.req("key")?;
                let (setting, spec) = if let Some(i) = GATE.iter().position(|s| s.key == key) {
                    (DynSetting::Gate(i), &GATE[i])
                } else if let Some(i) = COMP.iter().position(|s| s.key == key) {
                    (DynSetting::Comp(i), &COMP[i])
                } else if let Some(i) = DENOISE.iter().position(|s| s.key == key) {
                    (DynSetting::Denoise(i), &DENOISE[i])
                } else if let Some(i) = DUCK.iter().position(|s| s.key == key) {
                    (DynSetting::Duck(i), &DUCK[i])
                } else if let Some(i) = GUARD.iter().position(|s| s.key == key) {
                    (DynSetting::Guard(i), &GUARD[i])
                } else {
                    return Err(format!("unknown setting {key:?}").into());
                };
                let v = f.num_of("v", spec.key, spec.min, spec.max)?.ok_or("missing \"v\"")?;
                // the ducker's key is a strip number: whole, like the v1 path
                let v = if setting == DynSetting::Duck(K_KEY) { v.round() } else { v };
                Cmd::DynSet { strip, setting, value: spec.clamp(v) }
            }
            "dynreset" => Cmd::DynReset { strip: f.strip()? },
            "vban" => Cmd::Vban { on: f.flag()? },
            "vbanport" => Cmd::VbanPort { port: vban::parse_port(f.req("v")?)? },
            "vbanin" => {
                let slot = f.index("slot", NUM_IN)?;
                let name = vban_name(&f)?;
                let from = f.get("from").map(FromAddr::parse).transpose()?;
                let strip = f.get("strip").map(vban::parse_strip).transpose()?;
                let buffer_ms = f.get("buffer").map(vban::parse_buffer_ms).transpose()?;
                let on = f.bool_of("on")?;
                Cmd::VbanIn { slot, name, from, strip, buffer_ms, on }
            }
            "vbanout" => {
                let slot = f.index("slot", NUM_OUT)?;
                let name = vban_name(&f)?;
                let to = f.get("to").map(vban::parse_to).transpose()?;
                let port = f.get("port").map(vban::parse_port).transpose()?;
                let source = f.get("src").map(vban::parse_source).transpose()?;
                let format = f.get("format").map(SampleFormat::parse_send).transpose()?;
                let channels = f.get("channels").map(vban::parse_channels).transpose()?;
                let on = f.bool_of("on")?;
                Cmd::VbanOut { slot, name, to, port, source, format, channels, on }
            }
            "play" => Cmd::Play {
                from: f.num_of("from", "position", 0.0, 1e9)?.map(f64::from),
                key: f.get("key").map(str::to_string),
            },
            "take" => Cmd::Take { key: f.req("key")?.to_string() },
            "pause" => Cmd::Pause,
            "stop" => Cmd::Stop,
            "seek" => Cmd::Seek { to: f64::from(f.num_of("v", "position", 0.0, 1e9)?.ok_or("missing \"v\"")?) },
            "playto" => {
                let bus = f.bus()?;
                Cmd::PlayTo { bus, on: f.flag()? }
            }
            "openfolder" => Cmd::OpenFolder,
            "scene" => {
                let name = scenes::validate_name(f.req("name")?)?.to_string();
                let act = match f.req("act")? {
                    "load" => SceneAct::Load,
                    "save" => SceneAct::Save,
                    "delete" => SceneAct::Delete,
                    a => return Err(format!("unknown scene action {a:?}").into()),
                };
                Cmd::Scene { name, act }
            }
            "theme" => Cmd::Theme(Theme::parse(f.req("v")?)?),
            "look" => Cmd::Look(match Look::parse(f.req("v")?)? {
                Look::Other(id) if !super::THEME_FILES.iter().any(|t| t.id == id) => {
                    return Err(format!("no theme {id:?}").into());
                }
                l => l,
            }),
            "closetray" => Cmd::CloseToTray(f.flag()?),
            "skypause" => Cmd::SkyPause(f.flag()?),
            "skyauto" => Cmd::SkyAutopause(f.flag()?),
            "devlevels" => Cmd::DeviceLevels(f.flag()?),
            "skyseen" => Cmd::SkySeen,
            "zoom" => Cmd::Zoom(parse_zoom(f.req("v")?)?),
            "listen" => Cmd::Listen(parse_listen(f.get("v").unwrap_or(""))?),
            "autostart" => Cmd::Autostart(f.flag()?),
            "install" => Cmd::Install,
            "autoupdate" => Cmd::AutoUpdate(f.flag()?),
            "update" => Cmd::Update(match f.get("a") {
                Some("check") => UpdateAct::Check,
                Some("install") => UpdateAct::Install,
                Some("restart") => UpdateAct::Restart,
                Some("page") => UpdateAct::Page,
                Some(a) => UpdateAct::Unknown(a.to_string()),
                None => UpdateAct::Missing,
            }),
            "show" => Cmd::Show {
                token: f.get("token").unwrap_or("").chars().filter(|c| c.is_ascii_graphic()).take(256).collect(),
            },
            "save" => {
                let buffer = match f.get("buffer") {
                    Some(v) => {
                        if crate::gui_platform::PLATFORM != "linux" {
                            return Err("audio buffer size is a Linux setting".into());
                        }
                        let n: u32 = v.parse().map_err(|_| "buffer size must be a number")?;
                        if !valid_buffer_size(n) {
                            return Err("buffer size must be 0 or a power of two in 16..=8192".into());
                        }
                        Some(n)
                    }
                    None => None,
                };
                Cmd::Save { buffer }
            }
            "reconnect" => Cmd::Reconnect,
            "quit" => Cmd::Quit,
            "midi" => match f.req("a")? {
                "learn" => Cmd::MidiLearn(true),
                "stop" => Cmd::MidiLearn(false),
                a => return Err(format!("unknown MIDI action {a:?}").into()),
            },
            "midiport" => {
                let name = |k: &str| -> Result<Option<String>, String> {
                    match f.get(k) {
                        None => Ok(None),
                        Some(n) if n.len() > 256 || n.chars().any(char::is_control) => {
                            Err(format!("bad {k} port name"))
                        }
                        Some(n) => Ok(Some(n.to_string())),
                    }
                };
                Cmd::MidiPort { input: name("in")?, output: name("out")? }
            }
            "midibind" => {
                use super::midi::{Action, Binding, Mode, Src};
                let src = Src::parse(f.req("src")?)?;
                let action = Action::parse(f.req("target")?)?;
                let mode = f.get("mode").filter(|m| !m.is_empty()).map(Mode::parse).transpose()?;
                Cmd::MidiBind(Binding::new(src, action, mode, f.bool_of("takeover")?, f.bool_of("feedback")?)?)
            }
            "midiunbind" => Cmd::MidiUnbind(super::midi::Src::parse(f.req("src")?)?),
            "deck" => Cmd::Deck,
            "source" => Cmd::Source,
            "soundboard" => {
                let pad =
                    f.req("pad")?.parse::<u8>().ok().filter(|n| (1..=9).contains(n)).ok_or("pad must be 1 to 9")?;
                let act = match (f.get("file"), f.get("icon")) {
                    (Some(p), _) if p.len() <= 4096 => SbAct::File(p.trim().to_string()),
                    (Some(_), _) => return Err("the file path is too long".into()),
                    (None, Some(t)) if t.chars().count() <= 16 => SbAct::Icon(t.to_string()),
                    (None, Some(_)) => return Err("icon is at most 16 characters".into()),
                    (None, None) => SbAct::Play,
                };
                Cmd::Soundboard { pad, act }
            }
            op => Cmd::Platform { op: op.to_string(), form: f },
        })
    }

    /// Does it need the token (`token.rs`) when it comes over HTTP? The
    /// operations with effects outside the mixer: quitting, updates, starting
    /// at login, the menu entry, opening a folder, a browser or the system's
    /// settings, recording (and where the files go), and everything that
    /// opens or moves a network connection for audio (VBAN on or off, the
    /// port it listens on, an incoming stream, an outgoing stream). Mixer
    /// controls do not.
    /// (`docs/api.md` lists them; keep the two the same.)
    pub fn needs_token(&self) -> bool {
        match self {
            Cmd::Quit
            | Cmd::Update(_)
            | Cmd::Install
            | Cmd::AutoUpdate(_)
            | Cmd::Autostart(_)
            | Cmd::OpenFolder
            | Cmd::Deck
            | Cmd::Source
            | Cmd::Soundboard { .. }
            | Cmd::Rec { .. }
            | Cmd::Vban { .. }
            | Cmd::VbanPort { .. }
            | Cmd::VbanIn { .. }
            | Cmd::VbanOut { .. } => true,
            Cmd::RecSet { folder, .. } => folder.is_some(),
            // a control bound to a protected value would change it later, with no token asked
            Cmd::MidiBind(b) => matches!(&b.action, super::midi::Action::Value(t) if t.needs_token()),
            // the "Virtual cables" window's buttons open pages and the system's settings;
            // the plug-in commands load and run code from the plug-in folders
            Cmd::Platform { op, form } => (op == "cables" && form.get("a") != Some("seen")) || op == "vst3",
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bananasplit::engine::{B1, B2};

    /// The channel of V1 and of V2 (the buses come after the strips).
    const V1: usize = NUM_STRIPS;
    const V2: usize = NUM_STRIPS + 1;

    /// The command, or the message a refusal gives.
    fn p(body: &str) -> Result<Cmd, String> {
        Cmd::parse(body).map_err(|e| e.msg)
    }

    fn refused(body: &str) -> String {
        p(body).unwrap_err()
    }

    #[test]
    fn gain_takes_spaces_and_the_ducker_key_is_a_whole_strip() {
        assert_eq!(p("op=gain&ch=2&v=%20-3%20"), Ok(Cmd::Gain { ch: 2, db: -3.0 }));
        assert_eq!(
            p("op=dynset&ch=0&key=duck_key&v=2.4"),
            Ok(Cmd::DynSet { strip: 0, setting: DynSetting::Duck(K_KEY), value: 2.0 })
        );
        assert_eq!(
            p("op=dynset&ch=0&key=duck_key&v=2.6"),
            Ok(Cmd::DynSet { strip: 0, setting: DynSetting::Duck(K_KEY), value: 3.0 })
        );
        assert_eq!(refused(&format!("op=duck&ch={V2}&v=1")), "this is on the input strips only");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_audio_period_is_a_valid_power_of_two_or_automatic() {
        assert_eq!(p("op=save"), Ok(Cmd::Save { buffer: None }));
        assert_eq!(p("op=save&buffer=0"), Ok(Cmd::Save { buffer: Some(0) }));
        for n in [128, 256, 512, 1024, 2048, 8192] {
            assert_eq!(p(&format!("op=save&buffer={n}")), Ok(Cmd::Save { buffer: Some(n) }));
        }
        for bad in ["100", "16384", "-1", "x", "12.5"] {
            assert!(p(&format!("op=save&buffer={bad}")).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_command_is_read_into_its_parts() {
        assert_eq!(p("op=gain&ch=2&v=-3.54"), Ok(Cmd::Gain { ch: 2, db: -3.5 }), "to a tenth of a dB");
        assert_eq!(
            p("op=gain&ch=6&v=99"),
            Ok(Cmd::Gain { ch: 6, db: bananasplit::engine::MAX_GAIN_DB }),
            "within the fader"
        );
        assert_eq!(p("op=trim&ch=1&v=6"), Ok(Cmd::Trim { ch: 1, db: 6.0 }));
        assert_eq!(p("op=listen&v=Starship%2FMatisse%20HD"), Ok(Cmd::Listen("Starship/Matisse HD".into())));
        assert_eq!(p("op=listen&v="), Ok(Cmd::Listen(String::new())));
        assert_eq!(p("op=listen"), Ok(Cmd::Listen(String::new())));
        assert!(p("op=listen&v=a%0Ab").is_err());
        let (b1, b2) = (NUM_STRIPS + B1, NUM_STRIPS + B2);
        assert_eq!(p(&format!("op=limit&ch={b1}&v=-6.04")), Ok(Cmd::Limit { bus: B1, db: -6.0 }));
        assert_eq!(p(&format!("op=limit&ch={V1}&v=off")), Ok(Cmd::Limit { bus: 0, db: limiter::LIMIT_OFF_DB }));
        assert_eq!(p(&format!("op=limit&ch={b2}&v=-99")), Ok(Cmd::Limit { bus: B2, db: limiter::LIMIT_MIN_DB }));
        assert!(p("op=limit&ch=2&v=-6").is_err(), "strips have none");
        assert!(p(&format!("op=limit&ch={V2}&v=nan")).is_err());
        assert_eq!(p("op=mute&ch=10&v=1"), Ok(Cmd::Mute { ch: 10, on: true }));
        assert_eq!(p("op=mono&ch=0&v=off"), Ok(Cmd::Mono { ch: 0, on: false }));
        assert_eq!(
            p("op=passion&ch=1&x=-0.5&y=0.25"),
            Ok(Cmd::Passion { strip: 1, on: None, x: Some(-0.5), y: Some(0.25) })
        );
        assert!(p("op=passion&ch=0&x=2").is_err());
        assert!(p(&format!("op=passion&ch={V1}&on=1")).is_err(), "strips only");
        assert_eq!(p("op=solo&ch=3&v=true"), Ok(Cmd::Solo { strip: 3, on: true }));
        assert_eq!(p("op=route&ch=7&bus=3&v=1"), Ok(Cmd::Route { ch: 7, bus: 3, on: true }));
        assert_eq!(p("op=dev&ch=0&client=Firefox&v=1"), Ok(Cmd::Dev { ch: 0, client: "Firefox".into(), on: true }));
        assert_eq!(p("op=stream&kind=rec&id=42&ch=none"), Ok(Cmd::Stream { rec: true, id: 42, ch: None }));
        assert_eq!(p("op=stream&kind=play&id=7&ch=3"), Ok(Cmd::Stream { rec: false, id: 7, ch: Some(3) }));
        assert_eq!(
            p("op=name&ch=2&v=++Voice+%26+Chat++"),
            Ok(Cmd::Name { ch: 2, name: "Voice & Chat".into() }),
            "trimmed"
        );
        assert_eq!(p("op=seek&v=12.5"), Ok(Cmd::Seek { to: 12.5 }));
        assert_eq!(
            p("op=play&from=3&key=2026-10-21_14-03-05"),
            Ok(Cmd::Play { from: Some(3.0), key: Some("2026-10-21_14-03-05".into()) })
        );
        assert_eq!(p("op=play"), Ok(Cmd::Play { from: None, key: None }));
        assert_eq!(p("op=quit"), Ok(Cmd::Quit));
        assert_eq!(p("op=theme&v=light"), Ok(Cmd::Theme(Theme::Light)));
        assert_eq!(p("op=look&v=console"), Ok(Cmd::Look(Look::Console)));
        assert_eq!(p("op=look&v=milkyway"), Ok(Cmd::Look(Look::MilkyWay)));
        assert!(p("op=look&v=fancy").is_err());
        assert_eq!(p("op=look&v=stinkyway"), Ok(Cmd::Look(Look::Other("stinkyway".into()))));
        assert_eq!(p("op=skypause&v=1"), Ok(Cmd::SkyPause(true)));
        assert_eq!(p("op=skypause&v=0"), Ok(Cmd::SkyPause(false)));
        assert_eq!(p("op=skyauto&v=off"), Ok(Cmd::SkyAutopause(false)));
        assert_eq!(p("op=devlevels&v=0"), Ok(Cmd::DeviceLevels(false)));
        assert!(p("op=skypause").is_err());
        assert_eq!(p("op=skyseen"), Ok(Cmd::SkySeen));
        assert_eq!(p("op=scene&name=Live&act=save"), Ok(Cmd::Scene { name: "Live".into(), act: SceneAct::Save }));
        assert_eq!(p("op=vbanport&v=6981"), Ok(Cmd::VbanPort { port: 6981 }));
    }

    /// What each field may be, and what is said when it is not.
    #[test]
    fn a_soundboard_pad_is_1_to_9() {
        let sb = |pad, act| Ok(Cmd::Soundboard { pad, act });
        assert!(p("op=soundboard").is_err(), "a pad is needed");
        assert_eq!(p("op=soundboard&pad=9"), sb(9, SbAct::Play));
        assert_eq!(p("op=soundboard&pad=2&file=+%2Ftmp%2Fa+b.mp3+"), sb(2, SbAct::File("/tmp/a b.mp3".into())));
        assert_eq!(p("op=soundboard&pad=2&file="), sb(2, SbAct::File(String::new())), "empties it");
        assert!(p(&format!("op=soundboard&pad=2&file={}", "x".repeat(4097))).is_err());
        assert_eq!(p("op=soundboard&pad=2&icon=%F0%9F%8E%BA"), sb(2, SbAct::Icon("🎺".into())));
        assert_eq!(p("op=soundboard&pad=2&icon="), sb(2, SbAct::Icon(String::new())), "clears it");
        assert!(p("op=soundboard&file=x").is_err() && p("op=soundboard&icon=x").is_err(), "they need a pad");
        assert!(p(&format!("op=soundboard&pad=1&icon={}", "x".repeat(17))).is_err());
        for bad in ["0", "10", "x", ""] {
            assert!(p(&format!("op=soundboard&pad={bad}")).is_err(), "pad {bad:?}");
        }
    }

    #[test]
    fn what_is_wrong_is_said() {
        assert_eq!(refused(""), "missing \"op\"");
        assert_eq!(refused("op=gain"), "missing \"ch\"");
        assert_eq!(refused(&format!("op=gain&ch={NUM_SOURCES}&v=0")), "bad channel");
        assert_eq!(refused("op=gain&ch=-1&v=0"), "bad channel");
        assert_eq!(refused("op=gain&ch=0&v=loud"), "gain must be a number");
        assert_eq!(refused("op=gain&ch=0&v=nan"), "gain must be finite");
        assert_eq!(refused("op=mute&ch=0&v=yes"), "expected 0 or 1, got \"yes\"");
        assert_eq!(refused("op=mute&ch=0"), "missing \"v\"");
        assert_eq!(refused(&format!("op=route&ch=0&bus={NUM_BUSES}&v=1")), "bad bus");
        assert_eq!(refused("op=playto&bus=x&v=1"), "bad bus");
        assert_eq!(refused("op=stream&kind=tape&id=1"), "unknown stream kind \"tape\"");
        assert_eq!(refused("op=stream&kind=play&id=x"), "bad stream id");
        assert_eq!(refused("op=band&ch=7&band=6"), "bad band");
        assert_eq!(refused("op=band&ch=7&band=1&g=99"), "gain must be -24 to 24");
        assert_eq!(refused("op=band&ch=7&band=1&type=comb"), Kind::parse("comb").unwrap_err());
        assert_eq!(refused("op=name&ch=0&v="), format!("names are 1-{MAX_NAME} characters"));
        assert_eq!(refused("op=name&ch=0&v=%01x"), format!("names are 1-{MAX_NAME} characters"));
        assert_eq!(refused("op=dev&ch=0&client=&v=1"), "bad client name");
        assert_eq!(refused("op=dynset&ch=0&key=nope&v=1"), "unknown setting \"nope\"");
        assert_eq!(refused("op=hum&ch=0&v=55"), "hum must be off, 50 or 60, got \"55\"");
        assert_eq!(refused(&format!("op=hum&ch={V2}&v=50")), "this is on the input strips only");
        assert_eq!(refused("op=seek"), "missing \"v\"");
        assert_eq!(refused("op=seek&v=-1"), "position must be 0 to 1000000000");
        assert!(Cmd::parse("op=%zz").is_err(), "a broken percent escape");
    }

    /// When a request is wrong in several ways, the first thing read says so: the
    /// checks run in the order they always did.
    #[test]
    fn the_first_fault_in_reading_order_is_the_one_said() {
        // the channel is read before the value, the value before the flag
        assert_eq!(refused("op=gain&v=x"), "missing \"ch\"");
        assert_eq!(refused("op=gain&ch=99&v=x"), "bad channel");
        assert_eq!(refused("op=mute&ch=99&v=7"), "bad channel");
        // a bus has no solo, whatever the flag says
        assert_eq!(refused(&format!("op=solo&ch={V2}&v=7")), "buses have no solo");
        assert_eq!(refused(&format!("op=solo&ch={V2}")), "buses have no solo");
        // the client's name before its channel
        assert_eq!(refused("op=dev&ch=99&client=&v=1"), "bad client name");
        // the scene's name before its action
        assert_eq!(refused("op=scene&name=&act=x"), scenes::validate_name("").unwrap_err().to_string());
        assert_eq!(refused("op=scene&name=Live&act=x"), "unknown scene action \"x\"");
        // the setting's name before its value; a strip before both
        assert_eq!(refused("op=dynset&ch=0&key=nope&v=x"), "unknown setting \"nope\"");
        assert_eq!(refused("op=dynset&ch=9&key=nope&v=x"), "this is on the input strips only");
        // route: channel, bus, flag
        assert_eq!(refused("op=route&ch=99&bus=99"), "bad channel");
        assert_eq!(refused("op=route&ch=0&bus=99"), "bad bus");
    }

    /// A refusal that depends on the mixer (an updater, recordings) is not the parser's:
    /// the command is read, and `apply` says no.
    #[test]
    fn what_only_the_mixer_can_know_is_left_to_it() {
        assert_eq!(p("op=update"), Ok(Cmd::Update(UpdateAct::Missing)));
        assert_eq!(p("op=update&a=bogus"), Ok(Cmd::Update(UpdateAct::Unknown("bogus".into()))));
        assert_eq!(p("op=update&a=restart"), Ok(Cmd::Update(UpdateAct::Restart)));
        assert_eq!(
            p(&format!("op=route&ch={V1}&bus=0&v=1")),
            Ok(Cmd::Route { ch: V1, bus: 0, on: true }),
            "V1 feeding V1 is for apply to refuse"
        );
    }

    #[test]
    fn the_rest_of_the_fields_are_optional_where_they_were() {
        assert_eq!(
            p("op=band&ch=7&band=1&g=-4.54&f=1000"),
            Ok(Cmd::Band { ch: 7, band: 1, on: None, kind: None, freq: Some(1000.0), gain_db: Some(-4.5), q: None })
        );
        assert_eq!(p("op=recset"), Ok(Cmd::RecSet { mode: None, format: None, kbps: None, folder: None }));
        assert_eq!(
            p("op=recset&mode=multi&folder=++/tmp/x++"),
            Ok(Cmd::RecSet { mode: Some(Mode::Multi), format: None, kbps: None, folder: Some("/tmp/x".into()) })
        );
        assert_eq!(
            p("op=vbanin&slot=1&on=1"),
            Ok(Cmd::VbanIn { slot: 1, name: None, from: None, strip: None, buffer_ms: None, on: Some(true) })
        );
        // a token is what a launch hands over: printable ASCII, 256 characters at most
        assert_eq!(p("op=show&token=a%20b%01c"), Ok(Cmd::Show { token: "abc".into() }));
        let long = format!("op=show&token={}", "x".repeat(300));
        assert_eq!(p(&long), Ok(Cmd::Show { token: "x".repeat(256) }));
        assert_eq!(p("op=show"), Ok(Cmd::Show { token: String::new() }));
    }

    /// An op the system adds (or nobody knows) is passed on whole.
    #[test]
    fn an_op_of_the_system_is_passed_on() {
        match p("op=cables&a=page") {
            Ok(Cmd::Platform { op, form }) => {
                assert_eq!(op, "cables");
                assert_eq!(form.get("a"), Some("page"));
            }
            other => panic!("{other:?}"),
        }
    }

    /// The operations with effects outside the mixer need the token; mixer
    /// controls (what the deck and simple scripts use) do not.
    /// The limit on a device name is in characters, as `docs/api.md` says
    /// (a name in another script is not cut at half the length).
    #[test]
    fn a_device_name_is_limited_in_characters_not_bytes() {
        let body = |n: usize, c: &str| format!("op=dev&ch=0&v=1&client={}", c.repeat(n));
        assert!(matches!(p(&body(200, "%C3%A9")), Ok(Cmd::Dev { .. })), "200 é = 400 bytes");
        assert!(matches!(p(&body(320, "x")), Ok(Cmd::Dev { .. })));
        assert_eq!(p(&body(321, "%C3%A9")).unwrap_err(), "bad client name");
        let listen = format!("op=listen&v={}", "%C3%A9".repeat(200));
        assert!(p(&listen).is_ok(), "op=listen counts characters too, as op=dev does");
    }

    /// Windows and macOS save a device as given: an `@` word that is not one
    /// of the keywords would be a config BananaSplit refuses at its next start.
    #[test]
    fn a_device_is_no_unknown_at_keyword() {
        assert!(p("op=dev&ch=0&client=%40foo&v=1").unwrap_err().contains("unknown connect keyword"));
        assert!(matches!(p("op=dev&ch=0&client=%40default&v=1"), Ok(Cmd::Dev { .. })));
        assert!(matches!(p("op=dev&ch=0&client=a%40b&v=1"), Ok(Cmd::Dev { .. })));
    }

    #[test]
    fn which_ops_need_the_token() {
        let needs = |body: &str| p(body).unwrap().needs_token();
        for body in [
            "op=quit",
            "op=update&a=check",
            "op=update&a=install",
            "op=update&a=restart",
            "op=update&a=page",
            "op=update",
            "op=install",
            "op=autoupdate&v=1",
            "op=autostart&v=0",
            "op=openfolder",
            "op=deck",
            "op=source",
            "op=rec&v=1",
            "op=rec&v=0",
            "op=recset&folder=%2Ftmp%2Fx",
            "op=recset&mode=multi&folder=",
            "op=vban&v=1",
            "op=vban&v=0",
            "op=vbanport&v=6981",
            "op=vbanin&slot=0&from=any",
            "op=vbanin&slot=0&on=1",
            "op=vbanin&slot=2&name=Stream3",
            "op=vbanout&slot=0&to=192.168.1.9",
            "op=vbanout&slot=0&on=1",
            "op=vbanout&slot=1&src=2",
            "op=cables&a=page",
            "op=cables&a=splitter",
            "op=cables&a=sound",
            "op=cables&a=midi",
            "op=vst3&a=scan",
            "op=vst3&a=load&ch=0&path=%2Fusr%2Flib%2Fvst3%2FX.vst3&class=00",
            "op=vst3&a=param&ch=0&id=1&value=0.5",
            "op=vst3&a=bypass&ch=0&on=1",
            "op=vst3&a=remove&ch=0",
            "op=midibind&src=note:1:5&target=%2Fvban%2Fon",
            "op=midibind&src=note:1:6&target=%2Frecorder%2Frecording",
        ] {
            assert!(needs(body), "{body} needs the token");
        }
        for body in [
            "op=gain&ch=0&v=-3",
            "op=mute&ch=6&v=1",
            "op=solo&ch=1&v=1",
            "op=route&ch=0&bus=1&v=1",
            "op=link&ch=0&v=1",
            "op=recset&mode=multi&format=wav32f",
            "op=eq&ch=0&v=1",
            "op=band&ch=0&band=1&g=3",
            "op=gate&ch=0&v=1",
            "op=hum&ch=0&v=50",
            "op=denoise&ch=0&v=1",
            "op=dynset&ch=0&key=denoise_amount&v=80",
            "op=duck&ch=1&v=1",
            "op=clipguard&ch=0&v=1",
            "op=dynset&ch=1&key=duck_key&v=1",
            "op=dynset&ch=0&key=clipguard_ceiling&v=-2",
            "op=play",
            "op=pause",
            "op=stop",
            "op=seek&v=3",
            "op=playto&bus=0&v=1",
            "op=scene&name=Live&act=load",
            "op=scene&name=Live&act=save",
            "op=name&ch=0&v=Mic",
            "op=theme&v=dark",
            "op=listen&v=",
            "op=show",
            "op=midibind&src=cc:1:7&target=%2Fstrips%2F1%2Fmute",
            "op=midibind&src=note:1:7&target=scene:Live",
            "op=save",
            "op=reconnect",
            "op=midi&a=learn",
            "op=cable&ch=0&v=1",
            "op=cables&a=seen",
            "op=nosuchop",
        ] {
            assert!(!needs(body), "{body} is a mixer control");
        }
    }
}
