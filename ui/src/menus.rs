//! What opens over the mixer: the channel menu (what a channel is connected
//! to, from `GET /api/devices`), the scene menu and its "Save scene" dialog,
//! the main menu, renaming a channel and editing the recordings folder. The
//! same commands as the page's (gui/gui.html: buildChanMenu, buildSceneMenu,
//! the main menu).

use crate::state::{BUSES, Cand, Devices, STRIPS, State};
use crate::view::{Mixer, Sink, col, id};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Key, Order, Rect, Response, Sense, Stroke, StrokeKind, Ui, pos2, vec2,
};

/// The channel ids, 0 to 15.
pub const IDS: [&str; STRIPS + BUSES] =
    ["1", "2", "3", "4", "5", "6", "7", "8", "V1", "V2", "V3", "V4", "V5", "B1", "B2", "B3"];

/// A menu that is open, with the rectangle of the button it hangs under.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Open {
    /// A channel's menu.
    Chan(usize, Rect),
    /// The scene menu.
    Scene(Rect),
    /// The main menu.
    Main(Rect),
}

/// What is open over the mixer.
#[derive(Default)]
pub struct Overlay {
    /// The menu that is open.
    pub open: Option<Open>,
    /// A channel being renamed: its number and the text so far.
    pub rename: Option<(usize, String)>,
    /// The "Save scene" dialog and the name so far.
    pub scene_dlg: Option<String>,
    /// The recordings folder being edited.
    pub folder: Option<String>,
    /// "Click again to delete": until when, and which scene.
    pub del_arm: Option<(f64, String)>,
    /// "Click again to quit": until when.
    pub quit_arm: f64,
    /// The `devRev` the channel menu was fetched at.
    pub dev_rev: u64,
    /// Fetch the devices again at this time (after a change in the menu).
    pub refetch_at: Option<f64>,
    /// A rename or folder field was just opened: give it the keyboard.
    pub focus_new: bool,
}

pub(crate) const DEVICES: &str = "/api/devices";

impl Mixer {
    /// Open or close a menu.
    pub(crate) fn toggle_menu(&mut self, which: Open, sink: &dyn Sink) {
        let same = matches!(
            (self.ov.open, which),
            (Some(Open::Chan(a, _)), Open::Chan(b, _)) if a == b
        ) || matches!(
            (self.ov.open, which),
            (Some(Open::Scene(_)), Open::Scene(_)) | (Some(Open::Main(_)), Open::Main(_))
        );
        self.ov.del_arm = None;
        self.ov.quit_arm = 0.0;
        if same {
            self.ov.open = None;
        } else {
            if let Open::Chan(..) = which {
                sink.fetch(DEVICES);
            }
            self.ov.open = Some(which);
        }
    }

    /// Draw what is open, after the mixer (so it is on top).
    pub(crate) fn overlays(&mut self, ui: &mut Ui, now: f64, s: &State, sink: &dyn Sink) {
        let ctx = ui.ctx().clone();
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.ov.open = None;
            self.ov.scene_dlg = None;
        }
        if let Some(Open::Chan(..)) = self.ov.open {
            if s.dev_rev != self.ov.dev_rev {
                self.ov.dev_rev = s.dev_rev;
                sink.fetch(DEVICES);
            }
            if self.ov.refetch_at.is_some_and(|t| now >= t) {
                self.ov.refetch_at = None;
                sink.fetch(DEVICES);
            }
            if self.ov.refetch_at.is_some() {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
        }
        if let Some(open) = self.ov.open {
            let anchor = match open {
                Open::Chan(_, r) | Open::Scene(r) | Open::Main(r) => r,
            };
            let screen = ctx.content_rect();
            let width = match open {
                Open::Chan(..) => 300.0,
                _ => 280.0,
            };
            // under the button, kept on the screen
            let x = anchor.min.x.min(screen.max.x - width - 26.0).max(screen.min.x + 8.0);
            let pos = pos2(x, anchor.max.y + 4.0);
            let area =
                egui::Area::new(id("menu")).order(Order::Foreground).fixed_pos(pos).constrain(true).show(&ctx, |ui| {
                    egui::Frame::new()
                        .fill(col::CARD)
                        .stroke(Stroke::new(1.0, col::EDGE))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(8.0)
                        .show(ui, |ui| {
                            ui.set_width(width);
                            let max_h = (screen.max.y - pos.y - 30.0).max(200.0);
                            egui::ScrollArea::vertical().max_height(max_h).min_scrolled_height(max_h).show(ui, |ui| {
                                match open {
                                    Open::Chan(ch, _) => self.chan_menu(ui, now, s, ch, sink),
                                    Open::Scene(_) => self.scene_menu(ui, now, s, sink),
                                    Open::Main(_) => self.main_menu(ui, now, s, sink),
                                }
                            });
                        });
                });
            // a click elsewhere closes it (not on its own button: that toggles)
            let clicked_out = ctx.input(|i| {
                i.pointer.any_pressed()
                    && i.pointer.interact_pos().is_some_and(|p| !area.response.rect.contains(p) && !anchor.contains(p))
            });
            if clicked_out {
                self.ov.open = None;
            }
        }
        if self.ov.scene_dlg.is_some() {
            self.scene_dialog(&ctx, sink);
        }
    }

