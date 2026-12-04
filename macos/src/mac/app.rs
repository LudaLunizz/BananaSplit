//! The app: its window (BananaSplit's own, drawn by the `ui` crate: no web
//! view) and its menu bar icon, on the main thread, as AppKit wants. The
//! mixer runs on a thread of its own (`main.rs`) and drives this through a
//! [`Ui`] handle: what the window processes of the Linux and Windows
//! versions get on their input (show, hide, close to the tray, recording,
//! quit). Here → mixer: [`FromUi`].
//!
//! With its window shown BananaSplit is an ordinary app, with a Dock icon
//! and a menu bar. Closed (with "Closing the window keeps it running" on,
//! the default) it keeps running as a menu bar icon only, until Quit: in
//! its menu, Cmd+Q, the window's Quit, or the Dock's Quit. Started in the
//! background (`--no-open`, at login) only the icon shows.

use crate::gui::{FromWindow, ToWindow, token};
use bananasplit_ui::host::{Cmd, Host, OnClose, Options, Seen, Waker};
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering::SeqCst};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};
use tray_icon::menu::accelerator::{Accelerator, Code, Modifiers};
use tray_icon::menu::{AboutMetadata, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder, TrayIconEvent};

/// The window's default size (logical pixels), within the screen.
const DEFAULT_SIZE: (u32, u32) = (1200, 800);
/// How long a quit from macOS (log out, the Dock's Quit) waits for the
/// mixer to save and stop.
const QUIT_WAIT: Duration = Duration::from_secs(5);
/// The menu bar icon (the Linux tray pixmaps: ARGB32, big-endian).
const ICON_IDLE: &[u8] = include_bytes!("../../assets/tray/idle-64.argb");
const ICON_REC: &[u8] = include_bytes!("../../assets/tray/rec-64.argb");

const MENU_SHOW: &str = "bs-show";
const MENU_RECORD: &str = "bs-record";
const MENU_QUIT: &str = "bs-quit";

/// What the window should look like when it is made.
pub struct StartOpts {
    pub url: String,
    /// Started in the background: only the menu bar icon shows.
    pub hidden: bool,
    pub close_to_tray: bool,
    pub size: Option<(u32, u32)>,
}

/// Mixer (or a menu) → the app.
pub enum ToUi {
    /// Make the window (and show it, unless hidden).
    Start(StartOpts),
    /// What the mixer says to a window on every system (`gui::ToWindow`; here
    /// the app is the window, and ends with `Exit`, so `Quit` is not used).
    Window(ToWindow),
    /// The mixer has finished: end the app with this code.
    Exit(i32),
    /// A menu item was chosen (its id).
    Menu(String),
}

/// The app → the mixer.
#[derive(Debug, PartialEq)]
pub enum FromUi {
    /// What a window says to the mixer on every system (`gui::FromWindow`):
    /// quit (the window was closed with "Closing the window keeps it running"
    /// off, or Quit was chosen), record (the menu bar icon's menu), the size
    /// the user left the window at.
    Window(FromWindow),
    /// The menu bar icon could not be made (closing the window quits).
    NoTray,
    /// The window could not be made: why.
    NoWindow(String),
}

/// Wakes the window when the mixer sent something (set once it runs).
type WakeSlot = Arc<Mutex<Option<Waker>>>;

/// The mixer's end of the app.
pub struct Ui {
    tx: mpsc::Sender<ToUi>,
    wake: WakeSlot,
    rx: mpsc::Receiver<FromUi>,
}

impl Ui {
    pub fn send(&self, m: ToUi) {
        let _ = self.tx.send(m);
        if let Some(w) = self.wake.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            w.wake();
        }
    }

    pub fn poll(&self) -> Vec<FromUi> {
        self.rx.try_iter().collect()
    }
}

/// The app's end, until it runs: what the mixer sends, and a way for the
/// menus to send too.
pub struct AppLoop {
    rx: mpsc::Receiver<ToUi>,
    tx: mpsc::Sender<ToUi>,
    wake: WakeSlot,
}

/// The app's channels (made on the main thread before the mixer starts),
/// the mixer's handle, and the app's end of the channel back. (`hidden`:
/// started in the background; the window learns it from `Start`.)
pub fn event_loop(_hidden: bool) -> (AppLoop, Ui, mpsc::Sender<FromUi>) {
    let (tx, rx) = mpsc::channel();
    let (back_tx, back_rx) = mpsc::channel();
    let wake: WakeSlot = Arc::new(Mutex::new(None));
    let ui = Ui { tx: tx.clone(), wake: wake.clone(), rx: back_rx };
    (AppLoop { rx, tx, wake }, ui, back_tx)
}

