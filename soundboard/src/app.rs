//! The window: the pad grid, the pad editor, the outputs and the
//! "Set up in BananaSplit" button.

use crate::board::{self, Board, MAX_DB, MAX_OUTPUTS, MIN_DB, Output, Pad, Retrigger};
use crate::bsapi;
use crate::decode::{self, Clip, Via};
use crate::look;
use crate::mix::Player;
use crate::send::Sender;
use crate::trigger::{self, Edit, Hotkeys, Midi, Shared, lock};
use eframe::egui::{self, CornerRadius, Sense, Stroke, StrokeKind, Vec2};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, Sender as Tx, channel};
use std::time::{Duration, Instant};

/// Most files one "Add folder" adds.
pub const MAX_FOLDER_FILES: usize = 500;
/// Most memory the board's decoded sounds may take together (2 GiB, about
/// 90 minutes of sound).
pub const MEMORY_BUDGET: usize = 2 << 30;
/// Files decoded at the same time.
pub const DECODERS: usize = 4;

/// How a pad's file is doing.
#[derive(Clone, PartialEq)]
enum Status {
    Loading,
    Ready { secs: f32, via: Via, bytes: usize },
    Failed(String),
}

/// What a background job sends back.
enum Msg {
    Loaded { id: u64, path: PathBuf, result: Result<Arc<Clip>, String> },
    Picked { purpose: Pick, paths: Vec<PathBuf> },
    SetUp(Result<Vec<String>, String>),
}

#[derive(Clone, Copy, PartialEq)]
enum Pick {
    AddFiles,
    AddFolder,
    Replace(u64),
}

/// The window's state: the saved `board` and the live parts that act on it (loading queue, VBAN sender, MIDI, hotkeys).
pub struct App {
    board: Board,
    /// A stable id per pad (same order as `board.pads`), so a file that
    /// finishes loading finds its pad after pads moved.
    ids: Vec<u64>,
    status: Vec<Status>,
    next_id: u64,
    shared: Arc<Shared>,
    sender: Option<Sender>,
    send_error: Option<String>,
    midi: Option<Midi>,
    midi_error: Option<String>,
    hotkeys: Hotkeys,
    hotkey_errors: Vec<String>,
    tx: Tx<Msg>,
    rx: Receiver<Msg>,
    selected: Option<usize>,
    show_outputs: bool,
    note: Option<(String, Instant)>,
    setup_lines: Vec<String>,
    dirty_since: Option<Instant>,
    path: PathBuf,
    ffmpeg: bool,
    picking: bool,
    hotkey_edit: String,
    loader: Loader,
}

type Job = (u64, PathBuf);

/// The decoding queue: [`DECODERS`] threads take files from it in order,
/// and a file that would take the board past [`MEMORY_BUDGET`] is refused.
struct Loader {
    queue: Arc<(std::sync::Mutex<std::collections::VecDeque<Job>>, std::sync::Condvar)>,
    used: Arc<std::sync::atomic::AtomicUsize>,
}

impl Loader {
    fn start(tx: &Tx<Msg>) -> Loader {
        let l = Loader { queue: Arc::default(), used: Arc::default() };
        for _ in 0..DECODERS {
            let (q, used, tx) = (l.queue.clone(), l.used.clone(), tx.clone());
            if let Err(e) = std::thread::Builder::new().name("decode".into()).spawn(move || {
                loop {
                    let (id, path) = {
                        let (m, cv) = &*q;
                        let mut g = lock(m);
                        loop {
                            if let Some(j) = g.pop_front() {
                                break j;
                            }
                            g = cv.wait(g).unwrap_or_else(|e| e.into_inner());
                        }
                    };
                    let result = decode::load(&path).and_then(|clip| {
                        let bytes = clip.frames.len() * 4;
                        if used.fetch_add(bytes, Ordering::SeqCst) + bytes > MEMORY_BUDGET {
                            used.fetch_sub(bytes, Ordering::SeqCst);
                            return Err(format!(
                                "not loaded: the board's sounds already take {} GB of memory",
                                MEMORY_BUDGET >> 30
                            ));
                        }
                        Ok(Arc::new(clip))
                    });
                    // The window is gone: stop.
                    if tx.send(Msg::Loaded { id, path, result }).is_err() {
                        return;
                    }
                }
            }) {
                eprintln!("bananasplit-soundboard: cannot start a decoder thread: {e}");
            }
        }
        l
    }

    fn push(&self, job: Job) {
        let (m, cv) = &*self.queue;
        lock(m).push_back(job);
        cv.notify_one();
    }

    /// A loaded sound of `bytes` was let go.
    fn free(&self, bytes: usize) {
        let mut u = self.used.load(Ordering::SeqCst);
        while let Err(now) = self.used.compare_exchange(u, u.saturating_sub(bytes), Ordering::SeqCst, Ordering::SeqCst)
        {
            u = now;
        }
    }
}

impl App {
    /// The app for `board` (saved at `path`), with its threads started.
    /// Call on the window's thread (the shortcuts need it).
    pub fn new(ctx: &egui::Context, board: Board, path: PathBuf, load_error: Option<String>) -> App {
        App::build(ctx, board, path, load_error, /* live = */ true)
    }

    /// The app without its outside connections: no VBAN, MIDI, shortcuts
    /// or command line (the window drawn in a test). Files still load.
    pub fn offline(ctx: &egui::Context, board: Board, path: PathBuf) -> App {
        App::build(ctx, board, path, None, /* live = */ false)
    }

