//! The mixer's state as `/api/state` and `/api/events` send it (docs/api.md,
//! "The state"). Only what the window shows is read; every field has a
//! default, so a field that an older or newer mixer leaves out is no error.

use serde::Deserialize;

/// Number of input strips (channels 0 to 7); `layout` says how many are in use.
pub const STRIPS: usize = 8;
/// Number of buses (channels 8 to 15: V1 to V5, B1 to B3).
pub const BUSES: usize = 8;
/// Number of virtual buses (V1 to V5); the output buses come after them.
pub const NV: usize = 5;
/// The buses' short names, bit 0 to bit 7 of `routes`.
pub const BUS_IDS: [&str; BUSES] = ["V1", "V2", "V3", "V4", "V5", "B1", "B2", "B3"];

/// One state message.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct State {
    /// The JACK client name (Linux) or the app's name.
    pub client: String,
    /// Sample rate, Hz.
    pub sr: u32,
    /// Buffer size, frames.
    pub bs: u32,
    /// One buffer's length, ms.
    pub period: f64,
    /// Round-trip latency, ms.
    pub rtt: f64,
    /// Audio load, percent.
    pub cpu: f64,
    /// Dropouts since start.
    pub xruns: u64,
    /// Virtual cables in use.
    pub cables: u32,
    /// Goes up when what a channel menu lists changes.
    #[serde(rename = "devRev")]
    pub dev_rev: u64,
    /// The status line.
    pub status: String,
    /// A strip is soloed.
    #[serde(rename = "anySolo")]
    pub any_solo: bool,
    /// Which channels are in use.
    pub layout: Layout,
    /// The 16 channels: 8 strips, then 8 buses.
    pub ch: Vec<Chan>,
    /// The recorder.
    pub rec: Rec,
    /// The player; `play_to` says which buses it feeds.
    pub player: Player,
    /// The buses the player feeds (bit 0 = V1).
    #[serde(rename = "playTo")]
    pub play_to: u32,
    /// The current scene ("" = none).
    pub scene: String,
    /// The saved scenes.
    pub scenes: Vec<String>,
    /// Where recordings go.
    pub disk: Option<Disk>,
    /// Settings of the program.
    pub app: App,
    /// VBAN: on, the port, the streams.
    pub vban: Vban,
    /// The updater, if there is one.
    pub update: Option<Update>,
    /// MIDI, once it runs.
    pub midi: Option<Midi>,
    /// The recordings.
    pub takes: TakesInfo,
}

/// How many strips, V buses and B buses are in use (strips 1 to `strips`,
/// V1 to V`v`, B1 to B`b`); the others are hidden. An older mixer sends
/// none: the classic 6 / 3 / 2.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(default)]
pub struct Layout {
    /// Strips in use, 1 to 8.
    pub strips: usize,
    /// V buses in use, 1 to 5.
    pub v: usize,
    /// B buses in use, 2 to 3.
    pub b: usize,
}

impl Default for Layout {
    fn default() -> Self {
        Layout { strips: 6, v: 3, b: 2 }
    }
}

impl Layout {
    /// The fewest of each (the `layout` command's limits).
    pub const MIN: Layout = Layout { strips: 1, v: 1, b: 2 };
    /// The most of each.
    pub const MAX: Layout = Layout { strips: STRIPS, v: NV, b: BUSES - NV };
}

/// The updater.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Update {
    /// `idle`, `checking`, `current`, `available`, `downloading`, ...
    pub phase: String,
    /// This version.
    pub current: Option<String>,
    /// The newest release.
    pub latest: Option<String>,
    /// What it says.
    pub message: Option<String>,
    /// Bytes downloaded and in all.
    pub got: u64,
    /// Bytes in all.
    pub total: u64,
    /// Automatic updates.
    pub auto: bool,
    /// It can install by itself.
    #[serde(rename = "canInstall")]
    pub can_install: bool,
    /// Seconds since it last looked.
    #[serde(rename = "checkedAgo")]
    pub checked_ago: Option<f64>,
    /// Counts up with every change of the updater (what the notes belong to).
    #[serde(default)]
    pub rev: u64,
}

