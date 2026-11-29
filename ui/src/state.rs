//! The mixer's state as `/api/state` and `/api/events` send it (docs/api.md,
//! "The state"). Only what the window shows is read; every field has a
//! default, so a field that an older or newer mixer leaves out is no error.

use serde::Deserialize;

/// Number of input strips (channels 0 to 5).
pub const STRIPS: usize = 6;
/// Number of buses (channels 6 to 10: V1, V2, V3, B1, B2).
pub const BUSES: usize = 5;
/// The buses' short names, bit 0 to bit 4 of `routes`.
pub const BUS_IDS: [&str; BUSES] = ["V1", "V2", "V3", "B1", "B2"];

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
    /// The 11 channels: 6 strips, then 5 buses.
    pub ch: Vec<Chan>,
    /// The recorder.
    pub rec: Rec,
    /// The player.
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
    /// VBAN, only `on` is read here.
    pub vban: Vban,
    /// The updater, if there is one.
    pub update: Option<Update>,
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
    /// Streams that play.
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
    /// The app.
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
    /// `1` ... `B2`.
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
    /// On.
    pub on: bool,
    /// Its name.
    pub name: String,
}

impl Devices {
    /// Read `/api/devices`.
    pub fn parse(json: &str) -> Result<Devices, String> {
        serde_json::from_str(json).map_err(|e| format!("devices: {e}"))
    }
}

/// A channel.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Chan {
    /// `1` to `6`, `V1` ... `B2`.
    pub id: String,
    /// Its name.
    pub name: String,
    /// An input strip (not a bus).
    pub strip: bool,
    /// The fader, dB.
    pub gain: f64,
    /// Input gain, dB.
    pub trim: f64,
    /// Pan or balance, -1 to 1.
    pub pan: f64,
    /// Muted.
    pub mute: bool,
    /// Mono.
    pub mono: bool,
    /// Recorded.
    pub link: bool,
    /// Soloed (strips only).
    pub solo: bool,
    /// The buses it feeds, bit 0 = V1.
    pub routes: u32,
    /// Buses only: what reaches it, bits 0..5 strips, 6..10 buses.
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
    /// The EQ.
    pub eq: Eq,
    /// Strips only: gate, compressor, hum, noise suppressor.
    #[serde(rename = "dyn")]
    pub dynamics: Option<Dyn>,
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
        }
    }
}

/// A channel's EQ.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Eq {
    /// On.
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

/// A strip's dynamics.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Dyn {
    /// Gate on.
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
}

impl Dyn {
    /// Anything of the dynamics section is on (the DYN button lights).
    pub fn any(&self) -> bool {
        self.gate || self.comp || self.hum != 0 || self.dn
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

/// The player.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Player {
    /// `stopped`, `playing`, `paused`.
    pub state: String,
    /// Position, s.
    pub pos: f64,
    /// Length, s.
    pub dur: f64,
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
}

/// VBAN.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Vban {
    /// On.
    pub on: bool,
}

impl State {
    /// Read one state message.
    pub fn parse(json: &str) -> Result<State, String> {
        serde_json::from_str(json).map_err(|e| format!("state: {e}"))
    }

    /// The strips (at most 6).
    pub fn strips(&self) -> &[Chan] {
        &self.ch[..self.ch.len().min(STRIPS)]
    }

    /// The buses (at most 5).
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
        assert_eq!(s.strips().len(), 6);
        assert_eq!(s.buses().len(), 5);
        assert_eq!(s.ch[0].name, "Mic");
        assert_eq!(s.ch[7].id, "V2");
        assert!(s.ch[0].dynamics.is_some() && s.ch[7].dynamics.is_none());
        assert_eq!(s.ch[7].limit, 12.0, "an older state without a limiter reads as off");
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
}
