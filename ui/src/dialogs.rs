//! The page's other windows: VBAN network audio, MIDI controllers, "Which
//! output do you listen on?", Updates and (Windows, macOS) Virtual cables.
//! The same commands as the page (docs/api.md).

use crate::menus::{DEVICES, IDS};
use crate::state::{Devices, STRIPS, State};
use crate::view::{Mixer, Sink, col, id};
use eframe::egui::{self, RichText, Stroke, Ui};
use serde::Deserialize;

/// A dialog that is open.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Dialog {
    /// VBAN network audio.
    Vban,
    /// MIDI controllers.
    Midi,
    /// Which output do you listen on.
    Listen,
    /// Updates: the version check and "Restart now".
    Update,
    /// Virtual cables (Windows, macOS).
    Cables,
}

/// The ways a control's messages can be read (`midibind`'s `mode`).
pub const MIDI_MODES: [(&str, &str); 7] = [
    ("abs", "Absolute (fader, knob)"),
    ("rel2", "Relative: 1 up, 127 down"),
    ("rel64", "Relative: 65 up, 63 down"),
    ("relsign", "Relative: 1 up, 65 down"),
    ("toggle", "Button: press switches"),
    ("momentary", "Button: on while held"),
    ("trigger", "Button: press loads"),
];

/// Seconds a first click on "Restart now" during a recording waits for the
/// second, as on the page.
const RESTART_ARM: f64 = 4.0;

/// A click on "Restart now" at `now`: `None` restarts; `Some(until)` only
/// arms it (recording: the restart would end the take, so it asks first).
fn restart_click(rec_on: bool, armed_until: f64, now: f64) -> Option<f64> {
    (rec_on && now >= armed_until).then_some(now + RESTART_ARM)
}

/// The mode a caught control starts with: the server's suggestion (an
/// endless encoder is relative) when it fits, else the first that does.
fn pick_mode(modes: &[&str], suggested: Option<&str>) -> String {
    suggested.filter(|m| modes.contains(m)).or(modes.first().copied()).unwrap_or("").to_string()
}

/// A binding's pickup and LED/motor after one of them (`field`) is clicked:
/// the server fills a field left out with its default, so both are sent.
fn flags_after_click(takeover: bool, feedback: bool, field: &str) -> (&'static str, &'static str) {
    let b01 = |on: bool| if on { "1" } else { "0" };
    match field {
        "takeover" => (b01(!takeover), b01(feedback)),
        _ => (b01(takeover), b01(!feedback)),
    }
}

/// The modes a control `src` may have for `target` (the server checks again).
pub fn midi_modes(src: &str, target: &str, is_number: bool) -> Vec<&'static str> {
    let k = src.split(':').next().unwrap_or("");
    if target.starts_with("scene:") {
        return vec!["trigger"];
    }
    if is_number {
        return match k {
            "cc" => vec!["abs", "rel2", "rel64", "relsign"],
            "note" | "pc" => vec![],
            _ => vec!["abs"],
        };
    }
    match k {
        "note" => vec!["toggle", "momentary"],
        "pc" => vec!["toggle"],
        _ => vec!["toggle", "abs", "momentary"],
    }
}

/// `GET /api/v1/paths`, what a binding can drive.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Paths {
    /// Every path.
    pub paths: Vec<Path>,
}

/// One path of API v1.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Path {
    /// `/strips/1/gain_db` ...
    pub path: String,
    /// What it is, as text.
    pub label: String,
    /// `flag`, `number`, `choice`, `text`.
    pub kind: String,
    /// A MIDI control can be bound to it.
    pub midi: bool,
}

/// `GET /api/update`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct UpdateInfo {
    notes: Option<String>,
    manual: Option<String>,
}

