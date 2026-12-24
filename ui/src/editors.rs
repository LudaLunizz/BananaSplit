//! The two editors a strip or bus opens: the EQ (six bands on a curve, as
//! the page's EQ dialog) and, on strips, clean-up and dynamics (hum
//! remover, noise suppressor, gate, compressor, ducker, clip guard). The
//! same commands as the page: `eq`, `band`, `eqreset`, `hum`, `denoise`,
//! `gate`, `comp`, `duck`, `clipguard`, `dynset`, `dynreset`. Strips also
//! open the Passion Fruit tone pad (`passion`): one point in a circle.

use crate::state::{Band, STRIPS, State};
use crate::view::{Mixer, Sink, col, id};
use eframe::egui::{self, Align2, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use std::f64::consts::PI;

/// The band types: the name in commands and what the page calls it.
pub const KINDS: [(&str, &str); 6] = [
    ("bell", "Bell"),
    ("lowshelf", "Low shelf"),
    ("highshelf", "High shelf"),
    ("lowcut", "Low cut"),
    ("highcut", "High cut"),
    ("notch", "Notch"),
];

/// Lowest and highest frequency on the graph, Hz.
const FMIN: f64 = 20.0;
const FMAX: f64 = 20000.0;
/// The graph's gain range, ± dB.
const GMAX: f64 = 24.0;

/// The gate's settings: `dynset` key, label, unit, lowest, highest.
pub const GATE: [(&str, &str, &str, f64, f64); 5] = [
    ("gate_threshold", "Threshold", "dB", -80.0, 0.0),
    ("gate_range", "Range", "dB", -80.0, 0.0),
    ("gate_attack", "Attack", "ms", 0.1, 50.0),
    ("gate_hold", "Hold", "ms", 0.0, 2000.0),
    ("gate_release", "Release", "ms", 5.0, 4000.0),
];
/// The compressor's settings.
pub const COMP: [(&str, &str, &str, f64, f64); 6] = [
    ("comp_threshold", "Threshold", "dB", -60.0, 0.0),
    ("comp_ratio", "Ratio", ":1", 1.0, 20.0),
    ("comp_knee", "Knee", "dB", 0.0, 24.0),
    ("comp_attack", "Attack", "ms", 0.1, 200.0),
    ("comp_release", "Release", "ms", 10.0, 4000.0),
    ("comp_makeup", "Make-up", "dB", 0.0, 24.0),
];
/// The noise suppressor's setting.
pub const DENOISE: [(&str, &str, &str, f64, f64); 1] = [("denoise_amount", "Amount", "%", 0.0, 100.0)];
/// The ducker's settings after its key strip (`duck_key`, a list of its own).
pub const DUCK: [(&str, &str, &str, f64, f64); 5] = [
    ("duck_threshold", "Threshold", "dB", -80.0, 0.0),
    ("duck_depth", "Depth", "dB", -60.0, 0.0),
    ("duck_attack", "Attack", "ms", 1.0, 1000.0),
    ("duck_hold", "Hold", "ms", 0.0, 3000.0),
    ("duck_release", "Release", "ms", 10.0, 5000.0),
];
/// The clip guard's setting.
pub const GUARD: [(&str, &str, &str, f64, f64); 1] = [("clipguard_ceiling", "Ceiling", "dB", -24.0, 0.0)];

/// Does a band of this type have a gain?
pub fn has_gain(kind: &str) -> bool {
    matches!(kind, "bell" | "lowshelf" | "highshelf")
}

/// The RBJ cookbook biquad of a band, normalised: `[b0, b1, b2, a1, a2]`
/// (the same formulas as the mixer's eq.rs and the page).
pub fn biquad(kind: &str, f0: f64, g: f64, q: f64, fs: f64) -> [f64; 5] {
    let f = f0.clamp(FMIN, 0.49 * fs);
    let w0 = 2.0 * PI * f / fs;
    let (cw, sw) = (w0.cos(), w0.sin());
    let al = sw / (2.0 * q.max(0.01));
    let a = 10f64.powf(g / 40.0);
    let sa = a.sqrt();
    let (b0, b1, b2, a0, a1, a2) = match kind {
        "bell" => (1.0 + al * a, -2.0 * cw, 1.0 - al * a, 1.0 + al / a, -2.0 * cw, 1.0 - al / a),
        "lowshelf" => (
            a * ((a + 1.0) - (a - 1.0) * cw + 2.0 * sa * al),
            2.0 * a * ((a - 1.0) - (a + 1.0) * cw),
            a * ((a + 1.0) - (a - 1.0) * cw - 2.0 * sa * al),
            (a + 1.0) + (a - 1.0) * cw + 2.0 * sa * al,
            -2.0 * ((a - 1.0) + (a + 1.0) * cw),
            (a + 1.0) + (a - 1.0) * cw - 2.0 * sa * al,
        ),
        "highshelf" => (
            a * ((a + 1.0) + (a - 1.0) * cw + 2.0 * sa * al),
            -2.0 * a * ((a - 1.0) + (a + 1.0) * cw),
            a * ((a + 1.0) + (a - 1.0) * cw - 2.0 * sa * al),
            (a + 1.0) - (a - 1.0) * cw + 2.0 * sa * al,
            2.0 * ((a - 1.0) - (a + 1.0) * cw),
            (a + 1.0) - (a - 1.0) * cw - 2.0 * sa * al,
        ),
        "lowcut" => ((1.0 + cw) / 2.0, -(1.0 + cw), (1.0 + cw) / 2.0, 1.0 + al, -2.0 * cw, 1.0 - al),
        "highcut" => ((1.0 - cw) / 2.0, 1.0 - cw, (1.0 - cw) / 2.0, 1.0 + al, -2.0 * cw, 1.0 - al),
        _ => (1.0, -2.0 * cw, 1.0, 1.0 + al, -2.0 * cw, 1.0 - al),
    };
    [b0 / a0, b1 / a0, b2 / a0, a1 / a0, a2 / a0]
}

/// A biquad's gain at `f` Hz, dB.
pub fn band_db(c: &[f64; 5], f: f64, fs: f64) -> f64 {
    let [b0, b1, b2, a1, a2] = *c;
    let w = 2.0 * PI * f.min(0.49 * fs) / fs;
    let (c1, s1, c2, s2) = (w.cos(), w.sin(), (2.0 * w).cos(), (2.0 * w).sin());
    let num = (b0 + b1 * c1 + b2 * c2).powi(2) + (b1 * s1 + b2 * s2).powi(2);
    let den = (1.0 + a1 * c1 + a2 * c2).powi(2) + (a1 * s1 + a2 * s2).powi(2);
    10.0 * (num / den).log10()
}

/// `120 Hz`, `1.50 kHz`, `16.0 kHz`.
pub fn fmt_f(f: f64) -> String {
    if f < 1000.0 {
        format!("{f:.0} Hz")
    } else if f < 10000.0 {
        format!("{:.2} kHz", f / 1000.0)
    } else {
        format!("{:.1} kHz", f / 1000.0)
    }
}

/// Which editor is open, for which channel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Editor {
    /// The EQ of a channel.
    Eq(usize),
    /// A strip's clean-up and dynamics.
    Dyn(usize),
    /// A strip's Passion Fruit tone pad.
    Passion(usize),
}