/// `GET /api/devices`: what each channel can be connected to.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Devices {
    /// Whether virtual cables work.
    pub cables: CablesOk,
    /// The sound server's streams are listed.
    pub pulse: bool,
    /// What a strip can connect to.
    pub strip: Vec<Cand>,
    /// What a bus can connect to.
    pub bus: Vec<Cand>,
    /// Apps' playback streams, each in at most one channel's cable (`Stream::ch`, -1 = none).
    pub play: Vec<Stream>,
    /// Streams that record.
    pub rec: Vec<Stream>,
    /// Per channel.
    pub ch: Vec<DevChan>,
}

/// Whether virtual cables work.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct CablesOk {
    /// They work.
    pub ok: bool,
    /// Why not.
    pub why: String,
    /// None installed (Windows, macOS).
    pub none: bool,
}

/// Something a channel can connect to.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Cand {
    /// The name used in `dev`.
    pub client: String,
    /// What to show.
    pub label: String,
    /// `device`, `app`, `monitor`.
    pub kind: String,
    /// The system's default.
    pub default: bool,
}

/// An app's stream.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Stream {
    /// Its id for `stream`.
    pub id: serde_json::Value,
    /// Name of the app that owns the stream.
    pub app: String,
    /// What it plays.
    pub media: String,
    /// The device it is on.
    pub on: String,
    /// The channel whose cable it is in, or -1.
    pub ch: i64,
}

impl Default for Stream {
    fn default() -> Self {
        Stream { id: serde_json::Value::Null, app: String::new(), media: String::new(), on: String::new(), ch: -1 }
    }
}

/// A channel in `/api/devices`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct DevChan {
    /// `1` ... `B3`.
    pub id: String,
    /// Its virtual cable.
    pub cable: DevCable,
    /// What it is connected to now.
    pub conn: Vec<String>,
    /// Its `connect` lines.
    pub connect: Vec<String>,
}

/// A channel's virtual cable.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct DevCable {
    /// The cable is created.
    pub on: bool,
    /// The cable's name as other apps list it.
    pub name: String,
}

impl Devices {
    /// Read `/api/devices`.
    pub fn parse(json: &str) -> Result<Devices, String> {
        // lint-allow(flattened-error): the String is the crate's error type and shown to the user
        serde_json::from_str(json).map_err(|e| format!("devices: {e}"))
    }
}

/// A channel.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Chan {
    /// `1` to `8`, `V1` ... `B3`.
    pub id: String,
    /// The name shown on the strip or bus.
    pub name: String,
    /// An input strip (not a bus).
    pub strip: bool,
    /// The fader, dB.
    pub gain: f64,
    /// Input gain, dB.
    pub trim: f64,
    /// Pan or balance, -1 to 1.
    pub pan: f64,
    /// Silences the channel's output.
    pub mute: bool,
    /// Sums left and right into one signal.
    pub mono: bool,
    /// Recorded.
    pub link: bool,
    /// Soloed (strips only).
    pub solo: bool,
    /// The buses it feeds, bit 0 = V1.
    pub routes: u32,
    /// Buses only: what reaches it, one bit per channel (bits 0..8 strips, 8..16 buses).
    pub from: u32,
    /// Buses only: what reaches it only through other buses.
    pub via: u32,
    /// Buses only: the limiter, dBFS (12 = off).
    pub limit: f64,
    /// Buses only: the limiter's gain reduction now, dB.
    #[serde(rename = "limGr")]
    pub lim_gr: f64,
    /// Output level, [left, right] dB.
    pub m: [f64; 2],
    /// Input level, [left, right] dB.
    pub mi: [f64; 2],
    /// What it is connected to.
    pub conn: String,
    /// What the menu button says.
    pub dev: String,
    /// It has a virtual cable.
    pub cable: bool,
    /// The channel's equalizer.
    pub eq: Eq,
    /// Strips only: gate, compressor, hum remover, noise suppressor, ducker,
    /// clip guard.
    #[serde(rename = "dyn")]
    pub dynamics: Option<Dyn>,
    /// Strips only: the Passion Fruit tone pad.
    pub pf: Option<Pf>,
}

impl Default for Chan {
    fn default() -> Self {
        Chan {
            id: String::new(),
            name: String::new(),
            strip: false,
            gain: 0.0,
            trim: 0.0,
            pan: 0.0,
            mute: false,
            mono: false,
            link: false,
            solo: false,
            routes: 0,
            from: 0,
            via: 0,
            limit: 12.0,
            lim_gr: 0.0,
            m: [-60.0; 2],
            mi: [-60.0; 2],
            conn: String::new(),
            dev: String::new(),
            cable: false,
            eq: Eq::default(),
            dynamics: None,
            pf: None,
        }
    }
}

