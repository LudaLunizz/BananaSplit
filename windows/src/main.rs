//! BananaSplit for Windows (WASAPI).
//!
//! The mixer itself (`bananasplit` crate) is shared with the Linux version;
//! this binary supplies the Windows audio backend (`win/`) and the GUI.
//!
//! A Windows (GUI-subsystem) program: no console window opens, whether it
//! is started from Explorer, the Start Menu or the autostart entry. Run from
//! a terminal for a command-line option, it borrows that terminal's console
//! (`win::console::attach_parent`).

// Not for `cargo test`: the test harness prints to its console.
#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

#[path = "../../gui/mod.rs"]
mod gui;
mod gui_platform;
// The same file as linux/src/tui.rs; the Windows console uses part of it.
#[cfg(windows)]
#[path = "win/window.rs"]
mod app_window;
#[cfg(windows)]
#[path = "win/tray.rs"]
mod tray;
use bananasplit::{clock, tui};
#[path = "update.rs"]
mod update;
#[path = "win/mod.rs"]
mod win;

#[path = "win/desktop.rs"]
pub mod desktop;
#[path = "win/sys.rs"]
pub mod sys;

use bananasplit::config::Config;
use bananasplit::engine::{NUM_BUSES, NUM_STRIPS, Shared};
use bananasplit::player::{PlayTap, Player};
use bananasplit::recorder::{self, RecTap, Recorder};
use bananasplit::scenes::SceneStore;
use bananasplit::vban::{InState, OutState, Vban, VbanTap};
use gui::Request;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::Ordering::{Relaxed, SeqCst};
use std::time::{Duration, Instant};
use win::{SERVER_GONE, Session};

use update::VERSION;

const HELP: &str = concat!(
    "BananaSplit ",
    env!("CARGO_PKG_VERSION"),
    " - 6-strip, 5-bus low-latency virtual audio mixer (Windows WASAPI)

USAGE:
    bananasplit [--config FILE] [--gui] [--headless] [--no-open]
    bananasplit --window URL
    bananasplit --list-devices
    bananasplit --print-default-config
    bananasplit --update
    bananasplit --quit

OPTIONS:
    --gui                Run the desktop app window (default)
    --gui-port PORT      GUI port (default 8790)
    --no-open, --hidden  Start in the background: only the tray icon shows
    --headless           Run the audio engine without a UI
    --list-devices       List Windows audio endpoints
    --print-default-config
                         Print the default configuration and exit
    --update             Look for a new version on GitHub and install it (the
                         window has this in Menu > Updates, and can do it by itself)
    --quit               Ask a running BananaSplit to quit
    -h, --help           Show this help
    -V, --version        Show the version
"
);

struct Args {
    path: PathBuf,
    headless: bool,
    no_open: bool,
    port: u16,
    explicit_port: bool,
    list: bool,
    quit: bool,
    print_default: bool,
    update: bool,
}

fn parse_args() -> Result<Args, String> {
    parse_args_from(std::env::args_os().skip(1))
}

/// The command line as the system gave it: a `--config` path that is not
/// valid Unicode (an unpaired surrogate) is kept as it is; `std::env::args()`
/// panicked on it, and a program without a console exits silently on a panic.
fn parse_args_from(args: impl Iterator<Item = std::ffi::OsString>) -> Result<Args, String> {
    let mut args = args;
    let mut a = Args {
        path: Config::default_path(),
        headless: false,
        no_open: false,
        port: gui::DEFAULT_PORT,
        explicit_port: false,
        list: false,
        quit: false,
        print_default: false,
        update: false,
    };
    while let Some(os) = args.next() {
        let s = os.to_string_lossy().into_owned();
        match s.as_str() {
            "-h" | "--help" => return Err(HELP.to_string()),
            "-V" | "--version" => return Err(format!("BananaSplit {VERSION} (Windows, WASAPI)\n")),
            "--config" => {
                let p = args.next().ok_or("missing path after --config")?;
                a.path = PathBuf::from(p);
            }
            "--gui" => {}
            "--headless" | "--no-gui" => a.headless = true,
            "--no-open" | "--hidden" => a.no_open = true,
            "--gui-port" => {
                let p = args.next().ok_or("missing port after --gui-port")?;
                a.port = p.to_string_lossy().parse().map_err(|_| "bad port")?;
                a.explicit_port = true;
            }
            "--list-devices" => a.list = true,
            "--quit" => a.quit = true,
            "--print-default-config" => a.print_default = true,
            "--update" => a.update = true,
            other => return Err(format!("unknown option {other:?}\n\n{HELP}")),
        }
    }
    Ok(a)
}