/// A frequency on the graph's x axis (log), 0..1.
fn fx(f: f64) -> f64 {
    (f.clamp(FMIN, FMAX) / FMIN).ln() / (FMAX / FMIN).ln()
}

fn xf(x: f64) -> f64 {
    FMIN * (FMAX / FMIN).powf(x.clamp(0.0, 1.0))
}

impl Mixer {
    /// Open an editor (closing any other).
    pub(crate) fn open_editor(&mut self, e: Editor) {
        self.editor = Some(e);
        self.ov.open = None;
    }

    /// The band `k` of channel `ch` as shown: the state's, with what is
    /// held (being changed) on top.
    fn band(&self, ch: usize, k: usize, b: &Band, now: f64) -> Band {
        let key = |f: &str| format!("band{ch}/{k}/{f}");
        let t = self.held(&key("type"), KINDS.iter().position(|(n, _)| *n == b.1).unwrap_or(0) as f64, now);
        Band(
            u8::from(self.held(&key("on"), f64::from(b.0), now) > 0.5),
            KINDS[(t as usize).min(KINDS.len() - 1)].0.to_string(),
            self.held(&key("f"), b.2, now),
            self.held(&key("g"), b.3, now),
            self.held(&key("q"), b.4, now),
        )
    }

    /// Send one field of a band and hold it.
    #[allow(clippy::too_many_arguments)]
    fn set_band(&mut self, sink: &dyn Sink, ch: usize, k: usize, field: &str, v: f64, text: &str, now: f64) {
        let key = format!("band{ch}/{k}/{field}");
        self.hold(&key, v, now);
        sink.send(&key, &[("op", "band"), ("ch", &ch.to_string()), ("band", &k.to_string()), (field, text)]);
    }

    /// Draw the open editor, if any.
    pub(crate) fn editors(&mut self, ctx: &egui::Context, now: f64, s: &State, sink: &dyn Sink) {
        let Some(e) = self.editor else { return };
        let ch = match e {
            Editor::Eq(c) | Editor::Dyn(c) | Editor::Passion(c) => c,
        };
        if ch >= s.ch.len() {
            self.editor = None;
            return;
        }
        let mut close = false;
        let m = egui::Modal::new(id(("editor", ch)))
            .frame(
                egui::Frame::new()
                    .fill(col::CARD)
                    .stroke(Stroke::new(1.0, col::EDGE))
                    .corner_radius(8)
                    .inner_margin(16.0),
            )
            .show(ctx, |ui| match e {
                Editor::Eq(ch) => close = self.eq_editor(ui, now, s, ch, sink),
                Editor::Dyn(ch) => close = self.dyn_editor(ui, now, s, ch, sink),
                Editor::Passion(ch) => close = self.passion_editor(ui, now, s, ch, sink),
            });
        if close || m.should_close() {
            self.editor = None;
        }
    }

