//! The board: its outputs (VBAN streams into BananaSplit) and its pads,
//! saved as `soundboard.json` in BananaSplit's config folder.

use serde::{Deserialize, Serialize};
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

/// Most outputs a board can have (BananaSplit takes 8 incoming streams).
pub const MAX_OUTPUTS: usize = 8;
/// Lowest pad or master volume in dB; at or below it the pad is silent.
pub const MIN_DB: f32 = -60.0;
/// Highest pad or master volume in dB.
pub const MAX_DB: f32 = 12.0;

/// One VBAN stream the board sends: BananaSplit plays it into one strip,
/// and that strip's routes decide which buses hear it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Output {
    /// The VBAN stream name, 1 to 16 printable ASCII characters.
    pub name: String,
    /// Where BananaSplit listens (127.0.0.1 when it runs on this computer).
    pub host: Ipv4Addr,
    /// BananaSplit's VBAN port (6980 by default).
    pub port: u16,
    /// The strip it plays into, 1 to 6 (used by "Set up in BananaSplit").
    pub strip: u8,
}

impl Output {
    /// A new output on this computer at the default VBAN port.
    pub fn local(name: &str, strip: u8) -> Output {
        Output { name: name.to_string(), host: Ipv4Addr::LOCALHOST, port: bananasplit_core::vban::DEFAULT_PORT, strip }
    }
}

/// A MIDI message that triggers a pad.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MidiBind {
    /// A note-on (velocity above 0) on `channel` (0 to 15).
    Note {
        /// MIDI channel, 0 to 15.
        channel: u8,
        /// Note number, 0 to 127.
        note: u8,
    },
    /// A control change with a value of 64 or more (a button's press).
    Cc {
        /// MIDI channel, 0 to 15.
        channel: u8,
        /// Controller number, 0 to 127.
        cc: u8,
    },
    /// A program change.
    Program {
        /// MIDI channel, 0 to 15.
        channel: u8,
        /// Program number, 0 to 127.
        program: u8,
    },
}

impl MidiBind {
    /// The trigger in a MIDI message, if it is one: a note-on with a
    /// velocity, a CC at 64 or more, or a program change. Note-offs, CC
    /// releases and everything else give `None`.
    pub fn from_message(msg: &[u8]) -> Option<MidiBind> {
        let (&status, rest) = msg.split_first()?;
        let channel = status & 0x0F;
        match (status & 0xF0, rest) {
            (0x90, [note, vel, ..]) if *vel > 0 => Some(MidiBind::Note { channel, note: note & 0x7F }),
            (0xB0, [cc, val, ..]) if *val >= 64 => Some(MidiBind::Cc { channel, cc: cc & 0x7F }),
            (0xC0, [program, ..]) => Some(MidiBind::Program { channel, program: program & 0x7F }),
            _ => None,
        }
    }

    /// Short text for the pad editor, like `Note 36 ch 10`.
    pub fn label(&self) -> String {
        match *self {
            MidiBind::Note { channel, note } => format!("Note {note} ch {}", channel + 1),
            MidiBind::Cc { channel, cc } => format!("CC {cc} ch {}", channel + 1),
            MidiBind::Program { channel, program } => format!("Program {program} ch {}", channel + 1),
        }
    }
}

/// What pressing a pad that is already playing does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Retrigger {
    /// Stop it (press once to play, again to stop).
    #[default]
    Stop,
    /// Start it again from the beginning.
    Restart,
    /// Play another copy on top.
    Overlap,
}

/// One pad: a sound file and where it goes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pad {
    /// The name on the pad.
    pub name: String,
    /// A short icon shown on the pad: an emoji or a few characters (empty = none).
    #[serde(default)]
    pub icon: String,
    /// The sound file.
    pub path: PathBuf,
    /// Optional position in the integrated 12-pad banks (one-based).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub panel_slot: Option<usize>,
    /// Stable artwork identity after a clip is replaced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub panel_art: Option<String>,
    /// Volume in dB, [`MIN_DB`] to [`MAX_DB`].
    #[serde(default)]
    pub volume_db: f32,
    /// Which outputs (indexes into [`Board::outputs`]) it plays into.
    #[serde(default = "first_output")]
    pub outputs: Vec<usize>,
    /// What a press does while it plays.
    #[serde(default)]
    pub retrigger: Retrigger,
    /// Play it over and over until it is stopped.
    #[serde(default)]
    pub looped: bool,
    /// The MIDI message that plays it.
    #[serde(default)]
    pub midi: Option<MidiBind>,
    /// The global shortcut that plays it, like `ctrl+alt+F1`.
    #[serde(default)]
    pub hotkey: Option<String>,
}

fn first_output() -> Vec<usize> {
    vec![0]
}

