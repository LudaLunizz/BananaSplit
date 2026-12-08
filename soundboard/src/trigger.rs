//! Everything that presses pads besides the mouse: MIDI controllers, global
//! shortcuts and the command line (`bananasplit-soundboard --play 3`).
//!
//! Each runs on its own thread and goes straight to the player, so pads
//! play while the window is minimised or hidden.

use crate::board::{Board, MidiBind};
use crate::mix::Player;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A change the command line asks of the window (it owns the loading queue).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    /// Open the file picker for pad `n` (0-based; past the last pad = a new pad).
    Pick(usize),
    /// Load this file into pad `n` (0-based; past the last pad = a new pad).
    File(usize, PathBuf),
    /// Set the icon of pad `n` (0-based, an existing pad).
    Icon(usize, String),
}

/// Rename request handled by the companion's UI thread, which owns the saved board.
pub(crate) struct Rename {
    pub number: usize,
    pub revision: String,
    pub name: String,
    pub sound: Option<PathBuf>,
    pub result: std::sync::mpsc::SyncSender<Result<String, String>>,
    pub deadline: std::time::Instant,
}

/// What a remote controller asked the native picker for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum PickKind {
    File,
    Files,
    Folder,
}

/// A native file picker is started on the UI thread and polled over IPC.
pub(crate) enum PickStatus {
    Requested,
    Choosing,
    Chosen(PathBuf),
    /// Import paths chosen; the UI thread adds them as pads.
    Picked(Vec<PathBuf>),
    Added(usize),
    Cancelled,
}
pub(crate) struct PanelPick {
    pub id: String,
    pub kind: PickKind,
    pub status: PickStatus,
}

impl PanelPick {
    /// Take the import paths if the picker finished choosing them.
    pub(crate) fn take_picked(&mut self) -> Option<(PickKind, Vec<PathBuf>)> {
        match std::mem::replace(&mut self.status, PickStatus::Choosing) {
            PickStatus::Picked(paths) => Some((self.kind, paths)),
            other => {
                self.status = other;
                None
            }
        }
    }
}

/// A board change the UI thread (the window or the headless loop) must make:
/// it owns the saved board, the sender, MIDI and the shortcuts.
pub(crate) enum BoardOp {
    Save { number: usize, revision: String, json: String },
    Delete { number: usize, revision: String },
    Master(f32),
    Columns(usize),
    Outputs(String),
    Rescan,
    Setup,
    Status,
}

pub(crate) struct PanelRequest {
    pub op: BoardOp,
    pub result: std::sync::mpsc::SyncSender<Result<String, String>>,
    pub deadline: std::time::Instant,
}

/// The runtime note this process wrote, so an exiting engine never deletes
/// another instance's note.
struct OwnNote {
    note: PathBuf,
    text: String,
    lock: PathBuf,
    token: String,
}

static OWN_NOTE: Mutex<Option<OwnNote>> = Mutex::new(None);

/// What the trigger threads share with the window.
pub struct Shared {
    /// The board as the window last saved it.
    pub board: Mutex<Board>,
    /// The player the pads trigger; locked by the window and the trigger threads.
    pub player: Arc<Mutex<Player>>,
    /// While set, the next MIDI press is bound to this pad instead of playing.
    pub learn: Mutex<Option<usize>>,
    /// The last MIDI press seen (for the window), with the port name.
    pub last_midi: Mutex<Option<(MidiBind, String)>>,
    /// Set when a trigger thread changed the board (MIDI learn).
    pub board_changed: std::sync::atomic::AtomicBool,
    /// Changes from the command line, taken by the window.
    pub edits: Mutex<Vec<Edit>>,
    pub(crate) rename: Mutex<Option<Rename>>,
    pub(crate) request: Mutex<Option<PanelRequest>>,
    pub(crate) panel_pick: Mutex<Option<PanelPick>>,
    /// A remote controller asked to show the pad editor.
    pub show_window: std::sync::atomic::AtomicBool,
    /// A remote controller asked the headless engine to stop.
    pub quit: std::sync::atomic::AtomicBool,
    /// The window asks to be redrawn.
    pub repaint: Mutex<Option<Box<dyn Fn() + Send>>>,
}

impl Shared {
    /// Wraps `board` and `player` with no pending learn, last MIDI press or repaint callback.
    pub fn new(board: Board, player: Arc<Mutex<Player>>) -> Arc<Shared> {
        Arc::new(Shared {
            board: Mutex::new(board),
            player,
            learn: Mutex::new(None),
            last_midi: Mutex::new(None),
            board_changed: Default::default(),
            edits: Mutex::new(Vec::new()),
            rename: Mutex::new(None),
            request: Mutex::new(None),
            panel_pick: Mutex::new(None),
            show_window: Default::default(),
            quit: Default::default(),
            repaint: Mutex::new(None),
        })
    }

    pub(crate) fn repaint(&self) {
        if let Some(f) = &*lock(&self.repaint) {
            f();
        }
    }

    /// Triggers `pad` on the player, then asks the window to redraw.
    pub fn press(&self, pad: usize) {
        lock(&self.player).trigger(pad);
        self.repaint();
    }

    /// Stop every pad.
    pub fn stop_all(&self) {
        lock(&self.player).stop_all();
        self.repaint();
    }

    /// A MIDI message arrived from `port`.
    pub fn midi(&self, port: &str, msg: &[u8]) {
        let Some(bind) = MidiBind::from_message(msg) else { return };
        *lock(&self.last_midi) = Some((bind, port.to_string()));
        let learning = lock(&self.learn).take();
        if let Some(pad) = learning {
            let mut b = lock(&self.board);
            // One message, one pad: take it off any other pad first.
            for p in &mut b.pads {
                if p.midi == Some(bind) {
                    p.midi = None;
                }
            }
            if let Some(p) = b.pads.get_mut(pad) {
                p.midi = Some(bind);
            }
            self.board_changed.store(true, std::sync::atomic::Ordering::SeqCst);
        } else {
            let pad = lock(&self.board).pad_for_midi(bind);
            if let Some(pad) = pad {
                lock(&self.player).trigger(pad);
            }
        }
        self.repaint();
    }
}