    fn chan_menu(&mut self, ui: &mut Ui, now: f64, s: &State, ch: usize, sink: &dyn Sink) {
        let strip = ch < STRIPS;
        let cid = IDS[ch];
        let name = s.ch.get(ch).map(|c| c.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| cid.to_string());
        head(ui, &format!("{cid} · {name}"), if strip { "what comes in" } else { "where it plays" });
        if item(ui, None, "Rename…", "", "", /* warn = */ false, /* enabled = */ true).clicked() {
            self.ov.open = None;
            self.ov.rename = Some((ch, s.ch.get(ch).map(|c| c.name.clone()).unwrap_or_default()));
            self.ov.focus_new = true;
            return;
        }
        let d = match sink.got(DEVICES) {
            Some(Ok(json)) => match Devices::parse(&json) {
                Ok(d) => d,
                Err(e) => return empty(ui, &e),
            },
            Some(Err(e)) => return empty(ui, &e),
            None => return empty(ui, "Loading…"),
        };
        let Some(c) = d.ch.get(ch) else { return empty(ui, "This channel is not in the list.") };
        let chs = ch.to_string();
        let mut sent = false;
        let mut send = |fields: &[(&str, &str)]| {
            sink.act(fields);
            sent = true;
        };

        // its own virtual cable
        section(ui, if strip { "Virtual cable · an output device for apps" } else { "Virtual microphone · for apps" });
        let users: Vec<&str> = (if strip { &d.play } else { &d.rec })
            .iter()
            .filter(|x| x.ch == ch as i64)
            .map(|x| x.app.as_str())
            .collect();
        let sub = if !d.cables.ok {
            d.cables.why.clone()
        } else if c.cable.on {
            if users.is_empty() {
                if strip { "Any app can choose it as its output" } else { "Any app can choose it as its microphone" }
                    .into()
            } else {
                format!("Used by {}", users.join(", "))
            }
        } else if strip {
            format!("Off: no app can play into {cid} by itself")
        } else {
            format!("Off: no app can record {cid}")
        };
        // with none installed (macOS without BlackHole, Windows without a
        // cable) the line explains them, as on the page; only an error that
        // is all there is to say leaves it dead
        if item(ui, Some(c.cable.on), &c.cable.name, &sub, "", !d.cables.ok, d.cables.ok || d.cables.none).clicked() {
            if d.cables.ok {
                send(&[("op", "cable"), ("ch", &chs), ("v", if c.cable.on { "0" } else { "1" })]);
            } else {
                self.ov.open = None;
                self.open_dialog(crate::dialogs::Dialog::Cables, sink);
                return;
            }
        }

        // apps, moved into the cable
        if d.pulse {
            section(ui, if strip { "Apps playing sound" } else { "Apps recording" });
            let list = if strip { &d.play } else { &d.rec };
            if list.is_empty() {
                empty(ui, if strip { "No app is playing sound right now." } else { "No app is recording right now." });
            }
            for x in list {
                let here = x.ch == ch as i64;
                let label = if !x.media.is_empty() && x.media != x.app {
                    format!("{} · {}", x.app, x.media)
                } else {
                    x.app.clone()
                };
                let sub = if here {
                    if strip {
                        format!("plays into {cid} (through its virtual cable)")
                    } else {
                        format!("records {cid}'s mix")
                    }
                } else if x.ch >= 0 {
                    format!(
                        "{} {}",
                        if strip { "plays into" } else { "records" },
                        IDS.get(x.ch as usize).unwrap_or(&"?")
                    )
                } else if !x.on.is_empty() {
                    format!("{} {}", if strip { "plays on" } else { "records" }, x.on)
                } else {
                    String::new()
                };
                if item(ui, Some(here), &label, &sub, "", /* warn = */ false, /* enabled = */ true).clicked() {
                    let sid = match &x.id {
                        serde_json::Value::String(t) => t.clone(),
                        v => v.to_string(),
                    };
                    let to = if here { "none".to_string() } else { chs.clone() };
                    send(&[("op", "stream"), ("kind", if strip { "play" } else { "rec" }), ("id", &sid), ("ch", &to)]);
                }
            }
        }

        // devices and programs
        let cands: &[Cand] = if strip { &d.strip } else { &d.bus };
        let kinds: &[(&str, &str)] = if strip {
            &[
                ("device", "Inputs · microphones, sound cards"),
                ("app", "Programs (JACK)"),
                ("monitor", "What an output plays"),
            ]
        } else {
            &[("device", "Outputs · speakers, headphones"), ("app", "Programs (JACK)")]
        };
        for (kind, title) in kinds {
            let list: Vec<&Cand> = cands.iter().filter(|x| x.kind == *kind).collect();
            if list.is_empty() && *kind != "device" {
                continue;
            }
            section(ui, title);
            if list.is_empty() {
                empty(ui, if strip { "No input device found." } else { "No output device found." });
            }
            for x in list {
                let on = c.conn.contains(&x.client);
                let sub = if *kind == "monitor" {
                    "Records what plays there (can feed back)".to_string()
                } else if x.label != x.client {
                    x.client.clone()
                } else {
                    String::new()
                };
                let tag = if x.default { "default" } else { "" };
                if item(ui, Some(on), &x.label, &sub, tag, *kind == "monitor", /* enabled = */ true).clicked() {
                    send(&[("op", "dev"), ("ch", &chs), ("client", &x.client), ("v", if on { "0" } else { "1" })]);
                }
            }
        }

        // connections made elsewhere
        let others: Vec<&String> = c.conn.iter().filter(|k| !cands.iter().any(|x| &x.client == *k)).collect();
        if !others.is_empty() {
            section(ui, "Other connections");
            for k in others {
                if item(
                    ui,
                    Some(true),
                    k,
                    "Made elsewhere; click to disconnect",
                    "",
                    /* warn = */ false,
                    /* enabled = */ true,
                )
                .clicked()
                {
                    send(&[("op", "dev"), ("ch", &chs), ("client", k), ("v", "0")]);
                }
            }
        }

        // the desktop's default, and other config lines
        section(ui, "Follow the desktop");
        let follows = c.connect.iter().any(|p| p == "@default");
        let def = cands.iter().find(|x| x.default);
        let where_ = if s.app.platform == "macos" { "System Settings › Sound" } else { "the sound settings" };
        let sub = format!(
            "{}Follows what you pick in {where_}",
            def.map(|d| format!("Now {}. ", d.label)).unwrap_or_default()
        );
        if item(
            ui,
            Some(follows),
            if strip { "Default input" } else { "Default output" },
            &sub,
            "",
            /* warn = */ false,
            /* enabled = */ true,
        )
        .clicked()
        {
            send(&[("op", "devdefault"), ("ch", &chs), ("v", if follows { "0" } else { "1" })]);
        }
        let linux = s.app.platform == "linux" || s.app.platform.is_empty();
        let exact: Vec<String> = cands
            .iter()
            .map(|x| if linux { format!("^{}:", re_escape(&x.client)) } else { x.client.clone() })
            .collect();
        for p in c.connect.iter().filter(|p| *p != "@default" && !exact.contains(p)) {
            if item(
                ui,
                Some(true),
                &format!("connect = {p}"),
                "A line of the config file; click to remove it",
                "",
                /* warn = */ false,
                /* enabled = */ true,
            )
            .clicked()
            {
                send(&[("op", "devpattern"), ("ch", &chs), ("pattern", p)]);
            }
        }
        sep(ui);
        let sub = format!("{cid}'s virtual cable stays");
        if item(ui, None, "Disconnect all", &sub, "", /* warn = */ false, /* enabled = */ true).clicked() {
            send(&[("op", "devnone"), ("ch", &chs)]);
        }
        ui.add_space(4.0);
        ui.label(small("Kept with Menu › Save settings and on quit.", col::DIM));
        if sent {
            self.ov.refetch_at = Some(now + 0.3);
        }
    }

