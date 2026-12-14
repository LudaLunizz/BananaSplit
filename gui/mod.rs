//! Graphical control surface (`bananasplit --gui`), with no dependencies: a tiny
//! HTTP server on 127.0.0.1 serves one self-contained page (`gui.html`,
//! embedded in the binary) and streams the mixer state to it.
//!
//! This file is the one copy of that layer for all three apps. It lives in
//! `gui/` at the root of the repository and each app compiles it with
//! `#[path = "../../gui/mod.rs"] mod gui;`; the few things that really differ
//! between the systems are in the app's own `gui_platform` module (see below).
//!
//! * `GET  /`            the page
//! * `GET  /api/events`  Server-Sent Events: one JSON state object per UI frame
//! * `GET  /api/state`   the latest JSON state, once
//! * `GET  /api/takes`   the recordings in the recorder folder (JSON)
//! * `GET  /api/wave?key=K&n=N`  a recording's waveform overview (JSON)
//! * `GET  /api/ping`    `bananasplit-gui` (lets a second `bananasplit --gui` find this one)
//! * `GET  /api/devices` what each channel can be connected to (its menu, JSON)
//! * `GET  /api/update`  the updater's release page and notes (JSON)
//! * `POST /api/cmd`     one control change, form-encoded (`op=gain&ch=0&v=-3.5`)
//! * plus what the app's `gui_platform` adds (Windows and macOS: `GET /api/cables`)
//!
//! All mixer parameters (EQ, input gain and pan included) are atomics in
//! [`Shared`], so the page changes them exactly like the terminal UI does,
//! with the same click-free ramps. VBAN settings go to [`Vban`], which
//! applies them within a few milliseconds; transport commands go to the
//! [`Player`] and the [`Recorder`]. Things that need the main loop (save,
//! reconnect, rename, quit, window and theme settings) are queued as
//! [`Request`]s.
//!
//! The page is shown by the app's window: a window process managed by
//! `WindowProc` (`window.rs`, Linux and Windows), or the app's own window in
//! this process (macOS).
//!
//! Security: listens on 127.0.0.1 only, and answers only processes of its own
//! user (`peer_allowed`). Every request must carry a `Host` naming this server
//! (defeats DNS rebinding). A `POST` must also carry `X-BananaSplit: 1` and, if
//! the browser sends one, a same-origin `Origin`; a custom header forces a CORS
//! preflight, which this server never grants, so other web pages open in the
//! browser cannot drive the mixer. The operations with effects outside the
//! mixer (quit, updates, recording, opening things, sending audio over the
//! network) also need the token of this start (`token.rs`), from a file only
//! the user can read.
//!
//! # The platform contract: `crate::gui_platform`
//!
//! Each app (`linux/src/gui_platform.rs`, `windows/src/gui_platform.rs`,
//! `macos/src/gui_platform.rs`) provides the same items, and this file and
//! `window.rs` reach the operating system only through them. A change to the
//! list is a compile error in the app that misses it.
//!
//! | item | what it is |
//! |---|---|
//! | `PLATFORM` | `"linux"`, `"windows"` or `"macos"`: set on the page as `<html data-platform>` |
//! | `Updater` | the app's updater (`crate::update::Updater`) |
//! | `LocalIp`, `local_timestamp()` | the addresses and the clock the page shows |
//! | `open_page(url)`, `open_folder(path)` | the default browser and file manager |
//! | `autostart_enabled()`, `set_autostart(on)` | starting at login |
//! | `menu_installed()`, `install()` | the application menu entry (Start menu, ...) |
//! | `port_dir()`, `create_private_dir(dir)` | where a running GUI notes its port |
//! | `random_bytes(buf)`, `write_private_file(path, text)` | the token: the system's random source, a file only the user can read |
//! | `peer_is_ours(peer, us)` | whose process is at the other end of a loopback connection |
//! | `get(path)` | extra `GET` endpoints of the system (`None`: not ours) |
//! | `command(hub, op, form)` | extra `op`s of `POST /api/cmd` (`None`: not ours) |
//!
//! The apps with a window process (Linux, Windows) also provide `window_command()`
//! and `window_stderr()`, which `window.rs` needs, and `open_window(url)`.

use crate::tui::{Info, ROWS};
use bananasplit::config::{Config, GuiConfig, Look, Theme};
use bananasplit::engine::{MAX_GAIN_DB, MAX_TRIM_DB, MIN_GAIN_DB, MIN_TRIM_DB, NUM_BUSES, NUM_STRIPS, Shared};
use bananasplit::player::{self, PlayStatus, Player, ScanCache, TakeInfo};
use bananasplit::recorder::{self, Recorder, Settings, Status};
use bananasplit::scenes::SceneStore;
use bananasplit::vban::{InState, OutState, Vban, VbanConfig, VbanStatus};
use std::fmt::Write as _;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, mpsc};
use std::time::Duration;

// Pure helpers whose answer depends on the system, compiled for it and under
// `cargo test` everywhere (see each file).
pub mod peer;
pub mod portdir;
// The token for the operations with effects outside the mixer.
pub mod token;

// The API: what it refuses with (`api`), a command read and checked (`cmd`) and
// done (`apply`).
pub mod api;
mod apply;
mod cmd;
// API v1: paths, set/toggle/step/fade, batches (`v1`), on a small JSON reader (`json`).
pub mod json;
pub mod v1;
// MIDI controllers: bindings to v1 paths, learn, takeover, feedback; the device
// side is each app's `midi::io()`.
pub mod midi;
pub use api::ApiError;
#[allow(unused_imports, reason = "the tray menus of Windows and macOS (and the tests)")]
pub use apply::command;
pub use cmd::Form;

// What the mixer and its window say to each other (all three apps).
mod winmsg;
pub use winmsg::{FromWindow, ToWindow};

// The Milky Way look's pause (by hand, or while the GPU is busy).
mod sky;

// The window process: Linux and Windows. macOS has its window in this process.
#[cfg(not(target_os = "macos"))]
mod window;
#[cfg(not(target_os = "macos"))]
pub use window::*;

// The updater's state as JSON.
pub mod updater;

pub const DEFAULT_PORT: u16 = 8790;
/// The page: one for all three systems, told its own by `<html data-platform>`.
const PAGE_HTML: &str = include_str!("gui.html");
/// The page with the theme files of `gui/themes/` in it.
static PAGE: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| with_themes(PAGE_HTML, THEME_FILES));

/// A theme file of `gui/themes/`, checked by the build script (`gui/theme_check.rs`).
pub struct ThemeSheet {
    pub id: &'static str,
    pub name: &'static str,
    pub author: &'static str,
    pub base: &'static str,
    pub css: &'static str,
}

include!(concat!(env!("OUT_DIR"), "/themes.rs"));

/// `html` with each theme's `<style>` and its button in MENU ▸ Theme.
/// Their text was checked at build time: no `<` in the CSS, plain words in the rest.
fn with_themes(html: &str, themes: &[ThemeSheet]) -> String {
    let (mut styles, mut buttons) = (String::new(), String::new());
    for t in themes {
        let _ = writeln!(
            styles,
            "<style data-look=\"{}\" data-base=\"{}\" media=\"not all\">\n{}\n</style>",
            t.id, t.base, t.css
        );
        let _ = write!(
            buttons,
            "<button data-look-v=\"{}\" title=\"{} by {}\">{}</button>",
            t.id, t.name, t.author, t.name
        );
    }
    html.replacen("<!-- THEMES: ", &format!("{styles}<!-- THEMES: "), 1).replacen("<!-- THEME BUTTONS -->", &buttons, 1)
}
/// The touch deck at `/deck` (shared: `core/src/deck.html`).
const DECK: &str = bananasplit::DECK_PAGE;
const MAX_HEAD: usize = 16 * 1024;
const MAX_BODY: usize = 64 * 1024;
/// The longest a request may take to arrive, head and body together (the 5 s
/// socket timeout is per read: a byte every 4 s would hold a slot for hours).
const REQUEST_TIME: Duration = Duration::from_secs(10);
/// How long a page's "my sky is on screen" counts (it says so every 2 s).
const SKY_SEEN_FOR: Duration = Duration::from_secs(5);
const MAX_CONNS: usize = 32;
const MAX_STREAMS: usize = 8;
const MAX_NAME: usize = 32;

/// Work for the main loop.
#[derive(Debug, PartialEq)]
pub enum Request {
    Save,
    /// Save a new requested audio period (frames; 0 = automatic).
    BufferSize(u32),
    Reconnect,
    Quit,
    /// Rename channel (0..5 strips, 6..10 buses).
    Rename(usize, String),
    /// Bring the window up (a second `bananasplit --gui`); the startup /
    /// activation token of the launch, if any.
    Show(String),
    Theme(Theme),
    Look(Look),
    CloseToTray(bool),
    /// The Milky Way sky's automatic pause on or off (saved with the settings).
    SkyAutopause(bool),
    /// The buses' levels follow the output device, or move only by hand (saved with the settings).
    DeviceLevels(bool),
    Zoom(f32),
    /// The output device the user listens on ("" = none).
    Listen(String),
    /// The current scene ("" = none).
    Scene(String),
    /// A scene was deleted: if it is the current one, there is none now.
    SceneDeleted(String),
    /// Automatic updates on or off.
    AutoUpdate(bool),
    /// Quit and start the version the updater installed.
    Restart,
    /// What a channel is connected to (JACK, the cables, the apps), answered
    /// by the main loop.
    Dev(DevOp, Reply),
}

/// A change to what a channel is connected to, or the list for its menu.
#[derive(Debug, Clone, PartialEq)]
pub enum DevOp {
    /// The menus' contents (JSON).
    List,
    /// Connect (or disconnect) channel `ch` and JACK client `client`.
    Client { ch: usize, client: String, on: bool },
    /// `connect = @default` on or off.
    Default { ch: usize, on: bool },
    /// Remove one `connect` line (and what only it connected).
    Unpattern { ch: usize, pattern: String },
    /// Disconnect everything (the channel's cable stays).
    Nothing { ch: usize },
    /// The channel's virtual cable on or off.
    Cable { ch: usize, on: bool },
    /// Move an app's stream (`rec`: a recording one) into channel `ch`'s
    /// cable; None: back to the default device.
    Stream { rec: bool, id: u32, ch: Option<usize> },
    /// The channels in use changed (already in [`Shared::off`]): keep it in
    /// the config, and give the channels no longer in use up (their cables,
    /// connections, devices) and the new ones theirs.
    Layout(bananasplit::engine::Layout),
}

/// Where the main loop sends the answer to a [`Request::Dev`].
pub struct Reply(pub mpsc::Sender<Result<String, String>>, Arc<AtomicU8>);

/// Where a [`Reply`]'s request is: waiting, taken by the main loop, or given
/// up on by the asker (only from waiting: a request taken is done).
const QUEUED: u8 = 0;
const TAKEN: u8 = 1;
const GIVEN_UP: u8 = 2;

impl PartialEq for Reply {
    fn eq(&self, _: &Reply) -> bool {
        true
    }
}

impl std::fmt::Debug for Reply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Reply")
    }
}

impl Reply {
    /// The main loop takes the request: true if it is to be done, false if
    /// the asker gave up on it first (and told the page "try again"), so
    /// that it is not done later behind the page's back.
    pub fn claim(&self) -> bool {
        self.1.compare_exchange(QUEUED, TAKEN, SeqCst, SeqCst).is_ok()
    }

    pub fn send(self, r: Result<String, String>) {
        let _ = self.0.send(r);
    }
}

const THEMES: [Theme; 3] = [Theme::Dark, Theme::Light, Theme::Auto];

/// State shared between the main loop and the HTTP threads.
pub struct Hub {
    pub shared: Arc<Shared>,
    pub recorder: Arc<Recorder>,
    pub vban: Arc<Vban>,
    pub player: Arc<Player>,
    pub takes: Arc<Takes>,
    pub scenes: SceneStore,
    scene_list: Mutex<Vec<String>>,
    /// Index into THEMES, for the page as it is served.
    theme: AtomicU8,
    look: Mutex<Look>,
    zoom: AtomicU32,
    /// The Soundboard pads' player (see [`soundboard_pad`]), started at the first press.
    pads: std::sync::OnceLock<Player>,
    /// The pad last pressed (1-9, 0 = none).
    pad_now: AtomicU8,
    /// The Milky Way sky's pause; `sky_auto`: its automatic pause is on.
    sky: Mutex<sky::Governor>,
    sky_auto: AtomicBool,
    /// When a page last said its sky is on screen (`op=skyseen`).
    sky_seen: Mutex<Option<std::time::Instant>>,
    pub autostart: AtomicBool,
    pub installed: AtomicBool,
    /// The first start without virtual cables (Windows, macOS): the page opens
    /// its "Virtual cables" window by itself, once.
    #[allow(dead_code, reason = "Linux has no such window")]
    pub cable_welcome: AtomicBool,
    state: Mutex<(u64, Arc<String>)>,
    cond: Condvar,
    names: Mutex<Vec<String>>,
    requests: Mutex<Vec<Request>>,
    closing: AtomicBool,
    conns: AtomicUsize,
    streams: AtomicUsize,
    /// The JACK client name, told to a second launch that probes the port.
    client: Mutex<String>,
    /// Bus sends are checked for loops and set under this lock.
    routing: Mutex<()>,
    /// The updater (the GUI has one; tests may not).
    updater: Mutex<Option<Arc<crate::gui_platform::Updater>>>,
    /// API v1 fades running now.
    pub fades: v1::Fades,
    /// MIDI, once `start_midi` has run.
    midi: std::sync::OnceLock<Arc<midi::Midi>>,
    /// The token of this start (`token.rs`; empty if the system gave no random
    /// bytes: then the protected operations are closed). Never in a state.
    api_token: String,
    /// Where it is written (`note_port`), for the refusal's message.
    token_file: Mutex<Option<PathBuf>>,
    /// The port the server listens on (0 until `start`).
    port: std::sync::atomic::AtomicU16,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A new token from the system's random source; empty if there is none (the
/// protected operations then stay closed, and BananaSplit says why).
fn new_token() -> String {
    let mut b = [0u8; token::BYTES];
    match crate::gui_platform::random_bytes(&mut b) {
        Ok(()) => token::hex(&b),
        Err(e) => {
            eprintln!(
                "bananasplit: warning: no API token ({e}): what needs it (quit, record, updates) is refused over HTTP"
            );
            String::new()
        }
    }
}

impl Hub {
    pub fn new(
        shared: Arc<Shared>,
        recorder: Arc<Recorder>,
        vban: Arc<Vban>,
        player: Arc<Player>,
        takes: Arc<Takes>,
        scenes: SceneStore,
    ) -> Arc<Hub> {
        let list = scenes.list();
        Arc::new(Hub {
            shared,
            recorder,
            vban,
            player,
            takes,
            scenes,
            scene_list: Mutex::new(list),
            theme: AtomicU8::new(0),
            look: Mutex::new(Look::Classic),
            zoom: AtomicU32::new(1f32.to_bits()),
            pads: std::sync::OnceLock::new(),
            pad_now: AtomicU8::new(0),
            sky: Mutex::new(sky::Governor::default()),
            sky_auto: AtomicBool::new(true),
            sky_seen: Mutex::new(None),
            autostart: AtomicBool::new(false),
            installed: AtomicBool::new(false),
            cable_welcome: AtomicBool::new(false),
            state: Mutex::new((0, Arc::new("{}".into()))),
            cond: Condvar::new(),
            names: Mutex::new(Vec::new()),
            requests: Mutex::new(Vec::new()),
            closing: AtomicBool::new(false),
            conns: AtomicUsize::new(0),
            streams: AtomicUsize::new(0),
            client: Mutex::new(String::new()),
            routing: Mutex::new(()),
            updater: Mutex::new(None),
            fades: v1::Fades::default(),
            midi: std::sync::OnceLock::new(),
            api_token: new_token(),
            token_file: Mutex::new(None),
            port: std::sync::atomic::AtomicU16::new(0),
        })
    }

    /// Does `given` (an `X-BananaSplit-Token` header) match this start's token?
    pub fn token_matches(&self, given: Option<&str>) -> bool {
        given.is_some_and(|t| token::same(t, &self.api_token))
    }

    /// The refusal of a protected operation without the token.
    pub fn token_refused(&self) -> ApiError {
        token::refused(lock(&self.token_file).as_deref())
    }

    /// The page's address with the token in its fragment: for the window and a
    /// browser this BananaSplit opens itself. Never printed.
    pub fn page_url(&self, port: u16) -> String {
        token::with_fragment(&url(port), &self.api_token)
    }

    /// The touch deck's address with the token (`op=deck`).
    pub fn deck_url(&self) -> Option<String> {
        let port = self.port.load(SeqCst);
        (port != 0).then(|| token::with_fragment(&format!("{}deck", url(port)), &self.api_token))
    }

    pub fn set_updater(&self, u: Arc<crate::gui_platform::Updater>) {
        *lock(&self.updater) = Some(u);
    }

    fn updater(&self) -> Result<Arc<crate::gui_platform::Updater>, String> {
        lock(&self.updater).clone().ok_or_else(|| "no updater here".to_string())
    }

    /// Ask the main loop (JACK, the cables, the config) and wait for its
    /// answer. Its refusal is a 400; no answer in time is a 503 (busy: a
    /// client may try again, as `docs/api.md` says).
    pub fn ask(&self, op: DevOp) -> Result<String, ApiError> {
        self.ask_within(op, Duration::from_secs(5))
    }

    fn ask_within(&self, op: DevOp, limit: Duration) -> Result<String, ApiError> {
        let (tx, rx) = mpsc::channel();
        let state = Arc::new(AtomicU8::new(QUEUED));
        self.request(Request::Dev(op, Reply(tx, state.clone())));
        let answer = rx.recv_timeout(limit).map_err(|_| {
            if state.compare_exchange(QUEUED, GIVEN_UP, SeqCst, SeqCst).is_ok() {
                ApiError::new(503, "BananaSplit is busy; try again")
            } else {
                // taken already: it is being done, a retry would do it twice (so not a 5xx)
                ApiError::new(400, "BananaSplit is still doing it; look at the menu again in a moment")
            }
        })?;
        answer.map_err(ApiError::from)
    }

    /// Which mixer this is (its JACK client name), for `/api/ping`.
    pub fn set_client(&self, name: &str) {
        *lock(&self.client) = name.to_string();
    }

    /// The 11 channel names (used for multi-track file names).
    pub fn set_names(&self, names: Vec<String>) {
        *lock(&self.names) = names;
    }

    /// New state for every connected page (with MIDI's part, once it runs).
    pub fn publish(&self, mut json: String) {
        if json.ends_with('}') {
            json.pop();
            if let Some(m) = self.midi.get() {
                json.push_str(if json.ends_with('{') { "\"midi\":" } else { ",\"midi\":" });
                m.state_json(&mut json, &self.names());
            }
            json.push_str(if json.ends_with('{') { "\"sky\":" } else { ",\"sky\":" });
            self.sky_json(&mut json);
            json.push('}');
        }
        let mut st = lock(&self.state);
        st.0 = st.0.wrapping_add(1);
        st.1 = Arc::new(json);
        drop(st);
        self.cond.notify_all();
    }

    pub fn take_requests(&self) -> Vec<Request> {
        std::mem::take(&mut *lock(&self.requests))
    }

    fn request(&self, r: Request) {
        lock(&self.requests).push(r);
    }

    /// End all event streams (on quit).
    pub fn close(&self) {
        self.closing.store(true, SeqCst);
        self.cond.notify_all();
        self.fades.wake();
        if let Some(m) = self.midi.get() {
            m.wake();
        }
    }

    /// MIDI, if it was started.
    pub fn midi(&self) -> Result<&Arc<midi::Midi>, String> {
        self.midi.get().ok_or_else(|| "MIDI is not running".to_string())
    }

    pub fn is_closing(&self) -> bool {
        self.closing.load(SeqCst)
    }

    /// The 11 channel names as last set.
    pub fn names(&self) -> Vec<String> {
        lock(&self.names).clone()
    }

    /// Theme, look and zoom of the page as it is served (no flash on load).
    pub fn set_look(&self, g: &GuiConfig) {
        self.theme.store(THEMES.iter().position(|t| *t == g.theme).unwrap_or(0) as u8, SeqCst);
        *lock(&self.look) = g.look.clone();
        self.zoom.store(g.zoom.to_bits(), SeqCst);
        self.sky_auto.store(g.sky_autopause, SeqCst);
    }

    /// The pause and play buttons of the Milky Way sky.
    pub fn sky_pause(&self, on: bool) {
        lock(&self.sky).set_paused(std::time::Instant::now(), on);
    }

    /// A page has its sky on screen (it says so every 2 s while it does).
    pub fn sky_seen(&self) {
        *lock(&self.sky_seen) = Some(std::time::Instant::now());
    }