/// Ask `probe` up to `tries` times, `pause` apart, for the GUI port of a
/// BananaSplit that is still starting.
fn wait_for_running(mut probe: impl FnMut() -> Option<u16>, tries: u32, pause: Duration) -> Option<u16> {
    for i in 0..tries {
        if let Some(p) = probe() {
            return Some(p);
        }
        if i + 1 < tries {
            std::thread::sleep(pause);
        }
    }
    None
}

fn channel_names(cfg: &Config) -> Vec<String> {
    cfg.strips.iter().map(|s| s.name.clone()).chain(cfg.buses.iter().map(|b| b.name.clone())).collect()
}

fn rec_folder(rec: &Recorder) -> PathBuf {
    recorder::expand_home(&rec.settings().folder)
}

fn capture_all(cfg: &mut Config, shared: &Shared, rec: &Recorder, vban: &Vban) {
    cfg.capture(shared);
    cfg.recorder.set_settings(&rec.settings());
    cfg.vban = vban.config();
}

fn error_main() -> ExitCode {
    sys::pause_on_error();
    ExitCode::FAILURE
}

/// An error that stops BananaSplit: printed, and shown in a dialog when
/// nobody would read it (started from Explorer, a shortcut or autostart).
fn fail(e: &str, headless: bool) -> ExitCode {
    eprintln!("error: {e}");
    if !headless && !win::console::has_output() {
        desktop::error_dialog(&format!("BananaSplit stopped.\n\n{e}"));
    }
    error_main()
}

struct Ctx {
    path: PathBuf,
    shared: Arc<Shared>,
    rec: Arc<Recorder>,
    vban: Arc<Vban>,
    player: Arc<Player>,
    session: Session,
}

// ---------------------------------------------------------------------------
// Headless
// ---------------------------------------------------------------------------