    fn eq_editor(&mut self, ui: &mut Ui, now: f64, s: &State, ch: usize, sink: &dyn Sink) -> bool {
        let c = &s.ch[ch];
        let chs = ch.to_string();
        let mut close = false;
        ui.set_width(900.0);
        let on_key = format!("eq{ch}");
        let on = self.held(&on_key, if c.eq.on { 1.0 } else { 0.0 }, now) > 0.5;
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(format!("EQ · {} {}", c.id, c.name)).size(16.0).color(col::TEXT));
            ui.add_space(12.0);
            if ui.add(egui::Button::new(if on { "On" } else { "Off" }).selected(on)).clicked() {
                self.hold(&on_key, if on { 0.0 } else { 1.0 }, now);
                sink.send(&on_key, &[("op", "eq"), ("ch", &chs), ("v", if on { "0" } else { "1" })]);
            }
            if ui.button("Reset bands").on_hover_text("All bands back to flat").clicked() {
                sink.act(&[("op", "eqreset"), ("ch", &chs)]); // a key of its own per channel
                self.drop_holds(&format!("band{ch}/")); // the sliders show the reset at once
            }
            if ui.button("Close").clicked() {
                close = true;
            }
        });
        ui.add_space(8.0);
        let fs = if s.sr > 0 { f64::from(s.sr) } else { 48000.0 };
        let bands: Vec<Band> = c.eq.b.iter().enumerate().map(|(k, b)| self.band(ch, k, b, now)).collect();

        // the graph
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 270.0), Sense::hover());
        let p = ui.painter().clone();
        p.rect_filled(r, 6.0, col::WELL);
        let inner = r.shrink2(vec2(30.0, 14.0));
        let gx = |f: f64| inner.min.x + inner.width() * fx(f) as f32;
        let gy = |g: f64| inner.center().y - (g / GMAX) as f32 * inner.height() / 2.0;
        for f in [50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10000.0] {
            let x = gx(f);
            p.line_segment([pos2(x, inner.min.y), pos2(x, inner.max.y)], Stroke::new(1.0, col::EDGE));
            let t = if f >= 1000.0 { format!("{}k", f / 1000.0) } else { format!("{f}") };
            p.text(pos2(x + 3.0, r.max.y - 4.0), Align2::LEFT_BOTTOM, t, FontId::proportional(10.0), col::FAINT);
        }
        for g in [-18.0, -12.0, -6.0, 0.0, 6.0, 12.0, 18.0] {
            let y = gy(g);
            let c0 = if g == 0.0 { col::DIM } else { col::EDGE };
            p.line_segment([pos2(inner.min.x, y), pos2(inner.max.x, y)], Stroke::new(1.0, c0));
            let t = if g > 0.0 { format!("+{g}") } else { format!("{g}") };
            p.text(pos2(r.min.x + 4.0, y), Align2::LEFT_CENTER, t, FontId::proportional(10.0), col::FAINT);
        }
        let coefs: Vec<[f64; 5]> = bands.iter().map(|b| biquad(&b.1, b.2, b.3, b.4, fs)).collect();
        let curve = |db: &dyn Fn(f64) -> f64| -> Vec<Pos2> {
            (0..=200)
                .map(|i| {
                    let f = xf(f64::from(i) / 200.0);
                    pos2(gx(f), gy(db(f).clamp(-GMAX, GMAX)))
                })
                .collect()
        };
        for (k, b) in bands.iter().enumerate() {
            if b.on() && !(has_gain(&b.1) && b.3 == 0.0) {
                let pts = curve(&|f| band_db(&coefs[k], f, fs));
                p.add(egui::Shape::line(pts, Stroke::new(1.0, col::BLUE.gamma_multiply(0.45))));
            }
        }
        let sum = curve(&|f| {
            if !on {
                return 0.0;
            }
            bands.iter().zip(&coefs).filter(|(b, _)| b.on()).map(|(_, c)| band_db(c, f, fs)).sum()
        });
        p.add(egui::Shape::line(sum, Stroke::new(2.5, if on { col::GREEN } else { col::DIM })));
        // the handles: drag for frequency (and gain), scroll for Q
        for (k, b) in bands.iter().enumerate() {
            let y = if has_gain(&b.1) { gy(b.3) } else { gy(0.0) };
            let c0 = pos2(gx(b.2), y);
            let hr = Rect::from_center_size(c0, vec2(24.0, 24.0));
            let resp = ui.interact(hr, id(("eqh", ch, k)), Sense::drag());
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Slider, true, format!("Band {}", k + 1)));
            if resp.dragged()
                && let Some(pos) = resp.interact_pointer_pos()
            {
                let f = (xf(f64::from((pos.x - inner.min.x) / inner.width())) * 10.0).round() / 10.0;
                self.set_band(sink, ch, k, "f", f, &format!("{f:.1}"), now);
                if has_gain(&b.1) {
                    let g = ((f64::from((inner.center().y - pos.y) / (inner.height() / 2.0)) * GMAX)
                        .clamp(-24.0, 24.0)
                        * 10.0)
                        .round()
                        / 10.0;
                    self.set_band(sink, ch, k, "g", g, &format!("{g:.1}"), now);
                }
            }
            if resp.hovered() {
                let scroll = ui.input(|i| i.smooth_scroll_delta.y);
                if scroll != 0.0 {
                    let q = (b.4 * (1.0 + f64::from(scroll) * 0.004)).clamp(0.1, 30.0);
                    let q = (q * 100.0).round() / 100.0;
                    self.set_band(sink, ch, k, "q", q, &format!("{q:.2}"), now);
                }
            }
            let fill = if b.on() && on { col::GREEN } else { col::BTN };
            p.circle_filled(c0, 11.0, fill);
            p.circle_stroke(c0, 11.0, Stroke::new(1.0, col::TEXT.gamma_multiply(0.6)));
            p.text(c0, Align2::CENTER_CENTER, (k + 1).to_string(), FontId::proportional(12.0), col::BG);
        }
        ui.add_space(10.0);

        // the band cards
        ui.columns(6, |cols| {
            // (a mixer of another version may send more: six columns)
            for (k, b) in bands.iter().enumerate().take(6) {
                let ui = &mut cols[k];
                egui::Frame::new().fill(col::WELL).corner_radius(6).inner_margin(8.0).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(format!("Band {}", k + 1)).color(col::TEXT));
                        let bon = b.on();
                        if ui.add(egui::Button::new(if bon { "On" } else { "Off" }).selected(bon)).clicked() {
                            let v = if bon { 0.0 } else { 1.0 };
                            self.set_band(sink, ch, k, "on", v, if bon { "0" } else { "1" }, now);
                        }
                    });
                    let mut t = KINDS.iter().position(|(n, _)| *n == b.1).unwrap_or(0);
                    egui::ComboBox::from_id_salt(("type", ch, k))
                        .width(ui.available_width())
                        .selected_text(KINDS[t].1)
                        .show_ui(ui, |ui| {
                            for (i, (_, label)) in KINDS.iter().enumerate() {
                                ui.selectable_value(&mut t, i, *label);
                            }
                        });
                    if KINDS[t].0 != b.1 {
                        self.set_band(sink, ch, k, "type", t as f64, KINDS[t].0, now);
                    }
                    let mut f = b.2;
                    let speed = b.2 * 0.005;
                    let rf = ui.add(
                        egui::DragValue::new(&mut f)
                            .range(20.0..=20000.0)
                            .speed(speed)
                            .custom_formatter(|v, _| fmt_f(v))
                            .custom_parser(parse_f),
                    );
                    if rf.changed() {
                        let f = (f * 10.0).round() / 10.0;
                        self.set_band(sink, ch, k, "f", f, &format!("{f:.1}"), now);
                    }
                    let mut g = b.3;
                    let rg = ui.add_enabled(
                        has_gain(&b.1),
                        egui::DragValue::new(&mut g).range(-24.0..=24.0).speed(0.1).suffix(" dB").max_decimals(1),
                    );
                    if rg.changed() {
                        self.set_band(sink, ch, k, "g", g, &format!("{g:.1}"), now);
                    }
                    let mut q = b.4;
                    let rq =
                        ui.add(egui::DragValue::new(&mut q).range(0.1..=30.0).speed(0.01).prefix("Q ").max_decimals(2));
                    if rq.changed() {
                        self.set_band(sink, ch, k, "q", q, &format!("{q:.2}"), now);
                    }
                });
            }
        });
        close
    }

    fn dyn_editor(&mut self, ui: &mut Ui, now: f64, s: &State, ch: usize, sink: &dyn Sink) -> bool {
        let c = &s.ch[ch];
        let Some(d) = c.dynamics.clone() else { return true };
        let chs = ch.to_string();
        let mut close = false;
        ui.set_width(760.0);
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(format!("Clean-up & dynamics · {} {}", c.id, c.name)).size(16.0).color(col::TEXT),
            );
            ui.add_space(12.0);
            if ui
                .button("Voice preset")
                .on_hover_text(
                    "Voice clean-up: hum remover on 50 Hz, noise suppressor on at 100 %, EQ on with band 1 a low cut \
                     at 100 Hz and band 6 a high cut at 16 kHz (bands 2 to 5 stay as they are)",
                )
                .clicked()
            {
                for f in [
                    vec![("op", "hum"), ("ch", chs.as_str()), ("v", "50")],
                    vec![("op", "denoise"), ("ch", &chs), ("v", "1")],
                    vec![("op", "dynset"), ("ch", &chs), ("key", "denoise_amount"), ("v", "100")],
                    vec![
                        ("op", "band"),
                        ("ch", &chs),
                        ("band", "0"),
                        ("on", "1"),
                        ("type", "lowcut"),
                        ("f", "100"),
                        ("q", "0.71"),
                    ],
                    vec![
                        ("op", "band"),
                        ("ch", &chs),
                        ("band", "5"),
                        ("on", "1"),
                        ("type", "highcut"),
                        ("f", "16000"),
                        ("q", "0.71"),
                    ],
                    vec![("op", "eq"), ("ch", &chs), ("v", "1")],
                ] {
                    // each its own key: none replaces another
                    sink.act(&f);
                }
            }
            if ui
                .button("Reset settings")
                .on_hover_text(
                    "Every gate, compressor, noise suppressor, ducker and clip guard setting back to its default",
                )
                .clicked()
            {
                sink.act(&[("op", "dynreset"), ("ch", &chs)]); // a key of its own per channel
                // the sliders and every switch of the section (hum{ch} as a
                // key, not hum1x: a strip is one digit)
                for k in ["dyn{}/", "hum{}", "dn{}", "gate{}", "comp{}", "duck{}", "cg{}"] {
                    self.drop_holds(&k.replace("{}", &ch.to_string()));
                }
            }
            if ui.button("Close").clicked() {
                close = true;
            }
        });
        ui.add_space(10.0);
        ui.columns(2, |cols| {
            card(&mut cols[0], "Hum remover", |ui| {
                let key = format!("hum{ch}");
                let hum = self.held(&key, f64::from(d.hum), now) as u32;
                ui.horizontal(|ui| {
                    for (v, label) in [(0, "Off"), (50, "50 Hz"), (60, "60 Hz")] {
                        if ui.add(egui::Button::new(label).selected(hum == v)).clicked() && hum != v {
                            self.hold(&key, f64::from(v), now);
                            let t = if v == 0 { "off".to_string() } else { v.to_string() };
                            sink.send(&key, &[("op", "hum"), ("ch", &chs), ("v", &t)]);
                        }
                    }
                });
                note(ui, "Removes mains hum and buzz: narrow notches on the mains frequency and every harmonic up to 1 kHz. Europe 50 Hz, North America 60 Hz.");
            });
            card(&mut cols[1], "Noise suppressor", |ui| {
                self.switch(ui, sink, now, &format!("dn{ch}"), d.dn, &[("op", "denoise"), ("ch", &chs)]);
                self.fields(ui, sink, now, ch, &DENOISE, &d.d);
                gr(ui, "Removed", if d.dn { d.dgr } else { 0.0 }, 40.0, if d.dn { format!("{:.1} dB", d.dgr) } else { "off".into() });
                note(ui, "RNNoise: tells voice from steady noise and turns the noise down. The strip runs 20 ms later while it is on.");
            });
        });
        ui.add_space(8.0);
        ui.columns(2, |cols| {
            card(&mut cols[0], "Gate", |ui| {
                self.switch(ui, sink, now, &format!("gate{ch}"), d.gate, &[("op", "gate"), ("ch", &chs)]);
                self.fields(ui, sink, now, ch, &GATE, &d.g);
                gr(ui, "Gate", if d.gate { d.ggr } else { 0.0 }, 40.0, gate_text(d.gate, d.ggr));
                note(ui, "Mutes the strip while it is quieter than the threshold. Range: how far down it goes when closed (−80 dB = silent).");
            });
            card(&mut cols[1], "Compressor", |ui| {
                self.switch(ui, sink, now, &format!("comp{ch}"), d.comp, &[("op", "comp"), ("ch", &chs)]);
                self.fields(ui, sink, now, ch, &COMP, &d.c);
                gr(ui, "Reduction", if d.comp { d.cgr } else { 0.0 }, 40.0, comp_text(d.comp, d.cgr));
                note(ui, "Above the threshold the level rises only 1/ratio as fast. Make-up gain brings the whole strip back up.");
            });
        });
        ui.add_space(8.0);
        ui.columns(2, |cols| {
            card(&mut cols[0], "Ducker", |ui| {
                self.switch(ui, sink, now, &format!("duck{ch}"), d.dk, &[("op", "duck"), ("ch", &chs)]);
                // the key strip: every strip in use (and the key) by number and name
                let hk = format!("dyn{ch}/duck_key");
                let key = self.held(&hk, d.k.first().copied().unwrap_or(1.0), now).round().clamp(1.0, STRIPS as f64) as usize;
                let name = |i: usize| {
                    let c = &s.ch[i - 1];
                    let n = if c.name.is_empty() { format!("Strip {}", c.id) } else { format!("{} {}", c.id, c.name) };
                    if i == ch + 1 { format!("{n} (itself: no ducking)") } else { n }
                };
                egui::ComboBox::from_id_salt(("duckkey", ch)).selected_text(format!("Ducked by {}", name(key))).show_ui(
                    ui,
                    |ui| {
                        for i in (1..=s.ch.len().min(STRIPS)).filter(|&i| s.in_use(i - 1) || i == key) {
                            if ui.selectable_label(i == key, name(i)).clicked() && i != key {
                                self.hold(&hk, i as f64, now);
                                sink.send(
                                    &hk,
                                    &[("op", "dynset"), ("ch", &chs), ("key", "duck_key"), ("v", &i.to_string())],
                                );
                            }
                        }
                    },
                );
                self.fields(ui, sink, now, ch, &DUCK, d.k.get(1..).unwrap_or(&[]));
                let down = if d.dk { d.kgr } else { 0.0 };
                gr(
                    ui,
                    "Ducked",
                    down,
                    40.0,
                    if !d.dk {
                        "off".into()
                    } else if down > -0.1 {
                        "not now".into()
                    } else {
                        format!("{down:.1} dB")
                    },
                );
                note(ui, "Turns this strip down while the strip it is ducked by sounds: music under your voice, on every bus. A muted key strip ducks nothing.");
            });
            card(&mut cols[1], "Clip guard", |ui| {
                self.switch(ui, sink, now, &format!("cg{ch}"), d.cg, &[("op", "clipguard"), ("ch", &chs)]);
                self.fields(ui, sink, now, ch, &GUARD, &d.cgs);
                let held = if d.cg { d.cggr } else { 0.0 };
                gr(
                    ui,
                    "Held",
                    -held,
                    20.0, // as the page: the clip guard rarely holds more
                    if !d.cg {
                        "off".into()
                    } else if held < 0.1 {
                        "clear".into()
                    } else {
                        format!("−{held:.1} dB")
                    },
                );
                note(ui, "A ceiling at the very end of the strip, after its fader: nothing it sends goes above it, so nothing clips.");
            });
        });
        ui.add_space(8.0);
        note(
            ui,
            "In this order, all before the EQ: hum remover, noise suppressor, gate, compressor. After the fader: ducker, then clip guard. Off, each leaves the strip unchanged.",
        );
        close
    }

    /// The Passion Fruit pad: a round pad, left warm to right bright, up
    /// presence and a subtle echo, down soft. Moving the point switches it on.
    fn passion_editor(&mut self, ui: &mut Ui, now: f64, s: &State, ch: usize, sink: &dyn Sink) -> bool {
        let c = &s.ch[ch];
        let Some(pf) = c.pf else { return true };
        let chs = ch.to_string();
        let (kon, kx, ky) = (format!("pf{ch}"), format!("pf{ch}/x"), format!("pf{ch}/y"));
        let on = self.held(&kon, if pf.on { 1.0 } else { 0.0 }, now) > 0.5;
        let (x, y) = (self.held(&kx, pf.x, now), self.held(&ky, pf.y, now));
        let mut close = false;
        let mut moved: Option<(f64, f64)> = None;
        ui.set_width(360.0);
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(format!("Passion Fruit · {} {}", c.id, c.name)).size(16.0).color(col::TEXT));
        });
        ui.horizontal(|ui| {
            if ui.add(egui::Button::new(if on { "On" } else { "Off" }).selected(on)).clicked() {
                self.hold(&kon, if on { 0.0 } else { 1.0 }, now);
                sink.send(&kon, &[("op", "passion"), ("ch", &chs), ("on", if on { "0" } else { "1" })]);
            }
            if ui.button("Centre").on_hover_text("Back to neutral").clicked() {
                moved = Some((0.0, 0.0));
            }
            if ui.button("Close").clicked() {
                close = true;
            }
        });
        ui.add_space(8.0);
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 300.0), Sense::click_and_drag());
        let words = pf_words(x, y);
        resp.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::Role::Slider,
                true,
                if on { words.clone() } else { format!("off, {words}") },
            )
        });
        let p = ui.painter().clone();
        let (mid, rad) = (r.center(), 130.0_f32);
        p.circle_filled(mid, rad, col::WELL);
        // tint: warm left, bright right, presence on top
        p.circle_filled(mid - vec2(rad * 0.45, 0.0), rad * 0.5, col::AMBER.gamma_multiply(0.10));
        p.circle_filled(mid + vec2(rad * 0.45, 0.0), rad * 0.5, col::BLUE.gamma_multiply(0.10));
        p.circle_filled(mid - vec2(0.0, rad * 0.45), rad * 0.5, col::PURPLE.gamma_multiply(0.10));
        let ring = if on { col::PURPLE } else { col::EDGE };
        p.circle_stroke(mid, rad, Stroke::new(2.0, ring));
        p.circle_stroke(mid, rad * 0.5, Stroke::new(1.0, col::EDGE));
        p.line_segment([mid - vec2(rad, 0.0), mid + vec2(rad, 0.0)], Stroke::new(1.0, col::EDGE));
        p.line_segment([mid - vec2(0.0, rad), mid + vec2(0.0, rad)], Stroke::new(1.0, col::EDGE));
        let f = FontId::proportional(11.0);
        p.text(mid - vec2(rad + 6.0, 0.0), Align2::RIGHT_CENTER, "warm", f.clone(), col::DIM);
        p.text(mid + vec2(rad + 6.0, 0.0), Align2::LEFT_CENTER, "bright", f.clone(), col::DIM);
        p.text(mid - vec2(0.0, rad + 4.0), Align2::CENTER_BOTTOM, "presence + echo", f.clone(), col::DIM);
        p.text(mid + vec2(0.0, rad + 4.0), Align2::CENTER_TOP, "soft", f, col::DIM);
        let dot = mid + vec2(x as f32, -y as f32) * rad;
        let dc = if on { col::AMBER } else { col::DIM };
        p.circle_filled(dot, 11.0, col::PURPLE.gamma_multiply(if on { 1.0 } else { 0.4 }));
        p.circle_filled(dot, 5.0, dc);
        if resp.double_clicked() {
            moved = Some((0.0, 0.0));
        } else if (resp.dragged() || resp.clicked())
            && let Some(at) = resp.interact_pointer_pos()
        {
            let d = (at - mid) / rad;
            moved = Some((f64::from(d.x), f64::from(-d.y)));
        }
        if resp.has_focus() {
            // the arrows stay with the pad (they would move the focus on)
            let arrows = egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() };
            ui.memory_mut(|m| m.set_focus_lock_filter(resp.id, arrows));
            let step = if ui.input(|i| i.modifiers.shift) { 0.01 } else { 0.05 };
            let (dx, dy) = ui.input(|i| {
                let k = |key| if i.key_pressed(key) { 1.0 } else { 0.0 };
                (k(egui::Key::ArrowRight) - k(egui::Key::ArrowLeft), k(egui::Key::ArrowUp) - k(egui::Key::ArrowDown))
            });
            if dx != 0.0 || dy != 0.0 {
                moved = Some((x + dx * step, y + dy * step));
            }
            if ui.input(|i| i.key_pressed(egui::Key::Home)) {
                moved = Some((0.0, 0.0));
            }
        }
        if let Some((nx, ny)) = moved {
            let (nx, ny) = pf_point(nx, ny);
            self.hold(&kon, 1.0, now);
            self.hold(&kx, nx, now);
            self.hold(&ky, ny, now);
            let (xs, ys) = (format!("{nx:.2}"), format!("{ny:.2}"));
            sink.send(&format!("{kon}/pos"), &[("op", "passion"), ("ch", &chs), ("on", "1"), ("x", &xs), ("y", &ys)]);
        }
        ui.add_space(6.0);
        let text = if on { words } else { format!("Off · {words}") };
        ui.label(egui::RichText::new(text).size(13.0).color(col::TEXT));
        ui.label(
            egui::RichText::new(
                "Drag the point. Left warm, right bright; up adds presence and a light echo, down softens. \
                 Double-click or Home: back to the centre. Arrows move it, Shift for small steps.",
            )
            .size(11.0)
            .color(col::DIM),
        );
        close
    }

    /// An On/Off switch sending `fields` + `v`.
    fn switch(&mut self, ui: &mut Ui, sink: &dyn Sink, now: f64, key: &str, on: bool, fields: &[(&str, &str)]) {
        let on = self.held(key, if on { 1.0 } else { 0.0 }, now) > 0.5;
        let clicked =
            ui.horizontal(|ui| ui.add(egui::Button::new(if on { "On" } else { "Off" }).selected(on)).clicked()).inner;
        if clicked {
            self.hold(key, if on { 0.0 } else { 1.0 }, now);
            let mut f = fields.to_vec();
            f.push(("v", if on { "0" } else { "1" }));
            sink.send(key, &f);
        }
    }

    /// The sliders of a section (`dynset`).
    fn fields(
        &mut self,
        ui: &mut Ui,
        sink: &dyn Sink,
        now: f64,
        ch: usize,
        spec: &[(&str, &str, &str, f64, f64)],
        vals: &[f64],
    ) {
        for (i, (key, label, unit, lo, hi)) in spec.iter().enumerate() {
            let hk = format!("dyn{ch}/{key}");
            let mut v = self.held(&hk, vals.get(i).copied().unwrap_or(*lo), now);
            let log = is_log(*lo, *hi);
            let r = ui.add(
                egui::Slider::new(&mut v, *lo..=*hi)
                    .text(*label)
                    .suffix(format!(" {unit}"))
                    .logarithmic(log)
                    .max_decimals(1),
            );
            if r.changed() {
                let v = (v * 10.0).round() / 10.0;
                self.hold(&hk, v, now);
                sink.send(&hk, &[("op", "dynset"), ("ch", &ch.to_string()), ("key", key), ("v", &format!("{v}"))]);
            }
        }
    }
}