    /// The state's `sky` part: the GPU is read (once a second at most) only
    /// while the Milky Way sky is shown with its automatic pause on, and a
    /// page has it on screen (not with the window in the tray, nor for the
    /// deck alone: reading the load can wake a sleeping graphics card, and
    /// costs the main loop for nothing).
    fn sky_json(&self, o: &mut String) {
        let now = std::time::Instant::now();
        let auto = self.sky_auto.load(SeqCst);
        let seen = lock(&self.sky_seen).is_some_and(|t| now.duration_since(t) < SKY_SEEN_FOR);
        let shown = *lock(&self.look) == Look::MilkyWay && seen;
        let mut g = lock(&self.sky);
        if !(auto && shown) {
            g.release_busy();
        } else if g.due(now) {
            g.sample(now, sky::read_busy());
        }
        g.json(o, now, auto);
    }

    pub fn refresh_scenes(&self) {
        *lock(&self.scene_list) = self.scenes.list();
    }

    pub fn scene_list(&self) -> Vec<String> {
        lock(&self.scene_list).clone()
    }

    /// The page, which also learns what system it is on.
    fn page(&self) -> String {
        self.themed(&PAGE, &format!(" data-platform=\"{}\"", crate::gui_platform::PLATFORM))
    }

    fn deck(&self) -> String {
        self.themed(DECK, "")
    }

    /// `html` with the theme, look and zoom (and `extra`) set on its `<html lang="en">` tag.
    /// Classic is the page's default look and gets no attribute.
    fn themed(&self, html: &str, extra: &str) -> String {
        let theme = THEMES[self.theme.load(SeqCst) as usize % THEMES.len()];
        let look = lock(&self.look).clone();
        let zoom = f32::from_bits(self.zoom.load(SeqCst));
        let mut attrs = match theme {
            Theme::Auto => format!(" data-zoom=\"{zoom}\""),
            t => format!(" data-theme=\"{}\" data-zoom=\"{zoom}\"", t.as_str()),
        };
        if look != Look::Classic {
            let _ = write!(attrs, " data-look=\"{}\"", look.as_str());
        }
        html.replacen("<html lang=\"en\">", &format!("<html lang=\"en\"{attrs}{extra}>"), 1)
    }
}

// ---------------------------------------------------------------------------
// Recordings in the recorder folder
// ---------------------------------------------------------------------------

struct TakesInner {
    rev: u64,
    list: Arc<Vec<TakeInfo>>,
    folder: PathBuf,
}

/// A cached waveform: (key, frames, bytes, buckets) -> JSON.
type Wave = ((String, u64, u64, usize), Arc<String>);

/// Watches the recorder folder (a background thread rescans it every few
/// seconds, and at once when kicked) and caches waveform overviews.
pub struct Takes {
    inner: Mutex<TakesInner>,
    kick: (Mutex<bool>, Condvar),
    stop: AtomicBool,
    waves: Mutex<Vec<Wave>>,
}

impl Takes {
    pub fn start(folder: PathBuf) -> Arc<Takes> {
        let t = Arc::new(Takes {
            inner: Mutex::new(TakesInner { rev: 0, list: Arc::new(Vec::new()), folder }),
            kick: (Mutex::new(true), Condvar::new()),
            stop: AtomicBool::new(false),
            waves: Mutex::new(Vec::new()),
        });
        let t2 = t.clone();
        let _ = std::thread::Builder::new().name("bs-takes".into()).spawn(move || t2.run());
        t
    }

    fn run(&self) {
        let mut cache = ScanCache::default();
        while !self.stop.load(SeqCst) {
            let kicked;
            {
                let (m, c) = &self.kick;
                let g = lock(m);
                let (mut g, _) =
                    c.wait_timeout_while(g, Duration::from_secs(3), |k| !*k).unwrap_or_else(|e| e.into_inner());
                kicked = std::mem::take(&mut *g);
            }
            if self.stop.load(SeqCst) {
                break;
            }
            let folder = lock(&self.inner).folder.clone();
            // A file the scan trips over must not end the take list for the
            // rest of the session: keep the last list and try again later.
            // Unchanged folders are not rescanned (`scan_changed`), so a
            // big recordings folder costs next to nothing between takes.
            let scanned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                player::scan_changed(&folder, &mut cache, kicked)
            }));
            let list = match scanned {
                Ok(Some(list)) => list,
                Ok(None) => continue,
                Err(_) => {
                    cache = ScanCache::default();
                    continue;
                }
            };
            let mut g = lock(&self.inner);
            let same = g.folder == folder && *g.list == list;
            if !same && g.folder == folder {
                g.rev += 1;
                g.list = Arc::new(list);
            }
        }
    }

    /// Rescan now (a recording finished, the folder changed).
    pub fn kick(&self) {
        let (m, c) = &self.kick;
        *lock(m) = true;
        c.notify_all();
    }

    #[allow(dead_code, reason = "only the Linux app changes the recorder folder while it runs")]
    pub fn set_folder(&self, folder: PathBuf) {
        let mut g = lock(&self.inner);
        if g.folder != folder {
            g.folder = folder;
            g.list = Arc::new(Vec::new());
            g.rev += 1;
            drop(g);
            self.kick();
        }
    }

    pub fn shutdown(&self) {
        self.stop.store(true, SeqCst);
        self.kick();
    }

    pub fn snapshot(&self) -> (u64, Arc<Vec<TakeInfo>>) {
        let g = lock(&self.inner);
        (g.rev, g.list.clone())
    }

    pub fn find(&self, key: &str) -> Option<TakeInfo> {
        lock(&self.inner).list.iter().find(|t| t.key == key).cloned()
    }

    /// `{"key":…,"n":…,"secs":…,"peaks":[…]}` for take `key`.
    /// A take not in the list, or one whose files went since the last scan
    /// (the list is rescanned every few seconds), is 404, as a script takes
    /// that for "deleted"; a file that cannot be read is 500.
    pub fn wave_json(&self, key: &str, n: usize) -> Result<Arc<String>, ApiError> {
        let gone = || ApiError::new(404, "no such recording");
        let take = self.find(key).ok_or_else(gone)?;
        let id = (take.key.clone(), take.frames, take.bytes, n);
        if let Some((_, j)) = lock(&self.waves).iter().find(|(k, _)| *k == id) {
            return Ok(j.clone());
        }
        let peaks = player::overview(&take, n).map_err(|e| {
            if take.tracks.iter().flat_map(|t| &t.parts).any(|(p, _)| !p.exists()) {
                self.kick();
                gone()
            } else {
                ApiError::new(500, e)
            }
        })?;
        let mut o = String::with_capacity(16 + 4 * n);
        o.push_str("{\"key\":");
        jstr(&mut o, &take.key);
        let _ = write!(o, ",\"n\":{n},\"secs\":");
        jnum(&mut o, take.secs(), 3);
        o.push_str(",\"peaks\":[");
        for (i, p) in peaks.iter().enumerate() {
            if i > 0 {
                o.push(',');
            }
            let _ = write!(o, "{p}");
        }
        o.push_str("]}");
        let j = Arc::new(o);
        let mut w = lock(&self.waves);
        w.push((id, j.clone()));
        if w.len() > 24 {
            w.remove(0);
        }
        Ok(j)
    }

    /// The list for `GET /api/takes`, oldest first (TAKE 1 is the first).
    pub fn list_json(&self) -> String {
        let (rev, list) = self.snapshot();
        let mut o = String::with_capacity(256 + 160 * list.len());
        let _ = write!(o, "{{\"rev\":{rev},\"takes\":[");
        for (i, t) in list.iter().enumerate() {
            if i > 0 {
                o.push(',');
            }
            o.push_str("{\"key\":");
            jstr(&mut o, &t.key);
            let _ = write!(o, ",\"n\":{},\"when\":", i + 1);
            jopt(&mut o, t.when.as_deref());
            o.push_str(",\"label\":");
            jstr(&mut o, &t.label());
            o.push_str(",\"tracks\":[");
            for (k, tr) in t.tracks.iter().enumerate() {
                if k > 0 {
                    o.push(',');
                }
                jstr(&mut o, &tr.label);
            }
            o.push_str("],\"secs\":");
            jnum(&mut o, t.secs(), 3);
            let _ = write!(o, ",\"sr\":{},\"fmt\":", t.sample_rate);
            jstr(&mut o, &t.fmt);
            let _ = write!(o, ",\"bytes\":{}}}", t.bytes);
        }
        o.push_str("]}");
        o
    }
}

// ---------------------------------------------------------------------------
// State as JSON
// ---------------------------------------------------------------------------

pub(crate) fn jstr(o: &mut String, s: &str) {
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            '<' | '>' | '&' | '\u{2028}' | '\u{2029}' => {
                let _ = write!(o, "\\u{:04x}", c as u32);
            }
            c if (c as u32) < 0x20 => {
                let _ = write!(o, "\\u{:04x}", c as u32);
            }
            c => o.push(c),
        }
    }
    o.push('"');
}

fn jnum(o: &mut String, v: f64, decimals: usize) {
    let v = if v.is_finite() { v } else { 0.0 };
    let _ = write!(o, "{v:.decimals$}");
}

/// Remove ANSI escape sequences (status texts are shared with the TUI).
pub fn plain(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\x1b' {
            for d in it.by_ref() {
                if d.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            o.push(c);
        }
    }
    o
}

/// What the page shows about a channel's connections.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChanView {
    /// In a few words: what it takes in / plays on ("Yeti · Discord").
    pub dev: String,
    /// Its virtual cable exists.
    pub cable: bool,
    /// Apps taking sound from it right now (a bus's virtual mic: Discord,
    /// OBS, ...). Known on Linux; empty where the system doesn't say.
    pub apps: Vec<String>,
}

pub struct Frame<'a> {
    pub info: &'a Info<'a>,
    pub cfg: &'a Config,
    /// The config's buffer size when this audio session started; `cfg` holds
    /// the saved one, so a difference means a restart is pending.
    pub start_buffer_size: u32,
    pub meters: &'a [[f32; 2]; ROWS],
    /// Input levels (shown greyed while a channel is muted).
    pub in_meters: &'a [[f32; 2]; ROWS],
    pub conn: &'a [String],
    pub chans: &'a [ChanView],
    /// Bumped when what the channels' menus list changes.
    pub dev_rev: u64,
    /// This computer's IPv4 addresses (for the VBAN window).
    pub ips: &'a [crate::gui_platform::LocalIp],
    pub status: &'a str,
    pub rec: &'a Status,
    pub rec_settings: &'a Settings,
    pub vban: &'a VbanStatus,
    pub vban_cfg: &'a VbanConfig,
    pub extra: &'a Extra<'a>,
}

/// Player, recordings, disk, scenes and window state for the page.
pub struct Extra<'a> {
    pub player: &'a PlayStatus,
    pub play_to: u8,
    pub takes_rev: u64,
    pub takes_count: usize,
    pub newest: Option<&'a str>,
    /// (total, free) bytes where recordings go.
    pub disk: Option<(u64, u64)>,
    pub scenes: &'a [String],
    pub autostart: bool,
    pub installed: bool,
    /// "app" (our own window), "browser" or "none".
    pub window: &'a str,
    pub tray: bool,
    /// `Some`: the first start's "Virtual cables" welcome is still to be shown
    /// (Windows, macOS). `None` on Linux, which has no such window: the page's
    /// state then has no `welcome` at all.
    pub welcome: Option<bool>,
    /// The updater's state (a JSON object, `Updater::json`).
    pub update: &'a str,
}

fn jopt(o: &mut String, s: Option<&str>) {
    match s {
        Some(s) => jstr(o, s),
        None => o.push_str("null"),
    }
}

fn in_state(s: InState) -> &'static str {
    match s {
        InState::Off => "off",
        InState::Blocked => "blocked",
        InState::Waiting => "waiting",
        InState::Receiving => "receiving",
    }
}

fn out_state(s: OutState) -> &'static str {
    match s {
        OutState::Off => "off",
        OutState::Blocked => "blocked",
        OutState::Sending => "sending",
    }
}

fn vban_json(o: &mut String, st: &VbanStatus, c: &VbanConfig, sample_rate: u32, ips: &[crate::gui_platform::LocalIp]) {
    let _ = write!(o, "{{\"on\":{},\"port\":{},\"ips\":[", c.enabled, c.port);
    for (k, a) in ips.iter().enumerate() {
        if k > 0 {
            o.push(',');
        }
        o.push_str("{\"if\":");
        jstr(o, &a.iface);
        let _ = write!(o, ",\"ip\":\"{}\",\"bc\":", a.ip);
        jopt(o, a.broadcast.map(|b| b.to_string()).as_deref());
        o.push('}');
    }
    o.push_str("],\"listening\":");
    match st.listening {
        Some(p) => {
            let _ = write!(o, "{p}");
        }
        None => o.push_str("null"),
    }
    o.push_str(",\"error\":");
    jopt(o, if c.enabled { st.error.as_deref() } else { None });
    o.push_str(",\"in\":[");
    for (k, s) in c.ins.iter().enumerate() {
        if k > 0 {
            o.push(',');
        }
        let t = &st.ins[k];
        let _ = write!(o, "{{\"on\":{},\"name\":", s.on);
        jstr(o, &s.name);
        o.push_str(",\"from\":");
        jstr(o, &s.from.to_string());
        let _ = write!(
            o,
            ",\"strip\":{},\"buffer\":{},\"state\":\"{}\",\"text\":",
            s.strip,
            s.buffer_ms,
            in_state(t.state)
        );
        jstr(o, &t.describe(s));
        let _ = write!(o, ",\"lost\":{},\"dropouts\":{},\"ppm\":", t.lost, t.underruns);
        jnum(o, t.clock_ppm as f64, 1);
        o.push('}');
    }
    o.push_str("],\"out\":[");
    for (k, s) in c.outs.iter().enumerate() {
        if k > 0 {
            o.push(',');
        }
        let t = &st.outs[k];
        let _ = write!(o, "{{\"on\":{},\"name\":", s.on);
        jstr(o, &s.name);
        o.push_str(",\"to\":");
        jstr(o, &s.to.map_or(String::new(), |ip| ip.to_string()));
        let _ = write!(
            o,
            ",\"port\":{},\"src\":{},\"format\":\"{}\",\"channels\":{},\"state\":\"{}\",\"text\":",
            s.port,
            s.source,
            s.format.as_str(),
            s.channels,
            out_state(t.state)
        );
        jstr(o, &t.describe(s, sample_rate));
        let _ = write!(o, ",\"packets\":{},\"errors\":{}}}", t.packets, t.errors);
    }
    o.push_str("],\"seen\":[");
    for (k, s) in st.seen.iter().enumerate() {
        if k > 0 {
            o.push(',');
        }
        o.push_str("{\"name\":");
        jstr(o, &s.name);
        o.push_str(",\"from\":");
        jstr(o, &s.from.ip().to_string());
        let _ = write!(o, ",\"sr\":{},\"ch\":{},\"format\":", s.sample_rate, s.channels);
        jstr(o, s.format.label());
        o.push('}');
    }
    o.push_str("]}");
}