    fn scene_menu(&mut self, ui: &mut Ui, now: f64, s: &State, sink: &dyn Sink) {
        head(ui, if s.scenes.is_empty() { "No scenes yet" } else { "Load a scene" }, "");
        for name in &s.scenes {
            if item(ui, Some(*name == s.scene), name, "", "", /* warn = */ false, /* enabled = */ true).clicked() {
                self.ov.open = None;
                sink.act(&[("op", "scene"), ("act", "load"), ("name", name)]);
            }
        }
        sep(ui);
        if item(ui, None, "Save the mix as a new scene…", "", "", /* warn = */ false, /* enabled = */ true).clicked()
        {
            self.ov.open = None;
            self.ov.scene_dlg = Some(String::new());
            self.ov.focus_new = true;
        }
        if !s.scene.is_empty() {
            let cur = s.scene.clone();
            if item(ui, None, &format!("Update “{cur}”"), "", "", /* warn = */ false, /* enabled = */ true).clicked()
            {
                self.ov.open = None;
                sink.act(&[("op", "scene"), ("act", "save"), ("name", &cur)]);
            }
            let armed = self.ov.del_arm.as_ref().is_some_and(|(t, n)| *t > now && *n == cur);
            let label =
                if armed { format!("Click again to delete “{cur}”") } else { format!("Delete “{cur}”") };
            if item(ui, None, &label, "", "", /* warn = */ true, /* enabled = */ true).clicked() {
                if armed {
                    self.ov.open = None;
                    self.ov.del_arm = None;
                    sink.act(&[("op", "scene"), ("act", "delete"), ("name", &cur)]);
                } else {
                    self.ov.del_arm = Some((now + 3.0, cur));
                }
            }
        }
    }

