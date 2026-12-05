//! BananaSplit's native window: the mixer drawn with egui instead of
//! the HTML page in a web view.
//!
//! It is a client of the app's own server on 127.0.0.1, like the page: the
//! state comes from `GET /api/events`, every change is a `POST /api/cmd`
//! (docs/api.md). So the mixer, its API, the touch deck and MIDI stay as they
//! are; only what draws the window changes.
//!
//! * [`state`]: the state JSON, typed.
//! * [`net`]: the two connections (events in, commands out).
//! * [`view`]: the drawing, testable without a window (`tests/shots.rs`).
//! * [`menus`]: the channel, scene and main menus, renaming, the folder.
//! * [`editors`]: the EQ and the clean-up and dynamics editors.
//! * [`dialogs`]: VBAN, MIDI, listening, updates, virtual cables.
//! * [`host`]: the window inside an app (the Windows window process, the
//!   macOS app): show, hide, the close button, the size, a tray.

pub mod dialogs;
pub mod editors;
pub mod fonts;
pub mod host;
pub mod menus;
pub mod net;
pub mod state;
pub mod view;

use eframe::egui;
use net::{Conn, Link};

/// The window's app: the connection and the view's memory.
pub struct App {
    link: Link,
    mixer: view::Mixer,
}

impl Sink for Link {
    fn send(&self, key: &str, fields: &[(&str, &str)]) {
        Link::send(self, key, fields);
    }

    fn fetch(&self, path: &str) {
        Link::fetch(self, path);
    }

    fn got(&self, path: &str) -> Option<Result<String, String>> {
        Link::got(self, path)
    }
}

pub use view::Sink;

/// Draw the mixer from the newest state the link has; shared by the plain
/// window ([`App`]) and the hosted one (`host`).
pub(crate) fn draw(ui: &mut egui::Ui, link: &Link, mixer: &mut view::Mixer) {
    let (state, online, note) = {
        let mut g = link.shared.lock().unwrap_or_else(|e| e.into_inner());
        let (note, left) = g.note_at(std::time::Instant::now());
        if let Some(d) = left {
            ui.ctx().request_repaint_after(d);
        }
        (g.state.clone(), g.online, note)
    };
    mixer.show(ui, state.as_ref(), online, note.as_deref(), link);
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        draw(ui, &self.link, &mut self.mixer);
    }
}

/// Get a context ready for the window: the system's fonts, the dark theme,
/// the mixer's colours for selected controls.
pub fn setup(ctx: &egui::Context) {
    fonts::install(ctx);
    ctx.set_theme(egui::Theme::Dark);
    ctx.style_mut_of(egui::Theme::Dark, |s| {
        let v = &mut s.visuals;
        v.selection.bg_fill = view::col::GREEN.gamma_multiply(0.8);
        v.selection.stroke.color = view::col::BG;
        v.widgets.inactive.weak_bg_fill = view::col::BTN;
        v.widgets.inactive.bg_fill = view::col::BTN;
        v.window_fill = view::col::CARD;
        v.panel_fill = view::col::BG;
        v.extreme_bg_color = view::col::WELL;
    });
}

/// Open the window and run it until it is closed. `title` is the window's
/// title; the mixer is reached through `conn`.
pub fn run(conn: Conn, title: &str) -> Result<(), String> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(title)
            .with_inner_size([1600.0, 900.0])
            .with_min_inner_size([1100.0, 700.0]),
        ..Default::default()
    };
    eframe::run_native(
        title,
        options,
        Box::new(move |cc| {
            setup(&cc.egui_ctx);
            let ctx = cc.egui_ctx.clone();
            let link = Link::start(conn, move || ctx.request_repaint());
            Ok(Box::new(App { link, mixer: view::Mixer::default() }))
        }),
    )
    // lint-allow(flattened-error): the String is the crate's error type and shown to the user
    .map_err(|e| format!("could not open the window: {e}"))
}