    fn build(ctx: &egui::Context, board: Board, path: PathBuf, load_error: Option<String>, live: bool) -> App {
        let player = Arc::new(std::sync::Mutex::new(Player::new(&board)));
        let shared = Shared::new(board.clone(), player.clone());
        {
            let c = ctx.clone();
            *lock(&shared.repaint) = Some(Box::new(move || c.request_repaint()));
        }
        let (sender, send_error) = match live.then(|| Sender::start(player, &board.outputs)) {
            Some(Ok(s)) => (Some(s), None),
            Some(Err(e)) => (None, Some(e)),
            None => (None, None),
        };
        let (midi, midi_error) = match live.then(|| Midi::open_all(&shared)) {
            Some(Ok(m)) => (Some(m), None),
            Some(Err(e)) => (None, Some(e)),
            None => (None, None),
        };
        let mut hotkeys = if live { Hotkeys::new(&shared) } else { Hotkeys::off("off in this test") };
        let hotkey_errors = hotkeys.apply(&board);
        if live {
            look::follow_mixer(ctx.clone());
        }
        if live && let Err(e) = trigger::serve(shared.clone()) {
            eprintln!("bananasplit-soundboard: --play from the command line will not work: {e}");
        }
        let (tx, rx) = channel();
        let loader = Loader::start(&tx);
        let mut app = App {
            loader,
            ids: Vec::new(),
            status: Vec::new(),
            next_id: 1,
            board,
            shared,
            sender,
            send_error,
            midi,
            midi_error,
            hotkeys,
            hotkey_errors,
            tx,
            rx,
            selected: None,
            show_outputs: false,
            note: load_error
                .map(|e| (format!("Could not read the saved board ({e}); starting empty."), Instant::now())),
            setup_lines: Vec::new(),
            dirty_since: None,
            path,
            ffmpeg: decode::ffmpeg_available(),
            picking: false,
            hotkey_edit: String::new(),
        };
        for i in 0..app.board.pads.len() {
            let id = app.new_id();
            app.ids.push(id);
            app.status.push(Status::Loading);
            app.load(i);
        }
        app
    }

    fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn index_of(&self, id: u64) -> Option<usize> {
        self.ids.iter().position(|&x| x == id)
    }

    /// Queue pad `i`'s file for decoding (its old sound is let go).
    fn load(&mut self, i: usize) {
        self.forget(i);
        self.status[i] = Status::Loading;
        lock(&self.shared.player).set_clip(i, None);
        self.loader.push((self.ids[i], self.board.pads[i].path.clone()));
    }

    /// Pad `i`'s sound no longer counts against the memory budget.
    fn forget(&mut self, i: usize) {
        if let Some(Status::Ready { bytes, .. }) = self.status.get(i) {
            self.loader.free(*bytes);
        }
    }

    fn add_files(&mut self, paths: Vec<PathBuf>) {
        let mut added = 0;
        for p in paths {
            self.board.pads.push(Pad::for_file(&p));
            let id = self.new_id();
            self.ids.push(id);
            self.status.push(Status::Loading);
            added += 1;
        }
        if added > 0 {
            self.changed();
            let n = self.board.pads.len();
            for i in n - added..n {
                self.load(i);
            }
            self.say(format!("Added {added} sound{}.", if added == 1 { "" } else { "s" }));
        }
    }

    /// Pad `i` plays `path` from now on; a name that was the old file's name follows the new file.
    fn set_file(&mut self, i: usize, path: PathBuf) {
        let stem = |p: &std::path::Path| p.file_stem().map(|s| s.to_string_lossy().into_owned());
        let pad = &mut self.board.pads[i];
        if stem(&pad.path).as_deref() == Some(pad.name.as_str())
            && let Some(new) = stem(&path)
        {
            pad.name = new;
        }
        pad.path = path;
        self.changed();
        self.load(i);
    }

    /// What the command line asked: pick or load a file for a pad, set an icon.
    fn run_edit(&mut self, edit: Edit) {
        let n = self.board.pads.len();
        match edit {
            Edit::Pick(i) if i < n => self.pick(Pick::Replace(self.ids[i])),
            Edit::Pick(_) => self.pick(Pick::AddFiles),
            Edit::File(i, path) if i < n => self.set_file(i, path),
            Edit::File(_, path) => self.add_files(vec![path]),
            Edit::Icon(i, text) => {
                if let Some(p) = self.board.pads.get_mut(i) {
                    p.icon = board::clean_icon(&text);
                    self.changed();
                }
            }
        }
    }

    fn remove_pad(&mut self, i: usize) {
        if i >= self.board.pads.len() {
            return;
        }
        self.forget(i);
        self.board.pads.remove(i);
        self.ids.remove(i);
        self.status.remove(i);
        lock(&self.shared.player).remove_pad(i);
        let after = |x: Option<usize>| match x {
            Some(s) if s == i => None,
            Some(s) if s > i => Some(s - 1),
            s => s,
        };
        self.selected = after(self.selected);
        {
            let mut learn = lock(&self.shared.learn);
            *learn = after(*learn);
        }
        self.changed();
        // shortcuts point at pad numbers, which moved
        self.shortcuts_changed();
    }