/// Lock a mutex, also after a panic in another thread.
pub fn lock<T: ?Sized>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------------------
// MIDI
// ---------------------------------------------------------------------------

/// Open MIDI inputs. Dropping it closes them.
pub struct Midi {
    conns: Vec<midir::MidiInputConnection<()>>,
    /// The ports listened to, by name.
    pub ports: Vec<String>,
}

impl Midi {
    /// Listen to every MIDI input there is now.
    ///
    /// # Errors
    /// The system's MIDI service cannot be opened.
    pub fn open_all(shared: &Arc<Shared>) -> Result<Midi, String> {
        // lint-allow(flattened-error): the String is the crate's error type and shown to the user
        let probe = midir::MidiInput::new("BananaSplit Soundboard").map_err(|e| e.to_string())?;
        let ports = probe.ports();
        let mut m = Midi { conns: Vec::new(), ports: Vec::new() };
        for port in &ports {
            // lint-allow(swallowed-error): a port that cannot be named is skipped, the others still listen
            let Ok(name) = probe.port_name(port) else { continue };
            // Our own ALSA "Midi Through" port echoes nothing useful.
            if name.contains("Midi Through") {
                continue;
            }
            // lint-allow(swallowed-error): a port that cannot be opened is skipped, the others still listen
            let Ok(mut input) = midir::MidiInput::new("BananaSplit Soundboard") else { continue };
            input.ignore(midir::Ignore::All);
            let (s, n) = (shared.clone(), name.clone());
            if let Ok(c) = input.connect(port, "soundboard-in", move |_, msg, _| s.midi(&n, msg), ()) {
                m.conns.push(c);
                m.ports.push(name);
            }
        }
        Ok(m)
    }

    /// Number of open inputs.
    pub fn len(&self) -> usize {
        self.conns.len()
    }

    /// Whether no input is open.
    pub fn is_empty(&self) -> bool {
        self.conns.is_empty()
    }
}

// ---------------------------------------------------------------------------
// Global shortcuts
// ---------------------------------------------------------------------------

/// The registered global shortcuts.
///
/// On Linux these work in an X11 session; under Wayland the desktop does
/// not let programs take keys, so use a desktop shortcut that runs
/// `bananasplit-soundboard --play N` instead.
pub struct Hotkeys {
    manager: Option<global_hotkey::GlobalHotKeyManager>,
    registered: Vec<(global_hotkey::hotkey::HotKey, usize)>,
    map: Arc<Mutex<Vec<(u32, usize)>>>,
    /// Why shortcuts are not available, if they are not.
    pub unavailable: Option<String>,
}

impl Hotkeys {
    /// No shortcuts at all (the window drawn in a test).
    pub fn off(why: &str) -> Hotkeys {
        Hotkeys { manager: None, registered: Vec::new(), map: Arc::default(), unavailable: Some(why.into()) }
    }

    /// No window: on Windows and macOS the shortcut manager needs an event
    /// loop on its thread, so say so instead of registering dead bindings.
    /// Linux X11 keeps the normal manager; Wayland already reports its own
    /// limit in [`Hotkeys::new`].
    pub fn new_headless(shared: &Arc<Shared>) -> Hotkeys {
        #[cfg(any(windows, target_os = "macos"))]
        {
            let _ = shared;
            Hotkeys::off(
                "global shortcuts need a window event loop; use a desktop shortcut that runs bananasplit-soundboard --play N, or open the standalone window",
            )
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            Hotkeys::new(shared)
        }
    }

    /// The manager, and a thread that presses pads on shortcut events.
    /// Must be called on the thread that runs the window's event loop.
    pub fn new(shared: &Arc<Shared>) -> Hotkeys {
        let map: Arc<Mutex<Vec<(u32, usize)>>> = Arc::default();
        if wayland_only() {
            return Hotkeys {
                manager: None,
                registered: Vec::new(),
                map,
                unavailable: Some("global shortcuts need an X11 session; under Wayland add a desktop shortcut that runs bananasplit-soundboard --play N".into()),
            };
        }
        let manager = match global_hotkey::GlobalHotKeyManager::new() {
            Ok(m) => m,
            Err(e) => {
                return Hotkeys { manager: None, registered: Vec::new(), map, unavailable: Some(e.to_string()) };
            }
        };
        let (s, m) = (shared.clone(), map.clone());
        global_hotkey::GlobalHotKeyEvent::set_event_handler(Some(move |ev: global_hotkey::GlobalHotKeyEvent| {
            if ev.state != global_hotkey::HotKeyState::Pressed {
                return;
            }
            let pad = lock(&m).iter().find(|(id, _)| *id == ev.id).map(|&(_, p)| p);
            if let Some(pad) = pad {
                s.press(pad);
            }
        }));
        Hotkeys { manager: Some(manager), registered: Vec::new(), map, unavailable: None }
    }

    /// Register the board's shortcuts (replacing the old ones). Returns
    /// one message per shortcut that could not be taken.
    pub fn apply(&mut self, board: &Board) -> Vec<String> {
        let Some(mgr) = &self.manager else { return Vec::new() };
        for (hk, _) in self.registered.drain(..) {
            let _ = mgr.unregister(hk);
        }
        let mut errors = Vec::new();
        let mut map = Vec::new();
        for (i, p) in board.pads.iter().enumerate() {
            let Some(text) = p.hotkey.as_deref() else { continue };
            match parse_hotkey(text) {
                Ok(hk) => match mgr.register(hk) {
                    Ok(()) => {
                        self.registered.push((hk, i));
                        map.push((hk.id(), i));
                    }
                    Err(e) => errors.push(format!("{}: {text}: {e}", p.name)),
                },
                Err(e) => errors.push(format!("{}: {e}", p.name)),
            }
        }
        *lock(&self.map) = map;
        errors
    }
}