    fn scene_dialog(&mut self, ctx: &egui::Context, sink: &dyn Sink) {
        let mut close = false;
        let mut save = None;
        let focus = std::mem::take(&mut self.ov.focus_new);
        let Some(text) = self.ov.scene_dlg.as_mut() else { return };
        let m = egui::Modal::new(id("scenedlg"))
            .frame(
                egui::Frame::new()
                    .fill(col::CARD)
                    .stroke(Stroke::new(1.0, col::EDGE))
                    .corner_radius(8)
                    .inner_margin(16.0),
            )
            .show(ctx, |ui| {
                ui.set_width(380.0);
                ui.label(egui::RichText::new("Save scene").size(16.0).color(col::TEXT));
                ui.add_space(8.0);
                ui.label(small("NAME", col::DIM));
                let r = ui.add(egui::TextEdit::singleline(text).char_limit(40).desired_width(f32::INFINITY));
                if focus {
                    r.request_focus();
                }
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                let bad = !text.trim().is_empty() && !scene_name_ok(text.trim());
                if bad {
                    ui.label(small(
                        "Use letters, digits, spaces and - _ . , ( ) & + ' ! (not starting with a dot).",
                        col::AMBER,
                    ));
                }
                ui.add_space(6.0);
                ui.label(small(
                    "A scene keeps every fader, gain, pan, mute, solo, mono, routing and EQ, and the armed tracks. \
                     Names, devices, VBAN and recorder settings are not part of it.",
                    col::DIM,
                ));
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        // a name the mixer refuses keeps the dialog, and what was typed, open
                        if (ui.button("Save").clicked() || enter) && !bad {
                            save = Some(text.trim().to_string());
                        }
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                    });
                });
            });
        if m.should_close() {
            close = true;
        }
        if let Some(name) = save.filter(|n| !n.is_empty()) {
            sink.act(&[("op", "scene"), ("act", "save"), ("name", &name)]);
            close = true;
        }
        if close {
            self.ov.scene_dlg = None;
        }
    }

    fn main_menu(&mut self, ui: &mut Ui, now: f64, s: &State, sink: &dyn Sink) {
        let run = |op: &str| sink.send(op, &[("op", op)]);
        let mut closing = false;
        for (op, label) in [
            ("save", "Save settings"),
            ("reconnect", "Reconnect devices"),
            ("openfolder", "Open the recordings folder"),
            ("deck", "Open the touch deck"),
            ("source", "Source and credits…"),
        ] {
            if item(ui, None, label, "", "", /* warn = */ false, /* enabled = */ true).clicked() {
                run(op);
                closing = true;
            }
        }
        sep(ui);
        let zoom = if s.app.zoom > 0.0 { s.app.zoom } else { 1.0 };
        ui.horizontal(|ui| {
            ui.label(small("ZOOM", col::DIM));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut z = None;
                if ui.button("+").clicked() {
                    z = Some((zoom + 0.1).min(2.0));
                }
                if ui.button(format!("{:.0}%", zoom * 100.0)).clicked() {
                    z = Some(1.0);
                }
                if ui.button("−").clicked() {
                    z = Some((zoom - 0.1).max(0.5));
                }
                if let Some(z) = z {
                    sink.send("zoom", &[("op", "zoom"), ("v", &format!("{z:.2}"))]);
                }
            });
        });
        sep(ui);
        let flag = |v: bool| if v { "0" } else { "1" };
        if item(
            ui,
            Some(s.app.autostart),
            "Start with the system",
            "",
            "",
            /* warn = */ false,
            /* enabled = */ true,
        )
        .clicked()
        {
            sink.send("autostart", &[("op", "autostart"), ("v", flag(s.app.autostart))]);
        }
        if item(
            ui,
            Some(s.app.close_to_tray),
            "Closing the window keeps it running",
            "",
            "",
            /* warn = */ false,
            /* enabled = */ true,
        )
        .clicked()
        {
            sink.send("closetray", &[("op", "closetray"), ("v", flag(s.app.close_to_tray))]);
        }
        if !s.app.installed
            && item(
                ui,
                None,
                "Add BananaSplit to the app menu",
                "",
                "",
                /* warn = */ false,
                /* enabled = */ true,
            )
            .clicked()
        {
            run("install");
            closing = true;
        }
        use crate::dialogs::Dialog;
        let listen_sub = match s.app.listen.as_deref() {
            None => "not asked yet".to_string(),
            Some("") => "none marked".to_string(),
            Some(d) => d.to_string(),
        };
        if item(ui, None, "Listening on…", &listen_sub, "", /* warn = */ false, /* enabled = */ true).clicked() {
            self.open_dialog(Dialog::Listen, sink);
        }
        let midi_sub = s.midi.as_ref().map(|m| format!("{} binding(s)", m.bindings.len())).unwrap_or_default();
        if item(ui, None, "MIDI controllers…", &midi_sub, "", /* warn = */ false, /* enabled = */ true).clicked() {
            self.open_dialog(Dialog::Midi, sink);
        }
        if (s.app.platform == "windows" || s.app.platform == "macos")
            && item(ui, None, "Virtual cables…", "", "", /* warn = */ false, /* enabled = */ true).clicked()
        {
            self.open_dialog(Dialog::Cables, sink);
        }
        if let Some(u) = &s.update {
            let label = update_label(u);
            let sub = u.message.clone().unwrap_or_default();
            if item(ui, None, &label, &sub, "", /* warn = */ false, /* enabled = */ true).clicked() {
                self.open_dialog(Dialog::Update, sink);
            }
        }
        sep(ui);
        let armed = self.ov.quit_arm > now;
        let tail = if s.app.platform == "linux" { "removes the cables" } else { "cables fall silent" };
        let label = if armed { "Click again to quit" } else { "Quit BananaSplit" };
        if item(ui, None, label, tail, "", /* warn = */ true, /* enabled = */ true).clicked() {
            if armed {
                run("quit");
                closing = true;
            } else {
                self.ov.quit_arm = now + 3.0;
            }
        }
        if closing {
            self.ov.open = None;
        }
    }
}

