//! Native Windows desktop window for the mixer.
//!
//! The mixer starts this as a process of its own (`bananasplit --window URL
//! …`, see `gui::WindowProc`), so the audio process never loads a graphics
//! driver: if the window crashes, audio keeps running and the window can be
//! opened again. The window is drawn by BananaSplit itself (the `ui` crate,
//! egui on Direct3D 12, Vulkan or OpenGL): no web view, no WebView2 Runtime,
//! no browser. It talks to the mixer's 127.0.0.1 server like the page does.
//!
//! It speaks the line protocol of the Linux window (`shell.rs`). Mixer →
//! here (stdin): `show TOKEN|-`, `hide`, `close-to-tray 0|1`, `rec 0|1`
//! (the tray icon shows recording) and `quit`. The end of the input means
//! the mixer is gone, however it went, and the window closes with it.
//! Here → mixer (stdout): `ready app [tray]`, `fail REASON`, `quit`,
//! `record` (tray menu) and `size W H` (logical pixels, remembered as
//! `[gui] window`).
//!
//! It also owns BananaSplit's tray icon (`tray.rs`): a left click shows or
//! hides the window; the menu has Show, Start/Stop recording and Quit.
//! Closing the window hides it in the tray (while the icon is not in the
//! notification area, as on a server without Explorer, it minimizes
//! instead). With "Closing the
//! window keeps it running" off in the menu, closing it quits BananaSplit.
//! Started hidden (`--hidden`, the autostart entry), only the icon shows.

use crate::gui::{FromWindow, Hello, ToWindow};
use crate::tray::{Tray, TrayAction};
use crate::win::ffi::{
    FILE_TYPE_PIPE, GetDpiForSystem, GetFileType, GetStdHandle, GetSystemMetrics, HWND, STD_INPUT_HANDLE,
    SetForegroundWindow,
};
use bananasplit_ui::host::{Cmd, Host, OnClose, Options, Seen, Waker};
use std::io::{BufRead, Write};
use std::process::ExitCode;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

/// The window's default size (logical pixels), within the screen.
const DEFAULT_SIZE: (u32, u32) = (1200, 800);
/// Started hidden while the notification area is not there (at login,
/// before Explorer): how long to wait for it before the window shows
/// (minimized) instead, so BananaSplit can't end up with nothing to show.
const TRAY_WAIT: Duration = Duration::from_secs(60);
/// Clicking the tray icon takes the focus from the window first: a window
/// that had it this recently counts as the one in front.
const FOCUS_GRACE: Duration = Duration::from_millis(600);
/// The app icon (the tray pixmaps of the Linux version: ARGB32, big-endian).
const ICON_64: &[u8] = include_bytes!("../../assets/tray/idle-64.argb");
/// `GetSystemMetrics`: the primary screen's size.
const SM_CXSCREEN: i32 = 0;
const SM_CYSCREEN: i32 = 1;

#[derive(Debug, PartialEq)]
pub struct Opts {
    pub url: String,
    pub hidden: bool,
    pub close_to_tray: bool,
    pub size: Option<(u32, u32)>,
}

/// Parse `URL [--hidden] [--close-to-tray 0|1] [--size WxH] [--token T]`
/// (what follows `--window`).
pub fn parse_args(args: &[String]) -> Result<Opts, String> {
    let mut it = args.iter();
    let url = it.next().ok_or("--window needs a URL")?.clone();
    if !(url.starts_with("http://127.0.0.1:") || url.starts_with("http://localhost:")) {
        return Err("the desktop window only opens BananaSplit's own page".into());
    }
    let mut o = Opts { url, hidden: false, close_to_tray: true, size: None };
    while let Some(a) = it.next() {
        match a.as_str() {
            "--hidden" => o.hidden = true,
            "--close-to-tray" => o.close_to_tray = it.next().map(String::as_str) != Some("0"),
            "--size" => {
                let v = it.next().ok_or("--size needs WxH")?;
                let (w, h) = v.split_once('x').ok_or("--size needs WxH")?;
                let (w, h) =
                    // lint-allow(flattened-error): argument errors are plain text shown to the user
                    (w.parse::<u32>().map_err(|e| e.to_string())?, h.parse::<u32>().map_err(|e| e.to_string())?);
                o.size = Some((w.clamp(640, 8192), h.clamp(480, 8192)));
            }
            // A desktop activation token (Linux); Windows has none.
            "--token" => {
                it.next();
            }
            x => return Err(format!("unknown argument {x:?}")),
        }
    }
    Ok(o)
}