/// A shortcut from text like `ctrl+alt+F1` or `shift+KeyQ`.
///
/// # Errors
/// The text is not a shortcut.
pub fn parse_hotkey(text: &str) -> Result<global_hotkey::hotkey::HotKey, String> {
    // lint-allow(flattened-error): the String is the crate's error type and shown to the user
    text.trim().parse::<global_hotkey::hotkey::HotKey>().map_err(|e| format!("{text:?} is not a shortcut ({e})"))
}

#[cfg(target_os = "linux")]
fn wayland_only() -> bool {
    let set = |v: &str| std::env::var_os(v).is_some_and(|d| !d.is_empty());
    // Under Wayland, X11 shortcuts only fire while an X11 window has the focus.
    set("WAYLAND_DISPLAY") || !set("DISPLAY")
}

#[cfg(not(target_os = "linux"))]
fn wayland_only() -> bool {
    false
}

// ---------------------------------------------------------------------------
// The command line: a running board takes --play / --stop from another start
// ---------------------------------------------------------------------------

/// The note a running board leaves for `--play`: `port token` on one line,
/// readable by this user only.
pub fn remote_note() -> PathBuf {
    runtime_dir().join("bananasplit").join("soundboard.remote")
}

#[cfg(not(any(windows, target_os = "macos")))]
fn runtime_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(std::env::temp_dir)
}

#[cfg(windows)]
fn runtime_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(std::env::temp_dir)
}

#[cfg(target_os = "macos")]
fn runtime_dir() -> PathBuf {
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library").join("Caches")).unwrap_or_else(std::env::temp_dir)
}

/// A command from the command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Remote {
    /// Press the pad with this number (1 = first) or name.
    Play(String),
    /// Stop every pad.
    Stop,
    /// Is a board running?
    Ping,
    /// Open the file picker for pad N (1 = first; past the last = a new pad).
    Load(usize),
    /// Load this file into pad N (1 = first; past the last = a new pad).
    Set(usize, String),
    /// Set the icon of pad N (empty text clears it).
    Icon(usize, String),
}

impl Remote {
    fn line(&self) -> String {
        match self {
            Remote::Play(p) => format!("play {p}"),
            Remote::Stop => "stop".into(),
            Remote::Ping => "ping".into(),
            Remote::Load(n) => format!("load {n}"),
            Remote::Set(n, f) => format!("set {n} {f}"),
            Remote::Icon(n, t) => format!("icon {n} {t}"),
        }
    }
}

/// The pad a `--play` argument means: a number from 1, else a pad name
/// (without regard to case).
pub fn find_pad(board: &Board, what: &str) -> Option<usize> {
    let what = what.trim();
    if let Ok(n) = what.parse::<usize>() {
        return (1..=board.pads.len()).contains(&n).then(|| n - 1);
    }
    board.pads.iter().position(|p| p.name.eq_ignore_ascii_case(what))
}

/// Listen for commands on 127.0.0.1 and leave the note. The listener
/// thread runs until the program ends.
///
/// # Errors
/// No port could be opened or the note could not be written.
pub fn serve(shared: Arc<Shared>) -> Result<(), String> {
    // lint-allow(flattened-error): the String is the crate's error type and shown to the user
    let l = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    // lint-allow(flattened-error): the String is the crate's error type and shown to the user
    let port = l.local_addr().map_err(|e| e.to_string())?.port();
    let token = random_token();
    let note = remote_note();
    let lock_path = note.with_extension("lock");
    let note_text = format!("{port} {token}\n");
    claim_lock(&lock_path, &token)?;
    write_own_note(&note, &lock_path, &note_text, &token)?;
    *lock(&OWN_NOTE) = Some(OwnNote { note: note.clone(), text: note_text, lock: lock_path, token: token.clone() });
    std::thread::Builder::new()
        .name("remote".into())
        .spawn(move || {
            for conn in l.incoming().flatten() {
                let _ = conn.set_read_timeout(Some(Duration::from_secs(2)));
                let mut line = String::new();
                // one short line is a command: stop reading where no command can be
                let mut r = BufReader::new((&conn).take(4096));
                if r.read_line(&mut line).is_err() || !line.ends_with('\n') {
                    continue;
                }
                let answer = handle(&shared, &token, line.trim());
                // lint-allow(drop-call-result): the client may have hung up before the answer
                let _ = (&conn).write_all(format!("{answer}\n").as_bytes());
            }
        })
        // lint-allow(flattened-error): the String is the crate's error type and shown to the user
        .map_err(|e| e.to_string())?;
    Ok(())
}

// Reject a stale panel after the companion editor has changed pad ordering.
pub(crate) fn pad_art_key(board: &Board, i: usize) -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let p = &board.pads[i];
    if let Some(key) = &p.panel_art {
        return key.clone();
    }
    let mut h = DefaultHasher::new();
    p.path.hash(&mut h);
    // Distinguish duplicate clips while keeping unique clips stable on reorder.
    board.pads[..i].iter().filter(|other| other.path == p.path).count().hash(&mut h);
    format!("{:016x}", h.finish())
}

// Reserve explicit positions first, then fit legacy pads into free positions.
pub(crate) fn panel_slots(board: &Board) -> std::collections::BTreeMap<usize, usize> {
    let mut slots = std::collections::BTreeMap::new();
    let mut unplaced = Vec::new();
    let limit = board.pads.len().saturating_add(12).max(1200);
    for (i, pad) in board.pads.iter().enumerate() {
        if let Some(slot) = pad.panel_slot.filter(|s| *s > 0 && *s <= limit)
            && let std::collections::btree_map::Entry::Vacant(e) = slots.entry(slot)
        {
            e.insert(i);
        } else {
            unplaced.push(i);
        }
    }
    let mut slot = 1;
    for i in unplaced {
        while slots.contains_key(&slot) {
            slot += 1;
        }
        slots.insert(slot, i);
    }
    slots
}