    fn swap_pads(&mut self, a: usize, b: usize) {
        if a >= self.board.pads.len() || b >= self.board.pads.len() || a == b {
            return;
        }
        self.board.pads.swap(a, b);
        self.ids.swap(a, b);
        self.status.swap(a, b);
        lock(&self.shared.player).swap_pads(a, b);
        let swap = |x: Option<usize>| match x {
            Some(s) if s == a => Some(b),
            Some(s) if s == b => Some(a),
            s => s,
        };
        self.selected = swap(self.selected);
        {
            let mut learn = lock(&self.shared.learn);
            *learn = swap(*learn);
        }
        self.changed();
        // shortcuts point at pad numbers, which moved
        self.shortcuts_changed();
    }

    /// The board changed: pass it on now, save it soon.
    fn changed(&mut self) {
        self.board.fix();
        *lock(&self.shared.board) = self.board.clone();
        lock(&self.shared.player).sync(&self.board);
        if let Some(s) = &self.sender {
            s.set_outputs(&self.board.outputs);
        }
        self.dirty_since.get_or_insert_with(Instant::now);
    }

    fn shortcuts_changed(&mut self) {
        self.hotkey_errors = self.hotkeys.apply(&self.board);
    }

    fn save_now(&mut self) {
        if self.dirty_since.take().is_some()
            && let Err(e) = board::save(&self.path, &self.board)
        {
            self.say(format!("Not saved: {e}"));
        }
    }

    fn say(&mut self, text: String) {
        self.note = Some((text, Instant::now()));
    }

    fn pick(&mut self, purpose: Pick) {
        if self.picking {
            return;
        }
        self.picking = true;
        let tx = self.tx.clone();
        let folder = purpose == Pick::AddFolder;
        let multiple = purpose == Pick::AddFiles;
        run_picker(folder, multiple, move |paths| {
            let _ = tx.send(Msg::Picked { purpose, paths });
        });
    }

    fn set_up_in_bananasplit(&mut self) {
        let outputs = self.board.outputs.clone();
        let tx = self.tx.clone();
        self.say("Setting up BananaSplit…".into());
        if let Err(e) = std::thread::Builder::new().name("setup".into()).spawn(move || {
            let r = bsapi::Mixer::find().and_then(|m| m.set_up(&outputs));
            let _ = tx.send(Msg::SetUp(r));
        }) {
            eprintln!("bananasplit-soundboard: cannot start the setup thread: {e}");
        }
    }