/// `x` with the characters a regular expression gives a meaning escaped (as
/// the page's `reEscape`).
pub fn re_escape(x: &str) -> String {
    let mut out = String::with_capacity(x.len());
    for ch in x.chars() {
        if ".*+?^${}()|[]\\".contains(ch) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn small(t: &str, c: Color32) -> egui::RichText {
    egui::RichText::new(t).size(10.5).color(c)
}

fn head(ui: &mut Ui, title: &str, sub: &str) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(title).size(12.0).strong().color(col::TEXT));
        if !sub.is_empty() {
            ui.label(small(&format!("— {sub}"), col::DIM));
        }
    });
    ui.add_space(4.0);
}

fn section(ui: &mut Ui, title: &str) {
    ui.add_space(6.0);
    ui.label(small(&title.to_uppercase(), col::DIM));
}

fn empty(ui: &mut Ui, t: &str) {
    ui.label(small(t, col::DIM));
}

fn sep(ui: &mut Ui) {
    ui.add_space(4.0);
    let r = ui.available_rect_before_wrap();
    ui.painter().line_segment([pos2(r.min.x, r.min.y), pos2(r.max.x, r.min.y)], Stroke::new(1.0, col::EDGE));
    ui.add_space(5.0);
}

/// A name the mixer takes for a scene: `core::scenes::validate_name`'s
/// rule (this crate does not use core), 1-40 letters, digits, spaces and
/// `-_.,()&+'!`, not starting with a dot. (A name Windows keeps for a
/// device, CON or NUL, is refused by the mixer only.)
fn scene_name_ok(n: &str) -> bool {
    let ok = |c: char| c.is_alphanumeric() || " -_.,()&+'!".contains(c);
    !n.is_empty() && n.chars().count() <= 40 && !n.starts_with('.') && n.chars().all(ok)
}