/// A channel's EQ.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Eq {
    /// The EQ is applied to the signal.
    pub on: bool,
    /// The six bands.
    pub b: Vec<Band>,
}

/// One EQ band, as the state sends it: `[on, type, Hz, dB, Q]`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Band(pub u8, pub String, pub f64, pub f64, pub f64);

impl Band {
    /// The band is on.
    pub fn on(&self) -> bool {
        self.0 != 0
    }
}

/// A strip's Passion Fruit tone pad: a point in the unit circle.
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Pf {
    /// The pad is applied to the signal.
    pub on: bool,
    /// Warm (−1) to bright (+1).
    pub x: f64,
    /// Soft (−1) to presence and echo (+1).
    pub y: f64,
}

/// A strip's dynamics.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Dyn {
    /// The gate is active (its 5 settings are in `g`).
    pub gate: bool,
    /// Compressor on.
    pub comp: bool,
    /// Hum remover: 50, 60, 0 = off.
    pub hum: u32,
    /// Noise suppressor on.
    pub dn: bool,
    /// The gate's 5 settings, in the order of `dynset`'s table.
    pub g: Vec<f64>,
    /// The compressor's 6 settings.
    pub c: Vec<f64>,
    /// The noise suppressor's setting (amount, %).
    pub d: Vec<f64>,
    /// The gate's gain reduction now, dB.
    pub ggr: f64,
    /// The compressor's gain reduction now, dB.
    pub cgr: f64,
    /// How far the noise suppressor turned the strip down, dB.
    pub dgr: f64,
    /// Ducker on.
    pub dk: bool,
    /// The ducker's 6 settings (the first is the key strip, 1 to 8).
    pub k: Vec<f64>,
    /// How far the ducker turned the strip down now, dB (≤ 0).
    pub kgr: f64,
    /// Clip guard on.
    pub cg: bool,
    /// The clip guard's setting (ceiling, dBFS).
    pub cgs: Vec<f64>,
    /// How far the clip guard held the strip down lately, dB (≥ 0).
    pub cggr: f64,
}

impl Dyn {
    /// Anything of the dynamics section is on (the DYN button lights).
    pub fn any(&self) -> bool {
        self.gate || self.comp || self.hum != 0 || self.dn || self.dk || self.cg
    }
}

/// The recorder.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Rec {
    /// Recording.
    pub on: bool,
    /// `mix` or `multi` (the setting).
    pub mode: String,
    /// `mp3`, `wav16`, `wav24`, `wav32f`.
    pub format: String,
    /// MP3 bitrate.
    pub kbps: u32,
    /// The folder as written.
    pub folder: String,
    /// The running take's length, s.
    pub secs: f64,
    /// Why it cannot record.
    pub error: Option<String>,
}

/// The file player: what is loaded, its state and its position.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Player {
    /// `stopped`, `playing`, `paused`.
    pub state: String,
    /// Position, s.
    pub pos: f64,
    /// Length, s.
    pub dur: f64,
    /// The take loaded.
    pub take: Option<String>,
}

/// The disk recordings go to.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Disk {
    /// Bytes.
    pub total: u64,
    /// Bytes free.
    pub free: u64,
    /// Less than 1 GB free.
    pub low: bool,
}

/// The program's settings.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct App {
    /// `dark`, `light`, `auto`.
    pub theme: String,
    /// `classic`, `console`, `milkyway`.
    pub look: String,
    /// `linux`, `windows`, `macos`.
    pub platform: String,
    /// "Closing the window keeps it running".
    #[serde(rename = "closeToTray")]
    pub close_to_tray: bool,
    /// Starts with the system.
    pub autostart: bool,
    /// In the application menu.
    pub installed: bool,
    /// The page's zoom, 0.5 to 2.
    pub zoom: f64,
    /// The output listened on: `Some("")` none, `None` not asked yet.
    pub listen: Option<String>,
    /// Windows and macOS: the first-start cables window is still to be shown.
    pub welcome: bool,
}