    fn handle_messages(&mut self) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Loaded { id, path, result } => {
                    let Some(i) = self.index_of(id).filter(|&i| self.board.pads[i].path == path) else {
                        // Removed, or given another file, while it loaded.
                        if let Ok(clip) = result {
                            self.loader.free(clip.frames.len() * 4);
                        }
                        continue;
                    };
                    match result {
                        Ok(clip) => {
                            // A second load of the same pad (Reload twice) replaces the first.
                            self.forget(i);
                            let bytes = clip.frames.len() * 4;
                            self.status[i] = Status::Ready { secs: clip.seconds(), via: clip.via, bytes };
                            lock(&self.shared.player).set_clip(i, Some(clip));
                        }
                        Err(e) => {
                            // (a second load of the same file failed: the first one goes too)
                            self.forget(i);
                            lock(&self.shared.player).set_clip(i, None);
                            self.status[i] = Status::Failed(e);
                        }
                    }
                }
                Msg::Picked { purpose, paths } => {
                    self.picking = false;
                    match purpose {
                        Pick::AddFiles => self.add_files(paths),
                        Pick::AddFolder => {
                            if let Some(dir) = paths.first() {
                                let (files, more) = audio_files_in(dir);
                                if files.is_empty() {
                                    self.say(format!("No sound files in {}.", dir.display()));
                                }
                                self.add_files(files);
                                if more {
                                    self.say(format!("Added the first {MAX_FOLDER_FILES} sounds of the folder."));
                                }
                            }
                        }
                        Pick::Replace(id) => {
                            if let (Some(i), Some(p)) = (self.index_of(id), paths.into_iter().next()) {
                                self.set_file(i, p);
                            }
                        }
                    }
                }
                Msg::SetUp(r) => match r {
                    Ok(lines) => {
                        self.setup_lines = lines;
                        self.say(
                            "BananaSplit is set up: route the strip to the buses that should hear the pads.".into(),
                        );
                    }
                    Err(e) => {
                        self.setup_lines.clear();
                        self.say(format!("Set-up failed: {e}"));
                    }
                },
            }
        }
        let edits = std::mem::take(&mut *lock(&self.shared.edits));
        for e in edits {
            self.run_edit(e);
        }
        if self.shared.board_changed.swap(false, Ordering::SeqCst) {
            // MIDI learn changed a pad on another thread.
            let midi: Vec<_> = lock(&self.shared.board).pads.iter().map(|p| p.midi).collect();
            for (p, m) in self.board.pads.iter_mut().zip(midi) {
                p.midi = m;
            }
            self.changed();
        }
    }

    // -----------------------------------------------------------------------
    // Drawing
    // -----------------------------------------------------------------------

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        let c = look::current(ui.ctx());
        ui.horizontal_wrapped(|ui| {
            if ui.button("Add sounds…").on_hover_text("Pick one or more sound files").clicked() {
                self.pick(Pick::AddFiles);
            }
            if ui.button("Add folder…").on_hover_text("A pad for every sound file in a folder").clicked() {
                self.pick(Pick::AddFolder);
            }
            let stop =
                egui::Button::new(egui::RichText::new("Stop all").strong()).fill(c.raised.lerp_to_gamma(c.red, 0.3));
            if ui.add(stop).on_hover_text("Esc").clicked() {
                self.shared.stop_all();
            }
            ui.separator();
            let master = ui.label("Master").id;
            let mut db = self.board.master_db;
            if ui
                .add(egui::Slider::new(&mut db, MIN_DB..=MAX_DB).suffix(" dB").fixed_decimals(1))
                .labelled_by(master)
                .changed()
            {
                self.board.master_db = db;
                self.changed();
            }
            ui.separator();
            let columns = ui.label("Columns").id;
            let mut c = self.board.columns;
            if ui.add(egui::DragValue::new(&mut c).range(1..=12)).labelled_by(columns).changed() {
                self.board.columns = c;
                self.changed();
            }
            ui.separator();
            ui.toggle_value(&mut self.show_outputs, "Outputs");
            if ui
                .button("Set up in BananaSplit")
                .on_hover_text(
                    "Turn on VBAN in the running BananaSplit and point an incoming stream per output at its strip",
                )
                .clicked()
            {
                self.set_up_in_bananasplit();
            }
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        let c = look::current(ui.ctx());
        ui.horizontal_wrapped(|ui| {
            let sent = self
                .sender
                .as_ref()
                .map(|s| (s.stats.sent.load(Ordering::Relaxed), s.stats.errors.load(Ordering::Relaxed)));
            match (&self.send_error, sent) {
                (Some(e), _) => {
                    ui.colored_label(c.red, format!("Not sending: {e}"));
                }
                (None, Some((_, errors))) if errors > 0 => {
                    ui.colored_label(c.red, format!("VBAN: {errors} packets could not be sent"));
                }
                (None, None) => {
                    ui.colored_label(c.muted, "Not sending");
                }
                _ => {
                    let o = &self.board.outputs;
                    let names: Vec<String> = o.iter().map(|o| format!("{} → {}:{}", o.name, o.host, o.port)).collect();
                    ui.colored_label(c.muted, format!("Sending {}", names.join(", ")));
                }
            }
            ui.separator();
            match (&self.midi, &self.midi_error) {
                (Some(m), _) if !m.is_empty() => ui.colored_label(c.muted, format!("MIDI: {}", m.ports.join(", "))),
                (_, Some(e)) => ui.colored_label(c.red, format!("MIDI: {e}")),
                _ => ui.colored_label(c.muted, "MIDI: no controller"),
            };
            if ui.small_button("Rescan").on_hover_text("Look for MIDI controllers again").clicked() {
                self.midi = None;
                match Midi::open_all(&self.shared) {
                    Ok(m) => {
                        self.midi = Some(m);
                        self.midi_error = None;
                    }
                    Err(e) => self.midi_error = Some(e),
                }
            }
            ui.separator();
            if !self.ffmpeg {
                ui.colored_label(c.muted, "FFmpeg not found: Opus, WMA and video files will not load");
            }
            if let Some((text, at)) = &self.note
                && at.elapsed() < Duration::from_secs(8)
            {
                ui.separator();
                ui.label(text.as_str());
                ui.ctx().request_repaint_after(Duration::from_secs(1));
            }
        });
    }

    fn outputs_panel(&mut self, ui: &mut egui::Ui) {
        let c = look::current(ui.ctx());
        ui.heading("Outputs");
        ui.label(
            egui::RichText::new(
                "Each output is a VBAN stream that BananaSplit plays into one strip. The strip's routes decide who hears \
                 it: for example one output on a strip routed to B1 + A1 (chat and you), another on a strip routed to A1 \
                 only (just you). Pick strips without a gate or noise suppressor, or those may cut the sounds.",
            )
            .color(c.muted),
        );
        ui.add_space(6.0);
        let mut changed = false;
        let mut remove = None;
        let n = self.board.outputs.len();
        egui::Grid::new("outputs").num_columns(5).spacing([8.0, 6.0]).show(ui, |ui| {
            ui.label("Stream name");
            ui.label("To");
            let port_label = ui.label("Port").id;
            ui.label("Strip");
            ui.end_row();
            for (i, o) in self.board.outputs.iter_mut().enumerate() {
                let mut name = o.name.clone();
                let r = ui.add_sized([140.0, 22.0], egui::TextEdit::singleline(&mut name).char_limit(16));
                if r.changed() && bananasplit_core::vban::proto::validate_name(&name).is_ok() {
                    o.name = name;
                    changed = true;
                }
                let mut host = o.host.to_string();
                if ui.add_sized([120.0, 22.0], egui::TextEdit::singleline(&mut host)).changed()
                    && let Ok(h) = host.trim().parse()
                {
                    o.host = h;
                    changed = true;
                }
                changed |= ui
                    .add(egui::DragValue::new(&mut o.port).range(1..=65535))
                    .on_hover_text("Port")
                    .labelled_by(port_label)
                    .changed();
                egui::ComboBox::from_id_salt(("strip", i)).width(50.0).selected_text(o.strip.to_string()).show_ui(
                    ui,
                    |ui| {
                        for s in 1..=6u8 {
                            changed |= ui.selectable_value(&mut o.strip, s, s.to_string()).changed();
                        }
                    },
                );
                if n > 1 && ui.small_button("Remove").on_hover_text("Remove this output").clicked() {
                    remove = Some(i);
                }
                ui.end_row();
            }
        });
        if let Some(i) = remove {
            self.board.remove_output(i);
            changed = true;
        }
        if self.board.outputs.len() < MAX_OUTPUTS && ui.button("Add output").clicked() {
            let k = self.board.outputs.len() + 1;
            self.board.outputs.push(Output::local(&format!("Soundboard{k}"), 5));
            changed = true;
        }
        if changed {
            self.changed();
        }
        if !self.setup_lines.is_empty() {
            ui.add_space(6.0);
            ui.label("In BananaSplit:");
            for l in &self.setup_lines {
                ui.label(format!("  {l}"));
            }
        }
        ui.separator();
    }

    fn grid(&mut self, ui: &mut egui::Ui) {
        let c = look::current(ui.ctx());
        if self.board.pads.is_empty() {
            ui.centered_and_justified(|ui| {
                ui.label(
                    egui::RichText::new(
                        "No pads yet.\n\nAdd sounds or a folder with the buttons above, or drop files on this window.\n\
                         WAV, AIFF, CAF, FLAC, MP3, Ogg Vorbis, AAC/M4A and ALAC play as they are;\n\
                         Opus, WMA, AC-3 and the sound of video files play through FFmpeg when it is installed.",
                    )
                    .size(15.0)
                    .color(c.muted),
                );
            });
            return;
        }
        let cols = self.board.columns.max(1);
        let gap = 8.0;
        let w = ((ui.available_width() - gap * (cols as f32 - 1.0)) / cols as f32).max(80.0);
        let size = Vec2::new(w, (w * 0.55).clamp(56.0, 120.0));
        let mut action: Option<(usize, PadAction)> = None;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(gap);
            for row in 0..self.board.pads.len().div_ceil(cols) {
                ui.horizontal(|ui| {
                    for i in row * cols..((row + 1) * cols).min(self.board.pads.len()) {
                        if let Some(a) = self.pad(ui, i, size) {
                            action = Some((i, a));
                        }
                    }
                });
            }
        });
        if let Some((i, a)) = action {
            match a {
                PadAction::Press => self.shared.press(i),
                PadAction::Edit => {
                    self.selected = Some(i);
                    self.hotkey_edit = self.board.pads[i].hotkey.clone().unwrap_or_default();
                }
                PadAction::Left => self.swap_pads(i, i.wrapping_sub(1)),
                PadAction::Right => self.swap_pads(i, i + 1),
                PadAction::Remove => self.remove_pad(i),
            }
        }
    }

    fn pad(&self, ui: &mut egui::Ui, i: usize, size: Vec2) -> Option<PadAction> {
        let c = look::current(ui.ctx());
        let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
        let p = &self.board.pads[i];
        let progress = lock(&self.shared.player).progress(i);
        let painter = ui.painter_at(rect);
        let bg = if progress.is_some() { look::pressed(&c) } else { c.raised };
        let r = CornerRadius::same(c.radius);
        painter.rect_filled(rect, r, bg);
        if let Some(f) = progress {
            let mut bar = rect.shrink(2.0);
            bar.min.y = bar.max.y - 4.0;
            bar.max.x = bar.min.x + bar.width() * f.clamp(0.0, 1.0);
            painter.rect_filled(bar, 2, c.accent);
            ui.ctx().request_repaint_after(Duration::from_millis(30));
        }
        // the edge (drawn inside) changes, never the pad's size: the pads stay in place
        let edge = if self.selected == Some(i) {
            Stroke::new(2.0, c.focus)
        } else if progress.is_some() {
            Stroke::new(2.0, c.accent)
        } else if resp.hovered() {
            Stroke::new(1.0, c.accent)
        } else {
            Stroke::new(1.0, c.edge)
        };
        painter.rect_stroke(rect, r, edge, StrokeKind::Inside);
        // Number, name, and a line under it.
        painter.text(
            rect.left_top() + Vec2::new(8.0, 6.0),
            egui::Align2::LEFT_TOP,
            (i + 1).to_string(),
            egui::FontId::proportional(11.0),
            c.muted,
        );
        let name_col = if progress.is_some() { c.accent } else { c.text };
        let galley = painter.layout(p.name.clone(), egui::FontId::proportional(15.0), name_col, rect.width() - 16.0);
        let mut pos = rect.center() - galley.size() / 2.0;
        if !p.icon.is_empty() {
            // the icon above the name
            painter.text(
                rect.center() - Vec2::new(0.0, 14.0),
                egui::Align2::CENTER_CENTER,
                &p.icon,
                egui::FontId::proportional(26.0),
                name_col,
            );
            pos.y += 16.0;
        }
        painter.galley(pos, galley, name_col);
        let (sub, sub_col) = match &self.status[i] {
            Status::Loading => ("loading…".to_string(), c.muted),
            Status::Failed(_) => ("can't play".to_string(), c.red),
            Status::Ready { secs, .. } => {
                let mut s = format!("{secs:.1} s");
                if let Some(m) = p.midi {
                    s.push_str(&format!(" · {}", m.label()));
                }
                if let Some(h) = &p.hotkey {
                    s.push_str(&format!(" · {h}"));
                }
                (s, c.muted)
            }
        };
        painter.text(
            rect.center_bottom() - Vec2::new(0.0, 8.0),
            egui::Align2::CENTER_BOTTOM,
            sub,
            egui::FontId::proportional(10.5),
            sub_col,
        );
        let resp = match &self.status[i] {
            Status::Failed(e) => resp.on_hover_text(e.as_str()),
            _ => resp.on_hover_text("Click to play · right-click for more"),
        };
        let mut action = None;
        if resp.clicked() {
            action = Some(PadAction::Press);
        }
        resp.context_menu(|ui| {
            if ui.button("Edit…").clicked() {
                action = Some(PadAction::Edit);
                ui.close();
            }
            if i > 0 && ui.button("Move left").clicked() {
                action = Some(PadAction::Left);
                ui.close();
            }
            if i + 1 < self.board.pads.len() && ui.button("Move right").clicked() {
                action = Some(PadAction::Right);
                ui.close();
            }
            if ui.button("Remove").clicked() {
                action = Some(PadAction::Remove);
                ui.close();
            }
        });
        action
    }

    fn editor(&mut self, ui: &mut egui::Ui, i: usize) {
        let c = look::current(ui.ctx());
        let mut changed = false;
        let mut keys_changed = false;
        ui.horizontal(|ui| {
            ui.heading(format!("Pad {}", i + 1));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Close").on_hover_text("Close").clicked() {
                    self.selected = None;
                }
            });
        });
        if self.selected.is_none() {
            return;
        }
        ui.add_space(4.0);
        let id = self.ids[i];
        let n_out = self.board.outputs.len();
        let p = &mut self.board.pads[i];
        ui.label("Name");
        changed |= ui.add(egui::TextEdit::singleline(&mut p.name).desired_width(f32::INFINITY)).changed();
        ui.add_space(4.0);
        ui.label("Icon");
        let icon = ui.add(
            egui::TextEdit::singleline(&mut p.icon)
                .hint_text("an emoji or a few characters")
                .desired_width(f32::INFINITY),
        );
        if icon.changed() {
            p.icon = board::clean_icon(&p.icon);
            changed = true;
        }
        ui.add_space(4.0);
        ui.label("File");
        ui.label(egui::RichText::new(p.path.display().to_string()).small().color(c.muted));
        let mut replace = false;
        let mut reload = false;
        ui.horizontal(|ui| {
            replace = ui.button("Change file…").clicked();
            reload = ui.button("Reload").clicked();
        });
        match &self.status[i] {
            Status::Loading => {
                ui.label("Loading…");
            }
            Status::Ready { secs, via, .. } => {
                let v = match via {
                    Via::Symphonia => "built-in decoder",
                    Via::Ffmpeg => "FFmpeg",
                };
                ui.label(egui::RichText::new(format!("{secs:.2} s, read by the {v}")).color(c.muted));
            }
            Status::Failed(e) => {
                ui.colored_label(c.red, e.as_str());
            }
        }
        ui.separator();
        let volume = ui.label("Volume").id;
        changed |= ui
            .add(egui::Slider::new(&mut p.volume_db, MIN_DB..=MAX_DB).suffix(" dB").fixed_decimals(1))
            .labelled_by(volume)
            .changed();
        ui.add_space(4.0);
        ui.label("Plays into");
        for (o, out) in self.board.outputs.iter().enumerate().take(n_out) {
            let mut on = p.outputs.contains(&o);
            if ui.checkbox(&mut on, out.name.as_str()).changed() {
                if on {
                    p.outputs.push(o);
                } else {
                    p.outputs.retain(|&x| x != o);
                }
                changed = true;
            }
        }
        ui.add_space(4.0);
        ui.label("Pressed while it plays");
        egui::ComboBox::from_id_salt("retrigger").selected_text(retrigger_label(p.retrigger)).show_ui(ui, |ui| {
            for r in [Retrigger::Stop, Retrigger::Restart, Retrigger::Overlap] {
                changed |= ui.selectable_value(&mut p.retrigger, r, retrigger_label(r)).changed();
            }
        });
        changed |= ui.checkbox(&mut p.looped, "Loop until stopped").changed();
        ui.separator();
        ui.label("MIDI");
        let learning = *lock(&self.shared.learn) == Some(i);
        ui.horizontal(|ui| {
            ui.label(p.midi.map(|m| m.label()).unwrap_or_else(|| "none".into()));
            if learning {
                ui.colored_label(c.accent, "press a pad or key on the controller…");
                if ui.button("Cancel").clicked() {
                    *lock(&self.shared.learn) = None;
                }
                ui.ctx().request_repaint_after(Duration::from_millis(200));
            } else if ui.button("Learn").clicked() {
                *lock(&self.shared.learn) = Some(i);
            }
            if p.midi.is_some() && ui.button("Clear").clicked() {
                p.midi = None;
                changed = true;
            }
        });
        ui.add_space(4.0);
        ui.label("Global shortcut");
        if let Some(why) = &self.hotkeys.unavailable {
            ui.label(egui::RichText::new(why.as_str()).small().color(c.muted));
            ui.label(egui::RichText::new(format!("bananasplit-soundboard --play {}", i + 1)).monospace().small());
        } else {
            ui.horizontal(|ui| {
                let r = ui.add(
                    egui::TextEdit::singleline(&mut self.hotkey_edit).hint_text("ctrl+alt+F1").desired_width(140.0),
                );
                let enter = r.lost_focus() && ui.input(|k| k.key_pressed(egui::Key::Enter));
                if ui.button("Set").clicked() || enter {
                    let t = self.hotkey_edit.trim().to_string();
                    if t.is_empty() {
                        p.hotkey = None;
                        keys_changed = true;
                    } else {
                        match trigger::parse_hotkey(&t) {
                            Ok(_) => {
                                p.hotkey = Some(t);
                                keys_changed = true;
                            }
                            Err(e) => self.hotkey_errors = vec![e],
                        }
                    }
                }
                if p.hotkey.is_some() && ui.button("Clear").clicked() {
                    p.hotkey = None;
                    self.hotkey_edit.clear();
                    keys_changed = true;
                }
            });
            ui.label(
                egui::RichText::new("Modifiers ctrl, alt, shift, super; keys like A, F1, Digit1, Numpad1.")
                    .small()
                    .color(c.muted),
            );
            for e in &self.hotkey_errors {
                ui.colored_label(c.red, e.as_str());
            }
        }
        ui.separator();
        ui.horizontal(|ui| {
            if ui.button("Play").clicked() {
                self.shared.press(i);
            }
            if ui.button("Remove pad").clicked() {
                self.remove_pad(i);
            }
        });
        if self.selected != Some(i) {
            return;
        }
        if changed || keys_changed {
            self.changed();
        }
        if keys_changed {
            self.shortcuts_changed();
        }
        if replace {
            self.pick(Pick::Replace(id));
        }
        if reload {
            self.load(i);
        }
    }
}