/// The size to open with: the remembered or default one, within the screen
/// (leaving room for the menu bar, the Dock and the title bar).
pub fn fit_size(want: Option<(u32, u32)>, screen: Option<(u32, u32)>) -> (u32, u32) {
    let (w, h) = want.unwrap_or(DEFAULT_SIZE);
    match screen {
        Some((sw, sh)) if sw > 0 && sh > 0 => {
            (w.min(sw.saturating_sub(48)).max(640), h.min(sh.saturating_sub(120)).max(480))
        }
        _ => (w, h),
    }
}

/// ARGB32 (big-endian) pixels as RGBA.
pub fn rgba(argb: &[u8]) -> Vec<u8> {
    argb.as_chunks::<4>().0.iter().flat_map(|p| [p[1], p[2], p[3], p[0]]).collect()
}

fn icon(argb: &[u8]) -> Option<Icon> {
    Icon::from_rgba(rgba(argb), 64, 64).ok()
}

/// The menu bar: the app menu and Window (returned too: it becomes the
/// app's Window menu once the menu bar is the app's). No Edit menu: the
/// window reads Cmd+C, Cmd+V ... itself.
fn app_menu() -> Result<(Menu, Submenu), String> {
    let e = |e: tray_icon::menu::Error| format!("menu: {e}");
    let about = AboutMetadata {
        name: Some("BananaSplit".into()),
        version: Some(crate::update::VERSION.into()),
        ..Default::default()
    };
    let quit =
        MenuItem::with_id(MENU_QUIT, "Quit BananaSplit", true, Some(Accelerator::new(Modifiers::META, Code::KeyQ)));
    let app = Submenu::with_items(
        "BananaSplit",
        true,
        &[
            &PredefinedMenuItem::about(None, Some(about)),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::hide(None),
            &PredefinedMenuItem::hide_others(None),
            &PredefinedMenuItem::show_all(None),
            &PredefinedMenuItem::separator(),
            &quit,
        ],
    )
    .map_err(e)?;
    let window = Submenu::with_items(
        "Window",
        true,
        &[&PredefinedMenuItem::minimize(None), &PredefinedMenuItem::close_window(None)],
    )
    .map_err(e)?;
    let menu = Menu::with_items(&[&app, &window]).map_err(e)?;
    Ok((menu, window))
}

/// The menu bar icon and the item that says what Record does.
fn tray() -> Result<(TrayIcon, MenuItem), String> {
    let e = |e: tray_icon::menu::Error| format!("menu: {e}");
    let record = MenuItem::with_id(MENU_RECORD, "Start recording", true, None);
    let menu = Menu::with_items(&[
        &MenuItem::with_id(MENU_SHOW, "Show BananaSplit", true, None),
        &record,
        &PredefinedMenuItem::separator(),
        &MenuItem::with_id(MENU_QUIT, "Quit BananaSplit", true, None),
    ])
    .map_err(e)?;
    let mut b = TrayIconBuilder::new().with_menu(Box::new(menu)).with_tooltip("BananaSplit");
    if let Some(i) = icon(ICON_IDLE) {
        b = b.with_icon(i);
    }
    // lint-allow(flattened-error): the text is shown to the user and String is this function's error type
    let t = b.build().map_err(|e| format!("menu bar icon: {e}"))?;
    Ok((t, record))
}

/// With its window shown BananaSplit is an app in the Dock; hidden, a menu
/// bar icon only.
fn set_in_dock(on: bool) {
    if let Some(mtm) = MainThreadMarker::new() {
        let policy = if on { NSApplicationActivationPolicy::Regular } else { NSApplicationActivationPolicy::Accessory };
        NSApplication::sharedApplication(mtm).setActivationPolicy(policy);
    }
}

/// The app's side of the window: the mixer's messages, the menus, the menu
/// bar icon.
struct MacHost {
    rx: mpsc::Receiver<ToUi>,
    tx_menu: mpsc::Sender<ToUi>,
    wake: WakeSlot,
    back: mpsc::Sender<FromUi>,
    hidden: bool,
    close_to_tray: bool,
    recording: bool,
    icon_menu: Option<(TrayIcon, MenuItem)>,
    /// kept alive: the menu bar's items live as long as this
    menus: Option<Menu>,
    exit_code: Arc<AtomicI32>,
    mixer_done: Arc<AtomicBool>,
}