pub fn state_json(sh: &Shared, f: &Frame) -> String {
    use std::sync::atomic::Ordering::Relaxed;
    let i = f.info;
    let mut o = String::with_capacity(4096);
    let period = if i.sample_rate > 0 { i.buffer_size as f64 * 1000.0 / i.sample_rate as f64 } else { 0.0 };
    let measured = i.sample_rate > 0 && (i.lat_in > 0 || i.lat_out > 0);
    let rtt = if measured { (i.lat_in + i.lat_out) as f64 * 1000.0 / i.sample_rate as f64 } else { 2.0 * period };
    o.push_str("{\"client\":");
    jstr(&mut o, i.client);
    let _ = write!(
        o,
        ",\"sr\":{},\"bs\":{},\"req\":{},\"reqStart\":{},\"force\":{},\"period\":",
        i.sample_rate, i.buffer_size, f.cfg.buffer_size, f.start_buffer_size, f.cfg.force_buffer_size
    );
    jnum(&mut o, period, 2);
    o.push_str(",\"rtt\":");
    jnum(&mut o, rtt, 2);
    let _ = write!(o, ",\"measured\":{measured},\"cpu\":");
    jnum(&mut o, i.cpu as f64, 1);
    let _ = write!(
        o,
        ",\"xruns\":{},\"oversize\":{},\"panics\":{},\"cables\":{},\"devRev\":{},\"status\":",
        i.xruns, i.oversize, i.panics, i.cables, f.dev_rev
    );
    jstr(&mut o, &plain(f.status));
    let off = sh.off.load();
    let any_solo = sh.strips.iter().enumerate().any(|(s, p)| off & (1 << s) == 0 && p.solo.load(Relaxed));
    let links = sh.rec_links.load(Relaxed);
    let l = bananasplit::engine::Layout::from_off(off);
    let _ = write!(
        o,
        ",\"anySolo\":{any_solo},\"layout\":{{\"strips\":{},\"v\":{},\"b\":{}}},\"ch\":[",
        l.strips, l.v, l.b
    );
    for r in 0..ROWS {
        if r > 0 {
            o.push(',');
        }
        let strip = r < NUM_STRIPS;
        let (name, gain, mute, mono) = if strip {
            let p = &sh.strips[r];
            (&f.cfg.strips[r].name, p.gain_db.load(), p.mute.load(Relaxed), p.mono.load(Relaxed))
        } else {
            let p = &sh.buses[r - NUM_STRIPS];
            (&f.cfg.buses[r - NUM_STRIPS].name, p.gain_db.load(), p.mute.load(Relaxed), p.mono.load(Relaxed))
        };
        o.push_str("{\"id\":");
        jstr(&mut o, recorder::source_id(r));
        o.push_str(",\"name\":");
        jstr(&mut o, name);
        let _ = write!(o, ",\"strip\":{strip},\"gain\":");
        jnum(&mut o, gain as f64, 1);
        let (trim, pan) = if strip {
            (sh.strips[r].trim_db.load(), sh.strips[r].pan.load())
        } else {
            (sh.buses[r - NUM_STRIPS].trim_db.load(), sh.buses[r - NUM_STRIPS].pan.load())
        };
        o.push_str(",\"trim\":");
        jnum(&mut o, trim as f64, 1);
        o.push_str(",\"pan\":");
        jnum(&mut o, pan as f64, 2);
        let _ = write!(o, ",\"mute\":{mute},\"mono\":{mono},\"link\":{}", links & (1 << r) != 0);
        if strip {
            let p = &sh.strips[r];
            let _ = write!(o, ",\"solo\":{},\"routes\":{}", p.solo.load(Relaxed), p.routes.load(Relaxed));
        } else {
            let src = sh.sources(r - NUM_STRIPS);
            let _ = write!(
                o,
                ",\"routes\":{},\"from\":{},\"via\":{}",
                sh.bus_routes()[r - NUM_STRIPS],
                src.direct,
                src.through
            );
            let lim = &sh.buses[r - NUM_STRIPS].limit;
            o.push_str(",\"limit\":");
            jnum(&mut o, lim.load() as f64, 1);
            o.push_str(",\"limGr\":");
            jnum(&mut o, lim.gr.load() as f64, 1);
        }
        o.push_str(",\"m\":[");
        jnum(&mut o, f.meters[r][0] as f64, 1);
        o.push(',');
        jnum(&mut o, f.meters[r][1] as f64, 1);
        o.push_str("],\"mi\":[");
        jnum(&mut o, f.in_meters[r][0] as f64, 1);
        o.push(',');
        jnum(&mut o, f.in_meters[r][1] as f64, 1);
        o.push_str("],\"conn\":");
        jstr(&mut o, f.conn.get(r).map_or("", String::as_str));
        let cv = f.chans.get(r).cloned().unwrap_or_default();
        o.push_str(",\"dev\":");
        jstr(&mut o, &cv.dev);
        let _ = write!(o, ",\"cable\":{},\"apps\":[", cv.cable);
        for (k, a) in cv.apps.iter().enumerate() {
            if k > 0 {
                o.push(',');
            }
            jstr(&mut o, a);
        }
        o.push(']');
        // (last, so a naive reader of the fields above still finds them
        // before the first closing brace)
        let e = sh.eq(r);
        let _ = write!(o, ",\"eq\":{{\"on\":{},\"b\":[", e.on.load(Relaxed));
        for (k, b) in e.bands().iter().enumerate() {
            if k > 0 {
                o.push(',');
            }
            let _ = write!(o, "[{},\"{}\",", u8::from(b.on), b.kind.as_str());
            jnum(&mut o, b.freq as f64, 0);
            o.push(',');
            jnum(&mut o, b.gain_db as f64, 1);
            o.push(',');
            jnum(&mut o, b.q as f64, 2);
            o.push(']');
        }
        o.push_str("]}");
        if strip {
            // gate and compressor: on/off, settings in GATE / COMP order, and
            // their gain reduction in the last cycle (dB)
            let d = &sh.strips[r].dynamics;
            let list = |o: &mut String, v: &[bananasplit::engine::AtomicF32]| {
                for (i, a) in v.iter().enumerate() {
                    if i > 0 {
                        o.push(',');
                    }
                    jnum(o, a.load() as f64, 1);
                }
            };
            let _ = write!(o, ",\"dyn\":{{\"gate\":{},\"g\":[", d.gate_on.load(Relaxed));
            list(&mut o, &d.gate);
            let _ = write!(o, "],\"comp\":{},\"c\":[", d.comp_on.load(Relaxed));
            list(&mut o, &d.comp);
            o.push_str("],\"ggr\":");
            jnum(&mut o, d.gate_gr.load() as f64, 1);
            o.push_str(",\"cgr\":");
            jnum(&mut o, d.comp_gr.load() as f64, 1);
            // hum remover (Hz, 0 = off), noise suppressor: on/off, settings in
            // DENOISE order, and how far it turned the strip down (dB)
            let _ = write!(o, ",\"hum\":{},\"dn\":{},\"d\":[", d.hum.load(Relaxed), d.denoise_on.load(Relaxed));
            list(&mut o, &d.denoise);
            o.push_str("],\"dgr\":");
            jnum(&mut o, d.denoise_gr.load() as f64, 1);
            // ducker: on/off, settings in DUCK order (the key is a strip
            // number, 1 to 6), how far it turned the strip down (dB, ≤ 0);
            // clip guard: on/off, settings in GUARD order, its reduction (dB, ≥ 0)
            let _ = write!(o, ",\"dk\":{},\"k\":[", d.duck_on.load(Relaxed));
            list(&mut o, &d.duck);
            o.push_str("],\"kgr\":");
            jnum(&mut o, d.duck_gr.load() as f64, 1);
            let _ = write!(o, ",\"cg\":{},\"cgs\":[", d.guard_on.load(Relaxed));
            list(&mut o, &d.guard);
            o.push_str("],\"cggr\":");
            jnum(&mut o, d.guard_gr.load() as f64, 1);
            o.push('}');
        }
        o.push('}');
    }
    let st = f.rec;
    let s = f.rec_settings;
    let _ = write!(
        o,
        "],\"rec\":{{\"on\":{},\"takeMode\":\"{}\",\"mode\":\"{}\",\"format\":\"{}\",\"kbps\":{},\"sr\":{},\"folder\":",
        st.on,
        st.mode.as_str(),
        s.mode.as_str(),
        s.format.as_str(),
        s.kbps,
        st.sample_rate
    );
    jstr(&mut o, &s.folder);
    o.push_str(",\"path\":");
    jstr(&mut o, &recorder::expand_home(&s.folder).display().to_string());
    o.push_str(",\"secs\":");
    jnum(&mut o, st.seconds(), 2);
    o.push_str(",\"quiet\":");
    jnum(&mut o, if st.on { st.quiet_secs } else { 0.0 }, 1);
    let _ = write!(o, ",\"dropped\":{},\"clipped\":{},\"tracks\":{},\"files\":[", st.dropped, st.clipped, st.tracks);
    // only the files being written: the take's list grows every hour
    for (k, p) in st.current_files().iter().enumerate() {
        if k > 0 {
            o.push(',');
        }
        jstr(&mut o, &p.display().to_string());
    }
    o.push_str("],\"error\":");
    match &st.error {
        Some(e) => jstr(&mut o, e),
        None => o.push_str("null"),
    }
    o.push_str(",\"note\":");
    jopt(&mut o, st.note.as_deref());
    o.push_str("},\"vban\":");
    vban_json(&mut o, f.vban, f.vban_cfg, i.sample_rate, f.ips);
    let x = f.extra;
    let p = x.player;
    let _ = write!(o, ",\"player\":{{\"state\":\"{}\",\"take\":", p.state.as_str());
    jopt(&mut o, p.take.as_deref());
    o.push_str(",\"pos\":");
    jnum(&mut o, p.pos, 2);
    o.push_str(",\"dur\":");
    jnum(&mut o, p.dur, 2);
    let _ = write!(o, ",\"underruns\":{},\"error\":", p.underruns);
    jopt(&mut o, p.error.as_deref());
    let _ = write!(
        o,
        "}},\"playTo\":{},\"takes\":{{\"rev\":{},\"count\":{},\"newest\":",
        x.play_to, x.takes_rev, x.takes_count
    );
    jopt(&mut o, x.newest);
    o.push_str("},\"disk\":");
    match x.disk {
        Some((total, free)) => {
            // low: the recorder does not record (see recorder::MIN_FREE_BYTES)
            let low = free < recorder::MIN_FREE_BYTES;
            let _ = write!(o, "{{\"total\":{total},\"free\":{free},\"low\":{low}}}");
        }
        None => o.push_str("null"),
    }
    o.push_str(",\"scene\":");
    jstr(&mut o, &f.cfg.gui.scene);
    o.push_str(",\"scenes\":[");
    for (k, s) in x.scenes.iter().enumerate() {
        if k > 0 {
            o.push(',');
        }
        jstr(&mut o, s);
    }
    let g = &f.cfg.gui;
    let welcome = x.welcome.map(|w| format!(",\"welcome\":{w}")).unwrap_or_default();
    let _ = write!(
        o,
        "],\"app\":{{\"theme\":\"{}\",\"look\":\"{}\",\"closeToTray\":{},\"deviceLevels\":{},\"zoom\":{},\"listen\":{},\"autostart\":{},\"installed\":{},\"window\":\"{}\",\"tray\":{},\"platform\":\"{}\"{welcome}}}",
        g.theme.as_str(),
        g.look.as_str(),
        g.close_to_tray,
        g.device_levels,
        g.zoom,
        g.listen.as_deref().map_or("null".to_string(), |l| {
            let mut s = String::new();
            jstr(&mut s, l);
            s
        }),
        x.autostart,
        x.installed,
        x.window,
        x.tray,
        crate::gui_platform::PLATFORM
    );
    o.push_str(",\"update\":");
    o.push_str(if x.update.is_empty() { "null" } else { x.update });
    o.push('}');
    o
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

/// "C", "L25", "R100".
pub fn pan_text(p: f32) -> String {
    let n = (p * 100.0).round() as i32;
    match n {
        0 => "C".into(),
        n if n < 0 => format!("L{}", -n),
        n => format!("R{n}"),
    }
}

fn set_bit_u8(a: &std::sync::atomic::AtomicU8, bit: usize, on: bool) {
    if on {
        a.fetch_or(1 << bit, SeqCst)
    } else {
        a.fetch_and(!(1u8 << bit), SeqCst)
    };
}

/// Apply one control change. Returns a short message for the page.
/// The take in the player, as the take list has it now, if that is not
/// what the player loaded: a take selected while it was being recorded has
/// grown since (resuming or seeking would stop at the old end).
fn changed_take(hub: &Hub, st: &PlayStatus) -> Option<TakeInfo> {
    let t = hub.takes.find(st.take.as_deref()?)?;
    ((t.secs() - st.dur).abs() > 1e-6).then_some(t)
}

// ---------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub struct Req {
    pub method: String,
    pub path: String,
    pub query: String,
    headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Req {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
}

/// Read one request.
pub fn read_request(s: &mut impl Read) -> Result<Req, ApiError> {
    read_request_within(s, REQUEST_TIME)
}

/// Read one request that must be complete within `limit`.
fn read_request_within(s: &mut impl Read, limit: Duration) -> Result<Req, ApiError> {
    let start = std::time::Instant::now();
    let read = |s: &mut dyn Read, tmp: &mut [u8]| {
        let n = s.read(tmp).map_err(|_| ApiError::new(408, "request timeout"))?;
        if start.elapsed() > limit {
            return Err(ApiError::new(408, "request timeout"));
        }
        Ok(n)
    };
    let mut buf = Vec::with_capacity(2048);
    let mut tmp = [0u8; 4096];
    let head_end = loop {
        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break p;
        }
        if buf.len() > MAX_HEAD {
            return Err(ApiError::new(431, "request header too large"));
        }
        let n = read(s, &mut tmp)?;
        if n == 0 {
            return Err(ApiError::new(400, "incomplete request"));
        }
        buf.extend_from_slice(&tmp[..n]);
    };
    if head_end > MAX_HEAD {
        return Err(ApiError::new(431, "request header too large"));
    }
    let head = std::str::from_utf8(&buf[..head_end]).map_err(|_| ApiError::new(400, "bad request"))?;
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or("").split(' ');
    let (method, target, version) =
        (first.next().unwrap_or(""), first.next().unwrap_or(""), first.next().unwrap_or(""));
    if method.is_empty() || !target.starts_with('/') || !version.starts_with("HTTP/1.") || first.next().is_some() {
        return Err(ApiError::new(400, "bad request line"));
    }
    let mut headers = Vec::new();
    for line in lines {
        let (k, v) = line.split_once(':').ok_or_else(|| ApiError::new(400, "bad header"))?;
        headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let mut req =
        Req { method: method.to_string(), path: path.to_string(), query: query.to_string(), headers, body: Vec::new() };
    if req.header("transfer-encoding").is_some() {
        return Err(ApiError::new(411, "send a Content-Length"));
    }
    let len = match req.header("content-length") {
        None => 0,
        Some(v) => v.parse::<usize>().map_err(|_| ApiError::new(400, "bad Content-Length"))?,
    };
    if len > MAX_BODY {
        return Err(ApiError::new(413, "request body too large"));
    }
    let mut body = buf[head_end + 4..].to_vec();
    while body.len() < len {
        let n = read(s, &mut tmp)?;
        if n == 0 {
            return Err(ApiError::new(400, "incomplete body"));
        }
        body.extend_from_slice(&tmp[..n]);
    }
    body.truncate(len);
    req.body = body;
    Ok(req)
}

fn origins(port: u16) -> [String; 3] {
    [format!("127.0.0.1:{port}"), format!("localhost:{port}"), format!("[::1]:{port}")]
}

/// The request was addressed to this server (not a rebound DNS name).
pub fn host_ok(req: &Req, port: u16) -> bool {
    req.header("host").is_some_and(|h| origins(port).iter().any(|o| o.eq_ignore_ascii_case(h)))
}

/// A request comes from our own page, or from a program (which sends
/// neither header). A web page on another site or port is turned away:
/// it could otherwise hold all the event streams and lock the real window
/// out, or keep the main loop busy with device lists. Checked for every
/// request under `/api/`.
pub fn same_origin(req: &Req, port: u16) -> bool {
    let site = req.header("sec-fetch-site");
    if site.is_some_and(|v| v.eq_ignore_ascii_case("cross-site") || v.eq_ignore_ascii_case("same-site")) {
        return false;
    }
    match req.header("origin") {
        None => true,
        Some(o) => origins(port).iter().any(|h| o.eq_ignore_ascii_case(&format!("http://{h}"))),
    }
}

/// A state-changing request comes from our own page.
pub fn csrf_ok(req: &Req, port: u16) -> bool {
    req.header("x-bananasplit") == Some("1") && same_origin(req, port)
}

/// The request carries this start's token (`X-BananaSplit-Token`).
fn token_ok(req: &Req, hub: &Hub) -> bool {
    hub.token_matches(req.header("x-bananasplit-token"))
}

fn reason(code: u16) -> &'static str {
    match code {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        411 => "Length Required",
        413 => "Payload Too Large",
        431 => "Request Header Fields Too Large",
        503 => "Service Unavailable",
        _ => "Error",
    }
}

fn respond(s: &mut TcpStream, code: u16, ctype: &str, body: &[u8], extra: &str) {
    let head = format!(
        "HTTP/1.1 {code} {}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\nConnection: close\r\n{extra}\r\n",
        reason(code),
        body.len()
    );
    // one write: head and body as two small packets meet Nagle's delay and the
    // peer's delayed ACK (a stall on every fader move's reply)
    let mut out = head.into_bytes();
    out.extend_from_slice(body);
    let _ = s.write_all(&out);
    let _ = s.flush();
    let _ = s.shutdown(Shutdown::Write);
}

/// Refuse: the status and the message, as plain text; as `{"error": "..."}` if the
/// request (when there is one yet) says `Accept: application/json`.
fn fail(s: &mut TcpStream, req: Option<&Req>, e: &ApiError, extra: &str) {
    // API v1 always answers JSON
    if req.is_some_and(|r| r.path.starts_with("/api/v1/") || api::accepts_json(r.header("accept"))) {
        respond(s, e.status, "application/json", e.json().as_bytes(), extra)
    } else {
        respond(s, e.status, "text/plain; charset=utf-8", e.msg.as_bytes(), extra)
    }
}

/// The page "Source and credits…" opens: the repository's NOTICE, which names the
/// source, the licences and whose work is in BananaSplit (the AGPL's offer of the
/// source, section 13, for the flashbang of the Light switch).
pub(crate) const SOURCE_PAGE: &str = "https://github.com/LudaLunizz/BananaSplit/blob/main/NOTICE";

/// How many pads the Soundboard has (the 3 × 3 in the recorder card).
pub(crate) const SB_PADS: usize = 9;

/// One Soundboard pad: its name, icon and sound file (empty path = an empty pad).
#[derive(Debug, Clone, Default, PartialEq)]
struct SbPad {
    name: String,
    icon: String,
    path: String,
}

/// The Soundboard's board, `soundboard.json` next to the config (the format
/// the separate Soundboard app up to 2.9.37 wrote, so its boards still load).
fn sb_board_path() -> PathBuf {
    Config::default_path().with_file_name("soundboard.json")
}

/// The starter sounds (name, icon, file), CC0, by STINKWIND and Freesound
/// makers: see `gui/pad-sounds/README.md`. The first 9 fill a new board.
const STARTER: [(&str, &str, &str, &[u8]); 12] = [
    ("BananaShplit", "art:banana", "01-BananaShplit.mp3", include_bytes!("pad-sounds/01-BananaShplit.mp3")),
    ("Fart", "art:fart", "02-Fart.mp3", include_bytes!("pad-sounds/02-Fart.mp3")),
    ("Ba-dum-tss", "art:drum", "03-Ba-Dum-Tss.mp3", include_bytes!("pad-sounds/03-Ba-Dum-Tss.mp3")),
    ("Crickets", "art:crickets", "04-Crickets-Short.mp3", include_bytes!("pad-sounds/04-Crickets-Short.mp3")),
    ("Applause", "art:clap", "05-Applause.mp3", include_bytes!("pad-sounds/05-Applause.mp3")),
    ("Air horn", "art:horn", "06-Air-Horn.mp3", include_bytes!("pad-sounds/06-Air-Horn.mp3")),
    ("Wrong answer", "art:wrong", "07-Wrong-Answer.mp3", include_bytes!("pad-sounds/07-Wrong-Answer.mp3")),
    ("Record scratch", "art:scratch", "08-Record-Scratch.mp3", include_bytes!("pad-sounds/08-Record-Scratch.mp3")),
    ("Toilet flush", "art:flush", "09-Toilet-Flush.mp3", include_bytes!("pad-sounds/09-Toilet-Flush.mp3")),
    ("Crowd booing", "art:boo", "10-Crowd-Booing.mp3", include_bytes!("pad-sounds/10-Crowd-Booing.mp3")),
    ("Monkey scream", "art:chimp", "11-Monkey-Scream.mp3", include_bytes!("pad-sounds/11-Monkey-Scream.mp3")),
    ("Censored bleep", "art:censor", "12-Censored-Bleep.mp3", include_bytes!("pad-sounds/12-Censored-Bleep.mp3")),
];

/// No board yet: write the starter sounds into a `soundboard` folder next to
/// `board` and a board with the first 9 of them. An existing board is never touched.
fn sb_seed(board: &std::path::Path) -> std::io::Result<()> {
    if board.exists() {
        return Ok(());
    }
    let dir = board.with_file_name("soundboard");
    std::fs::create_dir_all(&dir)?;
    let mut pads = Vec::new();
    for (name, icon, file, bytes) in STARTER {
        let path = dir.join(file);
        if !path.exists() {
            std::fs::write(&path, bytes)?;
        }
        pads.push(SbPad { name: name.into(), icon: icon.into(), path: path.to_string_lossy().into_owned() });
    }
    pads.truncate(SB_PADS);
    let tmp = board.with_extension("json.tmp");
    std::fs::write(&tmp, sb_text(&pads))?;
    std::fs::rename(&tmp, board)
}

/// The 9 pads of the board (empty ones for a missing or unreadable board).
fn sb_read() -> Vec<SbPad> {
    let path = sb_board_path();
    if let Err(e) = sb_seed(&path) {
        eprintln!("BananaSplit: starter soundboard not written: {e}");
    }
    let text =
        std::fs::metadata(&path).ok().filter(|m| m.len() <= 4 << 20).and_then(|_| std::fs::read_to_string(&path).ok());
    sb_parse(text.as_deref())
}

/// [`sb_read`] from the board's text.
fn sb_parse(board: Option<&str>) -> Vec<SbPad> {
    let board = board.and_then(|t| json::parse(t).ok());
    let mut pads = vec![SbPad::default(); SB_PADS];
    if let Some(json::Value::Arr(list)) = board.as_ref().and_then(|b| b.get("pads")) {
        for (pad, p) in pads.iter_mut().zip(list) {
            let text = |k| p.get(k).and_then(json::Value::as_str).unwrap_or("").to_string();
            *pad = SbPad { name: text("name"), icon: text("icon"), path: text("path") };
        }
    }
    pads
}

/// The board as `soundboard.json` keeps it.
fn sb_text(pads: &[SbPad]) -> String {
    let mut o = String::from("{\"pads\":[");
    for (i, p) in pads.iter().enumerate() {
        o.push_str(if i == 0 { "\n{\"name\":" } else { ",\n{\"name\":" });
        jstr(&mut o, &p.name);
        o.push_str(",\"icon\":");
        jstr(&mut o, &p.icon);
        o.push_str(",\"path\":");
        jstr(&mut o, &p.path);
        o.push('}');
    }
    o.push_str("\n]}\n");
    o
}

/// Change pad `n` (1 = first) of the board with `edit` and save it (written
/// next to it, then moved over it, so a crash never leaves half a board).
fn sb_edit(n: u8, edit: impl FnOnce(&mut SbPad)) -> Result<(), String> {
    let mut pads = sb_read();
    edit(&mut pads[usize::from(n) - 1]);
    let path = sb_board_path();
    let tmp = path.with_extension("json.tmp");
    // lint-allow(flattened-error): the String is shown to the user as the toast
    std::fs::write(&tmp, sb_text(&pads)).and_then(|()| std::fs::rename(&tmp, &path)).map_err(|e| e.to_string())
}

/// `GET /api/soundboard`: the pads' names and icons, `{"pads":[{"name":"Air horn","icon":"📣"},...]}`
/// (9 of them; an empty pad has an empty name).
fn soundboard_pads_json() -> String {
    pads_json(&sb_read())
}

/// [`soundboard_pads_json`] for these pads.
fn pads_json(pads: &[SbPad]) -> String {
    let mut o = String::from("{\"pads\":[");
    for (i, p) in pads.iter().enumerate() {
        o.push_str(if i == 0 { "{\"name\":" } else { ",{\"name\":" });
        jstr(&mut o, if p.path.is_empty() { "" } else { &p.name });
        o.push_str(",\"icon\":");
        jstr(&mut o, if p.path.is_empty() { "" } else { &p.icon });
        o.push('}');
    }
    o.push_str("]}");
    o
}

/// `op=soundboard` with `pad` `n` (1-9): play the pad (or stop it, when it is
/// the one playing), give it a sound file, or set its icon. The toast's text.
pub(crate) fn soundboard_pad(hub: &Hub, n: u8, act: &cmd::SbAct) -> Result<String, String> {
    match act {
        cmd::SbAct::Play => {
            let pad = sb_read().swap_remove(usize::from(n) - 1);
            if pad.path.is_empty() {
                return Err(format!("pad {n} is empty: right-click it to load a sound"));
            }
            // shortcut: one pad sounds at a time (a press cuts the last one), add voices if users ask
            let p = hub.pads.get_or_init(|| Player::new(hub.shared.pads.clone(), hub.player.rate()));
            if hub.pad_now.load(std::sync::atomic::Ordering::Relaxed) == n
                && p.status().state == player::PlayState::Playing
            {
                p.stop()?;
                return Ok(format!("{} stopped", pad.name));
            }
            // the pads play to the buses the recorder's player plays to ("Play to")
            p.set_routes(hub.player.routes());
            p.play(&TakeInfo::of_file(std::path::Path::new(&pad.path))?, 0.0, true)?;
            hub.pad_now.store(n, std::sync::atomic::Ordering::Relaxed);
            Ok(format!("playing {}", pad.name))
        }
        cmd::SbAct::File(f) if f.is_empty() => {
            sb_edit(n, |p| *p = SbPad::default())?;
            Ok(format!("pad {n} is empty now"))
        }
        cmd::SbAct::File(f) => {
            let path = std::path::Path::new(f);
            TakeInfo::of_file(path).map_err(|e| format!("{f}: {e}"))?;
            let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("sound").to_string();
            sb_edit(n, |p| {
                p.name = name.clone();
                p.path = f.clone();
            })?;
            Ok(format!("pad {n}: {name}"))
        }
        cmd::SbAct::Icon(t) => {
            sb_edit(n, |p| p.icon = t.clone())?;
            Ok(format!("pad {n}'s icon set"))
        }
    }
}