#[derive(Clone, Copy)]
enum PadAction {
    Press,
    Edit,
    Left,
    Right,
    Remove,
}

fn retrigger_label(r: Retrigger) -> &'static str {
    match r {
        Retrigger::Stop => "Stop it",
        Retrigger::Restart => "Start again",
        Retrigger::Overlap => "Play another copy",
    }
}

/// The sound files in `dir` and its subfolders, sorted by path, at most
/// [`MAX_FOLDER_FILES`]; the flag says there were more.
pub fn audio_files_in(dir: &Path) -> (Vec<PathBuf>, bool) {
    let mut found = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    let mut seen_dirs = 0;
    while let Some(d) = stack.pop() {
        seen_dirs += 1;
        if seen_dirs > 2000 {
            break;
        }
        // lint-allow(swallowed-error): an unreadable subfolder is skipped, the rest still counts
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            match e.file_type() {
                Ok(t) if t.is_dir() => stack.push(p),
                Ok(t) if t.is_file() && decode::is_audio(&p) => found.push(p),
                _ => {}
            }
        }
    }
    found.sort();
    let more = found.len() > MAX_FOLDER_FILES;
    found.truncate(MAX_FOLDER_FILES);
    (found, more)
}

/// Show a file or folder picker and call `done` with what was chosen
/// (nothing if cancelled). On Linux it runs `zenity` (GNOME) or `kdialog`
/// (KDE) on a thread; on Windows and macOS the system's own dialog.
fn run_picker(folder: bool, multiple: bool, done: impl FnOnce(Vec<PathBuf>) + Send + 'static) {
    #[cfg(target_os = "linux")]
    {
        if let Err(e) =
            std::thread::Builder::new().name("picker".into()).spawn(move || done(linux_pick(folder, multiple)))
        {
            eprintln!("bananasplit-soundboard: cannot start the picker thread: {e}");
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let d = rfd::FileDialog::new().set_title(if folder { "Add a folder of sounds" } else { "Add sounds" });
        let paths = if folder {
            d.pick_folder().into_iter().collect()
        } else {
            let d = d.add_filter("Sound files", decode::EXTENSIONS).add_filter("All files", &["*"]);
            if multiple { d.pick_files().unwrap_or_default() } else { d.pick_file().into_iter().collect() }
        };
        done(paths);
    }
}

#[cfg(target_os = "linux")]
fn linux_pick(folder: bool, multiple: bool) -> Vec<PathBuf> {
    use std::process::Command;
    let filter = format!(
        "Sound files | {}",
        decode::EXTENSIONS
            .iter()
            .flat_map(|e| [format!("*.{e}"), format!("*.{}", e.to_uppercase())])
            .collect::<Vec<_>>()
            .join(" ")
    );
    let mut z = Command::new("zenity");
    z.args(["--file-selection", "--separator=\n"]);
    z.arg(if folder { "--title=Add a folder of sounds" } else { "--title=Add sounds" });
    if folder {
        z.arg("--directory");
    } else {
        z.arg(format!("--file-filter={filter}")).arg("--file-filter=All files | *");
    }
    if multiple {
        z.arg("--multiple");
    }
    let out = z.output().or_else(|_| {
        let mut k = Command::new("kdialog");
        if folder {
            k.arg("--getexistingdirectory");
        } else {
            k.arg("--getopenfilename");
            if multiple {
                k.args(["--multiple", "--separate-output"]);
            }
        }
        k.output()
    });
    match out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout)
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(PathBuf::from)
            .collect(),
        _ => Vec::new(),
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_now();
        trigger::remove_note();
    }
}