/// The main menu's update line. As on the page: an update found, downloaded
/// ("prepared") or one the server can install offers itself; a downloaded
/// one read "Check for updates…".
fn update_label(u: &crate::state::Update) -> String {
    match u.phase.as_str() {
        "ready" => "Restart to finish the update…".into(),
        p if p == "available" || p == "prepared" || u.can_install => {
            format!("Update to {}…", u.latest.as_deref().unwrap_or("the new version"))
        }
        _ => "Check for updates…".into(),
    }
}

/// A menu line: a tick box (`on`; `None`: no box), the label, a second line
/// under it, a tag on the right.
fn item(ui: &mut Ui, on: Option<bool>, label: &str, sub: &str, tag: &str, warn: bool, enabled: bool) -> Response {
    let h = if sub.is_empty() { 24.0 } else { 36.0 };
    let (r, resp) =
        ui.allocate_exact_size(vec2(ui.available_width(), h), if enabled { Sense::click() } else { Sense::hover() });
    resp.widget_info(|| match on {
        Some(on) => egui::WidgetInfo::selected(egui::Role::CheckBox, enabled, on, label),
        None => egui::WidgetInfo::labeled(egui::Role::Button, enabled, label),
    });
    let p = ui.painter();
    if resp.hovered() && enabled {
        p.rect_filled(r, 4.0, col::BTN);
    }
    let mut x = r.min.x + 6.0;
    if let Some(on) = on {
        let b = Rect::from_center_size(pos2(x + 7.0, r.min.y + 12.0), vec2(14.0, 14.0));
        p.rect_filled(b, 3.0, if on { col::GREEN } else { col::WELL });
        p.rect_stroke(b, 3.0, Stroke::new(1.0, if on { col::GREEN } else { col::EDGE }), StrokeKind::Inside);
        if on {
            let (a, m, z) = (
                pos2(b.min.x + 3.0, b.center().y),
                pos2(b.min.x + 6.0, b.max.y - 4.0),
                pos2(b.max.x - 3.0, b.min.y + 4.0),
            );
            p.line_segment([a, m], Stroke::new(2.0, col::BG));
            p.line_segment([m, z], Stroke::new(2.0, col::BG));
        }
        x += 22.0;
    }
    let tag_w = if tag.is_empty() { 0.0 } else { 54.0 };
    let clip = Rect::from_min_max(pos2(x, r.min.y), pos2(r.max.x - tag_w - 4.0, r.max.y));
    let tc = if !enabled {
        col::FAINT
    } else if warn && on.is_none() {
        col::RED
    } else {
        col::TEXT
    };
    p.with_clip_rect(clip).text(pos2(x, r.min.y + 12.0), Align2::LEFT_CENTER, label, FontId::proportional(12.5), tc);
    if !sub.is_empty() {
        p.with_clip_rect(clip).text(
            pos2(x, r.min.y + 27.0),
            Align2::LEFT_CENTER,
            sub,
            FontId::proportional(10.5),
            if warn { col::AMBER } else { col::DIM },
        );
    }
    if !tag.is_empty() {
        let t = Rect::from_min_size(pos2(r.max.x - tag_w, r.min.y + 4.0), vec2(tag_w - 4.0, 16.0));
        p.rect_stroke(t, 3.0, Stroke::new(1.0, col::DIM), StrokeKind::Inside);
        p.text(t.center(), Align2::CENTER_CENTER, tag.to_uppercase(), FontId::proportional(8.5), col::DIM);
    }
    resp
}