/// A slider spread on a log scale: a wide range that starts above 0 (attack,
/// release). One from 0 would start at 1e-6 in egui: 8 decades, the left half
/// of Amount 0-100 % all rounding to 0 (the suppressor off).
fn is_log(lo: f64, hi: f64) -> bool {
    lo > 0.0 && hi / lo > 100.0
}

/// A point kept inside the unit circle and rounded to 0.01, as the mixer stores it.
fn pf_point(x: f64, y: f64) -> (f64, f64) {
    let r = x.hypot(y);
    let (x, y) = if r > 1.0 { (x / r, y / r) } else { (x, y) };
    ((x * 100.0).round() / 100.0, (y * 100.0).round() / 100.0)
}

/// What the pad does, in words (the same as the page).
fn pf_words(x: f64, y: f64) -> String {
    let pc = |v: f64| format!("{} %", (v.abs() * 100.0).round());
    let mut parts = Vec::new();
    if x.abs() >= 0.01 {
        parts.push(format!("{}{}", if x < 0.0 { "warm " } else { "bright " }, pc(x)));
    }
    if y >= 0.01 {
        parts.push(format!("presence and echo {}", pc(y)));
    } else if y <= -0.01 {
        parts.push(format!("soft {}", pc(y)));
    }
    if parts.is_empty() { "neutral".into() } else { parts.join(", ") }
}