/// `GET /api/cables`: Windows has `splitter`, `pairs`, `voicemeeter`; both
/// have the system's defaults.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Cables {
    splitter: Option<Splitter>,
    pairs: Vec<String>,
    voicemeeter: Vec<String>,
    cables: Vec<serde_json::Value>,
    output: Option<DefaultDev>,
    input: Option<DefaultDev>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Splitter {
    found: bool,
    cables: Vec<serde_json::Value>,
    missing: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct DefaultDev {
    name: String,
    cable: bool,
}

/// What the dialogs keep between frames.
#[derive(Default)]
pub struct DialogState {
    /// Text being typed, by field.
    pub edits: std::collections::HashMap<String, String>,
    /// MIDI: the target picked for the control caught.
    pub midi_target: String,
    /// MIDI: the mode picked.
    pub midi_mode: String,
    /// MIDI: the control and target `midi_mode` was picked for (a new
    /// control or target starts from its own suggestion again).
    pub midi_mode_for: String,
    /// The listen dialog's choice.
    pub listen_pick: Option<String>,
    /// The cables' welcome was asked (or put off) this time.
    pub asked_welcome: bool,
    /// "Which output do you listen on?" was asked (or put off) this time.
    pub asked_listen: bool,
    /// Until when a click on "Restart now" restarts while recording (the
    /// first click only says the take will stop).
    pub restart_arm: f64,
    /// The updater's revision the update notes were asked for.
    pub upd_rev: Option<u64>,
    /// When they were asked for (the window's clock, seconds).
    pub upd_at: f64,
    /// When the open dialog last asked again for a list that did not come
    /// (`got_json`).
    pub asked_at: f64,
    /// MIDI: Learn was clicked while the dialog is open (the state may not
    /// say so yet).
    pub midi_asked: bool,
}

const PATHS: &str = "/api/v1/paths";
const UPDATE: &str = "/api/update";
const CABLES: &str = "/api/cables";

impl Mixer {
    /// Open a dialog (and fetch what it shows).
    pub(crate) fn open_dialog(&mut self, d: Dialog, sink: &dyn Sink) {
        match d {
            Dialog::Midi => sink.fetch(PATHS),
            Dialog::Update => sink.fetch(UPDATE),
            Dialog::Cables => sink.fetch(CABLES),
            Dialog::Listen => sink.fetch(DEVICES),
            Dialog::Vban => {}
        }
        self.ov.open = None;
        self.dialog = Some(d);
    }

    /// The questions of a first start: which output you listen on, and
    /// (Windows, macOS) the virtual cables' welcome.
    pub(crate) fn first_start(&mut self, s: &State, sink: &dyn Sink) {
        if self.dialog.is_some() || self.editor.is_some() {
            return;
        }
        // one question at a time, the welcome first; each is asked once
        if s.app.welcome && s.app.platform != "linux" && !self.dlg.asked_welcome {
            self.dlg.asked_welcome = true;
            self.open_dialog(Dialog::Cables, sink);
        } else if s.app.listen.is_none() && !self.dlg.asked_listen {
            self.dlg.asked_listen = true;
            self.open_dialog(Dialog::Listen, sink);
        }
    }

    /// Draw the open dialog, if any.
    pub(crate) fn dialogs(&mut self, ctx: &egui::Context, s: &State, sink: &dyn Sink) {
        let Some(d) = self.dialog else { return };
        let mut close = false;
        let m = egui::Modal::new(id(("dialog", d as u8)))
            .frame(
                egui::Frame::new()
                    .fill(col::CARD)
                    .stroke(Stroke::new(1.0, col::EDGE))
                    .corner_radius(8)
                    .inner_margin(16.0),
            )
            .show(ctx, |ui| {
                let max_h = ctx.content_rect().height() - 120.0;
                egui::ScrollArea::vertical().max_height(max_h).min_scrolled_height(max_h).show(ui, |ui| match d {
                    Dialog::Vban => close = self.vban_dialog(ui, s, sink),
                    Dialog::Midi => close = self.midi_dialog(ui, s, sink),
                    Dialog::Listen => close = self.listen_dialog(ui, s, sink),
                    Dialog::Update => close = self.update_dialog(ui, s, sink),
                    Dialog::Cables => close = self.cables_dialog(ui, s, sink),
                })
            });
        if close || m.should_close() {
            self.close_dialog(d, s, sink);
        }
    }

    /// Dialog `d` closes (a button, Esc or a click outside it).
    fn close_dialog(&mut self, d: Dialog, s: &State, sink: &dyn Sink) {
        if d == Dialog::Cables && s.app.welcome {
            sink.act(&[("op", "cables"), ("a", "seen")]);
        }
        // however it closes, learning stops: else the controller drives nothing for a minute
        if d == Dialog::Midi && (self.dlg.midi_asked || s.midi.as_ref().is_some_and(|m| m.learn.is_some())) {
            sink.send("midilearn", &[("op", "midi"), ("a", "stop")]);
        }
        self.dlg.midi_asked = false;
        self.dialog = None;
        self.dlg.listen_pick = None;
    }

    /// A text field that keeps what is typed until Enter or leaving it;
    /// then gives the text if it changed. Escape gives it up, as in
    /// [`crate::menus::edit_field`].
    fn field(&mut self, ui: &mut Ui, key: &str, server: &str, width: f32, hint: &str) -> Option<String> {
        let buf = self.dlg.edits.entry(key.to_string()).or_insert_with(|| server.to_string());
        let resp = ui.add_sized([width, 20.0], egui::TextEdit::singleline(buf).hint_text(hint));
        if resp.lost_focus() {
            let v = buf.trim().to_string();
            *buf = server.to_string();
            let escaped = ui.input(|i| i.key_pressed(egui::Key::Escape));
            return (v != server && !escaped).then_some(v);
        }
        if !resp.has_focus() {
            *buf = server.to_string();
        }
        None
    }

    fn vban_dialog(&mut self, ui: &mut Ui, s: &State, sink: &dyn Sink) -> bool {
        let v = &s.vban;
        let mut close = false;
        ui.set_width(920.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("VBAN network audio").size(16.0).color(col::TEXT));
            ui.add_space(10.0);
            if ui.add(egui::Button::new(if v.on { "On" } else { "Off" }).selected(v.on)).clicked() {
                sink.send("vban", &[("op", "vban"), ("v", if v.on { "0" } else { "1" })]);
            }
            ui.label(small("UDP PORT"));
            if let Some(p) = self.field(ui, "vbanport", &v.port.to_string(), 60.0, "6980") {
                sink.send("vbanport", &[("op", "vbanport"), ("v", &p)]);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Close").clicked() {
                    close = true;
                }
            });
        });
        ui.add_space(6.0);
        let ips: Vec<String> = v.ips.iter().map(|a| format!("{} ({})", a.ip, a.iface)).collect();
        ui.label(small(&format!(
            "THIS COMPUTER'S IP ADDRESS{}: {}",
            if ips.len() > 1 { "ES" } else { "" },
            if ips.is_empty() { "none found".into() } else { ips.join(", ") }
        )));
        ui.label(dim(&format!(
            "In Voicemeeter's VBAN window, send to this address on UDP port {} (open that port in the firewall if nothing arrives).",
            v.port
        )));
        if let Some(e) = &v.error {
            ui.label(RichText::new(e).color(col::RED).size(11.5));
        } else if v.on {
            ui.label(dim(&match v.listening {
                Some(p) => format!("Listening on UDP port {p}."),
                None => "Not listening.".into(),
            }));
        }
        ui.add_space(8.0);
        ui.label(RichText::new("Incoming streams").color(col::TEXT));
        ui.label(dim("Added to a strip's input, before its EQ and fader."));
        for x in &v.seen {
            ui.label(dim(&format!(
                "“{}” from {} · {} kHz · {} ch · {}",
                x.name,
                x.from,
                crate::view::trim_khz(x.sr),
                x.ch,
                x.format
            )));
        }
        egui::Grid::new(id("vbanin")).striped(true).spacing([10.0, 4.0]).show(ui, |ui| {
            for h in ["On", "Stream name", "From IP (or any)", "Into strip", "Reserve ms", "Status"] {
                ui.label(small(h));
            }
            ui.end_row();
            for (k, x) in v.ins.iter().enumerate() {
                let slot = k.to_string();
                let set = |f: &str, val: &str| {
                    sink.send(&format!("vbanin{k}{f}"), &[("op", "vbanin"), ("slot", &slot), (f, val)])
                };
                let on = ui.add(egui::Button::new(if x.on { "On" } else { "Off" }).selected(x.on));
                if on.accessible_name(format!("Incoming stream {} on", k + 1)).clicked() {
                    set("on", if x.on { "0" } else { "1" });
                }
                if let Some(t) = self.field(ui, &format!("vbi{k}name"), &x.name, 140.0, "Stream1") {
                    set("name", &t);
                }
                if let Some(t) = self.field(ui, &format!("vbi{k}from"), &x.from, 130.0, "any") {
                    set("from", &t);
                }
                let mut strip = x.strip as usize;
                egui::ComboBox::from_id_salt(("vbistrip", k))
                    .width(70.0)
                    .selected_text(format!("Strip {}", strip + 1))
                    .show_ui(ui, |ui| {
                        for i in (0..STRIPS).filter(|&i| s.in_use(i) || i == x.strip as usize) {
                            ui.selectable_value(&mut strip, i, format!("Strip {}", i + 1));
                        }
                    });
                if strip != x.strip as usize {
                    set("strip", &(strip + 1).to_string());
                }
                if let Some(t) = self.field(ui, &format!("vbi{k}buf"), &format!("{}", x.buffer), 50.0, "") {
                    set("buffer", &t);
                }
                ui.label(state_text(&x.state, &x.text));
                ui.end_row();
            }
        });
        ui.add_space(8.0);
        ui.label(RichText::new("Outgoing streams").color(col::TEXT));
        egui::Grid::new(id("vbanout")).striped(true).spacing([10.0, 4.0]).show(ui, |ui| {
            for h in ["On", "Stream name", "Source", "To IP", "Port", "Format", "Channels", "Status"] {
                ui.label(small(h));
            }
            ui.end_row();
            for (k, x) in v.out.iter().enumerate() {
                let slot = k.to_string();
                let set = |f: &str, val: &str| {
                    sink.send(&format!("vbanout{k}{f}"), &[("op", "vbanout"), ("slot", &slot), (f, val)])
                };
                let on = ui.add(egui::Button::new(if x.on { "On" } else { "Off" }).selected(x.on));
                if on.accessible_name(format!("Outgoing stream {} on", k + 1)).clicked() {
                    set("on", if x.on { "0" } else { "1" });
                }
                if let Some(t) = self.field(ui, &format!("vbo{k}name"), &x.name, 120.0, "Stream1") {
                    set("name", &t);
                }
                let mut src = x.src as usize;
                egui::ComboBox::from_id_salt(("vbosrc", k))
                    .width(56.0)
                    .selected_text(IDS[src.min(IDS.len() - 1)])
                    .show_ui(ui, |ui| {
                        for (i, n) in IDS.iter().enumerate().filter(|&(i, _)| s.in_use(i) || i == x.src as usize) {
                            ui.selectable_value(&mut src, i, *n);
                        }
                    });
                if src != x.src as usize {
                    set("src", IDS[src]);
                }
                if let Some(t) = self.field(ui, &format!("vbo{k}to"), &x.to, 120.0, "192.168.1.20") {
                    set("to", &t);
                }
                if let Some(t) = self.field(ui, &format!("vbo{k}port"), &x.port.to_string(), 50.0, "6980") {
                    set("port", &t);
                }
                let mut fmt = x.format.clone();
                egui::ComboBox::from_id_salt(("vbofmt", k)).width(70.0).selected_text(&fmt).show_ui(ui, |ui| {
                    for f in ["int16", "int24", "int32", "float32"] {
                        ui.selectable_value(&mut fmt, f.to_string(), f);
                    }
                });
                if fmt != x.format {
                    set("format", &fmt);
                }
                let mut chn = x.channels;
                egui::ComboBox::from_id_salt(("vboch", k)).width(40.0).selected_text(chn.to_string()).show_ui(
                    ui,
                    |ui| {
                        ui.selectable_value(&mut chn, 1, "1");
                        ui.selectable_value(&mut chn, 2, "2");
                    },
                );
                if chn != x.channels {
                    set("channels", &chn.to_string());
                }
                ui.label(state_text(&x.state, &x.text));
                ui.end_row();
            }
        });
        close
    }

    fn midi_dialog(&mut self, ui: &mut Ui, s: &State, sink: &dyn Sink) -> bool {
        let mut close = false;
        ui.set_width(820.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("MIDI controllers").size(16.0).color(col::TEXT));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Close").clicked() {
                    close = true;
                }
            });
        });
        let Some(m) = &s.midi else {
            ui.label(dim("MIDI is starting…"));
            return close;
        };
        if !m.available {
            ui.label(RichText::new(m.error.as_deref().unwrap_or("No MIDI on this system.")).color(col::RED));
            return close;
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            for (which, cur, list, none) in
                [("in", &m.input, &m.ins, "No input"), ("out", &m.out, &m.outs, "No output (no LEDs, no motor faders)")]
            {
                ui.label(small(if which == "in" { "FROM (INPUT)" } else { "TO (LEDS, MOTOR FADERS)" }));
                let mut pick = cur.clone();
                let shown = if cur.is_empty() { none.to_string() } else { cur.clone() };
                egui::ComboBox::from_id_salt(("midiport", which)).width(220.0).selected_text(shown).show_ui(ui, |ui| {
                    ui.selectable_value(&mut pick, String::new(), none);
                    for n in list.iter() {
                        ui.selectable_value(&mut pick, n.clone(), n);
                    }
                });
                if pick != *cur {
                    sink.send(&format!("midiport{which}"), &[("op", "midiport"), (which, &pick)]);
                }
            }
        });
        let state = match (m.in_open, m.out_open, &m.error) {
            (_, _, Some(e)) => e.clone(),
            (true, true, _) => "Input and output open.".into(),
            (true, false, _) => "Input open.".into(),
            _ => "No port open.".into(),
        };
        ui.label(dim(&state));
        ui.label(dim(&format!("Last message: {}", m.last.as_deref().unwrap_or("none yet"))));
        ui.add_space(8.0);

        // learning
        let paths: Vec<Path> = match self.got_json::<Paths>(ui, sink, PATHS) {
            Some(Ok(p)) => p.paths.into_iter().filter(|p| p.midi).collect(),
            Some(Err(e)) => {
                ui.label(RichText::new(e).color(col::RED));
                Vec::new()
            }
            None => Vec::new(),
        };
        let caught = m
            .learn
            .as_ref()
            .and_then(|l| l.src.clone().map(|src| (src, l.name.clone().unwrap_or_default(), l.mode.clone())));
        let learning = m.learn.is_some();
        egui::Frame::new().fill(col::WELL).corner_radius(6).inner_margin(10.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            match (&caught, learning) {
                (None, false) => {
                    ui.horizontal(|ui| {
                        if ui.button("Learn a control").clicked() {
                            self.dlg.midi_asked = true;
                            sink.send("midilearn", &[("op", "midi"), ("a", "learn")]);
                            sink.fetch(PATHS);
                        }
                        ui.label(dim(
                            "Click, move a knob, fader or button on your controller, then choose what it drives.",
                        ));
                    });
                }
                (None, true) => {
                    ui.horizontal(|ui| {
                        if ui.button("Cancel").clicked() {
                            sink.send("midilearn", &[("op", "midi"), ("a", "stop")]);
                        }
                        ui.label(RichText::new("Move a control on your MIDI controller…").color(col::AMBER));
                    });
                }
                (Some((src, name, mode)), _) => {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(format!("Caught: {name}")).color(col::GREEN));
                        let mut targets: Vec<(String, String, bool)> =
                            paths.iter().map(|p| (p.path.clone(), p.label.clone(), p.kind == "number")).collect();
                        targets.extend(s.scenes.iter().map(|n| (format!("scene:{n}"), format!("Scene: {n}"), false)));
                        if self.dlg.midi_target.is_empty() || !targets.iter().any(|t| t.0 == self.dlg.midi_target) {
                            self.dlg.midi_target = targets.first().map(|t| t.0.clone()).unwrap_or_default();
                        }
                        let label = targets
                            .iter()
                            .find(|t| t.0 == self.dlg.midi_target)
                            .map(|t| t.1.clone())
                            .unwrap_or_default();
                        egui::ComboBox::from_id_salt("miditarget").width(300.0).selected_text(label).show_ui(
                            ui,
                            |ui| {
                                for (p, l, _) in &targets {
                                    ui.selectable_value(&mut self.dlg.midi_target, p.clone(), l);
                                }
                            },
                        );
                        let is_num = targets.iter().find(|t| t.0 == self.dlg.midi_target).is_some_and(|t| t.2);
                        let modes = midi_modes(src, &self.dlg.midi_target, is_num);
                        let key = format!("{src}\n{}", self.dlg.midi_target);
                        if self.dlg.midi_mode_for != key || !modes.contains(&self.dlg.midi_mode.as_str()) {
                            self.dlg.midi_mode = pick_mode(&modes, mode.as_deref());
                            self.dlg.midi_mode_for = key;
                        }
                        let mlabel = MIDI_MODES.iter().find(|(k, _)| *k == self.dlg.midi_mode).map_or("—", |(_, l)| l);
                        egui::ComboBox::from_id_salt("midimode").width(190.0).selected_text(mlabel).show_ui(ui, |ui| {
                            for m in &modes {
                                let l = MIDI_MODES.iter().find(|(k, _)| k == m).map_or(*m, |(_, l)| l);
                                ui.selectable_value(&mut self.dlg.midi_mode, m.to_string(), l);
                            }
                        });
                        if ui.add_enabled(!modes.is_empty(), egui::Button::new("Bind")).clicked() {
                            let t = self.dlg.midi_target.clone();
                            let md = self.dlg.midi_mode.clone();
                            sink.send("midibind", &[("op", "midibind"), ("src", src), ("target", &t), ("mode", &md)]);
                            sink.send("midilearn", &[("op", "midi"), ("a", "stop")]);
                        }
                        if ui.button("Cancel").clicked() {
                            sink.send("midilearn", &[("op", "midi"), ("a", "stop")]);
                        }
                        if modes.is_empty() {
                            ui.label(RichText::new("A button cannot set a number.").color(col::AMBER));
                        }
                    });
                }
            }
        });
        ui.add_space(8.0);
        ui.label(RichText::new("Bindings").color(col::TEXT));
        if m.bindings.is_empty() {
            ui.label(dim("None yet."));
        }
        egui::Grid::new(id("midibindings")).striped(true).spacing([12.0, 4.0]).show(ui, |ui| {
            for h in ["Control", "Drives", "Reads as", "Pickup", "LED / motor", ""] {
                ui.label(small(h));
            }
            ui.end_row();
            for b in &m.bindings {
                ui.label(&b.name);
                ui.label(&b.label);
                ui.label(MIDI_MODES.iter().find(|(k, _)| *k == b.mode).map_or(b.mode.as_str(), |(_, l)| l));
                let flag = |ui: &mut Ui, on: bool, field: &str| {
                    if ui.add(egui::Button::new(if on { "On" } else { "Off" }).selected(on)).clicked() {
                        let (t, f) = flags_after_click(b.takeover, b.feedback, field);
                        sink.send(
                            &format!("midibind{}{field}", b.src),
                            &[
                                ("op", "midibind"),
                                ("src", &b.src),
                                ("target", &b.target),
                                ("mode", &b.mode),
                                ("takeover", t),
                                ("feedback", f),
                            ],
                        );
                    }
                };
                flag(ui, b.takeover, "takeover");
                flag(ui, b.feedback, "feedback");
                if ui.button("Remove").clicked() {
                    sink.send(&format!("midiunbind{}", b.src), &[("op", "midiunbind"), ("src", &b.src)]);
                }
                ui.end_row();
            }
        });
        ui.add_space(6.0);
        ui.label(dim(
            "A binding drives the same values as the window and the API. Faders and knobs pick a value up only when \
             they reach it, so nothing jumps. Kept in midi.json next to the settings.",
        ));
        close
    }

    fn listen_dialog(&mut self, ui: &mut Ui, s: &State, sink: &dyn Sink) -> bool {
        let mut close = false;
        ui.set_width(460.0);
        ui.label(RichText::new("Which output do you listen on?").size(16.0).color(col::TEXT));
        ui.label(dim(
            "Your headphones or speakers. The buses that play to it get a blue border, so you see at once where \
             your sound comes from. You can change this later in Menu › Listening on.",
        ));
        ui.add_space(8.0);
        let outs: Vec<(String, String)> = match self.got_json::<Devices>(ui, sink, DEVICES) {
            Some(Ok(d)) => d.bus.into_iter().filter(|c| c.kind == "device").map(|c| (c.client, c.label)).collect(),
            Some(Err(e)) => {
                ui.label(RichText::new(e).color(col::RED));
                Vec::new()
            }
            None => {
                ui.label(dim("Loading…"));
                Vec::new()
            }
        };
        let cur = s.app.listen.clone().unwrap_or_default();
        let pick = self.dlg.listen_pick.get_or_insert(cur);
        for (client, label) in &outs {
            ui.radio_value(pick, client.clone(), label);
        }
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if ui.button("Don't mark any").clicked() {
                sink.send("listen", &[("op", "listen"), ("v", "")]);
                close = true;
            }
            if ui.button("Ask me later").clicked() {
                close = true;
            }
            let pick = self.dlg.listen_pick.clone().unwrap_or_default();
            if ui.add_enabled(!pick.is_empty(), egui::Button::new("OK")).clicked() {
                sink.send("listen", &[("op", "listen"), ("v", &pick)]);
                close = true;
            }
        });
        if close {
            self.dlg.listen_pick = None;
        }
        close
    }

    fn update_dialog(&mut self, ui: &mut Ui, s: &State, sink: &dyn Sink) -> bool {
        let mut close = false;
        ui.set_width(560.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Updates").size(16.0).color(col::TEXT));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Close").clicked() {
                    close = true;
                }
            });
        });
        let Some(u) = &s.update else {
            ui.label(dim("This build has no updater."));
            return close;
        };
        // the notes belong to the release the updater found last: ask again when it changed
        // (a check that ends while the dialog is open, not only when it opens)
        let (now, failed) = (ui.input(|i| i.time), matches!(sink.got(UPDATE), Some(Err(_))));
        if crate::view::refetch(self.dlg.upd_rev != Some(u.rev), failed, self.dlg.upd_at, now) {
            self.dlg.upd_rev = Some(u.rev);
            self.dlg.upd_at = now;
            sink.fetch(UPDATE);
        }
        ui.label(format!("This is BananaSplit {}.", u.current.as_deref().unwrap_or("?")));
        if let Some(m) = &u.message {
            ui.label(RichText::new(m).color(if u.phase == "failed" { col::RED } else { col::TEXT }));
        }
        if u.phase == "downloading" && u.total > 0 {
            ui.add(egui::ProgressBar::new(u.got as f32 / u.total as f32).show_percentage());
        }
        if let Some(a) = u.checked_ago {
            let t = if a < 90.0 {
                "just now".to_string()
            } else if a < 5400.0 {
                format!("{:.0} minutes ago", a / 60.0)
            } else {
                format!("{:.0} hours ago", a / 3600.0)
            };
            ui.label(dim(&format!("Last looked {t}.")));
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            // each its own command: "Check now" must not replace a waiting "Release page"
            let act = |a: &str| sink.act(&[("op", "update"), ("a", a)]);
            if ui.add_enabled(u.phase != "checking", egui::Button::new("Check now")).clicked() {
                act("check");
            }
            // the server says when it can install: available, downloaded, or an install that failed
            if u.can_install
                && !matches!(u.phase.as_str(), "checking" | "downloading" | "installing")
                && ui.button("Install").clicked()
            {
                act("install");
            }
            if u.phase == "ready" {
                let now = ui.input(|i| i.time);
                let armed = s.rec.on && now < self.dlg.restart_arm;
                let label = if armed { "Click again: the recording stops" } else { "Restart now" };
                if ui.button(label).clicked() {
                    match restart_click(s.rec.on, self.dlg.restart_arm, now) {
                        Some(arm) => {
                            self.dlg.restart_arm = arm;
                            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(RESTART_ARM + 0.1));
                        }
                        None => {
                            self.dlg.restart_arm = 0.0;
                            act("restart");
                        }
                    }
                }
            }
            if ui.button("Release page").clicked() {
                act("page");
            }
        });
        match self.got_json::<UpdateInfo>(ui, sink, UPDATE) {
            Some(Err(e)) => {
                ui.label(RichText::new(e).color(col::RED));
            }
            Some(Ok(info)) => {
                if let Some(m) = info.manual {
                    ui.label(RichText::new(m).color(col::AMBER));
                }
                if let Some(n) = info.notes.filter(|n| !n.trim().is_empty()) {
                    ui.add_space(6.0);
                    ui.label(RichText::new("What's new").color(col::TEXT));
                    egui::ScrollArea::vertical().id_salt("notes").max_height(220.0).show(ui, |ui| {
                        ui.label(RichText::new(n).monospace().size(11.0).color(col::DIM));
                    });
                }
            }
            None => {}
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.add(egui::Button::new(if u.auto { "On" } else { "Off" }).selected(u.auto)).clicked() {
                sink.send("autoupdate", &[("op", "autoupdate"), ("v", if u.auto { "0" } else { "1" })]);
            }
            let mac = s.app.platform == "macos";
            ui.label(
                RichText::new(if mac { "Check for updates automatically" } else { "Install updates automatically" })
                    .strong(),
            );
        });
        ui.label(dim(if s.app.platform == "macos" {
            "BananaSplit then checks GitHub a minute after it starts and once a day, and tells you when there is a new \
             version. It doesn't install it itself: a macOS app is replaced as a whole."
        } else {
            "BananaSplit then checks GitHub a minute after it starts and once a day, installs a new version by itself \
             once it has been out for two days and tells you when a restart finishes it. It never restarts on its own."
        }));
        close
    }

    fn cables_dialog(&mut self, ui: &mut Ui, s: &State, sink: &dyn Sink) -> bool {
        let mut close = false;
        let mac = s.app.platform == "macos";
        ui.set_width(600.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Virtual cables").size(16.0).color(col::TEXT));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Close").clicked() {
                    close = true;
                }
            });
        });
        if s.app.welcome {
            ui.label(
                "Welcome to BananaSplit. One optional step before you start: virtual cables. You can skip it, and \
                 come back with Menu › Virtual cables… at any time.",
            );
        }
        ui.add_space(6.0);
        match sink.got(CABLES) {
            None => {
                ui.label(dim("Looking for cables…"));
            }
            Some(Err(e)) => {
                ui.label(RichText::new(e).color(col::RED));
            }
            Some(Ok(json)) => {
                // lint-allow(result-to-default): an unreadable answer shows as no cables, and logging would repeat every frame
                let c: Cables = serde_json::from_str(&json).unwrap_or_default();
                if let Some(sp) = &c.splitter {
                    let n = c.pairs.len();
                    if !sp.found && n == 0 {
                        ui.label("No virtual cables are installed. They are optional.");
                    } else {
                        if !sp.found {
                            ui.label("Splitter is not installed.");
                        } else if sp.missing.is_empty() {
                            ui.label(format!(
                                "Splitter is installed: {} cables, one for every channel.",
                                sp.cables.len()
                            ));
                        } else {
                            ui.label(
                                RichText::new(format!("Splitter is installed, but {} missing.", sp.missing.join(", ")))
                                    .color(col::AMBER),
                            );
                        }
                        ui.label(if n > 0 {
                            format!("VB-Audio cables: {}.", c.pairs.join(", "))
                        } else {
                            "VB-Audio cables: none.".into()
                        });
                    }
                    ui.label(dim(&if c.voicemeeter.is_empty() {
                        "Voicemeeter is not installed here.".to_string()
                    } else {
                        format!("Voicemeeter is installed here ({}).", c.voicemeeter.join(", "))
                    }));
                } else {
                    ui.label(if c.cables.is_empty() {
                        "No virtual cable (BlackHole) is installed. It is optional.".to_string()
                    } else {
                        format!("{} virtual cable(s) found.", c.cables.len())
                    });
                }
                let sys = if mac { "macOS" } else { "Windows" };
                for (what, d) in [("plays sound on", &c.output), ("records from", &c.input)] {
                    match d {
                        Some(d) if d.cable => {
                            ui.label(
                                RichText::new(format!(
                                    "{sys} {what} {}: a virtual cable, not your headset or speakers.",
                                    d.name
                                ))
                                .color(col::AMBER),
                            );
                        }
                        Some(d) => {
                            ui.label(dim(&format!("{sys} {what} {}.", d.name)));
                        }
                        None => {
                            ui.label(dim(&format!("{sys} {what} nothing (no device).")));
                        }
                    }
                }
            }
        }
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            let act = |a: &str| sink.act(&[("op", "cables"), ("a", a)]);
            if mac {
                if ui.button("BlackHole download page").clicked() {
                    act("page");
                }
                if ui.button("Sound settings").clicked() {
                    act("sound");
                }
                if ui.button("Audio MIDI Setup").clicked() {
                    act("midi");
                }
            } else {
                if ui.button("Splitter download page").clicked() {
                    act("splitter");
                }
                if ui.button("VB-Audio download page").clicked() {
                    act("page");
                }
                if ui.button("Windows sound settings").clicked() {
                    act("sound");
                }
            }
            if ui.button("Check again").clicked() {
                sink.fetch(CABLES);
            }
        });
        ui.add_space(8.0);
        ui.label(RichText::new("What they are for").color(col::TEXT));
        ui.label(dim(
            "A virtual cable is an audio device that only exists in software. On a strip it is an output device: pick \
             it as the speaker in a game, a browser or Discord, and that app's sound has a strip of its own. On a bus \
             it is a microphone: pick it in Discord or OBS, and they hear that bus's mix.",
        ));
        close
    }

    /// The answer to `GET path` as `T`, if one came: a failed `GET` or an
    /// answer that does not read is the error, and it is asked again 2 s
    /// later (as the page does).
    pub(crate) fn got_json<T: serde::de::DeserializeOwned>(
        &mut self,
        ui: &Ui,
        sink: &dyn Sink,
        path: &str,
    ) -> Option<Result<T, String>> {
        // lint-allow(flattened-error): the dialog shows the error as text, the cables dialog's way
        let r = sink.got(path)?.and_then(|j| serde_json::from_str(&j).map_err(|e| e.to_string()));
        let (now, failed) = (ui.input(|i| i.time), r.is_err());
        if failed && crate::view::refetch(/* changed = */ false, failed, self.dlg.asked_at, now) {
            self.dlg.asked_at = now;
            sink.fetch(path);
        }
        Some(r)
    }
}