/// VBAN network audio: the listening port, the 8 incoming streams and the outgoing ones.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Vban {
    /// VBAN is switched on; `listening` says whether the port was bound.
    pub on: bool,
    /// The UDP port it listens on.
    pub port: u16,
    /// This computer's addresses.
    pub ips: Vec<VbanIp>,
    /// The port bound, if it is.
    pub listening: Option<u16>,
    /// Why it does not work.
    pub error: Option<String>,
    /// The 8 incoming streams.
    #[serde(rename = "in")]
    pub ins: Vec<VbanIn>,
    /// The 8 outgoing streams.
    pub out: Vec<VbanOut>,
    /// Streams heard on the port.
    pub seen: Vec<VbanSeen>,
}

/// One of this computer's addresses.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct VbanIp {
    /// The interface.
    #[serde(rename = "if")]
    pub iface: String,
    /// The address.
    pub ip: String,
}

/// An incoming VBAN stream.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct VbanIn {
    /// This incoming stream is enabled; `state` says what it is doing.
    pub on: bool,
    /// The VBAN stream name this slot is for.
    pub name: String,
    /// The sender's address, `any` or empty.
    pub from: String,
    /// The strip it plays into, 0 to 7.
    pub strip: u8,
    /// Reserve, ms.
    pub buffer: f64,
    /// What it is doing, as text.
    pub text: String,
    /// `off`, `blocked`, `waiting`, `receiving`.
    pub state: String,
}

/// An outgoing VBAN stream.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct VbanOut {
    /// This outgoing stream is enabled; `state` says what it is doing.
    pub on: bool,
    /// The VBAN stream name put in the packets.
    pub name: String,
    /// Where it goes.
    pub to: String,
    /// The UDP port.
    pub port: u16,
    /// The channel it sends, 0 to 15.
    pub src: u8,
    /// `int16`, `int24`, `int32`, `float32`.
    pub format: String,
    /// 1 or 2.
    pub channels: u8,
    /// What it is doing, as text.
    pub text: String,
    /// `off`, `blocked`, `sending`.
    pub state: String,
}

/// A stream heard on the port.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct VbanSeen {
    /// The VBAN stream name in the packets heard.
    pub name: String,
    /// Who sends it.
    pub from: String,
    /// Its sample rate.
    pub sr: u32,
    /// Its channels.
    pub ch: u32,
    /// Sample format, as text.
    pub format: String,
}

/// MIDI controllers.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Midi {
    /// MIDI works on this system.
    pub available: bool,
    /// The chosen input port ("" none).
    #[serde(rename = "in")]
    pub input: String,
    /// The chosen output port.
    pub out: String,
    /// The input is open.
    #[serde(rename = "inOpen")]
    pub in_open: bool,
    /// The output is open.
    #[serde(rename = "outOpen")]
    pub out_open: bool,
    /// The input ports there are.
    pub ins: Vec<String>,
    /// The output ports there are.
    pub outs: Vec<String>,
    /// Why a port did not open.
    pub error: Option<String>,
    /// The last message, as text.
    pub last: Option<String>,
    /// Learning: what was caught.
    pub learn: Option<MidiLearn>,
    /// Every control bound to a target, as listed in the MIDI dialog.
    pub bindings: Vec<MidiBinding>,
}

/// What learning caught.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MidiLearn {
    /// The control, `cc:1:7` ...
    pub src: Option<String>,
    /// A suggested name for the control.
    pub name: Option<String>,
    /// The suggested mode.
    pub mode: Option<String>,
}

/// A MIDI control bound to something it drives (`target`).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MidiBinding {
    /// The control.
    pub src: String,
    /// The name given to the control, shown in the bindings list.
    pub name: String,
    /// What it drives.
    pub target: String,
    /// What it drives, as text.
    pub label: String,
    /// How it is read.
    pub mode: String,
    /// Soft takeover.
    pub takeover: bool,
    /// Sends the value back.
    pub feedback: bool,
}

/// The recordings' list, in short.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct TakesInfo {
    /// Goes up when the list changes.
    pub rev: u64,
    /// How many.
    pub count: u64,
    /// The newest one's key.
    pub newest: Option<String>,
}

/// `GET /api/takes`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Takes {
    /// The list's revision.
    pub rev: u64,
    /// The recordings, oldest first.
    pub takes: Vec<Take>,
}

/// One recording.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Take {
    /// The id commands use to name this take.
    pub key: String,
    /// Its number in the list.
    pub n: u64,
    /// When, as text (`null` for a file whose name has no time stamp).
    pub when: Option<String>,
    /// What it is called.
    pub label: String,
    /// Its length, s.
    pub secs: f64,
    /// Its sample rate.
    pub sr: u32,
    /// Its format, as text.
    pub fmt: String,
}