impl MacHost {
    fn set_recording(&mut self, on: bool) {
        if on != self.recording {
            self.recording = on;
            if let Some((t, item)) = &self.icon_menu {
                let _ = t.set_icon(icon(if on { ICON_REC } else { ICON_IDLE }));
                let _ = t.set_tooltip(Some(if on { "BananaSplit (recording)" } else { "BananaSplit" }));
                item.set_text(if on { "Stop recording" } else { "Start recording" });
            }
        }
    }

    fn show(out: &mut Vec<Cmd>) {
        set_in_dock(/* on = */ true);
        out.push(Cmd::Show);
    }

    fn hide(out: &mut Vec<Cmd>) {
        out.push(Cmd::Hide);
        set_in_dock(/* on = */ false);
    }
}

impl Host for MacHost {
    fn started(&mut self, wake: Waker) {
        *self.wake.lock().unwrap_or_else(|e| e.into_inner()) = Some(wake.clone());
        // Menus and the icon tell the window (it wakes up for them).
        let (tx, w) = (self.tx_menu.clone(), wake);
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e: MenuEvent| {
            let _ = tx.send(ToUi::Menu(e.id.0));
            w.wake();
        })));
        // The icon's own clicks are not used (its menu opens on a click), so
        // they are dropped instead of piling up.
        TrayIconEvent::set_event_handler(Some(|_| {}));
        match app_menu() {
            Ok((m, window)) => {
                m.init_for_nsapp();
                // (muda finds it in the app's menu bar, so only now)
                window.set_as_windows_menu_for_nsapp();
                self.menus = Some(m);
            }
            Err(e) => eprintln!("bananasplit: {e}"),
        }
        match tray() {
            Ok(t) => self.icon_menu = Some(t),
            Err(e) => {
                eprintln!("bananasplit: {e}");
                let _ = self.back.send(FromUi::NoTray);
            }
        }
        let rec = std::mem::take(&mut self.recording);
        self.set_recording(rec);
        set_in_dock(!self.hidden || self.icon_menu.is_none());
    }

    fn poll(&mut self, _seen: &Seen) -> Vec<Cmd> {
        let mut out = Vec::new();
        if std::mem::take(&mut self.hidden) && self.icon_menu.is_none() {
            // Hidden only with an icon to come back from.
            Self::show(&mut out);
        }
        while let Ok(m) = self.rx.try_recv() {
            match m {
                ToUi::Start(o) => {
                    self.close_to_tray = o.close_to_tray;
                    if !o.hidden {
                        Self::show(&mut out);
                    }
                }
                ToUi::Window(ToWindow::Show(_)) => Self::show(&mut out),
                ToUi::Window(ToWindow::Hide) => Self::hide(&mut out),
                ToUi::Window(ToWindow::CloseToTray(on)) => self.close_to_tray = on,
                ToUi::Window(ToWindow::Rec(on)) => self.set_recording(on),
                // (The mixer ends this app with `Exit`, after it has saved.)
                ToUi::Window(ToWindow::Quit) => {}
                ToUi::Exit(code) => {
                    self.exit_code.store(code, SeqCst);
                    self.icon_menu = None;
                    out.push(Cmd::Quit);
                }
                ToUi::Menu(id) => match id.as_str() {
                    MENU_SHOW => Self::show(&mut out),
                    MENU_RECORD => {
                        let _ = self.back.send(FromUi::Window(FromWindow::Record));
                    }
                    MENU_QUIT => {
                        // The mixer saves, then ends the app.
                        Self::hide(&mut out);
                        let _ = self.back.send(FromUi::Window(FromWindow::Quit));
                    }
                    _ => {}
                },
            }
        }
        out
    }

    fn close_requested(&mut self, _seen: &Seen) -> OnClose {
        if !self.close_to_tray || self.icon_menu.is_none() {
            // Quit BananaSplit: the mixer saves, then ends the app.
            let _ = self.back.send(FromUi::Window(FromWindow::Quit));
            set_in_dock(/* on = */ false);
            OnClose::HideAndQuit
        } else {
            set_in_dock(/* on = */ false);
            OnClose::Hide
        }
    }

    fn resized(&mut self, w: u32, h: u32) {
        let _ = self.back.send(FromUi::Window(FromWindow::Size(w, h)));
    }

    fn system_focus(&self) -> bool {
        true
    }

    /// macOS ends the app (log out, the Dock's Quit) or the mixer did: the
    /// mixer saves and stops first.
    fn exiting(&mut self) {
        crate::sys::QUIT.store(true, SeqCst);
        let t0 = Instant::now();
        while !self.mixer_done.load(SeqCst) && t0.elapsed() < QUIT_WAIT {
            std::thread::sleep(Duration::from_millis(20));
        }
        self.icon_menu = None;
        self.menus = None;
    }
}