impl App {
    /// Select pad `i` (opens its editor), as a right-click → Edit does.
    pub fn select(&mut self, i: usize) {
        if i < self.board.pads.len() {
            self.selected = Some(i);
        }
    }

    /// Show or hide the outputs.
    pub fn show_outputs(&mut self, on: bool) {
        self.show_outputs = on;
    }

    /// Press pad `i`.
    pub fn press(&self, i: usize) {
        self.shared.press(i);
    }

    /// Whether every pad's file has finished loading (or failed).
    pub fn loaded(&self) -> bool {
        !self.status.contains(&Status::Loading)
    }

    /// Draw the whole window into `ui` and handle what happened.
    pub fn show(&mut self, ui: &mut egui::Ui) {
        self.handle_messages();
        let ctx = ui.ctx().clone();

        // Files dropped on the window.
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect()
        });
        if !dropped.is_empty() {
            let mut files = Vec::new();
            for p in dropped {
                if p.is_dir() {
                    files.extend(audio_files_in(&p).0);
                } else {
                    files.push(p);
                }
            }
            self.add_files(files);
        }

        // Keys while the window has the focus and no text field does.
        if !ctx.egui_wants_keyboard_input() {
            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.shared.stop_all();
            }
            const DIGITS: [egui::Key; 10] = [
                egui::Key::Num1,
                egui::Key::Num2,
                egui::Key::Num3,
                egui::Key::Num4,
                egui::Key::Num5,
                egui::Key::Num6,
                egui::Key::Num7,
                egui::Key::Num8,
                egui::Key::Num9,
                egui::Key::Num0,
            ];
            for (n, k) in DIGITS.iter().enumerate() {
                if ctx.input(|i| i.key_pressed(*k) && i.modifiers.is_none()) && n < self.board.pads.len() {
                    self.shared.press(n);
                }
            }
        }

        egui::Panel::top("top").show(ui, |ui| {
            ui.add_space(4.0);
            self.top_bar(ui);
            ui.add_space(4.0);
        });
        egui::Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
        if let Some(i) = self.selected.filter(|&i| i < self.board.pads.len()) {
            egui::Panel::right("editor").default_size(300.0).min_size(240.0).show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| self.editor(ui, i));
            });
        }
        egui::CentralPanel::default().show(ui, |ui| {
            if self.show_outputs {
                self.outputs_panel(ui);
            }
            self.grid(ui);
        });

        if lock(&self.shared.player).busy() {
            ctx.request_repaint_after(Duration::from_millis(30));
        }
        if self.dirty_since.is_some_and(|t| t.elapsed() > Duration::from_millis(800)) {
            self.save_now();
        } else if self.dirty_since.is_some() {
            ctx.request_repaint_after(Duration::from_millis(900));
        }
    }
}