fn small(t: &str) -> RichText {
    RichText::new(t).size(10.5).color(col::DIM)
}

fn dim(t: &str) -> RichText {
    RichText::new(t).size(11.5).color(col::DIM)
}

fn state_text(state: &str, text: &str) -> RichText {
    let c = match state {
        "receiving" | "sending" => col::GREEN,
        "blocked" => col::RED,
        "waiting" => col::AMBER,
        _ => col::DIM,
    };
    RichText::new(if text.is_empty() { state } else { text }).size(11.0).color(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Quiet;
    impl Sink for Quiet {
        fn send(&self, _: &str, _: &[(&str, &str)]) {}
    }

    #[test]
    fn the_welcome_and_the_listen_question_are_both_asked() {
        let mut m = Mixer::default();
        let mut s = State::default();
        s.app.platform = "windows".into();
        s.app.welcome = true;
        s.app.listen = None;
        m.first_start(&s, &Quiet);
        assert_eq!(m.dialog, Some(Dialog::Cables));
        m.first_start(&s, &Quiet);
        assert_eq!(m.dialog, Some(Dialog::Cables), "not over an open dialog");
        m.dialog = None;
        m.first_start(&s, &Quiet);
        assert_eq!(m.dialog, Some(Dialog::Listen), "after the welcome, the listen question");
        m.dialog = None;
        m.first_start(&s, &Quiet);
        assert_eq!(m.dialog, None, "each only once");
    }

    #[test]
    fn closing_the_midi_dialog_stops_learning() {
        struct Sent(std::cell::RefCell<Vec<String>>);
        impl Sink for Sent {
            fn send(&self, key: &str, f: &[(&str, &str)]) {
                self.0.borrow_mut().push(format!("{key} {f:?}"));
            }
        }
        let sink = Sent(Default::default());
        let mut m = Mixer::default();
        let s = State::default();
        m.dialog = Some(Dialog::Midi);
        m.close_dialog(Dialog::Midi, &s, &sink);
        assert!(sink.0.borrow().is_empty(), "not learning: nothing to stop");
        m.dlg.midi_asked = true; // Learn clicked, the state not there yet
        m.close_dialog(Dialog::Midi, &s, &sink);
        assert_eq!(*sink.0.borrow(), [r#"midilearn [("op", "midi"), ("a", "stop")]"#]);
        assert!(!m.dlg.midi_asked && m.dialog.is_none());
    }

    #[test]
    fn restart_during_a_recording_asks_twice() {
        assert_eq!(restart_click(false, 0.0, 10.0), None, "not recording: at once");
        assert_eq!(restart_click(true, 0.0, 10.0), Some(14.0), "recording: the first click arms it");
        assert_eq!(restart_click(true, 14.0, 12.0), None, "the second within 4 s restarts");
        assert_eq!(restart_click(true, 14.0, 15.0), Some(19.0), "too late: armed again");
    }

    #[test]
    fn a_click_on_one_flag_keeps_the_other() {
        assert_eq!(flags_after_click(true, false, "takeover"), ("0", "0"), "LED/motor stays off");
        assert_eq!(flags_after_click(false, true, "feedback"), ("0", "0"), "pickup stays off");
        assert_eq!(flags_after_click(true, true, "feedback"), ("1", "0"));
    }

    #[test]
    fn a_new_control_starts_from_its_own_suggestion() {
        let modes = midi_modes("cc:1:7", "/strips/1/gain_db", true);
        assert_eq!(pick_mode(&modes, Some("rel64")), "rel64", "an encoder is relative");
        assert_eq!(pick_mode(&modes, None), "abs");
        assert_eq!(pick_mode(&["toggle", "momentary"], Some("rel2")), "toggle", "a suggestion that does not fit");
    }

    #[test]
    fn modes_fit_the_control_and_the_target() {
        assert_eq!(midi_modes("cc:1:7", "/strips/1/gain_db", true), ["abs", "rel2", "rel64", "relsign"]);
        assert!(midi_modes("note:1:60", "/strips/1/gain_db", true).is_empty(), "a button cannot set a number");
        assert_eq!(midi_modes("note:1:60", "/strips/1/mute", false), ["toggle", "momentary"]);
        assert_eq!(midi_modes("pc:1:3", "scene:Live", false), ["trigger"]);
        assert_eq!(midi_modes("pb:1", "/strips/1/gain_db", true), ["abs"]);
    }
}