/// `1.5k`, `120`, `120 Hz`, `1,5 kHz` as Hz.
fn parse_f(t: &str) -> Option<f64> {
    let t = t.trim().to_lowercase().replace(',', ".");
    let t = t.trim_end_matches("hz").trim();
    let (n, k) = match t.strip_suffix('k') {
        Some(n) => (n.trim(), 1000.0),
        None => (t, 1.0),
    };
    n.parse::<f64>().ok().map(|v| v * k)
}

fn card(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new().fill(col::WELL).corner_radius(6).inner_margin(10.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(egui::RichText::new(title).size(13.0).color(col::TEXT));
        ui.add_space(4.0);
        add(ui);
    });
}

fn note(ui: &mut Ui, t: &str) {
    ui.add(egui::Label::new(egui::RichText::new(t).size(10.5).color(col::DIM)).wrap());
}

/// The gate's line under its sliders, as the page words it: off, open,
/// closed (all the way down) or by how much it is down.
fn gate_text(on: bool, gr: f64) -> String {
    if !on {
        "off".into()
    } else if gr > -1.0 {
        "open".into()
    } else if gr <= -79.5 {
        "closed".into()
    } else {
        format!("{gr:.1} dB")
    }
}

/// How much of a reduction bar `db` fills when `full` dB fill all of it.
fn bar_fraction(db: f64, full: f64) -> f32 {
    (db.abs() / full).clamp(0.0, 1.0) as f32
}