/// The Soundboard pad pictures (`art:<name>` as a pad's icon), served at
/// `/pad-art/<name>.png`. CC0, by STINKWIND: see `gui/pad-art/README.md`.
const PAD_ART: [(&str, &[u8]); 12] = [
    ("banana", include_bytes!("pad-art/banana.png")),
    ("fart", include_bytes!("pad-art/fart.png")),
    ("drum", include_bytes!("pad-art/drum.png")),
    ("crickets", include_bytes!("pad-art/crickets.png")),
    ("clap", include_bytes!("pad-art/clap.png")),
    ("horn", include_bytes!("pad-art/horn.png")),
    ("wrong", include_bytes!("pad-art/wrong.png")),
    ("scratch", include_bytes!("pad-art/scratch.png")),
    ("flush", include_bytes!("pad-art/flush.png")),
    ("boo", include_bytes!("pad-art/boo.png")),
    ("chimp", include_bytes!("pad-art/chimp.png")),
    ("censor", include_bytes!("pad-art/censor.png")),
];

/// The picture for `/pad-art/<name>.png`, if `name` is one of [`PAD_ART`].
fn pad_art(path: &str) -> Option<&'static [u8]> {
    let name = path.strip_prefix("/pad-art/")?.strip_suffix(".png")?;
    PAD_ART.iter().find(|(n, _)| *n == name).map(|(_, b)| *b)
}

const PAGE_HEADERS: &str = "Content-Security-Policy: default-src 'none'; script-src 'unsafe-inline'; \
style-src 'unsafe-inline'; connect-src 'self'; img-src data: 'self'; base-uri 'none'; form-action 'none'; \
frame-ancestors 'none'\r\nX-Frame-Options: DENY\r\nReferrer-Policy: no-referrer\r\n";

/// Is the other end of this local connection a process of the user
/// BananaSplit runs as? Other users on this computer can reach 127.0.0.1
/// too: the server answers only its own user, and a BananaSplit that looks
/// for a running one (`--gui`, `--quit`, the Start menu launch) talks only to
/// its own user's. The system's own table of connections is asked by
/// `gui_platform::peer_is_ours`.
fn peer_allowed(s: &TcpStream) -> bool {
    let (Ok(peer), Ok(us)) = (s.peer_addr(), s.local_addr()) else { return false };
    // Seen from the client (`probe`, `post_cmd`), the server's end may show in
    // the system's list a moment after `connect` returns.
    for attempt in 0..4 {
        if let Some(ours) = crate::gui_platform::peer_is_ours(peer, us) {
            return ours;
        }
        if attempt < 3 {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    false
}

fn handle(mut s: TcpStream, hub: &Hub, port: u16) {
    let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = s.set_write_timeout(Some(Duration::from_secs(5)));
    if !peer_allowed(&s) {
        return fail(&mut s, None, &ApiError::new(403, peer::refused_message(peer::unreadable())), "");
    }
    let req = match read_request(&mut s) {
        Ok(r) => r,
        Err(e) => return fail(&mut s, None, &e, ""),
    };
    if !host_ok(&req, port) {
        return fail(&mut s, Some(&req), &ApiError::new(403, "wrong Host"), "");
    }
    if req.path.starts_with("/api/") && !same_origin(&req, port) {
        return fail(&mut s, Some(&req), &ApiError::new(403, "forbidden"), "");
    }
    let text = "text/plain; charset=utf-8";
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/") | ("GET", "/index.html") => {
            respond(&mut s, 200, "text/html; charset=utf-8", hub.page().as_bytes(), PAGE_HEADERS)
        }
        ("GET", "/deck") | ("GET", "/deck.html") => {
            respond(&mut s, 200, "text/html; charset=utf-8", hub.deck().as_bytes(), PAGE_HEADERS)
        }
        ("GET", "/api/ping") => {
            let who = format!("X-BananaSplit-Client: {}\r\n", url_encode(&lock(&hub.client)));
            respond(&mut s, 200, text, b"bananasplit-gui", &who)
        }
        ("GET", "/api/update") => match hub.updater() {
            Ok(u) => respond(&mut s, 200, "application/json", updater::details_json(&u).as_bytes(), ""),
            Err(e) => fail(&mut s, Some(&req), &ApiError::new(404, e), ""),
        },
        ("GET", "/api/soundboard") => respond(&mut s, 200, "application/json", soundboard_pads_json().as_bytes(), ""),
        ("GET", "/api/takes") => respond(&mut s, 200, "application/json", hub.takes.list_json().as_bytes(), ""),
        ("GET", "/api/devices") => match hub.ask(DevOp::List) {
            Ok(j) => respond(&mut s, 200, "application/json", j.as_bytes(), ""),
            Err(e) => fail(&mut s, Some(&req), &ApiError::new(503, e.msg), ""),
        },
        ("GET", "/api/wave") => {
            // a bad request is 400; 404 only for a recording that is not there
            // (a script takes that for "deleted")
            let r = Form::parse(&req.query).map_err(|e| ApiError::new(400, e)).and_then(|q| {
                let key = q.req("key").map_err(|e| ApiError::new(400, e))?.to_string();
                let n = q.get("n").map_or(Ok(480), |v| v.parse::<usize>().map_err(|_| ApiError::new(400, "bad n")))?;
                hub.takes.wave_json(&key, n.clamp(16, 2048))
            });
            match r {
                Ok(j) => respond(&mut s, 200, "application/json", j.as_bytes(), ""),
                Err(e) => fail(&mut s, Some(&req), &e, ""),
            }
        }
        ("GET", "/api/state") => {
            let json = lock(&hub.state).1.clone();
            respond(&mut s, 200, "application/json", json.as_bytes(), "")
        }
        ("GET", "/api/events") => stream(s, hub),
        ("GET", "/api/v1/state") => {
            let (rev, json) = lock(&hub.state).clone();
            respond(&mut s, 200, "application/json", v1::state(rev, &json).as_bytes(), "")
        }
        ("GET", "/api/v1/paths") => {
            respond(&mut s, 200, "application/json", v1::paths_json(hub, &hub.names()).as_bytes(), "")
        }
        ("POST", p) if p.starts_with("/api/v1/") => {
            if !csrf_ok(&req, port) {
                return fail(&mut s, Some(&req), &ApiError::new(403, "forbidden"), "");
            }
            let Ok(body) = std::str::from_utf8(&req.body) else {
                return fail(&mut s, Some(&req), &ApiError::new(400, "body is not UTF-8"), "");
            };
            match v1_post(hub, p, body, token_ok(&req, hub)) {
                Ok(j) => respond(&mut s, 200, "application/json", j.as_bytes(), ""),
                Err(e) => fail(&mut s, Some(&req), &e, ""),
            }
        }
        ("POST", "/api/cmd") => {
            if !csrf_ok(&req, port) {
                return fail(&mut s, Some(&req), &ApiError::new(403, "forbidden"), "");
            }
            let Ok(body) = std::str::from_utf8(&req.body) else {
                return fail(&mut s, Some(&req), &ApiError::new(400, "body is not UTF-8"), "");
            };
            match apply::command_over_http(hub, body, token_ok(&req, hub)) {
                Ok(m) => respond(&mut s, 200, text, m.as_bytes(), ""),
                Err(e) => fail(&mut s, Some(&req), &e, ""),
            }
        }
        ("GET", path) if path.starts_with("/pad-art/") => match pad_art(path) {
            Some(png) => respond(&mut s, 200, "image/png", png, ""),
            None => fail(&mut s, Some(&req), &ApiError::new(404, "not found"), ""),
        },
        ("GET", path) => match crate::gui_platform::get(path) {
            Some(Ok(json)) => respond(&mut s, 200, "application/json", json.as_bytes(), ""),
            Some(Err(e)) => fail(&mut s, Some(&req), &ApiError::new(503, e), ""),
            None => fail(&mut s, Some(&req), &ApiError::new(404, "not found"), ""),
        },
        ("POST", _) => fail(&mut s, Some(&req), &ApiError::new(404, "not found"), ""),
        _ => fail(&mut s, Some(&req), &ApiError::new(405, "method not allowed"), "Allow: GET, POST\r\n"),
    }
}

/// The `POST`s of API v1: the command endpoint and the shortcuts (recorder,
/// player, scenes).
fn v1_post(hub: &Hub, path: &str, body: &str, token_ok: bool) -> Result<String, ApiError> {
    let short = |c: &str| v1::command_over_http(hub, c, token_ok);
    match path {
        "/api/v1/command" => v1::command_over_http(hub, body, token_ok),
        "/api/v1/recorder/start" => short(r#"{"cmd":"set","path":"/recorder/recording","value":true}"#),
        "/api/v1/recorder/stop" => short(r#"{"cmd":"set","path":"/recorder/recording","value":false}"#),
        "/api/v1/player/play" => short(r#"{"cmd":"set","path":"/player/state","value":"playing"}"#),
        "/api/v1/player/pause" => short(r#"{"cmd":"set","path":"/player/state","value":"paused"}"#),
        "/api/v1/player/stop" => short(r#"{"cmd":"set","path":"/player/state","value":"stopped"}"#),
        p => {
            let name = p.strip_prefix("/api/v1/scenes/").and_then(|n| n.strip_suffix("/recall"));
            // a path keeps its '+' (only a form turns it into a space)
            let Some(name) = name.and_then(|n| cmd::url_decode(&n.replace('+', "%2B"))).filter(|n| !n.contains('/'))
            else {
                return Err(ApiError::new(404, "not found"));
            };
            let mut c = String::from(r#"{"cmd":"recall","scene":"#);
            jstr(&mut c, &name);
            c.push('}');
            short(&c)
        }
    }
}

struct Count<'a>(&'a AtomicUsize);
impl Drop for Count<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, SeqCst);
    }
}

fn stream(mut s: TcpStream, hub: &Hub) {
    if hub.streams.fetch_add(1, SeqCst) >= MAX_STREAMS {
        hub.streams.fetch_sub(1, SeqCst);
        return fail(&mut s, None, &ApiError::new(503, "too many windows open"), "");
    }
    let _count = Count(&hub.streams);
    let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\n\
                X-Content-Type-Options: nosniff\r\nConnection: keep-alive\r\n\r\nretry: 1000\n\n";
    if s.write_all(head.as_bytes()).is_err() {
        return;
    }
    let mut last = u64::MAX;
    loop {
        let (seq, json) = {
            let g = lock(&hub.state);
            let (g, _) = hub
                .cond
                .wait_timeout_while(g, Duration::from_secs(1), |st| st.0 == last && !hub.closing.load(SeqCst))
                .unwrap_or_else(|e| e.into_inner());
            (g.0, g.1.clone())
        };
        if hub.closing.load(SeqCst) {
            break;
        }
        let msg = if seq != last {
            last = seq;
            format!("data: {json}\n\n")
        } else {
            ": ping\n\n".to_string()
        };
        if s.write_all(msg.as_bytes()).is_err() {
            break;
        }
    }
}

/// Listen on 127.0.0.1:`port` (if it is busy and was not asked for
/// explicitly, on a free port instead). Returns the port in use.
pub fn start(hub: Arc<Hub>, port: u16, explicit: bool) -> Result<u16, String> {
    let listener = match TcpListener::bind((Ipv4Addr::LOCALHOST, port)) {
        Ok(l) => l,
        Err(e) if !explicit && e.kind() == std::io::ErrorKind::AddrInUse => {
            TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|e| format!("cannot open a port for the GUI: {e}"))?
        }
        Err(e) => return Err(format!("cannot listen on 127.0.0.1:{port} for the GUI: {e}")),
    };
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    hub.port.store(port, SeqCst);
    let h = hub.clone();
    std::thread::Builder::new()
        .name("bs-fades".into())
        .spawn(move || v1::Fades::run(&h))
        .map_err(|e| format!("cannot start the fade thread: {e}"))?;
    std::thread::Builder::new()
        .name("bs-gui".into())
        .spawn(move || accept_loop(&listener, &hub, port))
        .map_err(|e| format!("cannot start the GUI thread: {e}"))?;
    Ok(port)
}

fn accept_loop(l: &TcpListener, hub: &Arc<Hub>, port: u16) {
    for conn in l.incoming() {
        if hub.closing.load(SeqCst) {
            break;
        }
        let Ok(mut s) = conn else {
            std::thread::sleep(Duration::from_millis(20)); // e.g. out of file descriptors
            continue;
        };
        if hub.conns.fetch_add(1, SeqCst) >= MAX_CONNS {
            hub.conns.fetch_sub(1, SeqCst);
            fail(&mut s, None, &ApiError::new(503, "busy"), "");
            continue;
        }
        let h = hub.clone();
        let spawned = std::thread::Builder::new().name("bs-gui-conn".into()).spawn(move || {
            let _count = Count(&h.conns);
            handle(s, &h, port);
        });
        if spawned.is_err() {
            hub.conns.fetch_sub(1, SeqCst);
        }
    }
}

/// Start MIDI: the bindings from `midi.json` next to the config (beside the
/// `scenes` folder), and the thread that reads the controller through `io`
/// (each app's `midi::io()`; an error says why there is no MIDI here).
pub fn start_midi(hub: &Arc<Hub>, io: Result<Box<dyn midi::Io>, String>) {
    let dir = hub.scenes.dir().parent().map_or_else(PathBuf::new, |p| p.to_path_buf());
    let m = Arc::new(midi::Midi::load(dir.join("midi.json")));
    if hub.midi.set(m.clone()).is_err() {
        return; // already running
    }
    let h = hub.clone();
    let _ = std::thread::Builder::new().name("bs-midi".into()).spawn(move || midi::run(&h, &m, io));
}

pub fn url(port: u16) -> String {
    format!("http://127.0.0.1:{port}/")
}

/// Where a running GUI notes its port (`bananasplit/<client>.port` in the
/// system's per-user folder, `gui_platform::port_dir`), so that launching it
/// again and `--quit` find it when 8790 was busy.
fn port_file(client: &str) -> Option<PathBuf> {
    Some(portdir::file(&crate::gui_platform::port_dir()?, client))
}

/// The token file of the GUI for `client` (`bananasplit/<client>.token`, next
/// to the port note).
fn token_file(client: &str) -> Option<PathBuf> {
    Some(portdir::token_file(&crate::gui_platform::port_dir()?, client))
}

/// Note the port this GUI listens on, and its token (first, so that whoever
/// finds the port finds the token too). The token file is readable by this
/// user only from the moment it exists (`write_private_file`).
pub fn note_port(hub: &Hub, client: &str, port: u16) {
    let Some(f) = port_file(client) else { return };
    if let Some(d) = f.parent() {
        crate::gui_platform::create_private_dir(d);
    }
    if let Some(t) = token_file(client).filter(|_| !hub.api_token.is_empty()) {
        match crate::gui_platform::write_private_file(&t, &format!("{}\n", hub.api_token)) {
            Ok(()) => *lock(&hub.token_file) = Some(t),
            Err(e) => eprintln!("bananasplit: warning: cannot write {}: {e}", t.display()),
        }
    }
    let tmp = f.with_extension("port-tmp");
    if std::fs::write(&tmp, format!("{port}\n")).is_ok() && std::fs::rename(&tmp, &f).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// Remove the notes again, if they are still this GUI's.
pub fn forget_port(hub: &Hub, client: &str, port: u16) {
    if let Some(f) = port_file(client)
        && noted(&f) == Some(port)
    {
        let _ = std::fs::remove_file(&f);
    }
    if let Some(t) = token_file(client)
        && read_token_file(&t).is_some_and(|t| token::same(&t, &hub.api_token))
    {
        let _ = std::fs::remove_file(&t);
    }
}

fn read_token_file(f: &std::path::Path) -> Option<String> {
    token::parse_file(&std::fs::read_to_string(f).ok()?).map(str::to_string)
}

/// The token of the running GUI for `client`, from its file.
pub fn running_token(client: &str) -> Option<String> {
    read_token_file(&token_file(client)?)
}

/// The page of the running GUI for `client` on `port`, with its token if the
/// file has it: for a browser or window a second start opens. Never printed.
pub fn running_page_url(client: &str, port: u16) -> String {
    running_token(client).map_or_else(|| url(port), |t| token::with_fragment(&url(port), &t))
}

fn noted(f: &std::path::Path) -> Option<u16> {
    std::fs::read_to_string(f).ok()?.trim().parse().ok()
}

/// The port of a BananaSplit GUI that is already running for `client`:
/// `explicit` if given, else the noted port, else the default port.
pub fn find_running(client: &str, explicit: Option<u16>) -> Option<u16> {
    if let Some(p) = explicit {
        return probe(p, client).then_some(p);
    }
    let noted = port_file(client).and_then(|f| noted(&f)).filter(|&p| p != DEFAULT_PORT);
    noted.into_iter().chain([DEFAULT_PORT]).find(|&p| probe(p, client))
}

/// Is a BananaSplit GUI for JACK client `client` answering on this port?
/// (One that does not say which client it is, from before 2.6, counts.)
pub fn probe(port: u16, client: &str) -> bool {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let Ok(mut s) = TcpStream::connect_timeout(&addr, Duration::from_millis(300)) else { return false };
    if !peer_allowed(&s) {
        return false; // another user's program on this port: not ours
    }
    let _ = s.set_read_timeout(Some(Duration::from_millis(800)));
    let _ = s.set_write_timeout(Some(Duration::from_millis(800)));
    let req = format!("GET /api/ping HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    if s.write_all(req.as_bytes()).is_err() {
        return false;
    }
    let mut buf = Vec::new();
    let _ = s.take(4096).read_to_end(&mut buf);
    if !(buf.starts_with(b"HTTP/1.1 200") && buf.ends_with(b"\r\n\r\nbananasplit-gui")) {
        return false;
    }
    let text = String::from_utf8_lossy(&buf);
    let head = text.split("\r\n\r\n").next().unwrap_or("");
    let said = head.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.trim().eq_ignore_ascii_case("x-bananasplit-client").then(|| v.trim().to_string())
    });
    said.is_none_or(|c| c == url_encode(client))
}

/// Ask a running BananaSplit GUI to bring its window up. False if nothing
/// (or an older BananaSplit without this request) answered.
pub fn request_show(port: u16, token: &str) -> bool {
    post_cmd(port, &format!("op=show&token={}", url_encode(token)), None).is_some_and(|(code, _)| code == 200)
}

/// Ask the running BananaSplit GUI for `client` on `port` to quit, with the
/// token from its file.
pub fn request_quit(client: &str, port: u16) -> Option<(u16, String)> {
    post_cmd(port, "op=quit", running_token(client).as_deref())
}

fn url_encode(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            o.push(b as char);
        } else {
            let _ = write!(o, "%{b:02X}");
        }
    }
    o
}

fn post_cmd(port: u16, body: &str, api_token: Option<&str>) -> Option<(u16, String)> {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_millis(500)).ok()?;
    if !peer_allowed(&s) {
        return None; // never send requests (or a launch token) to another user
    }
    let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = s.set_write_timeout(Some(Duration::from_secs(2)));
    let key = api_token.filter(|t| token::valid(t)).map_or(String::new(), |t| format!("{}: {t}\r\n", token::HEADER));
    let req = format!(
        "POST /api/cmd HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-BananaSplit: 1\r\n{key}Content-Type: application/x-www-form-urlencoded\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    s.write_all(req.as_bytes()).ok()?;
    let mut buf = Vec::new();
    let _ = s.take(64 * 1024).read_to_end(&mut buf);
    let text = String::from_utf8_lossy(&buf);
    let code = text.strip_prefix("HTTP/1.1 ")?.get(..3)?.parse().ok()?;
    let body = text.split_once("\r\n\r\n").map_or("", |(_, b)| b).to_string();
    Some((code, body))
}

// The page hard-codes the fader range and the channel layout.
const _: () = assert!(MIN_GAIN_DB == -60.0 && MAX_GAIN_DB == 12.0, "gui.html assumes -60..+12 dB");
const _: () = assert!(MIN_TRIM_DB == -24.0 && MAX_TRIM_DB == 24.0, "gui.html assumes -24..+24 dB of input gain");
const _: () = assert!(NUM_STRIPS == 8 && NUM_BUSES == 8, "gui.html assumes 8 strips and 8 buses");

#[cfg(test)]
mod tests {
    use super::*;
    use bananasplit::dynamics::{COMP, GATE};
    use bananasplit::engine::{B1, B2, BUS_IDS};
    use bananasplit::eq::{DEFAULT_BANDS, Kind};
    use bananasplit::player::PlayState;
    use bananasplit::recorder::{Format, Mode, NUM_SOURCES, RecTap};
    use bananasplit::vban::{self, FromAddr, SampleFormat};
    use cmd::parse_form;
    use std::sync::atomic::Ordering::Relaxed;
    use std::time::Instant;