fn run_headless(ctx: &mut Ctx, cfg: &Config, notes: Vec<String>) -> Result<(), String> {
    for n in notes {
        eprintln!("bananasplit: {n}");
    }
    eprintln!("BananaSplit {VERSION} running (headless). Ctrl-C to quit.");
    sys::install_signal_handlers();
    let mut last = Instant::now();
    let mut apps = win::apppolicy::AppRestore::new(&ctx.path);
    while !sys::QUIT.load(SeqCst) {
        if ctx.session.take_changed() {
            let (_, errs) = ctx.session.connect(cfg, /* force = */ false);
            for e in errs {
                eprintln!("bananasplit: {e}");
            }
        }
        for m in apps.tick(cfg, &channel_names(cfg)) {
            eprintln!("bananasplit: {m}");
        }
        if last.elapsed() >= Duration::from_secs(1) {
            last = Instant::now();
            let st = ctx.session.status();
            let vst = ctx.vban.status();
            let ins = vst.ins.iter().filter(|x| x.state == InState::Receiving).count();
            let outs = vst.outs.iter().filter(|x| x.state == OutState::Sending).count();
            eprintln!(
                "cpu {:.0}%  xruns {}  rec {}  vban in/out {} / {}",
                st.cpu,
                ctx.shared.xruns.load(Relaxed),
                if ctx.rec.is_recording() { "on" } else { "off" },
                ins,
                outs
            );
        }
        if ctx.session.shutdown() {
            return Err(SERVER_GONE.to_string());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// GUI
// ---------------------------------------------------------------------------

struct GuiOpts {
    port: u16,
    explicit_port: bool,
    no_open: bool,
    /// The first start on this computer, without virtual cables: the page
    /// opens its "Virtual cables" window.
    cable_welcome: bool,
}

/// The mixer's desktop window: a `bananasplit --window` process of its own
/// (the protocol of the Linux window, see `gui::WindowProc`). It reads its
/// input from the mixer, so it closes when the mixer ends, however it ends.
struct Window {
    proc: Option<gui::WindowProc>,
    /// Starting (`poll_start` picks it up): the loop does not wait for it.
    starting: Option<gui::WindowStart>,
    /// It was started in the background (only the tray icon shows).
    start_hidden: bool,
    /// Asked to show while it was starting.
    show_when_ready: bool,
    url: String,
    /// Recording (the tray icon shows it).
    recording: bool,
}

impl Window {
    /// Start the window process: its window, and its tray icon. `hidden`
    /// (started in the background): only the tray icon shows.
    /// It runs on a thread of its own; `poll_start` (every tick) takes it in.
    fn start(&mut self, cfg: &Config, hidden: bool) {
        if self.starting.is_some() {
            return;
        }
        let opts = gui::WinOpts {
            url: &self.url,
            hidden,
            close_to_tray: cfg.gui.close_to_tray,
            size: cfg.gui.window,
            token: None,
        };
        self.starting = Some(gui::WindowStart::begin(&opts));
        self.start_hidden = hidden;
        self.show_when_ready = false;
    }

    /// A window that has finished starting: in use, or why there is none.
    fn poll_start(&mut self, cfg: &Config) {
        let Some(result) = self.starting.as_ref().and_then(gui::WindowStart::poll) else {
            return;
        };
        self.starting = None;
        match result {
            Ok(p) => {
                self.proc = Some(p);
                // Changed while it started (it was started with the old one).
                self.send(gui::ToWindow::CloseToTray(cfg.gui.close_to_tray));
                if self.recording {
                    self.send(gui::ToWindow::Rec(true));
                }
                if self.show_when_ready {
                    self.send(gui::ToWindow::Show(None));
                }
            }
            Err(e) => {
                eprintln!("bananasplit: no window: {e}");
                if self.start_hidden {
                    return; // nothing was asked to show; the next start tries again
                }
                // Not on this thread: the mixer keeps running meanwhile.
                let url = self.url.clone();
                std::thread::spawn(move || desktop::no_window(&e, &url));
            }
        }
    }

    /// Does the window process have a tray icon?
    fn tray(&self) -> bool {
        self.proc.as_ref().is_some_and(|p| p.tray)
    }

    /// Bring it up (BananaSplit was started again), or open it again.
    fn show(&mut self, cfg: &Config) {
        if self.starting.is_some() {
            self.start_hidden = false;
            self.show_when_ready = true;
            return;
        }
        let alive = self.proc.as_mut().is_some_and(gui::WindowProc::alive);
        match &mut self.proc {
            Some(p) if alive => p.send(gui::ToWindow::Show(None)),
            _ => {
                self.proc = None;
                self.start(cfg, /* hidden = */ false);
            }
        }
    }

    fn send(&mut self, m: gui::ToWindow) {
        if let Some(p) = &mut self.proc {
            p.send(m);
        }
    }

    fn close(&mut self) {
        // One still starting quits by itself: its input ends with the mixer.
        self.starting = None;
        if let Some(p) = self.proc.take() {
            p.close();
        }
    }
}

fn run_gui(ctx: &mut Ctx, cfg: &mut Config, notes: Vec<String>, opts: &GuiOpts) -> Result<(), String> {
    let rec = ctx.rec.clone();
    let folder = rec_folder(&rec);
    let takes = gui::Takes::start(folder.clone());
    let scenes = SceneStore::for_config(&ctx.path);
    if !cfg.gui.scene.is_empty() && !scenes.exists(&cfg.gui.scene) {
        cfg.gui.scene.clear();
    }
    let hub =
        gui::Hub::new(ctx.shared.clone(), rec.clone(), ctx.vban.clone(), ctx.player.clone(), takes.clone(), scenes);
    hub.set_names(channel_names(cfg));
    hub.set_look(&cfg.gui);
    hub.autostart.store(desktop::autostart_enabled(), SeqCst);
    hub.installed.store(desktop::menu_installed(), SeqCst);
    hub.cable_welcome.store(opts.cable_welcome, SeqCst);
    hub.set_client(&cfg.client_name);
    // Checks only when asked, unless automatic updates are on.
    let updater = update::Updater::start();
    hub.set_updater(updater.clone());

    let port = gui::start(hub.clone(), opts.port, opts.explicit_port)?;
    gui::start_midi(&hub, win::midi::io());
    gui::note_port(&hub, &cfg.client_name, port);
    let url = gui::url(port);
    let mut notes = notes;
    if port != opts.port {
        notes.push(format!("port {} is busy, using {port} instead", opts.port));
    }
    eprintln!("bananasplit: GUI at {url}  (quit with the power button, or Ctrl-C)");
    for n in &notes {
        eprintln!("bananasplit: {n}");
    }
    let mut window = Window {
        proc: None,
        starting: None,
        start_hidden: false,
        show_when_ready: false,
        url: hub.page_url(port),
        recording: false,
    };
    // Started after the first frame is published (it takes a moment). In the
    // background (`--no-open`), the window stays hidden: only the tray icon.
    let mut open_window = true;
    let mut was_recording = false;

    // What happened at start shows in the page's status line: there is no
    // console to print it to.
    let mut status = notes.join(" | ");
    let mut view = tui::View::default();
    let mut last_scan: Option<Instant> = None; // never: scan at once
    let mut last_slow: Option<Instant> = None;
    let mut last_save = Instant::now();
    let mut dev_rev = 0u64;
    let mut ips = sys::local_ipv4();
    let mut chans = win::chanmenu::views(cfg);
    let mut views_rev = dev_rev;
    let mut disk = sys::disk_space(&folder);
    let frame = Duration::from_millis(33);
    // Puts apps back on their strips (see `win::apphome`).
    let mut apps = win::apppolicy::AppRestore::new(&ctx.path);

    sys::install_signal_handlers();
    let result = loop {
        let t0 = Instant::now();
        if sys::QUIT.load(SeqCst) {
            break Ok(());
        }
        if ctx.session.shutdown() {
            break Err(SERVER_GONE.to_string());
        }

        let mut quit = false;
        for req in hub.take_requests() {
            match req {
                Request::Quit => quit = true,
                Request::Reconnect => {
                    let (_, errs) = ctx.session.connect(cfg, /* force = */ true);
                    status =
                        if errs.is_empty() { "all configured connections made".to_string() } else { errs.join(" | ") };
                    dev_rev += 1;
                }
                // refused by Cmd::parse on this system (a Linux setting)
                Request::BufferSize(_) => {}
                Request::Save => {
                    capture_all(cfg, &ctx.shared, &rec, &ctx.vban);
                    cfg.recorder.play_to = ctx.player.routes();
                    status = match cfg.save(&ctx.path) {
                        Ok(()) => format!("saved {}", ctx.path.display()),
                        Err(e) => format!("save failed: {e}"),
                    };
                    last_save = Instant::now();
                }
                Request::Rename(ch, name) => {
                    if ch < NUM_STRIPS {
                        cfg.strips[ch].name = name;
                    } else if ch - NUM_STRIPS < NUM_BUSES {
                        cfg.buses[ch - NUM_STRIPS].name = name;
                    }
                    hub.set_names(channel_names(cfg));
                    status = "renamed".to_string();
                }
                Request::Show(_) => window.show(cfg),
                Request::Theme(t) => {
                    cfg.gui.theme = t;
                    hub.set_look(&cfg.gui);
                }
                Request::CloseToTray(b) => {
                    cfg.gui.close_to_tray = b;
                    window.send(gui::ToWindow::CloseToTray(b));
                }
                Request::Look(l) => {
                    cfg.gui.look = l;
                    hub.set_look(&cfg.gui);
                }
                Request::SkyAutopause(on) => {
                    cfg.gui.sky_autopause = on;
                    hub.set_look(&cfg.gui);
                }
                // levels per output device: Linux only for now (the setting is kept)
                Request::DeviceLevels(on) => cfg.gui.device_levels = on,
                Request::Zoom(z) => {
                    cfg.gui.zoom = z;
                    hub.set_look(&cfg.gui);
                }
                Request::Listen(d) => cfg.gui.listen = Some(d),
                Request::Scene(name) => cfg.gui.scene = name,
                Request::SceneDeleted(name) => {
                    if cfg.gui.scene == name {
                        cfg.gui.scene.clear();
                    }
                }
                Request::AutoUpdate(on) => {
                    cfg.gui.auto_update = on;
                    // kept at once (a setting about what happens while nobody looks)
                    capture_all(cfg, &ctx.shared, &rec, &ctx.vban);
                    cfg.recorder.play_to = ctx.player.routes();
                    status = match cfg.save(&ctx.path) {
                        Ok(()) if on => {
                            "updates are installed automatically (BananaSplit checks once a day)".to_string()
                        }
                        Ok(()) => "automatic updates are off: BananaSplit checks only when you ask".to_string(),
                        Err(e) => format!("save failed: {e}"),
                    };
                    last_save = Instant::now();
                }
                Request::Restart => {
                    if updater.ready() {
                        update::RESTART.store(true, SeqCst);
                        quit = true;
                    }
                }
                Request::Dev(_, reply) if !reply.claim() => {}
                Request::Dev(op, reply) => {
                    let is_list = op == gui::DevOp::List;
                    let r = win::chanmenu::handle(op, cfg);
                    if !is_list {
                        match &r {
                            Ok(m) => status = m.clone(),
                            Err(e) => status = e.clone(),
                        }
                        let (_, errs) = ctx.session.connect(cfg, /* force = */ true);
                        if !errs.is_empty() {
                            status = errs.join(" | ");
                        }
                        dev_rev += 1;
                    }
                    reply.send(r);
                }
            }
        }
        window.poll_start(cfg);
        if let Some(p) = &mut window.proc {
            for m in p.poll() {
                match m {
                    // Closed with "Closing the window keeps it running" off.
                    gui::FromWindow::Quit => quit = true,
                    gui::FromWindow::Size(w, h) => cfg.gui.window = Some((w.clamp(640, 16384), h.clamp(480, 16384))),
                    // The tray menu.
                    gui::FromWindow::Record => {
                        let on = if rec.is_recording() { "0" } else { "1" };
                        status = match gui::command(&hub, &format!("op=rec&v={on}")) {
                            Ok(m) => m,
                            Err(e) => format!("recorder: {e}"),
                        };
                    }
                    // A browser (Linux without WebKitGTK); the reader's end.
                    gui::FromWindow::Open => {}
                }
            }
            if !p.alive() {
                eprintln!("bananasplit: the window closed; start BananaSplit again to open it");
                window.proc = None;
            }
        }
        if quit {
            break Ok(());
        }

        if ctx.session.take_changed() {
            let (_, errs) = ctx.session.connect(cfg, /* force = */ false);
            if !errs.is_empty() {
                status = errs.join(" | ");
            }
            dev_rev += 1;
        }
        if clock::since(last_scan, Instant::now()) >= Duration::from_secs(2) || dev_rev != views_rev {
            last_scan = Some(Instant::now());
            chans = win::chanmenu::views(cfg);
            views_rev = dev_rev;
        }
        if clock::since(last_slow, Instant::now()) >= Duration::from_secs(2) {
            last_slow = Some(Instant::now());
            ips = sys::local_ipv4();
            disk = sys::disk_space(&folder);
            hub.autostart.store(desktop::autostart_enabled(), SeqCst);
            hub.installed.store(desktop::menu_installed(), SeqCst);
            updater.tick(cfg.gui.auto_update);
        }
        let moved = apps.tick(cfg, &channel_names(cfg));
        if !moved.is_empty() {
            for m in &moved {
                eprintln!("bananasplit: {m}");
            }
            status = moved.join(" | ");
        }
        if let Some(m) = updater.take_event() {
            eprintln!("bananasplit: {m}");
            status = m;
        }

        view.update_meters(&ctx.shared);
        let st = ctx.session.status();
        let lat = ctx.session.io_latency();
        let (trev, tlist) = takes.snapshot();
        let scene_list = hub.scene_list();
        let mut update_json = String::new();
        gui::updater::json(&updater, &mut update_json, cfg.gui.auto_update);
        let rec_status = rec.status();
        let rec_settings = rec.settings();
        let vst = ctx.vban.status();
        let vcfg = ctx.vban.config();
        let play = ctx.player.status();
        let conn = ctx.session.wiring();
        let info = tui::Info {
            client: &cfg.client_name,
            sample_rate: st.sample_rate,
            buffer_size: st.buffer_size,
            cpu: st.cpu,
            xruns: ctx.shared.xruns.load(Relaxed),
            oversize: ctx.shared.oversize_cycles.load(Relaxed),
            panics: ctx.shared.panics.load(Relaxed),
            lat_in: lat.0,
            lat_out: lat.1,
            cables: ctx.session.cable_count(),
            vban: "",
        };
        let extra = gui::Extra {
            player: &play,
            play_to: ctx.player.routes(),
            takes_rev: trev,
            takes_count: tlist.len(),
            newest: tlist.last().map(|t| t.key.as_str()),
            disk,
            scenes: &scene_list,
            autostart: hub.autostart.load(SeqCst),
            installed: hub.installed.load(SeqCst),
            window: if window.proc.is_some() { "app" } else { "none" },
            tray: window.tray(),
            welcome: Some(hub.cable_welcome.load(SeqCst)),
            update: &update_json,
        };
        hub.publish(gui::state_json(
            &ctx.shared,
            &gui::Frame {
                info: &info,
                cfg,
                start_buffer_size: cfg.buffer_size,
                meters: view.meters(),
                in_meters: view.in_meters(),
                conn: &conn,
                chans: &chans,
                dev_rev,
                ips: &ips,
                status: &status,
                rec: &rec_status,
                rec_settings: &rec_settings,
                vban: &vst,
                vban_cfg: &vcfg,
                extra: &extra,
            },
        ));

        if std::mem::take(&mut open_window) {
            window.start(cfg, opts.no_open);
        }
        // The tray icon shows when it records; a finished take is listed.
        let recording = rec.is_recording();
        if recording != was_recording {
            was_recording = recording;
            window.recording = recording;
            window.send(gui::ToWindow::Rec(recording));
            takes.kick();
        }
        if last_save.elapsed() >= Duration::from_secs(120) {
            capture_all(cfg, &ctx.shared, &rec, &ctx.vban);
            cfg.recorder.play_to = ctx.player.routes();
            let _ = cfg.save(&ctx.path);
            last_save = Instant::now();
        }
        if let Some(rest) = frame.checked_sub(t0.elapsed()) {
            std::thread::sleep(rest);
        }
    };

    // Out of sight at once, rather than showing a disconnected page while
    // everything stops and the settings are saved.
    window.send(gui::ToWindow::Hide);
    hub.close();
    takes.shutdown();
    updater.shutdown();
    gui::forget_port(&hub, &cfg.client_name, port);
    ctx.rec.shutdown();
    ctx.player.shutdown();
    ctx.vban.shutdown();
    let saved = result.and_then(|()| {
        capture_all(cfg, &ctx.shared, &rec, &ctx.vban);
        cfg.recorder.play_to = ctx.player.routes();
        Ok(cfg.save(&ctx.path)?)
    });
    // Then the window (it goes by itself once the mixer has exited, too):
    // closing the console leaves BananaSplit only a few seconds in all.
    window.close();
    saved
}

// ---------------------------------------------------------------------------

fn main() -> ExitCode {
    // The mixer's window (a process of its own, started by the mixer).
    #[cfg(windows)]
    {
        let argv: Vec<String> = std::env::args_os().map(|a| a.to_string_lossy().into_owned()).collect();
        if argv.get(1).map(String::as_str) == Some(gui::WINDOW_FLAG) {
            return app_window::main(&argv[2..]);
        }
    }
    update::register();
    // Restarted after an update: the BananaSplit it replaces lets go first.
    update::wait_for_previous();
    let args = match parse_args() {
        Ok(a) => a,
        Err(s) => {
            win::console::attach_parent();
            if s == HELP || s.starts_with("BananaSplit ") {
                print!("{s}");
                return ExitCode::SUCCESS;
            }
            eprintln!("{s}");
            return ExitCode::FAILURE;
        }
    };
    // The command-line uses print to the terminal they were run from.
    if args.print_default || args.list || args.quit || args.headless || args.update {
        win::console::attach_parent();
    }
    if args.update {
        // A running app would start its window from the new file.
        let client = Config::load_or_default(&args.path)
            .map(|c| c.client_name)
            .unwrap_or_else(|_| Config::default().client_name);
        let running = gui::find_running(&client, args.explicit_port.then_some(args.port)).is_some();
        return match update::cli(running) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("bananasplit: {e}");
                ExitCode::FAILURE
            }
        };
    }
    if args.print_default {
        print!("{}", Config::default().to_ini());
        return ExitCode::SUCCESS;
    }
    if args.list {
        return match win::list_devices() {
            Ok(s) => {
                print!("{s}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("error: {e}");
                error_main()
            }
        };
    }
    if args.quit {
        let defq = Config::default();
        if let Some(p) = gui::find_running(&defq.client_name, args.explicit_port.then_some(args.port))
            && let Some((code, _)) = gui::request_quit(&defq.client_name, p)
            && code == 200
        {
            return ExitCode::SUCCESS;
        }
        if let Ok(c) = Config::load_or_default(&args.path)
            && let Some(p) = gui::find_running(&c.client_name, args.explicit_port.then_some(args.port))
        {
            let _ = gui::request_quit(&c.client_name, p);
            return ExitCode::SUCCESS;
        }
        eprintln!("no running BananaSplit found");
        return ExitCode::SUCCESS;
    }

    let mut notes = Vec::new();
    if let Ok(Some(note)) = Config::migrate_legacy(&args.path, &Config::legacy_path()) {
        eprintln!("bananasplit: {note}");
        notes.push(note);
    }
    // Before load_or_create writes it: the very first start.
    let first_start = !args.path.exists();
    let mut cfg = match Config::load_or_create(&args.path) {
        Ok(c) => c,
        Err(e) => return fail(&e.to_string(), args.headless),
    };

    // A second launch (the Start Menu shortcut while autostart already runs
    // BananaSplit) brings up the running mixer's page instead of starting a
    // second audio engine.
    if !args.headless
        && let Some(port) = gui::find_running(&cfg.client_name, args.explicit_port.then_some(args.port))
    {
        let url = gui::url(port);
        if args.no_open {
            eprintln!("bananasplit: already running at {url}");
            return ExitCode::SUCCESS;
        }
        // Its window comes to the front: this start may pass that on.
        sys::allow_foreground();
        if !gui::request_show(port, "") && !gui_platform::open_window(&gui::running_page_url(&cfg.client_name, port)) {
            return fail(
                &format!("BananaSplit is already running at {url}, but its window could not be opened"),
                /* headless = */ false,
            );
        }
        return ExitCode::SUCCESS;
    }

    // One mixer per client name: a second start while the first is still
    // coming up (its port is noted only after the audio is open) would start
    // a second audio engine on the same devices. Wait for the first one's
    // window and bring it up instead.
    if !args.headless && !win::single::claim(&cfg.client_name) {
        let probe = || gui::find_running(&cfg.client_name, args.explicit_port.then_some(args.port));
        if let Some(port) = wait_for_running(probe, 40, Duration::from_millis(250)) {
            let url = gui::url(port);
            if args.no_open {
                eprintln!("bananasplit: already running at {url}");
                return ExitCode::SUCCESS;
            }
            sys::allow_foreground();
            if !gui::request_show(port, "")
                && !gui_platform::open_window(&gui::running_page_url(&cfg.client_name, port))
            {
                return fail(
                    &format!("BananaSplit is already running at {url}, but its window could not be opened"),
                    /* headless = */ false,
                );
            }
            return ExitCode::SUCCESS;
        }
        // (it never came up: it failed, or it is not a mixer of this name:
        // go on rather than leave nothing running)
    }

    // What an update left next to the program (the old one, now unused).
    update::clean_leftovers();
    let shared = Shared::new();
    cfg.apply(&shared);
    shared.off.store(cfg.layout.off());
    let rate = 48_000u32;
    shared.sample_rate.store(rate, SeqCst);

    let rec_tap = RecTap::new();
    let vban_tap = VbanTap::new();
    let play_tap = PlayTap::new();
    let recorder = Arc::new(
        Recorder::new(rec_tap.clone(), rate, cfg.recorder.settings())
            .with_clock(sys::local_timestamp)
            .with_free_space(sys::disk_space),
    );
    let vban = Arc::new(Vban::start(vban_tap.clone(), rate, cfg.vban.clone()));
    let player = Arc::new(Player::new(play_tap.clone(), rate));
    player.set_routes(cfg.recorder.play_to);

    let no_cables = win::first_run(&mut cfg, &args.path, args.headless, &mut notes);
    let session =
        match Session::open(&cfg, shared.clone(), rec_tap.clone(), vban_tap.clone(), play_tap.clone(), &mut notes) {
            Ok(s) => s,
            Err(e) => return fail(&e, args.headless),
        };

    let mut ctx = Ctx { path: args.path.clone(), shared: shared.clone(), rec: recorder, vban, player, session };
    // The graph Session::open built (opening every device again would only
    // take time); its connection errors.
    let (_, errs) = ctx.session.connect(&cfg, /* force = */ false);
    notes.extend(errs);

    // Logoff, shutdown and `taskkill` (without /f) save and stop it.
    win::endsession::watch();
    let result = if args.headless {
        run_headless(&mut ctx, &cfg, notes)
    } else {
        run_gui(
            &mut ctx,
            &mut cfg,
            notes,
            &GuiOpts {
                port: args.port,
                explicit_port: args.explicit_port,
                no_open: args.no_open,
                cable_welcome: first_start && no_cables && !args.no_open,
            },
        )
    };
    match result {
        Ok(()) if update::RESTART.load(SeqCst) => {
            // The audio devices and the settings let go first.
            drop(ctx);
            match update::spawn_restarted(&[]) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => fail(
                    &format!(
                        "BananaSplit was updated, but could not start again: {e}\n\nStart it from the Start Menu."
                    ),
                    /* headless = */ false,
                ),
            }
        }
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => fail(&e, args.headless),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    fn parse(args: &[&str]) -> Result<Args, String> {
        parse_args_from(args.iter().map(OsString::from))
    }

    #[test]
    fn a_second_start_waits_for_the_first_one_to_come_up() {
        let mut calls = 0;
        let found = wait_for_running(
            || {
                calls += 1;
                (calls == 3).then_some(8790)
            },
            10,
            Duration::from_millis(1),
        );
        assert_eq!((found, calls), (Some(8790), 3));
        assert_eq!(wait_for_running(|| None, 3, Duration::from_millis(1)), None);
    }

    #[test]
    fn the_command_line_is_read() {
        let a = parse(&["--config", "C:\\studio.ini", "--gui-port", "9001", "--hidden"]).unwrap();
        assert_eq!(a.path, PathBuf::from("C:\\studio.ini"));
        assert!((a.port, a.explicit_port, a.no_open) == (9001, true, true));
        assert!(parse(&["--config"]).is_err(), "no path");
        assert!(parse(&["--gui-port", "x"]).is_err());
        assert!(parse(&["--nonsense"]).err().is_some_and(|e| e.contains("unknown option")));
    }

    /// A path with an unpaired surrogate (Windows allows it in a name) is kept
    /// as it is, not a panic and not another path.
    #[cfg(windows)]
    #[test]
    fn a_config_path_that_is_not_unicode_is_kept() {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        let odd = OsString::from_wide(&[u16::from(b'C'), u16::from(b':'), 0xD800, u16::from(b'x')]);
        let a = parse_args_from([OsString::from("--config"), odd.clone()].into_iter()).unwrap();
        assert!(a.path.as_os_str().encode_wide().eq(odd.encode_wide()));
    }
}