/// Run the app until the mixer says Exit, or macOS ends it (log out, the
/// Dock's Quit): then the mixer is asked to quit and given time to save.
/// `mixer_done` is set when the mixer has saved and stopped.
pub fn run(app: AppLoop, tx: mpsc::Sender<FromUi>, mixer_done: Arc<AtomicBool>) -> ! {
    // The mixer sends Start as soon as its server runs (hidden when started
    // in the background), or Exit if it could not start.
    let mut early_rec = false;
    let start = loop {
        match app.rx.recv() {
            Ok(ToUi::Start(o)) => break o,
            Ok(ToUi::Exit(code)) => std::process::exit(code),
            Ok(ToUi::Window(ToWindow::Rec(on))) => early_rec = on,
            Ok(_) => {}
            Err(_) => std::process::exit(1),
        }
    };
    let (base, tok) = token::split_fragment(&start.url);
    let port = base
        .strip_prefix("http://127.0.0.1:")
        .and_then(|r| r.split('/').next())
        .and_then(|p| p.parse::<u16>().ok())
        .unwrap_or(0);
    let conn = bananasplit_ui::net::Conn { port, token: tok.unwrap_or("").to_string() };
    let exit_code = Arc::new(AtomicI32::new(0));
    let hidden = start.hidden;
    let options = Options {
        title: "BananaSplit".into(),
        size: fit_size(start.size, None),
        min_size: (640, 480),
        hidden,
        minimized: false,
        icon: None, // the app bundle's icon
        own_menu: true,
    };
    let host = MacHost {
        rx: app.rx,
        tx_menu: app.tx,
        wake: app.wake,
        back: tx.clone(),
        hidden,
        close_to_tray: start.close_to_tray,
        recording: early_rec,
        icon_menu: None,
        menus: None,
        exit_code: exit_code.clone(),
        mixer_done: mixer_done.clone(),
    };
    if let Err(e) = bananasplit_ui::host::run_hosted(conn, options, Box::new(host)) {
        // No window: the mixer runs on and opens its page in the browser; the
        // app waits for it to finish.
        let _ = tx.send(FromUi::NoWindow(e));
        while !mixer_done.load(SeqCst) {
            std::thread::sleep(Duration::from_millis(100));
        }
        std::process::exit(exit_code.load(SeqCst));
    }
    // The window ended: the mixer said Exit, or macOS ends the app.
    crate::sys::QUIT.store(true, SeqCst);
    let t0 = Instant::now();
    while !mixer_done.load(SeqCst) && t0.elapsed() < QUIT_WAIT {
        std::thread::sleep(Duration::from_millis(20));
    }
    std::process::exit(exit_code.load(SeqCst))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_size_fits_the_screen() {
        assert_eq!(fit_size(None, Some((2560, 1440))), (1200, 800));
        assert_eq!(fit_size(None, Some((1440, 900))), (1200, 780));
        assert_eq!(fit_size(Some((1600, 900)), Some((1280, 800))), (1232, 680));
        assert_eq!(fit_size(Some((1600, 900)), None), (1600, 900));
        assert_eq!(fit_size(None, Some((640, 480))), (640, 480));
    }

    #[test]
    fn icons_are_square_argb() {
        assert_eq!(ICON_IDLE.len(), 64 * 64 * 4);
        assert_eq!(ICON_REC.len(), 64 * 64 * 4);
        assert_eq!(rgba(&[1, 2, 3, 4, 5, 6, 7, 8]), [2, 3, 4, 1, 6, 7, 8, 5]);
        assert!(icon(ICON_IDLE).is_some() && icon(ICON_REC).is_some());
    }
}