    /// A hub in a folder of its own. Tests run in parallel and `hub_in`
    /// starts by removing its folder, so two tests sharing one would delete
    /// each other's recordings (on Windows, mid-take).
    /// The channels of V1, V2, B1 and B2 (the buses come after the strips).
    const CH_V1: usize = NUM_STRIPS;
    const CH_V2: usize = NUM_STRIPS + 1;
    const CH_B1: usize = NUM_STRIPS + B1;
    const CH_B2: usize = NUM_STRIPS + B2;

    pub(super) fn hub() -> Arc<Hub> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        hub_in(&format!("{}-{}", std::process::id(), NEXT.fetch_add(1, Relaxed)))
    }

    /// A hub whose recorder folder and scenes live in a fresh folder.
    fn hub_in(tag: &str) -> Arc<Hub> {
        let base = std::env::temp_dir().join(format!("bananasplit-gui-test-{tag}"));
        let _ = std::fs::remove_dir_all(&base);
        let dir = base.join("rec");
        let rec =
            Recorder::new(RecTap::new(), 48000, Settings { folder: dir.display().to_string(), ..Settings::default() });
        let vban = Vban::start(bananasplit::vban::VbanTap::new(), 48000, VbanConfig::default());
        let player = Arc::new(Player::new(bananasplit::player::PlayTap::new(), 48000));
        let takes = Takes::start(dir);
        Hub::new(Shared::new(), Arc::new(rec), Arc::new(vban), player, takes, SceneStore::new(base.join("scenes")))
    }

    /// A value set from the page or the deck (`/api/cmd`) stops an API v1
    /// fade of that value, as a v1 `set` does; other fades keep running.
    #[test]
    fn a_page_fader_stops_an_api_fade() {
        let h = hub();
        let sh = &*h.shared;
        let t = |p: &str| v1::Target::parse(p).unwrap();
        h.fades.start(t("/strips/1/gain_db"), 0.0, -40.0, 60_000);
        h.fades.start(t("/strips/2/gain_db"), 0.0, -40.0, 60_000);
        h.fades.start(t("/strips/1/eq/2/gain_db"), 0.0, 6.0, 60_000);
        apply::command_over_http(&h, "op=gain&ch=0&v=-6", false).unwrap();
        assert_eq!(h.fades.running(), 2, "only strip 1's fader fade stops");
        h.fades.tick(&h, Instant::now() + Duration::from_secs(30));
        assert_eq!(sh.strips[0].gain_db.load(), -6.0);
        apply::command(&h, "op=eqreset&ch=0").unwrap();
        assert_eq!(h.fades.running(), 1);
    }

    fn extra<'a>(p: &'a PlayStatus, scenes: &'a [String]) -> Extra<'a> {
        Extra {
            player: p,
            play_to: 1,
            takes_rev: 3,
            takes_count: 2,
            newest: Some("2026-10-21_14-03-05"),
            disk: Some((64_000_000_000, 52_000_000_000)),
            scenes,
            autostart: false,
            installed: true,
            window: "app",
            tray: true,
            welcome: None,
            update: r#"{"auto":false,"phase":"idle"}"#,
        }
    }

    fn req(raw: &str) -> Result<Req, ApiError> {
        read_request(&mut raw.as_bytes())
    }

    #[test]
    fn the_gpu_is_read_only_while_a_page_shows_the_sky() {
        let h = hub();
        h.set_look(&GuiConfig { look: Look::MilkyWay, sky_autopause: true, ..GuiConfig::default() });
        let now = std::time::Instant::now();
        h.streams.fetch_add(1, SeqCst);
        h.sky_json(&mut String::new());
        assert!(lock(&h.sky).due(now), "a page connected (in the tray, or the deck) but no sky on screen: not read");
        h.sky_seen();
        h.sky_json(&mut String::new());
        assert!(!lock(&h.sky).due(std::time::Instant::now()), "a sky on screen: read");
        // the last "on screen" too long ago (and the last reading too): not read
        let past = std::time::Instant::now() - SKY_SEEN_FOR - Duration::from_secs(2);
        *lock(&h.sky_seen) = Some(past);
        *lock(&h.sky) = sky::Governor::default();
        h.sky_json(&mut String::new());
        assert!(lock(&h.sky).due(std::time::Instant::now()), "it lapses");
    }

    #[test]
    fn a_device_action_given_up_on_is_not_done_later() {
        let h = hub();
        let r = h.ask_within(DevOp::List, Duration::from_millis(10)).map_err(|e| (e.status, e.msg));
        assert_eq!(r, Err((503, "BananaSplit is busy; try again".into())), "busy: try again (5xx)");
        let reqs = h.take_requests();
        assert!(matches!(&reqs[..], [Request::Dev(DevOp::List, reply)] if !reply.claim()), "{reqs:?}");
        // taken in time, but slow: the page is told it is still being done
        let hub2 = h.clone();
        let t = std::thread::spawn(move || hub2.ask_within(DevOp::List, Duration::from_millis(100)));
        let reply = loop {
            if let Some(Request::Dev(_, r)) = h.take_requests().pop() {
                break r;
            }
            std::thread::sleep(Duration::from_millis(1));
        };
        assert!(reply.claim(), "taken before the time ran out");
        let r = t.join().unwrap().map_err(|e| (e.status, e.msg));
        assert_eq!(r, Err((400, "BananaSplit is still doing it; look at the menu again in a moment".into())));
        drop(reply);
    }

    /// A client sending a byte at a time, slowly.
    struct Trickle(&'static [u8], Duration);
    impl Read for Trickle {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            std::thread::sleep(self.1);
            let Some((&b, rest)) = self.0.split_first() else { return Ok(0) };
            out[0] = b;
            self.0 = rest;
            Ok(1)
        }
    }

    #[test]
    fn a_trickled_request_runs_out_of_time() {
        let raw = b"GET /api/state HTTP/1.1\r\nHost: 127.0.0.1:8790\r\n\r\n";
        let slow = read_request_within(&mut Trickle(raw, Duration::from_millis(2)), Duration::from_millis(30));
        assert_eq!(slow.err().map(|e| e.status), Some(408));
        let fast = read_request_within(&mut Trickle(raw, Duration::ZERO), Duration::from_secs(5));
        assert_eq!(fast.unwrap().path, "/api/state");
    }

    #[test]
    fn form_and_url_decoding() {
        let f = parse_form("op=name&ch=2&v=Voice+%26+Chat%21&x=").unwrap();
        assert_eq!(f[2], ("v".into(), "Voice & Chat!".into()));
        assert_eq!(f[3], ("x".into(), String::new()));
        assert!(parse_form("v=%zz").is_err());
        assert!(parse_form("v=%e2%82").is_err(), "invalid UTF-8");
        assert_eq!(parse_form("").unwrap(), vec![]);
    }

    #[test]
    fn request_parsing_and_limits() {
        let r = req("POST /api/cmd?x=1 HTTP/1.1\r\nHost: 127.0.0.1:8790\r\nContent-Length: 5\r\n\r\nop=sx").unwrap();
        assert_eq!((r.method.as_str(), r.path.as_str(), r.body.as_slice()), ("POST", "/api/cmd", &b"op=sx"[..]));
        assert_eq!(r.header("host"), Some("127.0.0.1:8790"));
        assert_eq!(req("GET / HTTP/1.1\r\nHost: x").unwrap_err().status, 400, "incomplete");
        assert_eq!(req("GARBAGE\r\n\r\n").unwrap_err().status, 400);
        assert_eq!(req("GET / HTTP/1.1\r\nContent-Length: 99999999\r\n\r\n").unwrap_err().status, 413);
        assert_eq!(req("POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n").unwrap_err().status, 411);
        let big = format!("GET / HTTP/1.1\r\nX: {}\r\n\r\n", "a".repeat(MAX_HEAD + 10));
        assert_eq!(req(&big).unwrap_err().status, 431);
    }

    #[test]
    fn host_and_csrf_checks() {
        let ok = req("POST /api/cmd HTTP/1.1\r\nHost: localhost:8790\r\nX-BananaSplit: 1\r\nOrigin: http://localhost:8790\r\n\r\n")
            .unwrap();
        assert!(host_ok(&ok, 8790) && csrf_ok(&ok, 8790));
        assert!(!host_ok(&ok, 8791));
        let rebound = req("GET / HTTP/1.1\r\nHost: evil.example:8790\r\n\r\n").unwrap();
        assert!(!host_ok(&rebound, 8790));
        let no_header = req("POST /api/cmd HTTP/1.1\r\nHost: 127.0.0.1:8790\r\n\r\n").unwrap();
        assert!(!csrf_ok(&no_header, 8790));
        let foreign =
            req("POST /api/cmd HTTP/1.1\r\nHost: 127.0.0.1:8790\r\nX-BananaSplit: 1\r\nOrigin: https://evil.example\r\n\r\n")
                .unwrap();
        assert!(!csrf_ok(&foreign, 8790));
        let cross = req(
            "POST /api/cmd HTTP/1.1\r\nHost: 127.0.0.1:8790\r\nX-BananaSplit: 1\r\nSec-Fetch-Site: cross-site\r\n\r\n",
        )
        .unwrap();
        assert!(!csrf_ok(&cross, 8790));
        // reads under /api/ are checked too (no X-BananaSplit needed)
        let get =
            |extra: &str| req(&format!("GET /api/events HTTP/1.1\r\nHost: 127.0.0.1:8790\r\n{extra}\r\n")).unwrap();
        assert!(same_origin(&get(""), 8790));
        assert!(same_origin(&get("Origin: http://127.0.0.1:8790\r\nSec-Fetch-Site: same-origin\r\n"), 8790));
        assert!(same_origin(&get("Sec-Fetch-Site: none\r\n"), 8790));
        assert!(!same_origin(&get("Origin: https://evil.example\r\n"), 8790));
        assert!(!same_origin(&get("Origin: null\r\n"), 8790));
        assert!(!same_origin(&get("Origin: http://localhost:3000\r\n"), 8790));
        assert!(!same_origin(&get("Sec-Fetch-Site: cross-site\r\n"), 8790));
        assert!(!same_origin(&get("Sec-Fetch-Site: same-site\r\n"), 8790));
    }

    #[test]
    fn commands_change_shared_state() {
        let h = hub();
        let sh = &h.shared;
        assert_eq!(command(&h, "op=gain&ch=0&v=-3.04").unwrap(), "-3.0 dB");
        assert_eq!(sh.strips[0].gain_db.load(), -3.0);
        command(&h, &format!("op=gain&ch={CH_B2}&v=99")).unwrap();
        assert_eq!(sh.buses[B2].gain_db.load(), MAX_GAIN_DB);
        assert!(command(&h, "op=gain&ch=0&v=NaN").is_err());
        assert!(command(&h, &format!("op=gain&ch={NUM_SOURCES}&v=0")).is_err());
        command(&h, &format!("op=mute&ch={CH_V2}&v=1")).unwrap();
        assert!(sh.buses[1].mute.load(Relaxed));
        command(&h, "op=mono&ch=2&v=1").unwrap();
        assert!(sh.strips[2].mono.load(Relaxed));
        command(&h, "op=solo&ch=5&v=1").unwrap();
        assert!(sh.strips[5].solo.load(Relaxed));
        assert!(command(&h, &format!("op=solo&ch={CH_V1}&v=1")).is_err(), "no solo on buses");
        command(&h, &format!("op=route&ch=1&bus={B1}&v=1")).unwrap();
        command(&h, "op=route&ch=1&bus=0&v=1").unwrap();
        command(&h, "op=route&ch=1&bus=0&v=1").unwrap(); // idempotent, not a toggle
        assert_eq!(sh.strips[1].routes.load(Relaxed), 1 << B1 | 1);
        command(&h, &format!("op=route&ch=1&bus={B1}&v=0")).unwrap();
        assert_eq!(sh.strips[1].routes.load(Relaxed), 0b00001);
        assert!(command(&h, &format!("op=route&ch=1&bus={NUM_BUSES}&v=1")).is_err());
        command(&h, "op=link&ch=0&v=1").unwrap();
        command(&h, "op=link&ch=9&v=1").unwrap();
        assert_eq!(sh.rec_links.load(Relaxed), (1 << 9) | 1);
        command(&h, "op=link&ch=0&v=0").unwrap();
        assert_eq!(sh.rec_links.load(Relaxed), 1 << 9);
        command(&h, "op=recset&mode=multi&format=wav32f&folder=+%2Ftmp%2Fx+").unwrap();
        let s = h.recorder.settings();
        assert_eq!((s.mode, s.format, s.folder.as_str()), (Mode::Multi, Format::Wav32f, "/tmp/x"));
        assert!(command(&h, "op=recset&format=ogg").is_err());
        assert!(command(&h, "op=name&ch=3&v=").is_err());
        assert!(command(&h, "op=name&ch=3&v=a%0Ab").is_err());
        command(&h, "op=name&ch=3&v=+Voice+").unwrap();
        // EQ
        command(&h, &format!("op=eq&ch={CH_V2}&v=1")).unwrap();
        assert!(sh.buses[1].eq.on.load(Relaxed));
        command(&h, "op=band&ch=0&band=5&type=lowcut&f=80.4&q=0.707&on=0").unwrap();
        let b = sh.strips[0].eq.bands[5].load();
        assert_eq!((b.kind, b.freq, b.q, b.on, b.gain_db), (Kind::LowCut, 80.0, 0.71, false, 0.0));
        command(&h, "op=band&ch=0&band=5&g=-3.04").unwrap();
        assert_eq!(sh.strips[0].eq.bands[5].load().gain_db, -3.0);
        for bad in [
            "op=band&ch=0&band=6&g=1",
            "op=band&ch=0&band=0&g=30",
            "op=band&ch=0&band=0&f=10",
            "op=band&ch=0&band=0&q=0",
            "op=band&ch=0&band=0&type=comb",
            "op=band&ch=0&band=0&g=NaN",
            &format!("op=band&ch={NUM_SOURCES}&band=0&g=1"),
            "op=band&ch=0&band=0&on=2",
        ] {
            assert!(command(&h, bad).is_err(), "{bad}");
        }
        command(&h, "op=eqreset&ch=0").unwrap();
        assert_eq!(sh.strips[0].eq.bands(), DEFAULT_BANDS);
        // gate and compressor
        command(&h, "op=gate&ch=0&v=1").unwrap();
        command(&h, "op=comp&ch=5&v=1").unwrap();
        assert!(sh.strips[0].dynamics.gate_on.load(Relaxed) && sh.strips[5].dynamics.comp_on.load(Relaxed));
        command(&h, "op=dynset&ch=0&key=gate_threshold&v=-36.04").unwrap();
        command(&h, "op=dynset&ch=0&key=comp_ratio&v=4.5").unwrap();
        let d = sh.strips[0].dynamics.settings();
        assert_eq!((d.gate[0], d.comp[1]), (-36.0, 4.5));
        for bad in [
            &format!("op=gate&ch={CH_V1}&v=1"),
            "op=dynset&ch=0&key=gate_threshold&v=5",
            "op=dynset&ch=0&key=comp_ratio&v=NaN",
            "op=dynset&ch=0&key=eq1&v=1",
            "op=dynset&ch=0&key=comp_ratio",
            &format!("op=dynset&ch={CH_V2}&key=comp_ratio&v=2"),
        ] {
            assert!(command(&h, bad).is_err(), "{bad}");
        }
        command(&h, "op=dynreset&ch=0").unwrap();
        assert_eq!(sh.strips[0].dynamics.settings().comp[1], COMP[1].def);
        assert!(sh.strips[0].dynamics.gate_on.load(Relaxed), "a reset keeps the switches");
        // VBAN
        command(&h, "op=vban&v=1").unwrap();
        command(&h, "op=vbanport&v=6990").unwrap();
        command(&h, "op=vbanin&slot=2&on=1&name=+Voicemeeter+&from=192.168.1.20&strip=4&buffer=20").unwrap();
        command(&h, "op=vbanout&slot=7&on=1&name=Mix&to=192.168.1.255&port=7000&src=B2&format=float32&channels=1")
            .unwrap();
        let c = h.vban.config();
        assert!(c.enabled && c.port == 6990);
        assert_eq!(
            c.ins[2],
            vban::InStream {
                on: true,
                name: "Voicemeeter".into(),
                from: FromAddr::Ip([192, 168, 1, 20].into()),
                strip: 3,
                buffer_ms: 20
            }
        );
        assert_eq!(
            c.outs[7],
            vban::OutStream {
                on: true,
                name: "Mix".into(),
                to: Some([192, 168, 1, 255].into()),
                port: 7000,
                source: CH_B2,
                format: SampleFormat::F32,
                channels: 1
            }
        );
        for bad in [
            "op=vbanin&slot=8&on=1",
            "op=vbanin&slot=0&name=0123456789abcdefg",
            "op=vbanin&slot=0&from=1.2.3",
            "op=vbanin&slot=0&strip=0",
            "op=vbanin&slot=0&buffer=999",
            "op=vbanout&slot=0&to=any",
            "op=vbanout&slot=0&src=C1",
            "op=vbanout&slot=0&format=mp3",
            "op=vbanout&slot=0&channels=3",
            "op=vbanout&slot=0&port=0",
            "op=vbanport&v=x",
        ] {
            assert!(command(&h, bad).is_err(), "{bad}");
        }
        assert_eq!(h.vban.config(), c, "a rejected change changes nothing");
        command(&h, "op=vbanin&slot=2&from=").unwrap();
        assert_eq!(h.vban.config().ins[2].from, FromAddr::Unset);
        command(&h, "op=vban&v=0").unwrap();
        command(&h, "op=save").unwrap();
        command(&h, "op=quit").unwrap();
        assert_eq!(h.take_requests(), vec![Request::Rename(3, "Voice".into()), Request::Save, Request::Quit]);
        assert!(h.take_requests().is_empty());
        assert!(command(&h, "op=explode").is_err());
        assert!(command(&h, "ch=1").is_err());
    }

    #[test]
    fn record_command_starts_and_stops() {
        let h = hub();
        h.set_names((0..NUM_SOURCES).map(|i| format!("n{i}")).collect());
        let dir = recorder::expand_home(&h.recorder.settings().folder);
        assert!(command(&h, "op=rec&v=1").unwrap_err().msg.contains("link"));
        command(&h, "op=link&ch=6&v=1").unwrap();
        let msg = command(&h, "op=rec&v=1").unwrap();
        assert!(msg.starts_with("recording to ") && msg.ends_with("_mix.mp3"), "{msg}");
        assert!(h.recorder.is_recording());
        command(&h, "op=rec&v=0").unwrap();
        assert!(!h.recorder.is_recording());
        h.recorder.shutdown();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_pad_pictures_are_pngs_and_only_they_are_served() {
        for (name, png) in PAD_ART {
            assert!(png.starts_with(b"\x89PNG"), "{name}");
            assert_eq!(pad_art(&format!("/pad-art/{name}.png")), Some(png));
        }
        for bad in ["/pad-art/horn", "/pad-art/../gui.html", "/pad-art/nope.png", "/pad-art/.png"] {
            assert_eq!(pad_art(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_soundboard_board_reads_writes_and_lists() {
        let empty = r#"{"name":"","icon":""}"#;
        assert_eq!(pads_json(&sb_parse(None)), format!(r#"{{"pads":[{}]}}"#, [empty; 9].join(",")), "no board");
        assert_eq!(sb_parse(Some("not json")), vec![SbPad::default(); 9]);
        // a board of the old separate app: extra fields are fine, a pad without a file is empty
        let board = r#"{"pads":[{"name":"Air \"horn\"","icon":"🎺","path":"/x.wav","volume_db":-3},{"name":"Boo"}]}"#;
        let pads = sb_parse(Some(board));
        assert_eq!(pads[0], SbPad { name: "Air \"horn\"".into(), icon: "🎺".into(), path: "/x.wav".into() });
        assert!(pads_json(&pads).starts_with(r#"{"pads":[{"name":"Air \"horn\"","icon":"🎺"},{"name":"","icon":""},"#));
        assert_eq!(sb_parse(Some(&sb_text(&pads))), pads, "what is written reads back the same");
        let many = format!(r#"{{"pads":[{}]}}"#, [r#"{"name":"a","path":"/a.wav"}"#; 12].join(","));
        assert_eq!(sb_parse(Some(&many)).len(), 9, "the first 9");
    }

    #[test]
    fn a_missing_board_gets_the_starter_sounds_and_a_board_is_never_overwritten() {
        let dir = std::env::temp_dir().join(format!("bs-seed-{}", std::process::id()));
        let board = dir.join("soundboard.json");
        sb_seed(&board).unwrap();
        let pads = sb_parse(std::fs::read_to_string(&board).ok().as_deref());
        assert_eq!((pads[0].name.as_str(), pads[8].icon.as_str()), ("BananaShplit", "art:flush"));
        for p in &pads {
            assert!(TakeInfo::of_file(std::path::Path::new(&p.path)).is_ok(), "{} plays", p.path);
            assert!(pad_art(&format!("/pad-art/{}.png", &p.icon[4..])).is_some(), "{} has a picture", p.icon);
        }
        assert!(dir.join("soundboard/12-Censored-Bleep.mp3").exists(), "all 12 are there to load by hand");
        std::fs::write(&board, "{\"pads\":[]}").unwrap();
        sb_seed(&board).unwrap();
        assert_eq!(std::fs::read_to_string(&board).unwrap(), "{\"pads\":[]}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn json_is_well_formed_and_escaped() {
        let h = hub();
        let mut cfg = Config::default();
        cfg.strips[0].name = "Mic \"1\" <b>\\".into();
        h.shared.rec_links.store(1, Relaxed);
        h.shared.strips[0].routes.store(1 << B1, Relaxed);
        let info = Info {
            client: "BananaSplit",
            sample_rate: 48000,
            buffer_size: 128,
            cpu: f32::NAN,
            xruns: 3,
            oversize: 0,
            panics: 0,
            lat_in: 128,
            lat_out: 256,
            cables: 8,
            vban: "",
        };
        let meters = [[-60.0f32, -12.5]; ROWS];
        let st = h.recorder.status();
        h.shared.strips[2].eq.on.store(true, Relaxed);
        h.shared.buses[0].eq.bands[3].gain_db.store(-4.5);
        let mut vcfg = VbanConfig { enabled: true, ..VbanConfig::default() };
        vcfg.ins[1].on = true;
        vcfg.ins[1].name = "Voice <1>".into();
        vcfg.outs[0].to = Some([192, 168, 1, 20].into());
        let mut vst = VbanStatus { listening: Some(6980), ..VbanStatus::default() };
        vst.ins[1].state = InState::Waiting;
        vst.seen.push(vban::Seen {
            name: "Stream1".into(),
            from: "10.0.0.2:6980".parse().unwrap(),
            sample_rate: 44100,
            channels: 2,
            format: SampleFormat::I24,
            last: std::time::Instant::now(),
        });
        h.shared.strips[1].trim_db.store(6.0);
        h.shared.buses[B2].pan.store(-0.25);
        h.shared.buses[B1].routes.store(0b00001, Relaxed); // B1 -> V1
        h.shared.buses[B1].limit.store(-6.0);
        cfg.gui.scene = "Live <Room>".into();
        let ps = h.player.status();
        let scene_list = vec!["Live <Room>".to_string()];
        let x = extra(&ps, &scene_list);
        let in_meters = [[-30.0f32, -31.5]; ROWS];
        let mut chans = vec![ChanView { dev: "Not connected".into(), ..Default::default() }; ROWS];
        chans[0] = ChanView { dev: "Yeti <USB>".into(), cable: true, apps: vec![] };
        chans[CH_B1] =
            ChanView { dev: "Vesktop".into(), cable: true, apps: vec!["Vesktop".into(), "OBS \"Studio\"".into()] };
        let ips = [crate::gui_platform::LocalIp {
            iface: "enp3s0".into(),
            ip: [192, 168, 1, 23].into(),
            broadcast: Some([192, 168, 1, 255].into()),
        }];
        let render = |x: &Extra| {
            state_json(
                &h.shared,
                &Frame {
                    info: &info,
                    cfg: &cfg,
                    start_buffer_size: cfg.buffer_size,
                    meters: &meters,
                    in_meters: &in_meters,
                    conn: &["Firefox".into()],
                    chans: &chans,
                    dev_rev: 42,
                    ips: &ips,
                    status: "\x1b[33msaved\x1b[0m\nok",
                    rec: &st,
                    rec_settings: &h.recorder.settings(),
                    vban: &vst,
                    vban_cfg: &vcfg,
                    extra: x,
                },
            )
        };
        let json = render(&x);
        assert!(!json.contains('\n'), "one SSE data line");
        let (lt, gt) = (format!("\\u{:04x}", '<' as u32), format!("\\u{:04x}", '>' as u32));
        assert!(json.contains(&format!(r#""name":"Mic \"1\" {lt}b{gt}\\""#)), "{json}");
        assert!(!json.contains('<') && !json.contains('>'));
        assert!(json.contains(r#""status":"saved\nok""#));
        assert!(json.contains(r#""rtt":8.00"#) && json.contains(r#""cpu":0.0"#));
        assert!(json.contains(r#""req":128,"reqStart":128,"force":false"#), "{json}");
        assert!(json.contains(r#""id":"1","name""#) && json.contains(r#""id":"B2""#));
        assert!(json.contains(&format!(r#""link":true,"solo":false,"routes":{},"m":[-60.0,-12.5],"mi":[-30.0,-31.5],"conn":"Firefox","dev":"Yeti {lt}USB{gt}","cable":true,"apps":[],"eq":{{"on":false,"b":[[1,"lowshelf",100,0.0,0.71],[1,"bell",250,0.0,1.00],"#, 1 << B1)), "{json}");
        assert!(json.contains(r#""id":"B1","name":"Mic out","strip":false,"gain":0.0,"trim":0.0,"pan":0.00,"mute":false,"mono":false,"link":false,"routes":1,"from":1,"via":0,"limit":-6.0,"limGr":0.0,"m":"#), "{json}");
        // V1 gets strip 1 through B1 (strip 1 → B1 → V1), and B1 straight
        assert!(json.contains(r#""id":"V1","name""#), "{json}");
        assert!(
            json.contains(&format!(r#""routes":0,"from":{},"via":1,"limit":12.0,"limGr":0.0,"m":"#, 1 << CH_B1)),
            "{json}"
        );
        assert!(json.contains(r#""cables":8,"devRev":42,"#));
        assert!(json.contains(r#"[1,"highshelf",10000,0.0,0.71]]},"dyn":{"gate":false,"g":[-50.0,-80.0,1.0,100.0,200.0],"comp":false,"c":[-18.0,3.0,6.0,10.0,150.0,0.0],"ggr":0.0,"cgr":0.0,"hum":0,"dn":false,"d":[100.0],"dgr":0.0,"dk":false,"k":[1.0,-40.0,-15.0,30.0,300.0,800.0],"kgr":0.0,"cg":false,"cgs":[-1.0],"cggr":0.0}},{"id":"2""#), "{json}");
        assert!(json.contains(r#"[1,"highshelf",10000,0.0,0.71]]}},{"id":"V2""#), "a bus has no dyn: {json}");
        assert!(json.contains(r#""id":"3","name":"Desktop","strip":true,"gain":0.0,"trim":0.0,"pan":0.00,"mute":false,"mono":false,"link":false,"solo":false,"routes":0,"m":[-60.0,-12.5],"mi":[-30.0,-31.5],"conn":"","dev":"Not connected","cable":false,"apps":[],"eq":{"on":true"#), "{json}");
        assert!(
            json.contains(r#""dev":"Vesktop","cable":true,"apps":["Vesktop","OBS \"Studio\""],"eq":"#),
            "a bus's apps: {json}"
        );
        assert!(json.contains(r#""id":"2","name":"Discord","strip":true,"gain":0.0,"trim":6.0,"pan":0.00,"#), "{json}");
        assert!(
            json.contains(r#""id":"B2","name":"System out","strip":false,"gain":0.0,"trim":0.0,"pan":-0.25,"#),
            "{json}"
        );
        assert!(json.contains(r#"[1,"bell",1500,-4.5,1.00]"#));
        let vin = vban::InStream::default_for(0).strip; // the strip a new incoming stream plays into
        assert!(json.contains(r#""rec":{"on":false"#) && json.contains(&format!(r#""error":null,"note":null}},"vban":{{"on":true,"port":6980,"ips":[{{"if":"enp3s0","ip":"192.168.1.23","bc":"192.168.1.255"}}],"listening":6980,"error":null,"in":[{{"on":false,"name":"Stream1","from":"","strip":{vin},"buffer":10,"state":"off""#)), "{json}");
        let (lt, gt) = (format!("\\u{:04x}", '<' as u32), format!("\\u{:04x}", '>' as u32));
        assert!(json.contains(&format!(r#"{{"on":true,"name":"Voice {lt}1{gt}","from":"","strip":{vin},"buffer":10,"state":"waiting","text":"waiting for \"Voice {lt}1{gt}\" from any sender""#)), "{json}");
        assert!(json.contains(&format!(r#""out":[{{"on":false,"name":"Stream1","to":"192.168.1.20","port":6980,"src":{CH_B1},"format":"int16","channels":2,"state":"off","text":"off""#)), "{json}");
        assert!(
            json.contains(
                r#""seen":[{"name":"Stream1","from":"10.0.0.2","sr":44100,"ch":2,"format":"24-bit"}]},"player":"#
            ),
            "{json}"
        );
        assert!(json.contains(r#","player":{"state":"stopped","take":null,"pos":0.00,"dur":0.00,"underruns":0,"error":null},"playTo":1,"takes":{"rev":3,"count":2,"newest":"2026-10-21_14-03-05"},"disk":{"total":64000000000,"free":52000000000,"low":false},"#), "{json}");
        let os = crate::gui_platform::PLATFORM;
        assert!(json.ends_with(&format!(r#""scene":"Live {lt}Room{gt}","scenes":["Live {lt}Room{gt}"],"app":{{"theme":"dark","look":"classic","closeToTray":true,"deviceLevels":true,"zoom":1,"listen":null,"autostart":false,"installed":true,"window":"app","tray":true,"platform":"{os}"}},"update":{{"auto":false,"phase":"idle"}}}}"#)), "{json}");
        // Windows and macOS add whether the cables welcome is still to come, and nothing else.
        let welcome = render(&Extra { welcome: Some(false), ..extra(&ps, &scene_list) });
        assert!(
            welcome.contains(&format!(r#""tray":true,"platform":"{os}","welcome":false}},"update":"#)),
            "{welcome}"
        );
        assert_eq!(welcome.replace(r#","welcome":false"#, ""), json);
        // balanced brackets outside strings
        let (mut depth, mut in_str, mut esc) = (0i32, false, false);
        for c in json.chars() {
            match (in_str, esc, c) {
                (true, true, _) => esc = false,
                (true, false, '\\') => esc = true,
                (true, false, '"') => in_str = false,
                (false, _, '"') => in_str = true,
                (false, _, '{' | '[') => depth += 1,
                (false, _, '}' | ']') => depth -= 1,
                _ => {}
            }
            assert!(depth >= 0);
        }
        assert_eq!(depth, 0);
        assert!(!in_str);
    }

    #[test]
    fn input_gain_pan_player_and_settings_commands() {
        let h = hub_in("cmds");
        let sh = &h.shared;
        assert_eq!(command(&h, "op=trim&ch=0&v=6.04").unwrap(), "gain +6.0 dB");
        assert_eq!(sh.strips[0].trim_db.load(), 6.0);
        command(&h, &format!("op=trim&ch={CH_B2}&v=-99")).unwrap();
        assert_eq!(sh.buses[B2].trim_db.load(), MIN_TRIM_DB);
        assert!(command(&h, "op=trim&ch=0&v=nan").is_err());
        assert_eq!(command(&h, "op=pan&ch=1&v=-0.254").unwrap(), "L25");
        assert_eq!(sh.strips[1].pan.load(), -0.25);
        assert_eq!(command(&h, "op=pan&ch=7&v=3").unwrap(), "R100");
        assert_eq!(command(&h, "op=pan&ch=7&v=0").unwrap(), "C");
        assert!(command(&h, &format!("op=pan&ch={NUM_SOURCES}&v=0")).is_err());
        assert_eq!(command(&h, &format!("op=limit&ch={CH_B1}&v=-6.04")).unwrap(), "limit -6.0 dB");
        assert_eq!(sh.buses[B1].limit.load(), -6.0);
        assert_eq!(command(&h, &format!("op=limit&ch={CH_B1}&v=off")).unwrap(), "limit off");
        assert_eq!(sh.buses[B1].limit.load(), bananasplit::limiter::LIMIT_OFF_DB);
        assert!(command(&h, "op=limit&ch=0&v=-6").is_err());
        command(&h, &format!("op=playto&bus={B1}&v=1")).unwrap();
        command(&h, "op=playto&bus=0&v=0").unwrap();
        assert_eq!(h.player.routes(), 1 << B1);
        assert!(command(&h, &format!("op=playto&bus={NUM_BUSES}&v=1")).is_err());
        // no recordings yet
        assert!(command(&h, "op=play").unwrap_err().msg.contains("no recordings"));
        assert!(command(&h, "op=play&key=nope").unwrap_err().msg.contains("no longer"));
        assert!(command(&h, "op=take&key=nope").is_err());
        assert!(command(&h, "op=seek&v=-1").is_err());
        command(&h, "op=pause").unwrap();
        command(&h, "op=stop").unwrap();
        // scenes
        sh.strips[2].gain_db.store(-9.0);
        assert_eq!(command(&h, "op=scene&act=save&name=Live+Room").unwrap(), "scene \"Live Room\" saved");
        assert_eq!(h.scene_list(), ["Live Room"]);
        sh.strips[2].gain_db.store(0.0);
        // a fade that is running must not write over what the scene sets
        h.fades.start(v1::Target::parse("/strips/4/gain_db").unwrap(), 0.0, -20.0, 60_000);
        assert_eq!(h.fades.running(), 1);
        command(&h, "op=scene&act=load&name=Live+Room").unwrap();
        assert_eq!(h.fades.running(), 0);
        assert_eq!(sh.strips[2].gain_db.load(), -9.0);
        assert!(command(&h, "op=scene&act=load&name=..%2Fx").is_err());
        assert!(command(&h, "op=scene&act=rename&name=x").is_err());
        command(&h, "op=scene&act=delete&name=Live+Room").unwrap();
        assert!(h.scene_list().is_empty());
        // app settings go to the main loop
        command(&h, "op=theme&v=light").unwrap();
        command(&h, "op=look&v=console").unwrap();
        command(&h, "op=closetray&v=0").unwrap();
        command(&h, "op=zoom&v=1.25").unwrap();
        command(&h, "op=listen&v=Starship%2FMatisse").unwrap();
        command(&h, "op=show&token=abc%0A%20d").unwrap();
        assert!(command(&h, "op=theme&v=pink").is_err());
        assert!(command(&h, "op=zoom&v=9").is_err());
        assert_eq!(
            h.take_requests(),
            vec![
                Request::Scene("Live Room".into()),
                Request::Scene("Live Room".into()),
                Request::SceneDeleted("Live Room".into()),
                Request::Theme(Theme::Light),
                Request::Look(Look::Console),
                Request::CloseToTray(false),
                Request::Zoom(1.25),
                Request::Listen("Starship/Matisse".into()),
                Request::Show("abcd".into()),
            ]
        );
        h.player.shutdown();
        h.takes.shutdown();
    }

    #[test]
    fn takes_and_waveforms_are_served() {
        let h = hub_in("takes");
        let folder = recorder::expand_home(&h.recorder.settings().folder);
        std::fs::create_dir_all(&folder).unwrap();
        // written elsewhere and moved in, so the scanner never sees half a file
        let tmp = folder.join("tmp.part");
        let mut f = std::fs::File::create(&tmp).unwrap();
        f.write_all(&recorder::wav_header(Format::Wav16, 48000, 4 * 4800)).unwrap();
        for i in 0..4800i16 {
            let v = if i < 2400 { 0i16 } else { 16384 };
            f.write_all(&v.to_le_bytes()).unwrap();
            f.write_all(&v.to_le_bytes()).unwrap();
        }
        drop(f);
        std::fs::rename(&tmp, folder.join("2026-10-21_14-03-05_mix.wav")).unwrap();
        h.takes.kick();
        let t0 = Instant::now();
        while h.takes.snapshot().1.is_empty() && t0.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
        }
        let j = h.takes.list_json();
        assert!(j.contains(r#""takes":[{"key":"2026-10-21_14-03-05","n":1,"when":"2026-10-21 14:03:05","label":"mix","tracks":["mix"],"secs":0.100,"sr":48000,"fmt":"16-bit","bytes":"#), "{j}");
        let w = h.takes.wave_json("2026-10-21_14-03-05", 4).unwrap();
        assert_eq!(w.as_str(), r#"{"key":"2026-10-21_14-03-05","n":4,"secs":0.100,"peaks":[0,0,50,50]}"#);
        assert_eq!(h.takes.wave_json("missing", 4).unwrap_err().status, 404);
        // the player can take it from here
        command(&h, "op=take&key=2026-10-21_14-03-05").unwrap();
        let t0 = Instant::now();
        while h.player.status().take.is_none() && t0.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        let st = h.player.status();
        assert_eq!((st.state, st.take.as_deref()), (PlayState::Stopped, Some("2026-10-21_14-03-05")));
        assert!((st.dur - 0.1).abs() < 1e-9);
        // and over HTTP
        let port = start(h.clone(), 0, true).unwrap();
        let get = |path: &str| -> String {
            let mut s = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").unwrap();
            let mut out = String::new();
            let _ = s.read_to_string(&mut out);
            out
        };
        assert!(get("/api/takes").contains(r#""label":"mix""#));
        assert!(get("/api/wave?key=2026-10-21_14-03-05&n=16").contains(r#""n":16,"#));
        assert!(get("/api/wave?key=nope").starts_with("HTTP/1.1 404"));
        // a bad request is no missing recording
        assert!(get("/api/wave").starts_with("HTTP/1.1 400"), "no key");
        assert!(get("/api/wave?key=2026-10-21_14-03-05&n=abc").starts_with("HTTP/1.1 400"), "bad n");
        // a second take (one the player never opened), deleted before the
        // next scan: 404 too (it was 500), as a script takes for deleted
        std::fs::copy(folder.join("2026-10-21_14-03-05_mix.wav"), &tmp).unwrap();
        std::fs::rename(&tmp, folder.join("2026-10-21_15-00-00_mix.wav")).unwrap();
        h.takes.kick();
        let t0 = Instant::now();
        while h.takes.find("2026-10-21_15-00-00").is_none() && t0.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
        }
        std::fs::remove_file(folder.join("2026-10-21_15-00-00_mix.wav")).unwrap();
        let r = get("/api/wave?key=2026-10-21_15-00-00&n=16");
        assert!(r.starts_with("HTTP/1.1 404"), "{r}");
        h.close();
        h.player.shutdown();
        h.takes.shutdown();
        let _ = std::fs::remove_dir_all(folder.parent().unwrap());
    }

    #[test]
    fn a_take_loaded_while_it_was_recorded_plays_to_its_new_end() {
        let h = hub_in("grown");
        let folder = recorder::expand_home(&h.recorder.settings().folder);
        std::fs::create_dir_all(&folder).unwrap();
        let key = "2026-10-21_14-03-05";
        // a take of `frames` frames, written elsewhere and moved in
        let write = |frames: u32| {
            let tmp = folder.join("tmp.part");
            let mut f = std::fs::File::create(&tmp).unwrap();
            f.write_all(&recorder::wav_header(Format::Wav16, 48000, 4 * frames)).unwrap();
            f.write_all(&vec![0u8; 4 * frames as usize]).unwrap();
            drop(f);
            std::fs::rename(&tmp, folder.join(format!("{key}_mix.wav"))).unwrap();
            h.takes.kick();
        };
        let wait = |what: &str, ok: &dyn Fn() -> bool| {
            let t0 = Instant::now();
            while !ok() {
                assert!(t0.elapsed() < Duration::from_secs(5), "{what}");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let listed = |secs: f64| h.takes.find(key).is_some_and(|t| (t.secs() - secs).abs() < 1e-9);
        write(4800); // 0.1 s: selected while it records
        wait("listed", &|| listed(0.1));
        command(&h, &format!("op=take&key={key}")).unwrap();
        wait("loaded", &|| (h.player.status().dur - 0.1).abs() < 1e-9);
        write(48000); // recording went on: 1 s
        wait("listed again", &|| listed(1.0));
        // seeking past the old end plays the whole take now
        command(&h, "op=seek&v=0.5").unwrap();
        wait("reloaded by seek", &|| (h.player.status().dur - 1.0).abs() < 1e-9);
        let st = h.player.status();
        assert!((st.pos - 0.5).abs() < 1e-6, "{st:?}");
        // and Play (resume) after it grew again
        write(96000);
        wait("listed a third time", &|| listed(2.0));
        command(&h, "op=play").unwrap();
        wait("reloaded by play", &|| (h.player.status().dur - 2.0).abs() < 1e-9);
        h.close();
        h.player.shutdown();
        h.takes.shutdown();
        let _ = std::fs::remove_dir_all(folder.parent().unwrap());
    }

    #[test]
    fn page_gets_the_theme_zoom_and_platform() {
        let h = hub_in("page");
        let os = crate::gui_platform::PLATFORM;
        assert!(h.page().starts_with(&format!(
            "<!doctype html>\n<html lang=\"en\" data-theme=\"dark\" data-zoom=\"1\" data-platform=\"{os}\">"
        )));
        let mut g = GuiConfig { theme: Theme::Auto, zoom: 1.25, ..GuiConfig::default() };
        h.set_look(&g);
        assert!(h.page().contains(&format!("<html lang=\"en\" data-zoom=\"1.25\" data-platform=\"{os}\">")));
        g.look = Look::Console;
        h.set_look(&g);
        assert!(
            h.page().contains(&format!(
                "<html lang=\"en\" data-zoom=\"1.25\" data-look=\"console\" data-platform=\"{os}\">"
            ))
        );
        g = GuiConfig { theme: Theme::Light, ..GuiConfig::default() };
        h.set_look(&g);
        assert!(
            h.page()
                .contains(&format!("<html lang=\"en\" data-theme=\"light\" data-zoom=\"1\" data-platform=\"{os}\">"))
        );
        // the deck is the same on every system and is not told which
        assert!(!h.deck().contains("data-platform"));
        h.player.shutdown();
        h.takes.shutdown();
    }

    /// The page holds the parts of all three systems; the server tells it which one it is.
    #[test]
    fn the_page_knows_its_three_systems() {
        assert!(["linux", "windows", "macos"].contains(&crate::gui_platform::PLATFORM));
        // every `data-only` names systems, and only these
        let mut seen = std::collections::BTreeSet::new();
        for part in PAGE.split("data-only=\"").skip(1) {
            let names = part.split('"').next().unwrap();
            for n in names.split(' ') {
                assert!(["linux", "windows", "macos"].contains(&n), "data-only names {n:?}");
                seen.insert(n);
            }
        }
        assert_eq!(seen.len(), 3, "each system has parts of its own: {seen:?}");
        // the hiding rules cover each system, and a page that is not told its system (opened as a file) shows Linux's
        for p in ["linux", "windows", "macos"] {
            assert!(
                PAGE.contains(&format!("html[data-platform=\"{p}\"] [data-only]:not([data-only~=\"{p}\"])")),
                "{p}"
            );
        }
        assert!(PAGE.contains("html:not([data-platform]) [data-only]:not([data-only~=\"linux\"])"));
    }

    /// With the markup of three systems in one file, an id must not appear twice: `$("x")` would
    /// find the first one, whatever system the page is on.
    #[test]
    fn the_pages_element_ids_are_unique() {
        let mut ids = std::collections::BTreeMap::<&str, usize>::new();
        for part in PAGE.split(" id=\"").skip(1) {
            *ids.entry(part.split('"').next().unwrap()).or_default() += 1;
        }
        let twice: Vec<_> = ids.iter().filter(|&(_, &n)| n > 1).map(|(id, _)| *id).collect();
        assert!(twice.is_empty(), "ids used twice: {twice:?}");
        assert!(ids.len() > 100, "the scan found only {} ids", ids.len());
    }

    #[test]
    fn url_encoding_and_pan_text() {
        assert_eq!(url_encode("a b/c&d=é"), "a%20b%2Fc%26d%3D%C3%A9");
        assert_eq!(pan_text(-1.0), "L100");
        assert_eq!(pan_text(0.004), "C");
    }

    /// A real connection: the system's table of connections says the other
    /// end is ours.
    #[test]
    fn our_own_connection_gets_in() {
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let c = TcpStream::connect(l.local_addr().unwrap()).unwrap();
        let (srv, _) = l.accept().unwrap();
        assert!(peer_allowed(&srv), "the server sees its own user");
        drop(c);
    }

    #[test]
    fn deck_is_self_contained() {
        assert!(DECK.starts_with("<!doctype html>\n<html lang=\"en\">"), "Hub::deck() injects the theme here");
        for bad in ["http://", "https://", "<link", "src=\"", "localStorage"] {
            assert!(!DECK.contains(bad), "deck references {bad}");
        }
        assert!(DECK.contains("X-BananaSplit") && DECK.contains("/api/events"));
        assert!(DECK.contains(r#":root[data-theme="light"]"#) && DECK.contains(r#":root:not([data-theme])"#));
        // the same channel layout, bus order and fader taper as the engine and the page
        assert!(DECK.contains(&format!("const NUM_STRIPS = {NUM_STRIPS}, BUS_IDS = {BUS_IDS:?};")));
        assert!(DECK.contains(&format!("const MIN_DB = {}, MAX_DB = {};", MIN_GAIN_DB, MAX_GAIN_DB)));
        let taper = |h: &str| h.lines().find(|l| l.starts_with("const TAPER")).map(str::to_string);
        assert_eq!(taper(DECK), taper(&PAGE), "deck and page faders use the same taper");
        for op in ["gain", "mute", "solo", "route", "rec"] {
            assert!(DECK.contains(&format!("op: \"{op}\"")), "deck never sends {op}");
            assert!(
                PAGE.contains(&format!("op: \"{op}\"")) || PAGE.contains(&format!("(ch, \"{op}\"")),
                "{op} is a page command"
            );
        }
    }

    #[test]
    fn page_is_self_contained() {
        assert!(PAGE.starts_with("<!doctype html>\n<html lang=\"en\">"), "Hub::page() injects the theme here");
        // no external resources: everything works offline and under the CSP
        for bad in ["http://", "https://", "<link", "src=\"", "localStorage"] {
            assert!(!PAGE.contains(bad), "page references {bad}");
        }
        assert!(PAGE.contains("X-BananaSplit"));
        assert!(PAGE.contains("/api/events") && PAGE.contains("/api/takes") && PAGE.contains("/api/wave?"));
        // dark (the default), light, and auto (follow the desktop)
        assert!(PAGE.contains(r#":root[data-theme="light"]"#) && PAGE.contains(r#":root:not([data-theme])"#));
        // the gate and compressor editor knows the same settings and ranges as dynamics.rs
        for sp in GATE.iter().chain(&COMP) {
            let js = format!(r#"["{}", "{}", "{}", {}, {}, {}]"#, sp.key, sp.label, sp.unit, sp.min, sp.max, sp.def);
            assert!(PAGE.contains(&js), "gui.html lacks {js}");
        }
        // every command the page sends exists
        for op in [
            "gain",
            "trim",
            "pan",
            "mute",
            "mono",
            "solo",
            "route",
            "link",
            "rec",
            "recset",
            "name",
            "eq",
            "band",
            "eqreset",
            "gate",
            "comp",
            "dynset",
            "dynreset",
            "vban",
            "vbanport",
            "vbanin",
            "vbanout",
            "play",
            "pause",
            "stop",
            "seek",
            "take",
            "playto",
            "openfolder",
            "source",
            "soundboard",
            "scene",
            "theme",
            "look",
            "closetray",
            "zoom",
            "listen",
            "autostart",
            "install",
            "save",
            "reconnect",
            "quit",
            "autoupdate",
            "update",
        ] {
            let sent = [
                format!("op: \"{op}\""),
                format!("data-op=\"{op}\""),
                format!("(ch, \"{op}\""),
                format!("(\"{op}\", k"),
            ];
            assert!(sent.iter().any(|p| PAGE.contains(p.as_str())), "page never sends {op}");
        }
    }

    /// "Source and credits…" opens the repository's NOTICE, which has to name
    /// the flashbang's author and the licence that came with his code.
    #[test]
    fn source_page_is_the_notice_that_credits_the_flashbang() {
        assert_eq!(SOURCE_PAGE, "https://github.com/LudaLunizz/BananaSplit/blob/main/NOTICE");
        let notice = include_str!("../NOTICE");
        for must in ["Silvertree2010", "ApolloOffice", "AGPL", "LICENSE-AGPL-3.0"] {
            assert!(notice.contains(must), "NOTICE lacks {must}");
        }
        assert!(PAGE.contains("Source and credits"), "the menu item is gone");
    }

    #[test]
    fn plain_strips_ansi() {
        assert_eq!(plain("\x1b[31;1msave failed\x1b[0m: x"), "save failed: x");
    }

    #[test]
    fn midi_with_a_fake_controller() {
        use midi::fake::Fake;
        let h = hub();
        let dev = Fake::default();
        {
            let mut d = dev.0.lock().unwrap();
            d.ins = vec!["Pad".into()];
            d.outs = vec!["Pad".into()];
        }
        start_midi(&h, Ok(Box::new(dev.clone())));
        let sh = &h.shared;
        let cmd = |b: &str| command(&h, b).map_err(|e| e.msg);
        let wait = |what: &str, f: &dyn Fn() -> bool| {
            let t = std::time::Instant::now();
            while !f() {
                assert!(t.elapsed() < Duration::from_secs(3), "timed out: {what}");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let state = || {
            h.publish("{}".into());
            lock(&h.state).1.to_string()
        };
        assert!(state().starts_with(r#"{"midi":{"available":"#), "{}", state());

        assert_eq!(cmd("op=midiport&in=Pad&out=Pad"), Ok("ok".into()));
        wait("the ports open", &|| dev.0.lock().unwrap().inbox.is_some());
        // the port opens before the state says so: wait for the state too (a single check failed on a slow
        // Windows runner, issue #241)
        let open = r#""in":"Pad","out":"Pad","inOpen":true,"outOpen":true,"ins":["Pad"],"outs":["Pad"]"#;
        let t = std::time::Instant::now();
        while !state().contains(open) {
            assert!(t.elapsed() < Duration::from_secs(3), "timed out: the state shows the open ports\n{}", state());
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(cmd("op=midibind&src=cc:1:7&target=/strips/1/gain_db"), Ok("CC 7 · ch 1 → Strip 1: fader".into()));
        assert_eq!(cmd("op=midibind&src=note:1:16&target=/strips/1/mute"), Ok("Note 16 · ch 1 → Strip 1: mute".into()));
        assert_eq!(
            cmd("op=midibind&src=cc:1:16&target=/buses/B1/gain_db&mode=rel2"),
            Ok("CC 16 · ch 1 → B1: fader".into())
        );
        assert_eq!(cmd("op=midibind&src=note:1:17&target=/strips/2/solo&mode=momentary").map(|_| ()), Ok(()));
        assert_eq!(cmd("op=midibind&src=pc:1:3&target=scene:Live").map(|_| ()), Ok(()));
        assert!(cmd("op=midibind&src=note:1:1&target=/strips/1/gain_db").unwrap_err().contains("is a button"));
        assert!(cmd("op=midibind&src=cc:1:7&target=/nope").is_err());

        // The feedback pass sends the fader's own position (102) to the controller within 30 ms of the
        // bind, and a message equal to it that comes back inside the echo window is dropped as our own
        // echo. Playing 102 at once raced with that pass: it won only when the test thread was not
        // stalled (a macOS runner failed on main, "the fader picks up"). So let the feedback go out first
        // and the window close, then play.
        wait("the fader's position is sent", &|| dev.0.lock().unwrap().sent.contains(&vec![0xb0, 7, 102]));
        std::thread::sleep(Duration::from_millis(ECHO_WAIT));
        // an absolute fader at the value picks it up and moves it (0 dB = 0.8 of the travel = 102)
        dev.play(&[0xb0, 7, 102]);
        wait("the fader picks up", &|| {
            sh.strips[0].gain_db.load() == v1::Target::parse("/strips/1/gain_db").unwrap().value_at(102.0 / 127.0)
        });
        dev.play(&[0xb0, 7, 64]);
        wait("the fader moves", &|| sh.strips[0].gain_db.load() < -10.0);
        // the page moves it far away: the fader does nothing until it gets there
        cmd("op=gain&ch=0&v=6").unwrap();
        dev.play(&[0xb0, 7, 20]);
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(sh.strips[0].gain_db.load(), 6.0, "soft-takeover");
        dev.play(&[0xb0, 7, 120]); // crossed the value on its way up: picked up
        wait("crossing picks up", &|| sh.strips[0].gain_db.load() > 6.0);

        // relative encoder: three clicks up, one down
        cmd(&format!("op=gain&ch={CH_B1}&v=0")).unwrap();
        dev.play(&[0xb0, 16, 1, 16, 1, 16, 1, 16, 127]);
        wait("the encoder steps", &|| sh.buses[B1].gain_db.load() > 0.0);
        // a button toggles, its release does nothing
        dev.play(&[0x90, 16, 127, 0x90, 16, 0]);
        wait("toggle", &|| sh.strips[0].mute.load(Relaxed));
        std::thread::sleep(Duration::from_millis(30));
        assert!(sh.strips[0].mute.load(Relaxed), "the release does not toggle back");
        // momentary: on while held
        dev.play(&[0x90, 17, 100]);
        wait("held", &|| sh.strips[1].solo.load(Relaxed));
        dev.play(&[0x80, 17, 0]);
        wait("released", &|| !sh.strips[1].solo.load(Relaxed));
        // a program change loads a scene
        h.scenes.save("Live", sh).unwrap();
        cmd("op=mute&ch=5&v=1").unwrap();
        dev.play(&[0xc0, 3]);
        wait("the scene loads", &|| !sh.strips[5].mute.load(Relaxed));

        // feedback: a change from the page lights the button's LED (Note On 127),
        // and turning it off sends a velocity-0 Note On
        std::thread::sleep(Duration::from_millis(ECHO_WAIT));
        dev.0.lock().unwrap().sent.clear();
        cmd("op=mute&ch=0&v=0").unwrap();
        wait("LED off", &|| dev.0.lock().unwrap().sent.contains(&vec![0x90, 16, 0]));
        cmd("op=gain&ch=0&v=0").unwrap();
        wait("fader value sent", &|| dev.0.lock().unwrap().sent.contains(&vec![0xb0, 7, 102]));
        // ... but what the controller itself just sent is not echoed back
        dev.0.lock().unwrap().sent.clear();
        dev.play(&[0x90, 16, 127]);
        wait("toggle again", &|| sh.strips[0].mute.load(Relaxed));
        std::thread::sleep(Duration::from_millis(midi::ECHO_MS + 100));
        assert!(!dev.0.lock().unwrap().sent.iter().any(|m| m[..2] == [0x90, 16]), "{:?}", dev.0.lock().unwrap().sent);

        // learning catches a control and changes nothing
        assert_eq!(cmd("op=midi&a=learn"), Ok("move a control on your MIDI controller".into()));
        let before = sh.strips[0].gain_db.load();
        dev.play(&[0xb0, 7, 0]);
        wait("learned", &|| state().contains(r#""learn":{"src":"cc:1:7","name":"CC 7 · ch 1","mode":null}"#));
        assert_eq!(sh.strips[0].gain_db.load(), before, "learning changes nothing");
        cmd("op=midi&a=stop").unwrap();
        assert!(state().contains(r#""learn":null"#));
        assert!(state().contains(r#"{"src":"cc:1:7","name":"CC 7 · ch 1","target":"/strips/1/gain_db","label":"Strip 1: fader","mode":"abs","takeover":true,"feedback":true}"#));

        // the controller goes away and comes back: the port is opened again
        dev.0.lock().unwrap().ins.clear();
        wait("closed when gone", &|| state().contains(r#""inOpen":false"#));
        dev.0.lock().unwrap().ins = vec!["Pad".into()];
        wait("opened when back", &|| dev.0.lock().unwrap().opens >= 2);

        // kept in midi.json, read back by the next start
        assert_eq!(cmd("op=midiunbind&src=pc:1:3"), Ok("Program 3 · ch 1 unbound".into()));
        assert_eq!(cmd("op=midiunbind&src=pc:1:3"), Ok("Program 3 · ch 1 was not bound".into()));
        let file = h.scenes.dir().parent().unwrap().join("midi.json");
        let again = midi::Midi::load(file.clone());
        assert_eq!(again.bindings(), h.midi().unwrap().bindings());
        assert_eq!(again.bindings().len(), 4);
        assert!(
            std::fs::read_to_string(&file)
                .unwrap()
                .starts_with(r#"{"in":"Pad","out":"Pad","bindings":[{"src":"cc:1:7","#)
        );

        // a motor fader (pitch bend) as a button: the default mode is toggle,
        // and past halfway is a press (it did nothing before)
        assert_eq!(cmd("op=midibind&src=pb:1&target=/strips/3/mute").map(|_| ()), Ok(()));
        assert!(!sh.strips[2].mute.load(Relaxed));
        dev.play(&[0xe0, 0x7f, 0x7f, 0xe0, 0x7f, 0x7e, 0xe0, 0, 0]);
        wait("pitch bend toggles", &|| sh.strips[2].mute.load(Relaxed));
        std::thread::sleep(Duration::from_millis(30));
        assert!(sh.strips[2].mute.load(Relaxed), "one press, one toggle");
        dev.play(&[0xe0, 0x7f, 0x7f]);
        wait("and back", &|| !sh.strips[2].mute.load(Relaxed));

        // unplugged and plugged in again between two listings: the name never
        // left the list, but the lost connection is noticed and made again
        let opens = dev.0.lock().unwrap().opens;
        dev.0.lock().unwrap().in_lost = true;
        wait("reconnected after a quick replug", &|| dev.0.lock().unwrap().opens > opens);

        // sending fails: the port is closed, and once it works again every
        // value is sent again (before, the failed ones counted as sent)
        std::thread::sleep(Duration::from_millis(ECHO_WAIT));
        dev.0.lock().unwrap().send_fails = true;
        cmd("op=mute&ch=0&v=0").unwrap();
        wait("the failure closes the output", &|| state().contains(r#""outOpen":false"#));
        assert!(state().contains(r#""error":"the device is gone""#), "{}", state());
        {
            let mut d = dev.0.lock().unwrap();
            d.send_fails = false;
            d.sent.clear();
        }
        wait("reopened and sent again", &|| dev.0.lock().unwrap().sent.contains(&vec![0x90, 16, 0]));
        assert!(state().contains(r#""outOpen":true"#));
        assert!(state().contains(r#""lost":0"#), "{}", state());
        h.close();
    }

    /// Longer than the echo window, so a test's own sends are not suppressed.
    const ECHO_WAIT: u64 = midi::ECHO_MS + 50;

    #[test]
    fn api_v1_round_trip() {
        let h = hub();
        let port = start(h.clone(), 0, true).unwrap();
        h.publish("{\"x\":1}".into());
        let send = |method: &str, path: &str, body: &str, hdr: &str| -> (u16, String) {
            let mut s = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            write!(
                s,
                "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{hdr}Content-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            let mut out = String::new();
            let _ = s.read_to_string(&mut out);
            assert!(out.contains("Content-Type: application/json\r\n"), "v1 always answers JSON: {out}");
            (out[9..12].parse().unwrap(), out.rsplit("\r\n\r\n").next().unwrap().to_string())
        };
        // (with the token: what needs it is tested in `the_token_guards_what_reaches_outside`)
        let key = format!("X-BananaSplit: 1\r\nX-BananaSplit-Token: {}\r\n", h.api_token);
        let post = |path: &str, body: &str| send("POST", path, body, &key);
        let cmd = |body: &str| post("/api/v1/command", body);
        let sh = &h.shared;

        let (code, st) = send("GET", "/api/v1/state", "", "");
        assert_eq!(code, 200);
        assert!(
            st.starts_with("{\"api\":1,\"rev\":")
                && st.ends_with(
                    ",\"x\":1,\"sky\":{\"paused\":\"\",\"auto\":true,\"gpu\":null,\"left\":0,\"busyAt\":60}}"
                ),
            "{st}"
        );
        let (_, paths) = send("GET", "/api/v1/paths", "", "");
        assert!(paths.contains(r#"{"path":"/strips/1/gain_db","label":"Strip 1: fader","kind":"number","min":-60,"max":12,"step":0.1,"unit":"dB","fade":true,"value":0.0,"midi":true}"#), "{paths}");
        assert!(
            paths.contains(r#"{"path":"/buses/B1/mute","label":"B1: mute","kind":"flag","value":false,"midi":true}"#)
        );
        assert!(paths.contains(r#"{"path":"/strips/1/eq/1/type","label":"Strip 1: EQ band 1 type","kind":"choice","choices":["bell","lowshelf","highshelf","lowcut","highcut","notch"],"value":"lowshelf","midi":false}"#), "{paths}");
        assert!(paths.contains(r#"{"path":"/strips/1/eq/1/freq_hz","label":"Strip 1: EQ band 1 frequency","kind":"number","min":20,"max":20000,"step":1,"unit":"Hz","fade":true,"value":100,"midi":true}"#), "{paths}");
        assert!(paths.contains(r#"{"path":"/vban/port","label":"VBAN: port","kind":"number","min":1,"max":65535,"step":1,"unit":"","fade":false,"value":6980,"midi":false}"#), "{paths}");
        assert!(
            paths.contains(
                r#"{"path":"/vban/in/1/name","label":"VBAN in 1: name","kind":"text","value":"Stream1","midi":false}"#
            ),
            "{paths}"
        );
        assert!(
            paths.contains(r#"{"path":"/player/take","label":"Player: take","kind":"text","value":null,"midi":false}"#),
            "{paths}"
        );
        assert!(paths.contains(r#"{"path":"/player/state","label":"Player: state","kind":"choice","choices":["stopped","playing","paused"],"value":"stopped","midi":false}"#), "{paths}");

        assert_eq!(
            cmd(r#"{"cmd":"set","path":"/strips/1/gain_db","value":-6.54}"#),
            (200, r#"{"ok":true,"text":"-6.5 dB","path":"/strips/1/gain_db","value":-6.5}"#.into())
        );
        assert_eq!(sh.strips[0].gain_db.load(), -6.5);
        assert_eq!(
            cmd(r#"{"cmd":"toggle","path":"/buses/B1/mute"}"#).1,
            r#"{"ok":true,"text":"ok","path":"/buses/B1/mute","value":true}"#
        );
        assert!(sh.buses[B1].mute.load(Relaxed));
        assert_eq!(cmd(r#"{"cmd":"step","path":"/strips/1/gain_db","by":-100}"#).1.rsplit(':').next(), Some("-60.0}"));
        assert_eq!(cmd(r#"{"cmd":"set","path":"/strips/2/sends/V1","value":true}"#).0, 200);
        assert_eq!(sh.strips[1].routes.load(Relaxed) & 1, 1);
        assert_eq!(
            cmd(r#"{"cmd":"set","path":"/buses/V2/limit_db","value":-3}"#).1,
            r#"{"ok":true,"text":"limit -3.0 dB","path":"/buses/V2/limit_db","value":-3.0}"#
        );
        // the checks of /api/cmd still hold: a bus send that would loop is refused
        assert_eq!(cmd(r#"{"cmd":"set","path":"/buses/V1/sends/B1","value":true}"#).0, 200);
        assert_eq!(
            cmd(r#"{"cmd":"set","path":"/buses/B1/sends/V1","value":true}"#),
            (400, r#"{"error":"V1 already feeds B1 (through its sends): that would be a loop"}"#.into())
        );

        // a batch is checked whole first: one bad command and nothing happens
        let (code, e) = cmd(
            r#"[{"cmd":"set","path":"/strips/3/mute","value":true},{"cmd":"set","path":"/strips/9/mute","value":true}]"#,
        );
        assert_eq!((code, e.as_str()), (400, r#"{"error":"command 2: unknown path \"/strips/9/mute\""}"#));
        assert!(!sh.strips[2].mute.load(Relaxed));
        // ... and then each one runs, with its own result
        let (code, r) = cmd(
            r#"[{"cmd":"set","path":"/strips/3/mute","value":true},{"cmd":"set","path":"/buses/B1/sends/V1","value":true}]"#,
        );
        assert_eq!(code, 200);
        assert!(
            r.starts_with(r#"{"ok":false,"results":[{"ok":true,"#)
                && r.contains(r#"{"ok":false,"error":"V1 already feeds B1"#),
            "{r}"
        );
        assert!(sh.strips[2].mute.load(Relaxed));
        assert_eq!(cmd("[]").0, 400);
        assert_eq!(cmd("{nope").0, 400);

        // a fade moves on its own and ends exactly on its value; a set stops it
        assert_eq!(cmd(r#"{"cmd":"set","path":"/strips/4/gain_db","value":0}"#).0, 200);
        assert_eq!(cmd(r#"{"cmd":"fade","path":"/strips/4/gain_db","to":-20,"ms":200}"#).0, 200);
        std::thread::sleep(Duration::from_millis(80));
        let mid = sh.strips[3].gain_db.load();
        assert!(mid < 0.0 && mid > -20.0, "{mid}");
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!((sh.strips[3].gain_db.load(), h.fades.running()), (-20.0, 0));
        assert_eq!(cmd(r#"{"cmd":"fade","path":"/strips/4/gain_db","to":0,"ms":5000}"#).0, 200);
        assert_eq!(cmd(r#"{"cmd":"set","path":"/strips/4/gain_db","value":-30}"#).0, 200);
        assert_eq!(h.fades.running(), 0);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(sh.strips[3].gain_db.load(), -30.0);

        // EQ bands, gate and compressor, VBAN and the player (#165)
        assert_eq!(
            cmd(r#"{"cmd":"set","path":"/buses/B1/eq/2/freq_hz","value":99999}"#).1,
            r#"{"ok":true,"text":"ok","path":"/buses/B1/eq/2/freq_hz","value":20000}"#
        );
        assert_eq!(sh.eq(CH_B1).bands[1].load().freq, 20_000.0);
        assert_eq!(
            cmd(r#"{"cmd":"set","path":"/strips/1/eq/2/type","value":"notch"}"#).1,
            r#"{"ok":true,"text":"ok","path":"/strips/1/eq/2/type","value":"notch"}"#
        );
        assert_eq!(sh.eq(0).bands[1].load().kind, Kind::Notch);
        assert_eq!(
            cmd(r#"{"cmd":"step","path":"/strips/2/comp/ratio","by":100}"#).1,
            r#"{"ok":true,"text":"ok","path":"/strips/2/comp/ratio","value":20.0}"#
        );
        assert_eq!(sh.strips[1].dynamics.comp[1].load(), 20.0);
        // a fade on a new number: the gate's threshold moves on its own and lands exactly
        assert_eq!(cmd(r#"{"cmd":"set","path":"/strips/2/gate/threshold_db","value":-60}"#).0, 200);
        assert_eq!(cmd(r#"{"cmd":"fade","path":"/strips/2/gate/threshold_db","to":-20,"ms":200}"#).0, 200);
        std::thread::sleep(Duration::from_millis(80));
        let mid = sh.strips[1].dynamics.gate[0].load();
        assert!(mid > -60.0 && mid < -20.0, "{mid}");
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!((sh.strips[1].dynamics.gate[0].load(), h.fades.running()), (-20.0, 0));
        // VBAN, text values included
        assert_eq!(
            cmd(r#"{"cmd":"set","path":"/vban/in/2/from","value":"192.168.1.20"}"#).1,
            r#"{"ok":true,"text":"ok","path":"/vban/in/2/from","value":"192.168.1.20"}"#
        );
        assert_eq!(h.vban.config().ins[1].from, vban::FromAddr::Ip(Ipv4Addr::new(192, 168, 1, 20)));
        assert_eq!(cmd(r#"{"cmd":"set","path":"/vban/out/1/source","value":"V2"}"#).0, 200);
        assert_eq!(h.vban.config().outs[0].source, CH_V2);
        // a batch with one bad new value changes nothing
        let (code, e) = cmd(
            r#"[{"cmd":"set","path":"/vban/in/3/name","value":"Desk"},{"cmd":"set","path":"/strips/1/eq/1/gain_db","value":6},{"cmd":"set","path":"/vban/out/1/to","value":"nowhere"}]"#,
        );
        assert_eq!(code, 400);
        assert!(e.starts_with(r#"{"error":"command 3: expected the receiver's IPv4"#), "{e}");
        assert_eq!((h.vban.config().ins[2].name.as_str(), sh.eq(0).bands[0].load().gain_db), ("Stream3", 0.0));
        // the player: no recordings yet, so playing is refused as op=play refuses it
        assert_eq!(cmd(r#"{"cmd":"set","path":"/player/sends/B2","value":true}"#).0, 200);
        assert_eq!(h.player.routes() & 1 << B2, 1 << B2);
        assert_eq!(cmd(r#"{"cmd":"set","path":"/player/playing","value":true}"#).0, 400);
        assert_eq!(
            cmd(r#"{"cmd":"set","path":"/player/playing","value":false}"#).1,
            r#"{"ok":true,"text":"not playing","path":"/player/playing","value":false}"#
        );
        assert_eq!(
            post("/api/v1/player/stop", "").1,
            r#"{"ok":true,"text":"stopped","path":"/player/state","value":"stopped"}"#
        );
        assert_eq!(cmd(r#"{"cmd":"set","path":"/player/take","value":"no-such-take"}"#).0, 400);

        // the shortcuts
        assert_eq!(
            post("/api/v1/recorder/stop", "").1,
            r#"{"ok":true,"text":"not recording","path":"/recorder/recording","value":false}"#
        );
        assert_eq!(post("/api/v1/scenes/No%20such/recall", "").0, 400);
        h.scenes.save("A+B", sh).unwrap();
        assert_eq!(post("/api/v1/scenes/A+B/recall", "").1, r#"{"ok":true,"text":"scene \"A+B\" loaded"}"#);
        assert_eq!(post("/api/v1/scenes/x/y/recall", "").0, 404);
        assert_eq!(post("/api/v1/nope", "").0, 404);

        // the same guards as /api/cmd: no custom header, no change
        assert_eq!(
            send("POST", "/api/v1/command", r#"{"cmd":"set","path":"/strips/5/mute","value":true}"#, ""),
            (403, r#"{"error":"forbidden"}"#.into())
        );
        assert!(!sh.strips[4].mute.load(Relaxed));
        let (code, _) = send("GET", "/api/v1/state", "", "Origin: http://evil.example\r\n");
        assert_eq!(code, 403);
        h.close();
    }

    #[test]
    fn server_round_trip() {
        let h = hub();
        h.set_client("Banana Split");
        let port = start(h.clone(), 0, true).unwrap();
        assert!(port > 0);
        assert!(probe(port, "Banana Split"));
        assert!(!probe(port, "BananaSplit"), "another mixer's GUI is not ours");
        h.publish("{\"x\":1}".into());
        let get = |path: &str, extra: &str| -> String {
            let mut s = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{extra}\r\n").unwrap();
            let mut out = String::new();
            let _ = s.read_to_string(&mut out);
            out
        };
        let page = get("/", "");
        assert!(page.starts_with("HTTP/1.1 200") && page.contains("Content-Security-Policy"));
        let deck = get("/deck", "");
        assert!(deck.starts_with("HTTP/1.1 200") && deck.contains("Content-Security-Policy"));
        assert!(deck.contains("<title>BananaSplit Deck</title>"));
        // the Milky Way sky's part is added to every state (the look is Classic: the GPU is not read)
        assert!(
            get("/api/state", "")
                .ends_with("{\"x\":1,\"sky\":{\"paused\":\"\",\"auto\":true,\"gpu\":null,\"left\":0,\"busyAt\":60}}")
        );
        assert!(get("/nope", "").starts_with("HTTP/1.1 404"));
        let post = |body: &str, hdr: &str| -> String {
            let mut s = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            write!(
                s,
                "POST /api/cmd HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{hdr}Content-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            let mut out = String::new();
            let _ = s.read_to_string(&mut out);
            out
        };
        assert!(post("op=mute&ch=0&v=1", "").starts_with("HTTP/1.1 403"));
        assert!(!h.shared.strips[0].mute.load(Relaxed));
        assert!(post("op=mute&ch=0&v=1", "X-BananaSplit: 1\r\n").starts_with("HTTP/1.1 200"));
        assert!(h.shared.strips[0].mute.load(Relaxed));
        // the sky's pause button needs no token and shows in the next state (the main loop publishes)
        assert!(post("op=skypause&v=1", "X-BananaSplit: 1\r\n").starts_with("HTTP/1.1 200"));
        h.publish("{\"x\":1}".into());
        assert!(get("/api/state", "").contains("\"sky\":{\"paused\":\"manual\""));
        assert!(post("op=skypause&v=0", "X-BananaSplit: 1\r\n").starts_with("HTTP/1.1 200"));
        h.publish("{\"x\":1}".into());
        assert!(get("/api/state", "").contains("\"sky\":{\"paused\":\"\""));
        assert!(post("op=skyauto&v=0", "X-BananaSplit: 1\r\n").starts_with("HTTP/1.1 200"));
        assert!(h.take_requests().contains(&Request::SkyAutopause(false)));
        // a refusal is the message as plain text, whichever step refused it ...
        let out = post("op=bogus", "X-BananaSplit: 1\r\n");
        let (head, body) = out.split_once("\r\n\r\n").unwrap();
        assert!(
            head.starts_with("HTTP/1.1 400") && head.contains("Content-Type: text/plain; charset=utf-8\r\n"),
            "{head}"
        );
        assert_eq!(body, "unknown op \"bogus\"");
        let refused = |body: &str, hdr: &str| post(body, hdr).rsplit("\r\n\r\n").next().unwrap().to_string();
        assert_eq!(refused("op=gain&ch=0&v=x", "X-BananaSplit: 1\r\n"), "gain must be a number");
        assert_eq!(refused("op=mute&ch=0&v=1", ""), "forbidden");
        // ... and {"error": "..."} for a client that says it wants JSON
        let json = |body: &str| {
            let out = post(body, "X-BananaSplit: 1\r\nAccept: application/json\r\n");
            assert!(out.contains("Content-Type: application/json\r\n"), "{out}");
            out.rsplit("\r\n\r\n").next().unwrap().to_string()
        };
        assert_eq!(json("op=bogus"), r#"{"error":"unknown op \"bogus\""}"#);
        assert_eq!(json("op=gain&ch=0&v=x"), r#"{"error":"gain must be a number"}"#);
        assert_eq!(refused("op=mute&ch=0&v=1", "Accept: application/json\r\n"), r#"{"error":"forbidden"}"#);
        let any = |path: &str, hdr: &str| {
            let mut s = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{hdr}\r\n").unwrap();
            let mut out = String::new();
            let _ = s.read_to_string(&mut out);
            (out[9..12].to_string(), out.rsplit("\r\n\r\n").next().unwrap().to_string())
        };
        assert_eq!(any("/nope", ""), ("404".to_string(), "not found".to_string()));
        assert_eq!(
            any("/nope", "Accept: */*\r\n"),
            ("404".to_string(), "not found".to_string()),
            "*/* is not asking for JSON"
        );
        assert_eq!(
            any("/nope", "Accept: application/json\r\n"),
            ("404".to_string(), r#"{"error":"not found"}"#.to_string())
        );
        let mut wrong_host = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        write!(wrong_host, "GET /api/state HTTP/1.1\r\nHost: evil.example\r\n\r\n").unwrap();
        let mut out = String::new();
        let _ = wrong_host.read_to_string(&mut out);
        assert!(out.starts_with("HTTP/1.1 403") && out.ends_with("\r\n\r\nwrong Host"), "{out}");
        // a request that cannot be read has no Accept to look at: plain text
        let mut broken = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        write!(broken, "GARBAGE\r\nAccept: application/json\r\n\r\n").unwrap();
        let mut out = String::new();
        let _ = broken.read_to_string(&mut out);
        assert!(out.starts_with("HTTP/1.1 400") && out.ends_with("\r\n\r\nbad request line"), "{out}");
        assert!(
            post("op=gain&ch=0&v=-3", "X-BananaSplit: 1\r\n").ends_with("\r\n\r\n-3.0 dB"),
            "a success is plain text"
        );
        // the program that talks to a running one (`--quit`, `--update`) asks for nothing special: the plain message
        assert_eq!(post_cmd(port, "op=gain&ch=0&v=x", None), Some((400, "gain must be a number".to_string())));
        assert_eq!(post_cmd(port, "op=gain&ch=0&v=-3", None), Some((200, "-3.0 dB".to_string())));
        // event stream delivers published state
        let mut s = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        write!(s, "GET /api/events HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").unwrap();
        s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut got = String::new();
        let mut buf = [0u8; 1024];
        while !got.contains("data: {\"x\":1,\"sky\":") {
            let n = s.read(&mut buf).unwrap();
            assert!(n > 0);
            got.push_str(&String::from_utf8_lossy(&buf[..n]));
        }
        assert!(got.contains("text/event-stream"));
        h.publish("{\"x\":2}".into());
        while !got.contains("data: {\"x\":2,\"sky\":") {
            let n = s.read(&mut buf).unwrap();
            assert!(n > 0);
            got.push_str(&String::from_utf8_lossy(&buf[..n]));
        }
        h.close();
        h.recorder.shutdown();
    }

    /// The operations with effects outside the mixer need this start's token;
    /// mixer controls do not; no answer ever shows the token.
    #[test]
    fn the_token_guards_what_reaches_outside() {
        let h = hub();
        let port = start(h.clone(), 0, true).unwrap();
        let tok = h.api_token.clone();
        assert!(token::valid(&tok), "a token is made at every start");
        assert_ne!(tok, hub().api_token, "and a new one each time");
        let send = |path: &str, body: &str, hdr: &str| -> (u16, String) {
            let mut s = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            write!(
                s,
                "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-BananaSplit: 1\r\n{hdr}Content-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            let mut out = String::new();
            let _ = s.read_to_string(&mut out);
            (out[9..12].parse().unwrap(), out.split_once("\r\n\r\n").unwrap().1.to_string())
        };
        let right = format!("X-BananaSplit-Token: {tok}\r\n");
        let mut wrong = tok.clone();
        wrong.replace_range(..1, if tok.starts_with('0') { "1" } else { "0" });
        let wrong = format!("X-BananaSplit-Token: {wrong}\r\n");
        let folder = std::env::temp_dir().join(format!("bananasplit-token-test-{}", std::process::id()));
        let recset = format!("op=recset&folder={}", url_encode(&folder.display().to_string()));
        let before = h.recorder.settings().folder;
        // missing, wrong: refused, with where the token is; nothing changed
        for hdr in ["", wrong.as_str(), "X-BananaSplit-Token: \r\n"] {
            let (code, msg) = send("/api/cmd", &recset, hdr);
            assert_eq!(code, 403, "{hdr:?}");
            assert!(msg.contains("X-BananaSplit-Token") && msg.contains("open BananaSplit's window"), "{msg}");
            assert!(!msg.contains(&tok));
        }
        assert_eq!(h.recorder.settings().folder, before);
        assert_eq!(send("/api/cmd", "op=rec&v=1", "").0, 403);
        assert!(!h.recorder.is_recording());
        assert_eq!(send("/api/cmd", "op=quit", "").0, 403);
        assert!(!h.take_requests().contains(&Request::Quit));
        // JSON when asked for it
        let (code, msg) = send("/api/cmd", "op=quit", "Accept: application/json\r\n");
        assert!(code == 403 && msg.starts_with("{\"error\":\"this needs BananaSplit's token"), "{msg}");
        // right: done
        assert_eq!(send("/api/cmd", &recset, &right).0, 200);
        assert_eq!(h.recorder.settings().folder, folder.display().to_string());
        assert_eq!(post_cmd(port, "op=quit", Some(&tok)), Some((200, "quitting".to_string())), "what --quit sends");
        assert!(h.take_requests().contains(&Request::Quit));
        // mixer controls need none
        assert_eq!(send("/api/cmd", "op=mute&ch=0&v=1", "").0, 200);
        assert!(h.shared.strips[0].mute.load(Relaxed));
        // API v1: the shortcuts and the paths, a batch refused whole
        assert_eq!(send("/api/v1/recorder/start", "", "").0, 403);
        assert!(!h.recorder.is_recording());
        let set = |p: &str, v: &str| format!(r#"{{"cmd":"set","path":"{p}","value":{v}}}"#);
        assert_eq!(send("/api/v1/command", &set("/vban/out/1/to", "\"192.168.1.9\""), "").0, 403);
        let batch = format!("[{},{}]", set("/strips/2/gain_db", "-7"), set("/vban/on", "true"));
        let (code, msg) = send("/api/v1/command", &batch, "");
        assert!(code == 403 && msg.contains("X-BananaSplit-Token"), "{msg}");
        assert_ne!(h.shared.strips[1].gain_db.load(), -7.0, "nothing in the batch was done");
        assert_eq!(send("/api/v1/command", &batch, &right).0, 200);
        assert_eq!(h.shared.strips[1].gain_db.load(), -7.0);
        assert_eq!(send("/api/v1/command", &set("/strips/3/gain_db", "-5"), "").0, 200);
        assert_eq!(send("/api/v1/command", &set("/vban/on", "false"), &wrong).0, 403);
        // no answer shows the token (state, paths, page, deck)
        h.publish("{\"x\":1}".into());
        for path in ["/", "/deck", "/api/state", "/api/v1/state", "/api/v1/paths", "/api/takes", "/api/ping"] {
            let mut s = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").unwrap();
            let mut out = String::new();
            let _ = s.read_to_string(&mut out);
            assert!(out.starts_with("HTTP/1.1 200") && !out.contains(&tok), "{path}");
        }
        // the addresses this BananaSplit opens carry it in the fragment only
        assert_eq!(h.page_url(port), format!("http://127.0.0.1:{port}/#t={tok}"));
        assert_eq!(h.deck_url(), Some(format!("http://127.0.0.1:{port}/deck#t={tok}")));
        h.close();
        h.recorder.shutdown();
        let _ = std::fs::remove_dir_all(&folder);
    }
}

// its own tests run with the app's
#[cfg(test)]
#[path = "theme_check.rs"]
mod theme_check;

#[cfg(test)]
mod theme_tests {
    use super::{PAGE, THEME_FILES};

    #[test]
    fn every_theme_file_passes_and_is_in_the_page() {
        assert!(THEME_FILES.iter().any(|t| t.id == "stinkyway" && t.author == "StinkWind"));
        for t in THEME_FILES {
            assert!(
                PAGE.contains(&format!("<style data-look=\"{}\" data-base=\"{}\" media=\"not all\">", t.id, t.base))
            );
            assert!(PAGE.contains(&format!(
                "<button data-look-v=\"{}\" title=\"{} by {}\">{}</button>",
                t.id, t.name, t.author, t.name
            )));
        }
        assert!(!PAGE.contains("<!-- THEME BUTTONS -->"));
    }
}