impl State {
    /// Read one state message.
    pub fn parse(json: &str) -> Result<State, String> {
        // lint-allow(flattened-error): the String is the crate's error type and shown to the user
        let mut s: State = serde_json::from_str(json).map_err(|e| format!("state: {e}"))?;
        // the window indexes the channels by these counts
        let (l, lo, hi) = (s.layout, Layout::MIN, Layout::MAX);
        s.layout =
            Layout { strips: l.strips.clamp(lo.strips, hi.strips), v: l.v.clamp(lo.v, hi.v), b: l.b.clamp(lo.b, hi.b) };
        Ok(s)
    }

    /// Channel `ch` (strips, then the buses) is in use.
    pub fn in_use(&self, ch: usize) -> bool {
        let l = self.layout;
        match ch.checked_sub(STRIPS) {
            None => ch < l.strips,
            Some(b) if b < NV => b < l.v,
            Some(b) => b - NV < l.b,
        }
    }

    /// The strips (at most 8).
    pub fn strips(&self) -> &[Chan] {
        &self.ch[..self.ch.len().min(STRIPS)]
    }

    /// The buses (at most 8).
    pub fn buses(&self) -> &[Chan] {
        let n = self.ch.len();
        &self.ch[n.min(STRIPS)..n.min(STRIPS + BUSES)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_canned_state_reads() {
        let s = State::parse(include_str!("../../gui/tests/pages/canned/state.json")).unwrap();
        let v2 = s.ch.iter().find(|c| c.id == "V2").unwrap();
        assert_eq!(s.ch[0].name, "Mic");
        assert!(s.ch[0].dynamics.is_some() && v2.dynamics.is_none());
        assert_eq!(v2.limit, 12.0, "an older state without a limiter reads as off");
        assert_eq!(s.ch[0].eq.b.len(), 6);
        assert_eq!(s.ch[0].eq.b[0], Band(1, "lowshelf".into(), 100.0, 0.0, 0.71));
        assert_eq!(s.ch[0].dynamics.as_ref().unwrap().c.len(), 6);
    }

    #[test]
    fn the_canned_devices_read() {
        let d = Devices::parse(include_str!("../../gui/tests/pages/canned/devices.json")).unwrap();
        assert_eq!(d.ch.len(), 11);
        assert_eq!(d.strip[1].client, "Firefox");
        assert_eq!(d.ch[9].connect, ["^OBS:input_1$"]);
        assert!(!d.cables.ok);
    }

    #[test]
    fn missing_fields_are_no_error() {
        let s = State::parse("{}").unwrap();
        assert!(s.ch.is_empty() && s.strips().is_empty() && s.buses().is_empty());
    }

    /// The classic layout (also an older mixer's, which sends none) hides
    /// strips 7-8, V4, V5 and B3; a route bit is the bus's place in BUS_IDS.
    #[test]
    fn the_classic_layout_hides_the_new_channels() {
        let s = State::parse(r#"{"layout":{"strips":6,"v":3,"b":2}}"#).unwrap();
        assert_eq!(State::parse("{}").unwrap().layout, s.layout);
        let hidden: Vec<&str> = (0..STRIPS + BUSES).filter(|&c| !s.in_use(c)).map(|c| crate::menus::IDS[c]).collect();
        assert_eq!(hidden, ["7", "8", "V4", "V5", "B3"]);
        assert_eq!(BUS_IDS.iter().position(|&b| b == "B1"), Some(5), "B1 is route bit 5");
        let wild = State::parse(r#"{"layout":{"strips":0,"v":9,"b":1}}"#).unwrap();
        assert_eq!(wild.layout, Layout { strips: 1, v: NV, b: 2 }, "kept within the limits");
    }

    /// A file without a time stamp (`"when":null`) is one take of the
    /// list, not a reason to show no list at all.
    #[test]
    fn a_take_without_a_time_stamp_keeps_the_list() {
        let t: Takes = serde_json::from_str(
            r#"{"rev":1,"takes":[{"key":"a","when":null,"label":"x","secs":1,"sr":48000,"fmt":"WAV"},
                {"key":"b","when":"30 Nov 12:00","label":"y","secs":2,"sr":48000,"fmt":"MP3"}]}"#,
        )
        .unwrap();
        assert_eq!(t.takes.len(), 2);
        assert_eq!(t.takes[0].when, None);
    }
}
