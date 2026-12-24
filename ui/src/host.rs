//! The window inside an app: what the app around it (the Windows window
//! process, the macOS app) asks of it and hears from it. The app implements
//! [`Host`]; [`run_hosted`] runs the window with it.
//!
//! It is the same contract the web-view windows had (`gui/winmsg.rs`):
//! show, hide, quit; the close button (hide in the tray, minimize, or quit);
//! the size the user leaves the window at.

use crate::net::{Conn, Link};
use crate::view::Mixer;
use eframe::egui::{self, ViewportCommand};
use std::time::{Duration, Instant};

/// What the app asks of the window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cmd {
    /// Bring it up (visible, not minimized, in front if the system lets it).
    Show,
    /// Out of sight.
    Hide,
    /// On the taskbar or in the Dock, minimized.
    Minimize,
    /// End the window (the app's event loop ends with it).
    Quit,
}

/// What the close button does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OnClose {
    /// Hide the window (in the tray or the menu bar).
    Hide,
    /// Minimize it (no tray to hide it in).
    Minimize,
    /// Hide it; the app quits (the window ends with a [`Cmd::Quit`] later).
    HideAndQuit,
    /// End the window now.
    Close,
}

/// The window as the app sees it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Seen {
    /// Shown (not hidden in the tray).
    pub visible: bool,
    /// Minimized, not hidden in the tray (see `visible`).
    pub minimized: bool,
    /// It has the keyboard.
    pub focused: bool,
    /// The native window: an `HWND` on Windows (0 elsewhere or not known).
    pub native: isize,
}

impl Seen {
    /// The native window handle, when it is known (not 0).
    #[must_use]
    pub fn handle(&self) -> Option<isize> {
        (self.native != 0).then_some(self.native)
    }
}

/// Wakes the window from any thread: it then asks [`Host::poll`] again.
#[derive(Clone)]
pub struct Waker(egui::Context);

impl Waker {
    /// Have the window look at the app's news.
    pub fn wake(&self) {
        self.0.request_repaint();
    }
}

/// The app around the window. Every method runs on the window's thread.
pub trait Host {
    /// The window's event loop runs: make what lives on its thread (a tray
    /// icon) and start what talks to it. `wake` makes it call `poll`.
    fn started(&mut self, wake: Waker);
    /// What to do now. Called on every pass, also while the window is hidden.
    fn poll(&mut self, seen: &Seen) -> Vec<Cmd>;
    /// The close button was pressed.
    fn close_requested(&mut self, seen: &Seen) -> OnClose;
    /// The user left the window at this size (logical pixels).
    fn resized(&mut self, w: u32, h: u32);
    /// Bring the shown window to the front; false if the system did not let
    /// it (the window then asks for attention instead).
    fn bring_to_front(&mut self, _seen: &Seen) -> bool {
        false
    }
    /// The longest the window may sleep before `poll` (a timer of the app's).
    fn next_poll(&self) -> Option<Duration> {
        None
    }
    /// The window system brings a shown window to the front itself (macOS:
    /// the app is activated); `bring_to_front` is then not asked.
    fn system_focus(&self) -> bool {
        false
    }
    /// The app is ending (macOS: Quit from the Dock, logging out): the last
    /// moment to let the mixer save.
    fn exiting(&mut self) {}
}

/// How the window starts.
pub struct Options {
    /// The window title, as the OS shows it.
    pub title: String,
    /// The size to open with (logical pixels).
    pub size: (u32, u32),
    /// The smallest size.
    pub min_size: (u32, u32),
    /// Started in the background: hidden (with a tray to come back from).
    pub hidden: bool,
    /// Started minimized (in the background, with no tray).
    pub minimized: bool,
    /// The window's icon: RGBA pixels, width, height.
    pub icon: Option<(Vec<u8>, u32, u32)>,
    /// macOS: the app makes its own menu bar (winit's default one is left out).
    pub own_menu: bool,
}

/// The window's size as the system sees it (what `with_inner_size` takes on
/// the next start): egui reports it in points, which shrink and grow with the
/// zoom (at 50 % a window shows twice as many points as it is wide).
fn logical_size(r: egui::Rect, zoom: f32) -> (u32, u32) {
    ((r.width() * zoom).round() as u32, (r.height() * zoom).round() as u32)
}

/// Report the size once it stops changing.
const SIZE_SETTLE: Duration = Duration::from_millis(500);

/// The window's default size (logical pixels), within the screen.
const DEFAULT_SIZE: (u32, u32) = (1200, 800);

/// The size to open with: the remembered or default one, within the screen
/// (logical pixels), leaving room for the taskbar or the menu bar and the
/// Dock, and the title bar.
#[must_use]
pub fn fit_size(want: Option<(u32, u32)>, screen: Option<(u32, u32)>) -> (u32, u32) {
    let (w, h) = want.unwrap_or(DEFAULT_SIZE);
    match screen {
        Some((sw, sh)) if sw > 0 && sh > 0 => {
            (w.min(sw.saturating_sub(48)).max(640), h.min(sh.saturating_sub(120)).max(480))
        }
        _ => (w, h),
    }
}