/// The size to open with: the remembered or default one, within the screen
/// (leaving room for the taskbar and the title bar).
pub fn fit_size(want: Option<(u32, u32)>, screen: Option<(u32, u32)>) -> (u32, u32) {
    let (w, h) = want.unwrap_or(DEFAULT_SIZE);
    match screen {
        Some((sw, sh)) if sw > 0 && sh > 0 => {
            (w.min(sw.saturating_sub(48)).max(640), h.min(sh.saturating_sub(120)).max(480))
        }
        _ => (w, h),
    }
}

/// One line to the mixer. Nobody reads it when started by hand; that's fine.
fn tell(msg: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{msg}");
    // lint-allow(drop-call-result): nobody may be reading the mixer pipe any more
    let _ = out.flush();
}

/// A message to the mixer.
fn say(m: FromWindow) {
    tell(&m.line());
}

/// The first line, which says what this window can do.
fn hello(h: Hello) {
    tell(&h.line());
}

/// Started by the mixer (input is a pipe from it), not by hand.
fn started_by_mixer() -> bool {
    // SAFETY: plain Win32 calls on this process's standard input handle.
    unsafe { GetFileType(GetStdHandle(STD_INPUT_HANDLE)) == FILE_TYPE_PIPE }
}

/// ARGB32 (big-endian) pixels as RGBA.
fn rgba(argb: &[u8]) -> Vec<u8> {
    argb.as_chunks::<4>().0.iter().flat_map(|p| [p[1], p[2], p[3], p[0]]).collect()
}

/// The primary screen in logical pixels, the unit of the window's size. The
/// manifest makes this process DPI-aware from the start, so Windows gives
/// physical pixels: at 150 % the window opened half again too tall.
fn screen() -> Option<(u32, u32)> {
    // SAFETY: plain Win32 calls without pointers.
    let (w, h, dpi) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN), GetDpiForSystem()) };
    let dpi = if dpi == 0 { 96 } else { dpi };
    (w > 0 && h > 0).then(|| (w as u32 * 96 / dpi, h as u32 * 96 / dpi))
}

enum FromMixer {
    Line(String),
    Gone,
    /// Not from the mixer: the tray icon.
    Tray(TrayAction),
}

/// The window's side of the mixer: the stdin lines, the tray icon, the
/// close button.
struct WinHost {
    owned: bool,
    hidden: bool,
    close_to_tray: bool,
    tray: Option<Tray>,
    tx: Sender<FromMixer>,
    rx: Receiver<FromMixer>,
    /// Started hidden, but the icon is not in the notification area yet.
    tray_wait: Option<Instant>,
    /// When the window last lost the focus (None: it has it, or never had).
    blurred: Option<Instant>,
    was_focused: bool,
    first_poll: bool,
}

impl Host for WinHost {
    fn started(&mut self, wake: Waker) {
        if self.owned {
            // The tray icon, on this thread (its messages come through the
            // window's message loop).
            let (tx, w) = (self.tx.clone(), wake.clone());
            match Tray::add(move |a| {
                let _ = tx.send(FromMixer::Tray(a));
                w.wake();
            }) {
                Ok(t) => self.tray = Some(t),
                Err(e) => eprintln!("bananasplit window: no tray icon: {e}"),
            }
        }
        self.tray_wait =
            (self.hidden && self.tray.as_ref().is_some_and(|t| !t.shown())).then(|| Instant::now() + TRAY_WAIT);
        hello(Hello::app(self.tray.is_some()));
        if self.owned {
            let tx = self.tx.clone();
            let spawned = std::thread::Builder::new().name("bs-window-input".into()).spawn(move || {
                for line in std::io::stdin().lock().lines() {
                    // lint-allow(swallowed-error): a broken stdin means the mixer is gone and the window quits below
                    let Ok(line) = line else { break };
                    if tx.send(FromMixer::Line(line.trim().to_string())).is_err() {
                        return;
                    }
                    wake.wake();
                }
                // The mixer quit, crashed or was ended: the window goes too.
                let _ = tx.send(FromMixer::Gone);
                wake.wake();
            });
            if spawned.is_err() {
                let _ = self.tx.send(FromMixer::Gone);
            }
        }
    }