impl Pad {
    /// A pad for `path`, named after the file, into the first output.
    pub fn for_file(path: &Path) -> Pad {
        let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Sound".into());
        Pad {
            name,
            icon: String::new(),
            path: path.to_path_buf(),
            panel_slot: None,
            panel_art: None,
            volume_db: 0.0,
            outputs: first_output(),
            retrigger: Retrigger::Stop,
            looped: false,
            midi: None,
            hotkey: None,
        }
    }
}

/// The whole board.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Board {
    /// The VBAN streams, at least one.
    pub outputs: Vec<Output>,
    /// The pads, in grid order.
    pub pads: Vec<Pad>,
    /// Master volume in dB.
    #[serde(default)]
    pub master_db: f32,
    /// Pads per grid row.
    #[serde(default = "default_columns")]
    pub columns: usize,
}

fn default_columns() -> usize {
    6
}

impl Default for Board {
    fn default() -> Board {
        Board { outputs: vec![Output::local("Soundboard", 6)], pads: Vec::new(), master_db: 0.0, columns: 6 }
    }
}

/// Most characters an icon can have (one emoji can be several).
pub const MAX_ICON_CHARS: usize = 8;

/// An icon text trimmed, without control characters, cut to [`MAX_ICON_CHARS`].
pub fn clean_icon(text: &str) -> String {
    text.trim().chars().filter(|c| !c.is_control()).take(MAX_ICON_CHARS).collect()
}

/// dB to a linear gain; [`MIN_DB`] and below is 0.
pub fn gain(db: f32) -> f32 {
    if db <= MIN_DB { 0.0 } else { 10f32.powf(db.min(MAX_DB) / 20.0) }
}

impl Board {
    /// Read a board from JSON text, then [`Board::fix`] it.
    ///
    /// # Errors
    /// The text is not a board.
    pub fn from_json(text: &str) -> Result<Board, String> {
        // lint-allow(flattened-error): the String is the crate's error type and shown to the user
        let mut b: Board = serde_json::from_str(text).map_err(|e| format!("soundboard.json: {e}"))?;
        b.fix();
        Ok(b)
    }

    /// The board as pretty JSON.
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    /// Put every value back in range: at least one output and at most
    /// [`MAX_OUTPUTS`], invalid stream names replaced, pad outputs that do
    /// not exist dropped, volumes clamped, 1 to 12 columns.
    pub fn fix(&mut self) {
        if self.outputs.is_empty() {
            self.outputs = Board::default().outputs;
        }
        self.outputs.truncate(MAX_OUTPUTS);
        for (i, o) in self.outputs.iter_mut().enumerate() {
            if bananasplit_core::vban::proto::validate_name(&o.name).is_err() {
                o.name = format!("Soundboard{}", i + 1);
            }
            o.strip = o.strip.clamp(1, 6);
            if o.port == 0 {
                o.port = bananasplit_core::vban::DEFAULT_PORT;
            }
        }
        let n = self.outputs.len();
        for p in &mut self.pads {
            p.outputs.retain(|&o| o < n);
            p.outputs.sort_unstable();
            p.outputs.dedup();
            p.volume_db = clamp_db(p.volume_db);
            p.icon = clean_icon(&p.icon);
            if p.hotkey.as_deref().is_some_and(|h| h.trim().is_empty()) {
                p.hotkey = None;
            }
        }
        self.master_db = clamp_db(self.master_db);
        self.columns = self.columns.clamp(1, 12);
    }

    /// Remove output `i` (not the last one): pads that used it lose it,
    /// and the indexes above it move down.
    pub fn remove_output(&mut self, i: usize) {
        if self.outputs.len() <= 1 || i >= self.outputs.len() {
            return;
        }
        self.outputs.remove(i);
        for p in &mut self.pads {
            p.outputs.retain(|&o| o != i);
            for o in &mut p.outputs {
                if *o > i {
                    *o -= 1;
                }
            }
        }
    }

    /// The pad a MIDI message plays, if any.
    pub fn pad_for_midi(&self, bind: MidiBind) -> Option<usize> {
        self.pads.iter().position(|p| p.midi == Some(bind))
    }
}

fn clamp_db(db: f32) -> f32 {
    if db.is_finite() { db.clamp(MIN_DB, MAX_DB) } else { 0.0 }
}

/// Where the board is saved: `soundboard.json` in BananaSplit's config folder.
pub fn board_path() -> PathBuf {
    config_home().join("bananasplit").join("soundboard.json")
}