/// ARGB32 (big-endian) pixels, as the apps keep their icons, as RGBA.
#[must_use]
pub fn rgba(argb: &[u8]) -> Vec<u8> {
    argb.as_chunks::<4>().0.iter().flat_map(|p| [p[1], p[2], p[3], p[0]]).collect()
}

struct HostedApp {
    link: Link,
    mixer: Mixer,
    host: Box<dyn Host>,
    started: bool,
    /// Passes run (the first few re-assert a hidden start: eframe shows the
    /// window after its first frame).
    passes: u32,
    start_hidden: bool,
    start_minimized: bool,
    visible: bool,
    quitting: bool,
    /// Bring the window to the front once it is shown.
    to_front: bool,
    size: Option<(u32, u32)>,
    resized_at: Option<Instant>,
    told: Option<(u32, u32)>,
}

impl HostedApp {
    fn seen(&self, ctx: &egui::Context, frame: &eframe::Frame) -> Seen {
        let (minimized, focused) =
            ctx.input(|i| (i.viewport().minimized.unwrap_or(false), i.viewport().focused.unwrap_or(false)));
        Seen { visible: self.visible, minimized, focused, native: native_handle(frame) }
    }

    fn apply(&mut self, ctx: &egui::Context, c: Cmd) {
        match c {
            Cmd::Show => {
                self.start_hidden = false;
                self.start_minimized = false;
                ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                self.visible = true;
                self.to_front = true;
                ctx.request_repaint();
            }
            Cmd::Hide => {
                ctx.send_viewport_cmd(ViewportCommand::Visible(false));
                self.visible = false;
            }
            Cmd::Minimize => {
                self.start_hidden = false;
                ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                self.visible = true;
            }
            Cmd::Quit => {
                self.quitting = true;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
    }
}

impl eframe::App for HostedApp {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if !self.started {
            self.started = true;
            self.host.started(Waker(ctx.clone()));
        }
        self.passes = self.passes.saturating_add(1);
        if self.passes <= 3 {
            if self.start_hidden {
                ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            } else if self.start_minimized {
                ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
            }
            ctx.request_repaint();
        }
        let seen = self.seen(ctx, frame);
        for c in self.host.poll(&seen) {
            self.apply(ctx, c);
        }
        if self.to_front && self.passes > 3 && self.visible {
            self.to_front = false;
            let seen = self.seen(ctx, frame);
            if self.host.system_focus() {
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            } else if !self.host.bring_to_front(&seen) {
                ctx.send_viewport_cmd(ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
            }
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting {
            let seen = self.seen(ctx, frame);
            self.report_size(/* now = */ true);
            match self.host.close_requested(&seen) {
                OnClose::Hide => {
                    ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                    self.apply(ctx, Cmd::Hide);
                }
                OnClose::Minimize => {
                    ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                }
                OnClose::HideAndQuit => {
                    ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                    self.apply(ctx, Cmd::Hide);
                }
                OnClose::Close => self.quitting = true,
            }
        }
        // the size the user leaves it at
        // read before `input`: a call on `ctx` inside its closure would wait
        // for the lock the closure holds
        let zoom = ctx.zoom_factor();
        // (a full-screen window's size, as on a Mac's green button, is not
        // the normal size either)
        let (size, not_normal) = ctx.input(|i| {
            let v = i.viewport();
            let flag = |f: Option<bool>| f.unwrap_or(false);
            (v.inner_rect.map(|r| logical_size(r, zoom)), flag(v.minimized) || flag(v.maximized) || flag(v.fullscreen))
        });
        if let Some(sz) = size.filter(|s| s.0 > 0 && s.1 > 0 && !not_normal) {
            if self.told.is_none() {
                self.told = Some(sz); // the size it opened with is not the user's choice
            }
            if self.size != Some(sz) {
                self.size = Some(sz);
                self.resized_at = Some(Instant::now());
            }
        }
        if let Some(t) = self.resized_at {
            if t.elapsed() >= SIZE_SETTLE {
                self.resized_at = None;
                self.report_size(/* now = */ false);
            } else {
                ctx.request_repaint_after(SIZE_SETTLE);
            }
        }
        if let Some(d) = self.host.next_poll() {
            ctx.request_repaint_after(d);
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.host.exiting();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        crate::draw(ui, &self.link, &mut self.mixer);
    }
}

impl HostedApp {
    fn report_size(&mut self, now: bool) {
        if !self.visible || (self.resized_at.is_some() && !now) {
            return;
        }
        if let Some(sz) = self.size
            && self.told != Some(sz)
        {
            self.told = Some(sz);
            self.host.resized(sz.0, sz.1);
        }
    }
}

/// The native window handle: an `HWND` on Windows.
fn native_handle(frame: &eframe::Frame) -> isize {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match frame.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(),
        _ => 0,
    }
}

/// Run the window inside an app until it ends ([`Cmd::Quit`] or
/// [`OnClose::Close`]). The window draws with wgpu, or OpenGL where wgpu
/// finds no graphics adapter.
pub fn run_hosted(conn: Conn, opts: Options, host: Box<dyn Host>) -> Result<(), String> {
    let mut host = Some(host);
    let mut first_error = None;
    for renderer in [eframe::Renderer::Wgpu, eframe::Renderer::Glow] {
        let mut vp = egui::ViewportBuilder::default()
            .with_title(&opts.title)
            .with_app_id("bananasplit")
            .with_inner_size([opts.size.0 as f32, opts.size.1 as f32])
            .with_min_inner_size([opts.min_size.0 as f32, opts.min_size.1 as f32]);
        if let Some((rgba, w, h)) = &opts.icon {
            vp = vp.with_icon(egui::IconData { rgba: rgba.clone(), width: *w, height: *h });
        }
        let mut options = eframe::NativeOptions { viewport: vp, renderer, ..Default::default() };
        options.event_loop_builder = event_loop_hook(opts.hidden, opts.own_menu);
        let conn = conn.clone();
        let (hidden, minimized) = (opts.hidden, opts.minimized);
        let slot = &mut host;
        let r = eframe::run_native(
            &opts.title,
            options,
            Box::new(move |cc| {
                crate::setup(&cc.egui_ctx);
                let ctx = cc.egui_ctx.clone();
                let link = Link::start(conn, move || ctx.request_repaint());
                let host = slot.take().ok_or("the window was started twice")?;
                Ok(Box::new(HostedApp {
                    link,
                    mixer: Mixer::default(),
                    host,
                    started: false,
                    passes: 0,
                    start_hidden: hidden,
                    start_minimized: minimized,
                    visible: !hidden,
                    quitting: false,
                    to_front: !hidden && !minimized,
                    size: None,
                    resized_at: None,
                    told: None,
                }))
            }),
        );
        match r {
            Ok(()) => return Ok(()),
            // the host went into an app that started: it does not come back
            Err(e) if host.is_none() => return Err(format!("the window failed: {e}")),
            Err(e) => {
                first_error.get_or_insert_with(|| e.to_string());
            }
        }
    }
    Err(format!("could not open the window: {}", first_error.unwrap_or_default()))
}

/// macOS: started in the background, the app has no Dock icon and leaves the
/// keyboard to the app in front; with a menu bar of the app's own, winit's
/// default one is left out.
#[cfg(target_os = "macos")]
fn event_loop_hook(hidden: bool, own_menu: bool) -> Option<eframe::EventLoopBuilderHook> {
    use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
    Some(Box::new(move |b| {
        b.with_activation_policy(if hidden { ActivationPolicy::Accessory } else { ActivationPolicy::Regular });
        b.with_activate_ignoring_other_apps(!hidden);
        if own_menu {
            b.with_default_menu(false);
        }
    }))
}

#[cfg(not(target_os = "macos"))]
fn event_loop_hook(_hidden: bool, _own_menu: bool) -> Option<eframe::EventLoopBuilderHook> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_window_handle_is_none() {
        assert_eq!(Seen::default().handle(), None);
        assert_eq!(Seen { native: 42, ..Seen::default() }.handle(), Some(42));
    }

    #[test]
    fn window_size_fits_the_screen() {
        assert_eq!(fit_size(None, Some((2560, 1440))), (1200, 800));
        assert_eq!(fit_size(None, Some((1366, 768))), (1200, 648));
        assert_eq!(fit_size(None, Some((1440, 900))), (1200, 780));
        assert_eq!(fit_size(Some((1600, 900)), Some((1280, 720))), (1232, 600));
        assert_eq!(fit_size(Some((1600, 900)), None), (1600, 900));
        assert_eq!(fit_size(None, Some((640, 480))), (640, 480));
    }

    #[test]
    fn argb_icons_turn_into_rgba() {
        assert_eq!(rgba(&[1, 2, 3, 4, 5, 6, 7, 8]), [2, 3, 4, 1, 6, 7, 8, 5]);
    }

    #[test]
    fn the_saved_size_does_not_follow_the_zoom() {
        let r = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(2000.0, 1000.0));
        assert_eq!(logical_size(r, 0.5), (1000, 500), "zoomed to 50 %: half as many pixels as points");
        assert_eq!(logical_size(r, 1.0), (2000, 1000));
        let r = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1239.67, 826.45));
        assert_eq!(logical_size(r, 0.968), (1200, 800), "the 1200x800 default under the fit zoom");
    }
}