/// A field drawn over `r` to edit `text` (`name`: what a screen reader calls
/// it): Enter or leaving it gives the text (`Some`), Escape gives up
/// (`Some(None)`); `None` while editing.
pub(crate) fn edit_field(
    ui: &mut Ui,
    r: Rect,
    text: &mut String,
    limit: usize,
    focus: bool,
    name: &str,
) -> Option<Option<String>> {
    let resp = ui
        .put(
            r,
            egui::TextEdit::singleline(text)
                .char_limit(limit)
                .font(FontId::proportional(13.0))
                .desired_width(r.width()),
        )
        .accessible_name(name);
    if focus {
        resp.request_focus();
    }
    if ui.input(|i| i.key_pressed(Key::Escape)) {
        return Some(None);
    }
    if resp.lost_focus() {
        return Some(Some(text.trim().to_string()));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scene_names_follow_the_mixers_rule() {
        for n in ["Live", "Q&A (late)", "Intro, loud!", "Ça va", "a-b_c.d+e'f"] {
            assert!(scene_name_ok(n), "{n}");
        }
        for n in ["", ".hidden", "Live/Show", "Intro: loud", "Q?", &"x".repeat(41)] {
            assert!(!scene_name_ok(n), "{n}");
        }
    }

    #[test]
    fn a_downloaded_update_offers_itself() {
        let u = |phase: &str, can_install: bool| crate::state::Update {
            phase: phase.into(),
            latest: Some("2.9.30".into()),
            can_install,
            ..Default::default()
        };
        assert_eq!(update_label(&u("prepared", false)), "Update to 2.9.30…", "downloaded");
        assert_eq!(update_label(&u("idle", true)), "Update to 2.9.30…", "the server can install it");
        assert_eq!(update_label(&u("available", false)), "Update to 2.9.30…");
        assert_eq!(update_label(&u("ready", true)), "Restart to finish the update…");
        assert_eq!(update_label(&u("idle", false)), "Check for updates…");
    }

    #[test]
    fn patterns_are_escaped_as_the_page_does() {
        assert_eq!(re_escape("Firefox"), "Firefox");
        assert_eq!(re_escape("a.b (c)"), "a\\.b \\(c\\)");
    }
}