pub(crate) fn panel_banks(slots: &std::collections::BTreeMap<usize, usize>) -> usize {
    let last = slots.last_key_value().map_or(0, |(s, _)| *s);
    (last / 12 + 1).max(1)
}

pub(crate) fn panel_revision(board: &Board) -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    // Every mutable board field: pads (name, path, slot, art, volume,
    // retrigger, loop, MIDI, hotkey, outputs) and board outputs, master and
    // columns. `to_json` is deterministic (serde field order).
    board.to_json().hash(&mut h);
    format!("{:016x}", h.finish())
}

/// Ask the UI thread to make a board change, and wait for its answer.
fn ask(shared: &Shared, op: BoardOp) -> String {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let timeout = Duration::from_millis(750);
    {
        let mut pending = lock(&shared.request);
        if pending.is_some() {
            return "error: editor busy; try again".into();
        }
        *pending = Some(PanelRequest { op, result: tx, deadline: std::time::Instant::now() + timeout });
    }
    shared.repaint();
    match rx.recv_timeout(timeout) {
        Ok(Ok(reply)) => reply,
        Ok(Err(e)) => format!("error: {e}"),
        Err(_) => {
            lock(&shared.request).take();
            "error: editor unavailable; try again".into()
        }
    }
}

fn handle(shared: &Shared, token: &str, line: &str) -> String {
    let Some((t, cmd)) = line.split_once(' ') else { return "error: bad request".into() };
    if !same(t, token) {
        return "error: wrong token".into();
    }
    if cmd == "ping" {
        return "ok".into();
    }
    if cmd == "manage" {
        shared.show_window.store(true, std::sync::atomic::Ordering::SeqCst);
        shared.repaint();
        return "ok".into();
    }
    if cmd == "quit" {
        shared.quit.store(true, std::sync::atomic::Ordering::SeqCst);
        return "ok".into();
    }
    if cmd == "settings" || cmd == "status" {
        return ask(shared, BoardOp::Status);
    }
    if cmd == "rescan" {
        return ask(shared, BoardOp::Rescan);
    }
    if cmd == "setup" {
        return ask(shared, BoardOp::Setup);
    }
    if let Some(db) = cmd.strip_prefix("master ") {
        let Ok(db) = db.parse::<f32>() else { return "error: bad level".into() };
        if !db.is_finite() {
            return "error: bad level".into();
        }
        return ask(shared, BoardOp::Master(db));
    }
    if let Some(columns) = cmd.strip_prefix("columns ") {
        let Ok(columns) = columns.parse::<usize>() else { return "error: bad columns".into() };
        if !(1..=12).contains(&columns) {
            return "error: columns must be 1 to 12".into();
        }
        return ask(shared, BoardOp::Columns(columns));
    }
    if let Some(json) = cmd.strip_prefix("outputs ") {
        return ask(shared, BoardOp::Outputs(json.into()));
    }
    if let Some(what) = cmd.strip_prefix("save ") {
        let mut parts = what.splitn(3, ' ');
        let Some(number) = parts.next().and_then(|s| s.parse::<usize>().ok()) else {
            return "error: bad pad".into();
        };
        let Some(revision) = parts.next().filter(|r| r.len() == 16 && r.bytes().all(|b| b.is_ascii_hexdigit())) else {
            return "error: bad revision".into();
        };
        let Some(json) = parts.next() else { return "error: missing pad settings".into() };
        return ask(shared, BoardOp::Save { number, revision: revision.into(), json: json.into() });
    }
    if let Some(what) = cmd.strip_prefix("delete ") {
        let Some((number, revision)) = what.split_once(' ') else { return "error: bad pad".into() };
        let Ok(number) = number.parse::<usize>() else { return "error: bad pad".into() };
        if number == 0 || revision.len() != 16 || !revision.bytes().all(|b| b.is_ascii_hexdigit()) {
            return "error: bad pad".into();
        }
        return ask(shared, BoardOp::Delete { number, revision: revision.into() });
    }
    if let Some(what) = cmd.strip_prefix("learn ") {
        let Some(i) = what.parse::<usize>().ok().and_then(|n| n.checked_sub(1)) else {
            return "error: bad pad".into();
        };
        if i >= lock(&shared.board).pads.len() {
            return "error: no such pad".into();
        }
        *lock(&shared.learn) = Some(i);
        shared.repaint();
        return "ok".into();
    }
    if cmd == "learncancel" {
        *lock(&shared.learn) = None;
        return "ok".into();
    }
    if cmd == "learnstatus" {
        let pad = *lock(&shared.learn);
        let last = lock(&shared.last_midi).clone();
        return serde_json::json!({
            "pad": pad.map(|i| i + 1),
            "midi": last.as_ref().map(|(m, _)| *m),
            "label": last.as_ref().map(|(m, p)| format!("{} · {p}", m.label())),
            "revision": panel_revision(&lock(&shared.board)),
        })
        .to_string();
    }
    if let Some(page) = cmd.strip_prefix("panel ") {
        let Ok(page) = page.parse::<usize>() else { return "error: bad bank".into() };
        let board = lock(&shared.board);
        let player = lock(&shared.player);
        let slots = panel_slots(&board);
        let banks = panel_banks(&slots);
        let bank = page.min(banks - 1);
        let pads: Vec<_> = slots
            .range((bank * 12 + 1)..=(bank * 12 + 12))
            .map(|(&slot, &i)| {
                let p = &board.pads[i];
                serde_json::json!({
                    "number": i + 1,
                    "slot": slot,
                    "file": p.path.file_name().map(|s| s.to_string_lossy()),
                    "name": p.name,
                    "art_key": pad_art_key(&board, i),
                    "ready": player.has_clip(i),
                    "progress": player.progress(i),
                    "volume_db": p.volume_db,
                    "outputs": p.outputs,
                    "retrigger": p.retrigger,
                    "looped": p.looped,
                    "midi": p.midi,
                    "midi_label": p.midi.map(|m| m.label()),
                    "hotkey": p.hotkey,
                })
            })
            .collect();
        return serde_json::json!({
            "bank": bank,
            "banks": banks,
            "pads": pads,
            "master_db": board.master_db,
            "columns": board.columns,
            "outputs": board.outputs,
            "revision": panel_revision(&board),
        })
        .to_string();
    }
    if cmd == "choose" || cmd.starts_with("choose ") {
        let kind = match cmd.strip_prefix("choose ").unwrap_or("file") {
            "file" => PickKind::File,
            "files" => PickKind::Files,
            "folder" => PickKind::Folder,
            _ => return "error: bad picker kind".into(),
        };
        let mut pick = lock(&shared.panel_pick);
        if pick.as_ref().is_some_and(|p| matches!(p.status, PickStatus::Requested | PickStatus::Choosing)) {
            return "error: a sound picker is already open".into();
        }
        let id = random_token();
        *pick = Some(PanelPick { id: id.clone(), kind, status: PickStatus::Requested });
        drop(pick);
        shared.repaint();
        return serde_json::json!({"id":id}).to_string();
    }
    if let Some(id) = cmd.strip_prefix("pickstatus ") {
        let pick = lock(&shared.panel_pick);
        let Some(p) = pick.as_ref().filter(|p| p.id == id) else { return "error: sound selection expired".into() };
        let revision = panel_revision(&lock(&shared.board));
        return match &p.status {
            PickStatus::Requested | PickStatus::Choosing | PickStatus::Picked(_) => {
                serde_json::json!({"status":"pending","revision":revision})
            }
            PickStatus::Cancelled => serde_json::json!({"status":"cancelled","revision":revision}),
            PickStatus::Added(n) => serde_json::json!({"status":"added","added":n,"revision":revision}),
            PickStatus::Chosen(path) => serde_json::json!({
                "status":"chosen",
                "file":path.file_name().map(|s|s.to_string_lossy()),
                "name":path.file_stem().map(|s|s.to_string_lossy()),
                "revision":revision,
            }),
        }
        .to_string();
    }
    if cmd == "stop" {
        shared.stop_all();
        return "ok".into();
    }
    if let Some((assign, what)) =
        cmd.strip_prefix("rename ").map(|s| (false, s)).or_else(|| cmd.strip_prefix("assign ").map(|s| (true, s)))
    {
        let mut parts = what.splitn(if assign { 4 } else { 3 }, ' ');
        let Some(number) = parts.next().and_then(|s| s.parse::<usize>().ok()).filter(|&n| n > 0) else {
            return "error: bad pad".into();
        };
        let Some(revision) = parts.next() else { return "error: bad revision".into() };
        let sound = if assign {
            let Some(id) = parts.next() else { return "error: missing sound selection".into() };
            let pick = lock(&shared.panel_pick);
            match pick.as_ref().filter(|p| p.id == id).map(|p| &p.status) {
                Some(PickStatus::Chosen(path)) => Some(path.clone()),
                _ => return "error: choose a sound file first".into(),
            }
        } else {
            None
        };
        let Some(name) = parts.next().and_then(|s| serde_json::from_str::<String>(s).ok()) else {
            return "error: bad name".into();
        };
        let name = name.trim().to_string();
        if name.is_empty() || name.chars().count() > 120 || name.chars().any(char::is_control) {
            return "error: pad names must be 1–120 characters".into();
        }
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let timeout = Duration::from_millis(750);
        {
            let mut pending = lock(&shared.rename);
            if pending.is_some() {
                return "error: editor busy; try again".into();
            }
            *pending = Some(Rename {
                number,
                revision: revision.into(),
                name,
                sound,
                result: tx,
                deadline: std::time::Instant::now() + timeout,
            });
        }
        shared.repaint();
        return match rx.recv_timeout(timeout) {
            Ok(Ok(reply)) => reply,
            Ok(Err(e)) => format!("error: {e}"),
            Err(_) => {
                lock(&shared.rename).take();
                "error: editor unavailable; try again".into()
            }
        };
    }
    if let Some(what) = cmd.strip_prefix("pad ") {
        let Some((number, revision)) = what.split_once(' ') else { return "error: bad pad".into() };
        let Ok(number) = number.parse::<usize>() else { return "error: bad pad".into() };
        let Some(i) = number.checked_sub(1) else { return "error: bad pad".into() };
        {
            let board = lock(&shared.board);
            if panel_revision(&board) != revision {
                return "error: board changed; try again".into();
            }
            let mut player = lock(&shared.player);
            if !player.has_clip(i) {
                return "error: pad not ready".into();
            }
            player.trigger(i);
        }
        shared.repaint();
        return "ok".into();
    }
    if let Some(what) = cmd.strip_prefix("play ") {
        let pad = find_pad(&lock(&shared.board), what);
        return match pad {
            Some(p) => {
                shared.press(p);
                "ok".into()
            }
            None => format!("error: no pad {what:?}"),
        };
    }
    if let Some(rest) = cmd.strip_prefix("load ") {
        return match pad_number(rest) {
            Some(n) => queue(shared, Edit::Pick(n - 1)),
            None => format!("error: no pad {rest:?}"),
        };
    }
    if let Some(rest) = cmd.strip_prefix("set ") {
        let (n, file) = rest.split_once(' ').unwrap_or((rest, ""));
        let Some(n) = pad_number(n) else { return format!("error: no pad {n:?}") };
        let file = PathBuf::from(file.trim());
        if !file.is_file() {
            return format!("error: {} is not a file", file.display());
        }
        return queue(shared, Edit::File(n - 1, file));
    }
    if let Some(rest) = cmd.strip_prefix("icon ") {
        let (n, text) = rest.split_once(' ').unwrap_or((rest, ""));
        return match pad_number(n) {
            Some(n) if n <= lock(&shared.board).pads.len() => queue(shared, Edit::Icon(n - 1, text.to_string())),
            _ => format!("error: no pad {n:?}"),
        };
    }
    "error: unknown command".into()
}