    fn poll(&mut self, seen: &Seen) -> Vec<Cmd> {
        let mut out = Vec::new();
        if std::mem::take(&mut self.first_poll) && self.hidden && self.tray.is_none() {
            out.push(Cmd::Minimize); // started hidden, but no icon to come back from
        }
        if seen.focused {
            self.blurred = None;
        } else if self.was_focused {
            self.blurred = Some(Instant::now());
        }
        self.was_focused = seen.focused;
        while let Ok(m) = self.rx.try_recv() {
            match m {
                FromMixer::Gone => out.push(self.quit()),
                FromMixer::Tray(TrayAction::Toggle) => {
                    let in_front = seen.focused || self.blurred.is_some_and(|t| t.elapsed() < FOCUS_GRACE);
                    out.push(if seen.visible && !seen.minimized && in_front { Cmd::Hide } else { Cmd::Show });
                }
                FromMixer::Tray(TrayAction::Show) => out.push(Cmd::Show),
                FromMixer::Tray(TrayAction::Record) => say(FromWindow::Record),
                FromMixer::Tray(TrayAction::Quit) => {
                    // The mixer saves, then ends this window.
                    out.push(Cmd::Hide);
                    say(FromWindow::Quit);
                }
                FromMixer::Line(line) => match ToWindow::parse(&line) {
                    Some(ToWindow::Show(_)) => out.push(Cmd::Show),
                    Some(ToWindow::Hide) => out.push(Cmd::Hide),
                    Some(ToWindow::CloseToTray(on)) => self.close_to_tray = on,
                    Some(ToWindow::Rec(on)) => {
                        if let Some(t) = &self.tray {
                            t.set_recording(on);
                        }
                    }
                    Some(ToWindow::Quit) => out.push(self.quit()),
                    None => {}
                },
            }
        }
        if self.tray.as_ref().is_some_and(Tray::shown) {
            self.tray_wait = None;
        }
        if self.tray_wait.is_some_and(|t| Instant::now() >= t) {
            self.tray_wait = None;
            if !seen.visible {
                // No notification area after all: on the taskbar.
                out.push(Cmd::Minimize);
            }
        }
        out
    }

    fn close_requested(&mut self, _seen: &Seen) -> OnClose {
        if !self.owned {
            OnClose::Close
        } else if self.close_to_tray && self.tray.as_ref().is_some_and(Tray::shown) {
            OnClose::Hide
        } else if self.close_to_tray {
            OnClose::Minimize
        } else {
            // Quit BananaSplit: the mixer saves, then ends this window.
            say(FromWindow::Quit);
            OnClose::HideAndQuit
        }
    }

    fn resized(&mut self, w: u32, h: u32) {
        say(FromWindow::Size(w, h));
    }

    /// Bring the window to the front when Windows lets this process (the
    /// start that asked for it passes its right on); otherwise the window
    /// flashes its taskbar button. Not winit's focus: when Windows says no,
    /// that fakes an Alt key press, which lands in whatever the user is
    /// typing in (and can leave a window in menu mode).
    fn bring_to_front(&mut self, seen: &Seen) -> bool {
        // SAFETY: our own, live window handle (0 is refused by Windows).
        seen.native != 0 && unsafe { SetForegroundWindow(seen.native as HWND) } != 0
    }

    fn next_poll(&self) -> Option<Duration> {
        self.tray_wait.map(|_| Duration::from_secs(1))
    }
}

impl WinHost {
    /// The window ends: the icon goes first (out of the notification area
    /// now, or a dead one stays until the mouse passes over it).
    fn quit(&mut self) -> Cmd {
        self.tray = None;
        Cmd::Quit
    }
}