/// The fonts, and the mixer's default look until the running mixer says which one it shows.
pub fn setup(ctx: &egui::Context) {
    crate::fonts::install(ctx);
    look::apply(ctx, "classic", "dark");
}

#[cfg(test)]
mod tests {
    use super::*;
    use bananasplit_core::scratch::Scratch;

    fn app_with(scratch: &Scratch, names: &[&str]) -> App {
        let pads = names.iter().map(|n| Pad::for_file(&scratch.path().join(n))).collect();
        App::offline(&egui::Context::default(), Board { pads, ..Board::default() }, scratch.path().join("board.json"))
    }

    /// A pad given another file while the first one still loaded plays the
    /// new file: the old file's sound, arriving last, is dropped.
    #[test]
    fn a_late_sound_of_the_old_file_is_dropped() {
        let scratch = Scratch::new("sb-late");
        // (new.wav is never written: the only sound that can arrive is the old one)
        let mut app = app_with(&scratch, &["new.wav"]);
        let clip = Arc::new(Clip { frames: vec![0.0; 96], via: Via::Symphonia });
        let old = scratch.path().join("old.wav");
        app.tx.send(Msg::Loaded { id: app.ids[0], path: old, result: Ok(clip) }).unwrap();
        app.handle_messages();
        assert!(!matches!(app.status[0], Status::Ready { .. }), "the old file's sound was taken");
    }