/// A pad number from 1 (not a name).
fn pad_number(text: &str) -> Option<usize> {
    text.trim().parse::<usize>().ok().filter(|&n| n >= 1)
}

/// Hand `edit` to the window.
fn queue(shared: &Shared, edit: Edit) -> String {
    lock(&shared.edits).push(edit);
    shared.repaint();
    "ok".into()
}

/// Compare two tokens in time that does not depend on where they differ.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Send `cmd` to the running board.
///
/// # Errors
/// No board runs, or it refused the command.
pub fn send_remote(cmd: &Remote) -> Result<(), String> {
    let note = remote_note();
    let text = std::fs::read_to_string(&note).map_err(|_| "the soundboard is not running".to_string())?;
    let (port, token) = text.trim().split_once(' ').ok_or("the soundboard's note is damaged")?;
    let port: u16 = port.parse().map_err(|_| "the soundboard's note is damaged")?;
    let mut s = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_secs(2))
        .map_err(|_| "the soundboard is not running".to_string())?;
    let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
    // lint-allow(flattened-error): the String is the crate's error type and shown to the user
    s.write_all(format!("{token} {}\n", cmd.line()).as_bytes()).map_err(|e| e.to_string())?;
    let mut answer = String::new();
    // lint-allow(flattened-error): the String is the crate's error type and shown to the user
    BufReader::new(s).read_line(&mut answer).map_err(|e| e.to_string())?;
    match answer.trim() {
        "ok" => Ok(()),
        a => Err(a.strip_prefix("error: ").unwrap_or(a).to_string()),
    }
}