/// `bananasplit --window …`: runs until the mixer goes away or says `quit`
/// (or, when started by hand, until the window is closed).
pub fn main(args: &[String]) -> ExitCode {
    let opts = match parse_args(args) {
        Ok(o) => o,
        Err(e) => {
            hello(Hello::Fail(e.to_string()));
            return ExitCode::from(2);
        }
    };
    match run(opts) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            hello(Hello::Fail(e.to_string()));
            ExitCode::FAILURE
        }
    }
}

/// The port in `http://127.0.0.1:PORT/...`.
pub fn url_port(url: &str) -> Option<u16> {
    let rest = url.strip_prefix("http://127.0.0.1:").or_else(|| url.strip_prefix("http://localhost:"))?;
    rest.split(['/', '#', '?']).next()?.parse().ok()
}

fn run(opts: Opts) -> Result<(), String> {
    let port = url_port(&opts.url).ok_or("the desktop window only opens BananaSplit's own page")?;
    // The mixer passes the API token in the environment.
    let token = std::env::var(crate::gui::token::ENV).ok().filter(|t| crate::gui::token::valid(t)).unwrap_or_default();
    let (tx, rx) = channel();
    let host = WinHost {
        owned: started_by_mixer(),
        hidden: opts.hidden,
        close_to_tray: opts.close_to_tray,
        tray: None,
        tx,
        rx,
        tray_wait: None,
        blurred: None,
        was_focused: false,
        first_poll: true,
    };
    let options = Options {
        title: "BananaSplit".into(),
        size: fit_size(opts.size, screen()),
        min_size: (640, 480),
        hidden: opts.hidden,
        minimized: false,
        icon: Some((rgba(ICON_64), 64, 64)),
        own_menu: false,
    };
    bananasplit_ui::host::run_hosted(bananasplit_ui::net::Conn { port, token }, options, Box::new(host))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_args() {
        let a = |v: &[&str]| parse_args(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let o =
            a(&["http://127.0.0.1:8790/", "--hidden", "--close-to-tray", "0", "--size", "1300x700", "--token", "x"])
                .unwrap();
        assert_eq!(
            o,
            Opts { url: "http://127.0.0.1:8790/".into(), hidden: true, close_to_tray: false, size: Some((1300, 700)) }
        );
        let o = a(&["http://127.0.0.1:8790/"]).unwrap();
        assert!(!o.hidden && o.close_to_tray && o.size.is_none());
        assert!(a(&["https://example.com/"]).is_err());
        assert!(a(&[]).is_err());
        assert!(a(&["http://127.0.0.1:1/", "--size", "big"]).is_err());
        assert!(a(&["http://127.0.0.1:1/", "--colour", "red"]).is_err());
        assert_eq!(a(&["http://127.0.0.1:1/", "--size", "10x10"]).unwrap().size, Some((640, 480)));
    }

    #[test]
    fn window_size_fits_the_screen() {
        assert_eq!(fit_size(None, Some((2560, 1440))), (1200, 800));
        assert_eq!(fit_size(None, Some((1366, 768))), (1200, 648));
        assert_eq!(fit_size(Some((1600, 900)), Some((1280, 720))), (1232, 600));
        assert_eq!(fit_size(Some((1600, 900)), None), (1600, 900));
        assert_eq!(fit_size(None, Some((640, 480))), (640, 480));
    }

    #[test]
    fn icons_are_square_argb() {
        assert_eq!(ICON_64.len(), 64 * 64 * 4);
        assert_eq!(rgba(&[1, 2, 3, 4, 5, 6, 7, 8]), [2, 3, 4, 1, 6, 7, 8, 5]);
    }

    #[test]
    fn the_port_is_read_from_the_url() {
        assert_eq!(url_port("http://127.0.0.1:8790/"), Some(8790));
        assert_eq!(url_port("http://localhost:18795/#t=x"), Some(18795));
        assert_eq!(url_port("http://127.0.0.1:8790"), Some(8790));
        assert_eq!(url_port("https://example.com/"), None);
        assert_eq!(url_port("http://127.0.0.1:x/"), None);
    }
}