/// The compressor's line: its reduction, or off.
fn comp_text(on: bool, gr: f64) -> String {
    if on { format!("{gr:.1} dB") } else { "off".into() }
}

/// A gain-reduction bar (0 to -40 dB).
fn gr(ui: &mut Ui, label: &str, db: f64, full: f64, text: String) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(label).size(10.5).color(col::DIM));
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width() - 60.0, 6.0), Sense::hover());
        let p = ui.painter();
        p.rect_filled(r, 3.0, col::BG);
        let f = bar_fraction(db, full);
        p.rect_filled(Rect::from_min_size(r.min, vec2(r.width() * f, r.height())), 3.0, col::AMBER);
        p.rect_stroke(r, 3.0, Stroke::new(1.0, col::EDGE), StrokeKind::Inside);
        ui.label(egui::RichText::new(text).size(10.5).color(col::TEXT));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pad_point_stays_in_the_circle_and_reads_as_the_page() {
        assert_eq!(pf_point(2.0, 0.0), (1.0, 0.0));
        let (x, y) = pf_point(1.0, 1.0);
        assert!((x.hypot(y) - 1.0).abs() < 0.01 && x == y);
        assert_eq!(pf_point(-0.304, 0.456), (-0.3, 0.46));
        assert_eq!(pf_words(0.0, 0.0), "neutral");
        assert_eq!(pf_words(-0.35, 0.5), "warm 35 %, presence and echo 50 %");
        assert_eq!(pf_words(0.2, -0.4), "bright 20 %, soft 40 %");
    }

    #[test]
    fn a_bell_peaks_at_its_gain() {
        let c = biquad("bell", 1000.0, 6.0, 1.0, 48000.0);
        assert!((band_db(&c, 1000.0, 48000.0) - 6.0).abs() < 0.01);
        assert!(band_db(&c, 50.0, 48000.0).abs() < 0.2);
    }

    #[test]
    fn a_low_cut_is_3_db_down_at_its_corner_with_q_0_71() {
        let c = biquad("lowcut", 100.0, 0.0, std::f64::consts::FRAC_1_SQRT_2, 48000.0);
        assert!((band_db(&c, 100.0, 48000.0) + 3.01).abs() < 0.05);
        assert!(band_db(&c, 5000.0, 48000.0).abs() < 0.01);
        assert!(band_db(&c, 20.0, 48000.0) < -20.0);
    }

    #[test]
    fn the_gate_and_compressor_lines_say_off_when_they_are_off() {
        assert_eq!(gate_text(false, -30.0), "off", "not 'open' or a level of a gate that is off");
        assert_eq!(gate_text(true, -0.3), "open");
        assert_eq!(gate_text(true, -12.34), "-12.3 dB");
        assert_eq!(gate_text(true, -80.0), "closed", "all the way down, as the page says");
        assert_eq!(comp_text(false, -6.0), "off");
        assert_eq!(comp_text(true, -6.0), "-6.0 dB");
    }

    #[test]
    fn the_clip_guard_bar_is_as_full_as_the_pages() {
        // the page: 0 to 20 dB across the bar for the clip guard, 0 to 40 for the rest
        assert_eq!(bar_fraction(10.0, 20.0), 0.5);
        assert_eq!(bar_fraction(-10.0, 40.0), 0.25, "a reduction is negative");
        assert_eq!(bar_fraction(60.0, 40.0), 1.0, "never past the end");
    }

    #[test]
    fn only_ranges_above_zero_are_logarithmic() {
        for (key, _, _, lo, hi) in GATE.iter().chain(&COMP).chain(&DENOISE).chain(&DUCK).chain(&GUARD) {
            if *lo <= 0.0 {
                assert!(!is_log(*lo, *hi), "{key} starts at {lo}: linear");
            }
        }
        assert!(!is_log(0.0, 100.0), "Amount %");
        assert!(is_log(0.1, 50.0) == (50.0 / 0.1 > 100.0), "gate attack as before");
        assert!(is_log(5.0, 4000.0), "a release");
    }

    #[test]
    fn frequencies_read_and_write() {
        assert_eq!(fmt_f(120.0), "120 Hz");
        assert_eq!(fmt_f(1500.0), "1.50 kHz");
        assert_eq!(fmt_f(16000.0), "16.0 kHz");
        assert_eq!(parse_f("1.5k"), Some(1500.0));
        assert_eq!(parse_f("1,5 kHz"), Some(1500.0));
        assert_eq!(parse_f("120 Hz"), Some(120.0));
        assert_eq!(parse_f("x"), None);
        assert!((xf(fx(440.0)) - 440.0).abs() < 1e-6);
    }
}