/// Remove this process's note and lock (at quit), if they still hold our
/// text. Another engine's files are left alone.
pub fn remove_note() {
    let own = lock(&OWN_NOTE).take();
    let Some(own) = own else { return };
    if std::fs::read_to_string(&own.note).ok().as_deref() == Some(own.text.as_str()) {
        remove_stale(&own.note);
    }
    release_lock(&own.lock, &own.token);
}

/// Write our note, unless another starter has taken the lock meanwhile.
/// A note without a lock would make its engine unreachable, so never leave
/// one behind: on any doubt, write nothing.
fn write_own_note(
    note: &std::path::Path,
    lock_path: &std::path::Path,
    note_text: &str,
    token: &str,
) -> Result<(), String> {
    if !owns_lock(lock_path, token) {
        return Err("another soundboard is starting".into());
    }
    if let Err(e) = write_private(note, note_text) {
        release_lock(lock_path, token);
        return Err(e);
    }
    if !owns_lock(lock_path, token) {
        // Lost the lock after the check: the note may be the other engine's.
        return Err("another soundboard is starting".into());
    }
    Ok(())
}

fn owns_lock(path: &std::path::Path, token: &str) -> bool {
    std::fs::read_to_string(path).map(|t| t.trim() == token).unwrap_or(false)
}

/// Claim the singleton lock with an exclusive create, replacing a lock whose
/// engine no longer answers. The note is written after this, and checked again.
fn claim_lock(path: &std::path::Path, token: &str) -> Result<(), String> {
    for _ in 0..2 {
        match create_new_private(path, token) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                if send_remote(&Remote::Ping).is_ok() {
                    return Err("the soundboard is already open".into());
                }
                remove_stale(path);
            }
            Err(e) => return Err(format!("cannot claim {}: {e}", path.display())),
        }
    }
    Err("could not claim the soundboard runtime note".into())
}

fn create_new_private(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut f = options.open(path)?;
    f.write_all(text.as_bytes())?;
    f.write_all(b"\n")
}

fn release_lock(path: &std::path::Path, token: &str) {
    if std::fs::read_to_string(path).map(|t| t.trim().to_string()).ok().as_deref() == Some(token) {
        remove_stale(path);
    }
}

/// Remove `path`; a file that is not there is fine, anything else is logged.
fn remove_stale(path: &std::path::Path) {
    if let Err(e) = std::fs::remove_file(path)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        eprintln!("bananasplit-soundboard: cannot remove {}: {e}", path.display());
    }
}