#[cfg(not(any(windows, target_os = "macos")))]
fn config_home() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(windows)]
fn config_home() -> PathBuf {
    std::env::var_os("APPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join("AppData").join("Roaming")))
        .unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(target_os = "macos")]
fn config_home() -> PathBuf {
    std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join("Library").join("Application Support"))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Read the board at `path`; a missing file is an empty board.
///
/// # Errors
/// The file exists but cannot be read or is not a board.
pub fn load(path: &Path) -> Result<Board, String> {
    match std::fs::read_to_string(path) {
        Ok(t) => Board::from_json(&t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Board::default()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// Save the board to `path`: written to a temporary file next to it, then
/// renamed over it, so a crash never leaves half a file.
///
/// # Errors
/// The folder cannot be made or the file cannot be written.
pub fn save(path: &Path, board: &Board) -> Result<(), String> {
    let err = |e: std::io::Error| format!("{}: {e}", path.display());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(err)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, board.to_json()).map_err(err)?;
    std::fs::rename(&tmp, path).map_err(err)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bananasplit_core::scratch::Scratch;

    #[test]
    fn midi_triggers_are_presses_only() {
        assert_eq!(MidiBind::from_message(&[0x99, 36, 100]), Some(MidiBind::Note { channel: 9, note: 36 }));
        assert_eq!(MidiBind::from_message(&[0x90, 36, 0]), None, "note-on at velocity 0 is a note-off");
        assert_eq!(MidiBind::from_message(&[0x80, 36, 64]), None);
        assert_eq!(MidiBind::from_message(&[0xB0, 20, 127]), Some(MidiBind::Cc { channel: 0, cc: 20 }));
        assert_eq!(MidiBind::from_message(&[0xB0, 20, 0]), None, "button release");
        assert_eq!(MidiBind::from_message(&[0xC3, 5]), Some(MidiBind::Program { channel: 3, program: 5 }));
        assert_eq!(MidiBind::from_message(&[0xF8]), None);
        assert_eq!(MidiBind::from_message(&[]), None);
        assert_eq!(MidiBind::Note { channel: 9, note: 36 }.label(), "Note 36 ch 10");
    }

    #[test]
    fn a_board_survives_json_and_is_fixed_on_load() {
        let mut b = Board::default();
        b.pads.push(Pad::for_file(Path::new("/x/Air horn.flac")));
        b.pads[0].midi = Some(MidiBind::Cc { channel: 1, cc: 7 });
        b.pads[0].hotkey = Some("ctrl+alt+F1".into());
        b.pads[0].icon = "🎺".into();
        let back = Board::from_json(&b.to_json()).unwrap();
        assert_eq!(back, b);
        assert_eq!(back.pads[0].name, "Air horn");

        let bad = r#"{"outputs":[{"name":"","host":"127.0.0.1","port":0,"strip":9}],
            "pads":[{"name":"a","path":"/a.wav","volume_db":99,"outputs":[0,3,0],"hotkey":" "}],
            "columns":0}"#;
        let b = Board::from_json(bad).unwrap();
        assert_eq!(b.outputs[0].name, "Soundboard1");
        assert_eq!((b.outputs[0].port, b.outputs[0].strip), (6980, 6));
        assert_eq!(b.pads[0].outputs, vec![0]);
        assert_eq!(b.pads[0].volume_db, MAX_DB);
        assert_eq!(b.pads[0].hotkey, None);
        assert_eq!(clean_icon("  🎺\n"), "🎺");
        assert_eq!(clean_icon("123456789"), "12345678", "cut to {MAX_ICON_CHARS}");
        assert_eq!(b.columns, 1);
        assert!(Board::from_json("{").is_err());
    }

    #[test]
    fn removing_an_output_renumbers_the_pads() {
        let mut b = Board::default();
        b.outputs.push(Output::local("Me", 5));
        b.outputs.push(Output::local("Chat", 4));
        let mut p = Pad::for_file(Path::new("a.wav"));
        p.outputs = vec![0, 1, 2];
        b.pads.push(p);
        b.remove_output(1);
        assert_eq!(b.pads[0].outputs, vec![0, 1]);
        assert_eq!(b.outputs[1].name, "Chat");
        b.remove_output(0);
        b.remove_output(0);
        assert_eq!(b.outputs.len(), 1, "the last output stays");
    }

    #[test]
    fn gain_is_zero_at_the_bottom() {
        assert_eq!(gain(MIN_DB), 0.0);
        assert!((gain(0.0) - 1.0).abs() < 1e-6);
        assert!((gain(-6.0) - 0.501).abs() < 1e-3);
        assert!((gain(100.0) - gain(MAX_DB)).abs() < 1e-6);
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = Scratch::new("sb-board");
        let path = dir.join("soundboard.json");
        assert_eq!(load(&path).unwrap(), Board::default(), "missing file = empty board");
        let mut b = Board::default();
        b.pads.push(Pad::for_file(Path::new("x.ogg")));
        save(&path, &b).unwrap();
        assert_eq!(load(&path).unwrap(), b);
    }
}