    /// MIDI learn waits for the same pad after pads are moved or removed.
    #[test]
    fn learn_follows_its_pad() {
        let scratch = Scratch::new("sb-learn");
        let mut app = app_with(&scratch, &["a.wav", "b.wav", "c.wav"]);
        *lock(&app.shared.learn) = Some(2);
        app.swap_pads(1, 2);
        assert_eq!(*lock(&app.shared.learn), Some(1));
        app.remove_pad(0);
        assert_eq!(*lock(&app.shared.learn), Some(0));
        app.remove_pad(0);
        assert_eq!(*lock(&app.shared.learn), None, "its pad is gone");
    }

    #[test]
    fn a_folder_gives_its_sound_files_sorted() {
        let scratch = Scratch::new("sb-folder");
        let d = scratch.path();
        std::fs::create_dir_all(d.join("sub")).unwrap();
        for f in ["b.mp3", "a.WAV", "notes.txt", "sub/c.opus"] {
            std::fs::write(d.join(f), b"x").unwrap();
        }
        let (files, more) = audio_files_in(d);
        // (with / on every system: Windows gives sub\c.opus)
        let names: Vec<_> =
            files.iter().map(|p| p.strip_prefix(d).unwrap().to_string_lossy().replace('\\', "/")).collect();
        assert_eq!(names, ["a.WAV", "b.mp3", "sub/c.opus"]);
        assert!(!more);
    }
}