/// 32 random bytes as hex, from the system's random source.
pub(crate) fn random_token() -> String {
    let mut bytes = [0u8; 32];
    fill_random(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(unix)]
fn fill_random(buf: &mut [u8]) {
    use std::io::Read;
    if let Ok(mut f) = std::fs::File::open("/dev/urandom")
        && f.read_exact(buf).is_ok()
    {
        return;
    }
    fallback_random(buf);
}

#[cfg(not(unix))]
fn fill_random(buf: &mut [u8]) {
    fallback_random(buf);
}

/// Random bytes from std's randomly seeded hasher (SipHash keys come from
/// the system's random source), when /dev/urandom is not there.
fn fallback_random(buf: &mut [u8]) {
    use std::hash::{BuildHasher, Hasher};
    for chunk in buf.chunks_mut(8) {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u64(chunk.len() as u64);
        let v = h.finish().to_le_bytes();
        chunk.copy_from_slice(&v[..chunk.len()]);
    }
}

/// Write `text` to `path`, readable by this user only.
fn write_private(path: &std::path::Path, text: &str) -> Result<(), String> {
    let err = |e: std::io::Error| format!("{}: {e}", path.display());
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(err)?;
    }
    remove_stale(path);
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(path).map_err(err)?;
    f.write_all(text.as_bytes()).map_err(err)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::Pad;
    use std::path::Path;

    fn shared(pads: &[&str]) -> Arc<Shared> {
        let mut b = Board::default();
        for p in pads {
            b.pads.push(Pad::for_file(Path::new(&format!("{p}.wav"))));
        }
        let player = Arc::new(Mutex::new(Player::new(&b)));
        for i in 0..pads.len() {
            lock(&player).set_clip(
                i,
                Some(Arc::new(crate::decode::Clip { frames: vec![0.1; 20_000], via: crate::decode::Via::Symphonia })),
            );
        }
        Shared::new(b, player)
    }

    #[test]
    fn pads_are_found_by_number_or_name() {
        let s = shared(&["Air horn", "Boo"]);
        let b = lock(&s.board);
        assert_eq!(find_pad(&b, "1"), Some(0));
        assert_eq!(find_pad(&b, " 2 "), Some(1));
        assert_eq!(find_pad(&b, "3"), None);
        assert_eq!(find_pad(&b, "0"), None);
        assert_eq!(find_pad(&b, "air HORN"), Some(0));
        assert_eq!(find_pad(&b, "nope"), None);
    }

    #[test]
    fn midi_learn_binds_then_plays() {
        let s = shared(&["a", "b"]);
        *lock(&s.learn) = Some(1);
        s.midi("pad", &[0x99, 36, 100]);
        assert_eq!(lock(&s.board).pads[1].midi, Some(MidiBind::Note { channel: 9, note: 36 }));
        assert!(lock(&s.player).progress(1).is_none(), "learning does not play");
        // Learn the same note on pad 0: pad 1 loses it.
        *lock(&s.learn) = Some(0);
        s.midi("pad", &[0x99, 36, 90]);
        assert_eq!(lock(&s.board).pads[1].midi, None);
        s.midi("pad", &[0x99, 36, 90]);
        assert!(lock(&s.player).progress(0).is_some());
        s.midi("pad", &[0x89, 36, 0]);
        assert!(lock(&s.player).progress(0).is_some(), "note-off does nothing");
    }

    #[test]
    fn remote_commands_need_the_token() {
        let s = shared(&["a"]);
        let t = "ab".repeat(32);
        assert_eq!(handle(&s, &t, "ping"), "error: bad request");
        assert_eq!(handle(&s, &t, "play 1"), "error: wrong token");
        assert_eq!(handle(&s, &t, &format!("{} play 1", "cd".repeat(32))), "error: wrong token");
        assert_eq!(handle(&s, &t, &format!("{t} play 1")), "ok");
        assert!(lock(&s.player).progress(0).is_some());
        assert_eq!(handle(&s, &t, &format!("{t} play 9")), "error: no pad \"9\"");
        assert_eq!(handle(&s, &t, &format!("{t} stop")), "ok");
        assert_eq!(handle(&s, &t, &format!("{t} dance")), "error: unknown command");
    }

    #[test]
    fn load_set_and_icon_go_to_the_window() {
        let s = shared(&["a", "b"]);
        let t = "ab".repeat(32);
        let me = std::env::current_exe().unwrap();
        assert_eq!(handle(&s, &t, &format!("{t} load 5")), "ok", "past the end = a new pad");
        assert_eq!(handle(&s, &t, &format!("{t} load 0")), "error: no pad \"0\"");
        assert_eq!(handle(&s, &t, &format!("{t} set 2 {}", me.display())), "ok");
        assert!(handle(&s, &t, &format!("{t} set 2 /nope/none.wav")).contains("is not a file"));
        assert_eq!(handle(&s, &t, &format!("{t} icon 1 🎺")), "ok");
        assert_eq!(handle(&s, &t, &format!("{t} icon 1")), "ok", "clears it");
        assert_eq!(handle(&s, &t, &format!("{t} icon 3 x")), "error: no pad \"3\"", "an icon needs a pad");
        assert_eq!(
            *lock(&s.edits),
            vec![Edit::Pick(4), Edit::File(1, me), Edit::Icon(0, "🎺".into()), Edit::Icon(0, String::new())]
        );
    }

    #[test]
    fn panel_lists_banks_and_live_progress_without_file_paths() {
        let s = shared(&["Air horn", "Boo"]);
        let t = "ab".repeat(32);
        assert_eq!(handle(&s, &t, "bad panel 0"), "error: wrong token");
        let status = |bank| -> serde_json::Value {
            serde_json::from_str(&handle(&s, &t, &format!("{t} panel {bank}"))).unwrap()
        };
        let j = status(999);
        assert_eq!(j["bank"], 0);
        assert_eq!(j["banks"], 1);
        assert_eq!(j["pads"][0]["name"], "Air horn");
        let key = j["pads"][0]["art_key"].as_str().unwrap().to_owned();
        assert_eq!(key.len(), 16);
        lock(&s.board).pads.swap(0, 1);
        assert_eq!(status(0)["pads"][1]["art_key"], key);
        lock(&s.board).pads.swap(0, 1);
        assert_eq!(j["pads"][0]["ready"], true);
        assert!(j["pads"][0].get("path").is_none());
        assert!(j["pads"][0]["progress"].is_null());
        let revision = j["revision"].as_str().unwrap();
        assert_eq!(handle(&s, &t, &format!("{t} pad 1 {revision}")), "ok");
        assert!(status(0)["pads"][0]["progress"].is_number());
        assert_eq!(handle(&s, &t, &format!("{t} pad 99 {revision}")), "error: pad not ready");
        assert_eq!(handle(&s, &t, &format!("{t} pad 1 stale")), "error: board changed; try again");
        assert_eq!(handle(&s, &t, &format!("{t} pad 1 {revision}")), "ok");
        assert!(status(0)["pads"][0]["progress"].is_null());
        assert_eq!(handle(&s, &t, &format!("{t} pad 1 {revision}")), "ok");
        assert_eq!(handle(&s, &t, &format!("{t} stop")), "ok");
        assert!(status(0)["pads"][0]["progress"].is_null());
        assert_eq!(handle(&s, &t, &format!("{t} manage")), "ok");
        assert!(s.show_window.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[test]
    fn sound_picker_is_authenticated_and_does_not_expose_paths() {
        let s = shared(&["one"]);
        let t = "ab".repeat(32);
        assert_eq!(handle(&s, &t, "bad choose"), "error: wrong token");
        let j: serde_json::Value = serde_json::from_str(&handle(&s, &t, &format!("{t} choose"))).unwrap();
        let id = j["id"].as_str().unwrap();
        assert_eq!(id.len(), 64);
        assert_eq!(handle(&s, &t, &format!("{t} choose")), "error: a sound picker is already open");
        lock(&s.panel_pick).as_mut().unwrap().status = PickStatus::Chosen(PathBuf::from("/private/test.wav"));
        let j: serde_json::Value = serde_json::from_str(&handle(&s, &t, &format!("{t} pickstatus {id}"))).unwrap();
        assert_eq!(j["file"], "test.wav");
        assert_eq!(j["name"], "test");
        assert!(!j.to_string().contains("/private/"));
        assert_eq!(handle(&s, &t, &format!("{t} pickstatus wrong")), "error: sound selection expired");
    }

    #[test]
    fn midi_learning_is_visible_to_the_panel_and_quit_is_reported() {
        let s = shared(&["a", "b"]);
        let t = "ab".repeat(32);
        assert_eq!(handle(&s, &t, &format!("{t} learn 2")), "ok");
        let j: serde_json::Value = serde_json::from_str(&handle(&s, &t, &format!("{t} learnstatus"))).unwrap();
        assert_eq!(j["pad"], 2);
        assert!(j["revision"].as_str().unwrap().len() == 16);
        s.midi("pad", &[0x90, 40, 100]);
        let j: serde_json::Value = serde_json::from_str(&handle(&s, &t, &format!("{t} learnstatus"))).unwrap();
        assert!(j["pad"].is_null());
        assert_eq!(j["midi"]["Note"]["note"], 40);
        assert!(j["label"].as_str().unwrap().contains("Note 40"));
        assert_eq!(handle(&s, &t, &format!("{t} learn 9")), "error: no such pad");
        assert_eq!(handle(&s, &t, &format!("{t} learncancel")), "ok");
        assert!(!s.quit.load(std::sync::atomic::Ordering::SeqCst));
        assert_eq!(handle(&s, &t, &format!("{t} quit")), "ok");
        assert!(s.quit.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[test]
    fn pickers_can_import_files_and_folders() {
        let s = shared(&["a"]);
        let t = "ab".repeat(32);
        let j: serde_json::Value = serde_json::from_str(&handle(&s, &t, &format!("{t} choose folder"))).unwrap();
        let id = j["id"].as_str().unwrap().to_owned();
        assert_eq!(lock(&s.panel_pick).as_ref().unwrap().kind, PickKind::Folder);
        lock(&s.panel_pick).as_mut().unwrap().status = PickStatus::Added(3);
        let j: serde_json::Value = serde_json::from_str(&handle(&s, &t, &format!("{t} pickstatus {id}"))).unwrap();
        assert_eq!(j["status"], "added");
        assert_eq!(j["added"], 3);
        assert_eq!(j["revision"].as_str().unwrap().len(), 16);
        assert_eq!(handle(&s, &t, &format!("{t} choose everything")), "error: bad picker kind");
        assert_eq!(handle(&s, &t, &format!("{t} columns 13")), "error: columns must be 1 to 12");
        assert_eq!(handle(&s, &t, &format!("{t} master 2.5")), "error: editor unavailable; try again");
    }

    #[test]
    fn panel_paginates_and_clamps() {
        let s = shared(&["x"; 13]);
        let t = "ab".repeat(32);
        let j: serde_json::Value = serde_json::from_str(&handle(&s, &t, &format!("{t} panel 8"))).unwrap();
        assert_eq!(j["bank"], 1);
        assert_eq!(j["banks"], 2);
        assert_eq!(j["pads"].as_array().unwrap().len(), 1);
        assert_eq!(j["pads"][0]["number"], 13);
    }

    #[test]
    fn a_starter_that_lost_the_lock_writes_no_note() {
        let dir = std::env::temp_dir().join(format!("bananasplit-note-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let lock = dir.join("soundboard.remote.lock");
        let note = dir.join("soundboard.remote");
        // Another starter claimed the lock while our note was not written yet.
        claim_lock(&lock, "second").unwrap();
        let err = write_own_note(&note, &lock, "4000 first\n", "first").unwrap_err();
        assert!(err.contains("starting"), "{err}");
        assert!(!note.exists(), "the losing starter must not write a note");
        assert_eq!(std::fs::read_to_string(&lock).unwrap().trim(), "second");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tokens_are_64_hex_digits_and_differ() {
        let (a, b) = (random_token(), random_token());
        assert_eq!(a.len(), 64);
        assert!(a.bytes().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
        assert!(same(&a, &a.clone()));
        assert!(!same(&a, &b));
    }

    #[test]
    fn hotkey_text_is_checked() {
        assert!(parse_hotkey("ctrl+alt+F1").is_ok());
        assert!(parse_hotkey("shift+KeyQ").is_ok());
        assert!(parse_hotkey("ctrl+").is_err());
        assert!(parse_hotkey("banana").is_err());
    }
}
