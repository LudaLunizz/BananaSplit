//! The mixer drawn with egui: the page's "Console" look (header, the strips,
//! virtual and output buses in use, the recorder, the footer), laid out by
//! hand in rectangles so it looks the same on every system.
//!
//! Every change goes out through a [`Sink`] as the same `POST /api/cmd`
//! command the page sends; the window never changes the mixer itself. While a
//! control is held (and a moment after), it shows its own value instead of
//! the state's, so a fader does not jump back while its command is on the way.

use crate::state::{BUS_IDS, BUSES, Chan, Layout, NV, STRIPS, State};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Id, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2, pos2,
    vec2,
};
use std::collections::HashMap;

/// Where commands go: the mixer's server ([`crate::net::Link`]) or, in tests,
/// a list.
pub trait Sink {
    /// Send `fields` (`op` first). A later command with the same `key` may
    /// replace this one if it has not gone yet.
    fn send(&self, key: &str, fields: &[(&str, &str)]);

    /// Send `fields` as a command of its own: an action (a menu tick, a
    /// button), never replaced by a later one (only the very same command
    /// waiting twice goes once).
    fn act(&self, fields: &[(&str, &str)]) {
        self.send(&crate::net::form(fields), fields);
    }

    /// `GET path` in the background (the channel menu's device list).
    fn fetch(&self, _path: &str) {}

    /// The last answer to `GET path`, if one came.
    fn got(&self, _path: &str) -> Option<Result<String, String>> {
        None
    }
}

/// The colours of the Console look (dark).
pub mod col {
    use eframe::egui::Color32;
    /// The window's background.
    pub const BG: Color32 = Color32::from_rgb(0x15, 0x17, 0x1b);
    /// A card (strip, bus, recorder, menu).
    pub const CARD: Color32 = Color32::from_rgb(0x1e, 0x21, 0x27);
    /// Sunken parts: meters, fields.
    pub const WELL: Color32 = Color32::from_rgb(0x11, 0x13, 0x16);
    /// Card borders and grid lines.
    pub const EDGE: Color32 = Color32::from_rgb(0x2c, 0x30, 0x38);
    /// A button that is off.
    pub const BTN: Color32 = Color32::from_rgb(0x2a, 0x2e, 0x36);
    /// Main text: names and values.
    pub const TEXT: Color32 = Color32::from_rgb(0xe6, 0xe8, 0xec);
    /// Labels and second lines.
    pub const DIM: Color32 = Color32::from_rgb(0x8a, 0x90, 0x9c);
    /// Scale marks, unlit dots.
    pub const FAINT: Color32 = Color32::from_rgb(0x55, 0x5b, 0x66);
    /// Inputs, on, the engine running.
    pub const GREEN: Color32 = Color32::from_rgb(0x3f, 0xd2, 0x8a);
    /// Meters from -12 dB, the limiter.
    pub const AMBER: Color32 = Color32::from_rgb(0xf0, 0xb4, 0x3c);
    /// Meters from -3 dB, recording, errors.
    pub const RED: Color32 = Color32::from_rgb(0xec, 0x5b, 0x5b);
    /// Virtual buses V1-V5.
    pub const BLUE: Color32 = Color32::from_rgb(0x4a, 0x8c, 0xff);
    /// The border of the buses that play to the output you listen on (the
    /// page's `--listen`).
    pub const LISTEN: Color32 = Color32::from_rgb(0x4f, 0x9d, 0xff);
    /// Output buses B1-B3, recorder choices.
    pub const PURPLE: Color32 = Color32::from_rgb(0xa8, 0x7c, 0xff);
    /// Output bus cards, VBAN on.
    pub const YELLOW: Color32 = Color32::from_rgb(0xe8, 0xc5, 0x47);
    /// MUTE when on.
    pub const MUTE: Color32 = Color32::from_rgb(0xd9, 0x4c, 0x4c);
    /// SOLO when on.
    pub const SOLO: Color32 = Color32::from_rgb(0xe8, 0xc5, 0x47);
}

/// The fader and meter scale: dB to the fraction of the height from the top
/// (+12 at the top, -60 at the bottom, more room around 0 dB).
const SCALE: [(f64, f32); 6] = [(12.0, 0.0), (0.0, 0.2), (-12.0, 0.45), (-24.0, 0.7), (-36.0, 0.85), (-60.0, 1.0)];

/// Does a bus connected to `conn` (clients joined by ` + `) play to the
/// output `listen` you listen on? The page's `paintRing` asks the same.
fn listens(listen: Option<&str>, conn: &str) -> bool {
    listen.is_some_and(|l| !l.is_empty() && conn.split(" + ").any(|c| c == l))
}

/// `db` as a fraction of the scale's height, from the top.
pub fn db_to_frac(db: f64) -> f32 {
    let db = db.clamp(-60.0, 12.0);
    for w in SCALE.windows(2) {
        let ((a, fa), (b, fb)) = (w[0], w[1]);
        if db <= a && db >= b {
            let t = ((a - db) / (a - b)) as f32;
            return fa + (fb - fa) * t;
        }
    }
    1.0
}

/// The fraction of the height from the top back to dB, rounded to 0.1.
pub fn frac_to_db(f: f32) -> f64 {
    let f = f.clamp(0.0, 1.0);
    for w in SCALE.windows(2) {
        let ((a, fa), (b, fb)) = (w[0], w[1]);
        if f >= fa && f <= fb {
            let db = a + (b - a) * f64::from((f - fa) / (fb - fa));
            return (db * 10.0).round() / 10.0;
        }
    }
    -60.0
}

/// Input gain as the page writes it: `0 dB`, `+06 dB`, `-12 dB`.
pub fn fmt_trim(v: f64) -> String {
    let r = v.round() as i64;
    if r == 0 { "0 dB".into() } else { format!("{r:+03} dB") }
}

/// The fader's value: `00.0`, `-03.0`, `+06.5`.
pub fn fmt_gain(v: f64) -> String {
    let v = (v * 10.0).round() / 10.0;
    if v == 0.0 {
        "00.0".into()
    } else if v > 0.0 {
        format!("+{v:04.1}")
    } else {
        format!("-{:04.1}", -v)
    }
}

/// Pan: `C`, `L25`, `R100`.
pub fn fmt_pan(v: f64) -> String {
    let p = (v * 100.0).round() as i64;
    match p {
        0 => "C".into(),
        p if p < 0 => format!("L{}", -p),
        p => format!("R{p}"),
    }
}

/// The buses a bus reaches through its sends, as a mask over the buses
/// (bit 0 = V1), itself not included.
pub fn reach(state: &State, bus: usize) -> u32 {
    let buses = state.buses();
    let mut seen = 0u32;
    let mut todo = vec![bus];
    while let Some(b) = todo.pop() {
        let Some(c) = buses.get(b) else { continue };
        for t in 0..BUSES {
            if (c.routes >> t) & 1 == 1 && (seen >> t) & 1 == 0 {
                seen |= 1 << t;
                todo.push(t);
            }
        }
    }
    seen & !(1 << bus)
}

/// The window's own memory: held values and peak holds.
#[derive(Default)]
pub struct Mixer {
    /// Values the window shows instead of the state's, until a time.
    holds: HashMap<String, (f64, f64)>,
    /// Per channel: the peak shown and when it was set.
    peaks: HashMap<usize, (f64, f64)>,
    /// Menus, dialogs and fields open over the mixer.
    pub(crate) ov: crate::menus::Overlay,
    /// The EQ or dynamics editor that is open.
    pub(crate) editor: Option<crate::editors::Editor>,
    /// The dialog that is open.
    pub(crate) dialog: Option<crate::dialogs::Dialog>,
    /// What the dialogs keep.
    pub(crate) dlg: crate::dialogs::DialogState,
    /// The takes list's revision last fetched, and when.
    takes_rev: Option<u64>,
    takes_at: f64,
    /// The waveform last asked for: what, for which length, when, how often.
    wave_asked: Option<WaveAsked>,
    /// The recorder card's Soundboard tab: it shows pads 1-9 instead of the
    /// multitrack controls.
    sb_pads: bool,
    /// When the pads' names and icons were last asked for (`GET /api/soundboard`).
    sb_asked: Option<f64>,
    /// The icon being typed in a pad's menu.
    sb_icon: String,
    /// The sound file path being typed in a pad's menu.
    sb_file: String,
}

/// What `GET /api/soundboard` answers: the Soundboard's first pads.
#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct SbPads {
    pads: Vec<SbPad>,
}

#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct SbPad {
    name: String,
    icon: String,
}

/// "Music (V1)": a channel's name with its id after it, or the id alone.
fn name_of(s: &State, ch: usize) -> String {
    let c = &s.ch[ch];
    if c.name.is_empty() || c.name == c.id { c.id.clone() } else { format!("{} ({})", c.name, c.id) }
}

/// The waveform asked for: a take that grows (it was being recorded) or an
/// answer that failed is asked for again.
#[derive(Debug, Clone, PartialEq)]
struct WaveAsked {
    path: String,
    secs: f64,
    at: f64,
    tries: u32,
}

/// Seconds between tries of a waveform that failed, and how many.
const WAVE_RETRY: f64 = 2.0;
const WAVE_TRIES: u32 = 5;

/// Ask for the waveform at `path` (a take `secs` long) now? Not while
/// recording (the take is still growing: asked once it stops, as the page
/// does); again when the take's length changed, or after a failed answer.
fn ask_wave(last: Option<&WaveAsked>, path: &str, secs: f64, rec_on: bool, failed: bool, now: f64) -> bool {
    match last {
        Some(a) if a.path == path => {
            !rec_on && (a.secs != secs || (failed && a.tries < WAVE_TRIES && now - a.at >= WAVE_RETRY))
        }
        _ => true,
    }
}

/// Ask `GET` again? When what it answers changed, or (as the page does) a
/// failed answer, a busy mixer, after 2 s.
pub(crate) fn refetch(changed: bool, failed: bool, asked_at: f64, now: f64) -> bool {
    changed || (failed && now - asked_at >= 2.0)
}

/// The size the layout is drawn for (points), with the classic 11 channels
/// in use: a smaller window scales it down.
const DESIGN: (f32, f32) = (1240.0, 700.0);
const DESIGN_CH: usize = 11;
/// Each channel in use past [`DESIGN_CH`] widens the layout by a card and
/// its gap, so it zooms out instead of squeezing the cards (as on the page).
const STRIP_W: f32 = 86.0;

/// How long a control keeps its own value after it was let go, s.
const HOLD: f64 = 0.8;

/// A bus limiter dragged on the meter goes from -40 to 0 dB (as on the
/// page); off is +12 dB, the top of the scale.
const LIM_MIN: f64 = -40.0;
const LIM_OFF: f64 = 12.0;

/// Route buttons in one row, at most: more wrap into two rows [`ROW_GAP`]
/// apart (8 in one row leave each too narrow for its label). A bus's id
/// needs more room than a strip's digit.
const ROW_MAX_BUSES: usize = 5;
const ROW_MAX_STRIPS: usize = 6;
const ROW_GAP: f32 = 3.0;

struct Ctx<'a> {
    now: f64,
    sink: &'a dyn Sink,
}

impl Mixer {
    pub(crate) fn held(&self, key: &str, server: f64, now: f64) -> f64 {
        match self.holds.get(key) {
            Some(&(v, until)) if until > now => v,
            _ => server,
        }
    }

    /// Let go of every held value whose key starts with `prefix` (a reset:
    /// the sliders show what the mixer says, not what was dragged to).
    pub(crate) fn drop_holds(&mut self, prefix: &str) {
        self.holds.retain(|k, _| !k.starts_with(prefix));
    }

    pub(crate) fn hold(&mut self, key: &str, v: f64, now: f64) {
        self.holds.insert(key.to_string(), (v, now + HOLD));
    }

    fn flag(&mut self, cx: &Ctx, key: &str, server: bool) -> bool {
        self.held(key, if server { 1.0 } else { 0.0 }, cx.now) > 0.5
    }

    /// A flag was clicked: hold its new value and send it.
    fn toggle(&mut self, cx: &Ctx, key: &str, now_on: bool, fields: &[(&str, &str)]) {
        let v = !now_on;
        self.hold(key, if v { 1.0 } else { 0.0 }, cx.now);
        let mut f: Vec<(&str, &str)> = fields.to_vec();
        f.push(("v", if v { "1" } else { "0" }));
        cx.sink.send(key, &f);
    }

    fn peak(&mut self, ch: usize, db: f64, now: f64) -> f64 {
        let e = self.peaks.entry(ch).or_insert((-60.0, now));
        if db >= e.0 || now - e.1 > 3.0 {
            *e = (db, now);
        }
        e.0
    }

    /// Draw the whole window into `ui` and handle what was done in it.
    pub fn show(&mut self, ui: &mut Ui, state: Option<&State>, online: bool, note: Option<&str>, sink: &dyn Sink) {
        let full = ui.max_rect();
        let p = ui.painter().clone();
        p.rect_filled(full, 0.0, col::BG);
        let now = ui.input(|i| i.time);
        let cx = Ctx { now, sink };
        self.holds.retain(|_, (_, until)| *until > now);

        let head = Rect::from_min_size(full.min, vec2(full.width(), 44.0));
        let foot = Rect::from_min_max(pos2(full.min.x, full.max.y - 34.0), full.max);
        let body =
            Rect::from_min_max(pos2(full.min.x + 14.0, head.max.y + 4.0), pos2(full.max.x - 14.0, foot.min.y - 8.0));
        // The app's zoom setting, and smaller when the window is smaller than
        // the layout needs (it then shrinks as a whole, as the page's zoom
        // does, instead of squeezing its parts).
        let want = state.map(|s| s.app.zoom).filter(|z| (0.5..=2.0).contains(z)).map_or(1.0, |z| z as f32);
        let cur = ui.ctx().zoom_factor();
        let (w_now, h_now) = (full.width() * cur, full.height() * cur); // at zoom 1
        let more = state.map_or(0, |s| (s.layout.strips + s.layout.v + s.layout.b).saturating_sub(DESIGN_CH));
        let fit = (w_now / (DESIGN.0 + more as f32 * STRIP_W)).min(h_now / DESIGN.1);
        let z = want.min(fit).max(0.4);
        if (cur - z).abs() > 0.001 {
            ui.ctx().set_zoom_factor(z);
        }
        self.header(ui, head, state, online, sink);
        self.footer(ui, foot, state, online, note);

        let Some(s) = state.filter(|s| s.ch.len() >= STRIPS + BUSES) else {
            let msg = if online { "Waiting for the mixer's state…" } else { "Connecting to BananaSplit…" };
            p.text(body.center(), Align2::CENTER_CENTER, msg, FontId::proportional(18.0), col::DIM);
            return;
        };

        let rec_w = (body.width() * 0.2).clamp(240.0, 330.0);
        let gap_group = 14.0;
        let gap = 6.0;
        let mix_w = body.width() - rec_w - gap_group;
        let (l, min, max) = (s.layout, Layout::MIN, Layout::MAX);
        let cards = (l.strips + l.v + l.b) as f32;
        let cw = (mix_w - 2.0 * gap_group - (cards - 3.0) * gap) / cards;
        let top = body.min.y + 18.0;
        let mut x = body.min.x;
        let label = |x: f32, t: &str| {
            p.text(pos2(x, body.min.y + 2.0), Align2::LEFT_TOP, t, FontId::proportional(11.0), col::DIM);
        };
        let ids = |a: &str, b: &str| if a == b { a.to_string() } else { format!("{a}–{b}") };
        let groups = [
            ("INPUTS", ids("1", &l.strips.to_string()), "strips", "input strip", 0, l.strips, min.strips, max.strips),
            ("VIRTUAL", ids("V1", BUS_IDS[l.v - 1]), "v", "V bus", STRIPS, l.v, min.v, max.v),
            ("OUTPUTS", ids("B1", BUS_IDS[NV + l.b - 1]), "b", "B bus", STRIPS + NV, l.b, min.b, max.b),
        ];
        for (g, (name, range, key, what, first, n, lo, hi)) in groups.into_iter().enumerate() {
            if g > 0 {
                x += gap_group - gap;
            }
            // the heading, cut short where its − and + start (kept inside the group)
            let gw = n as f32 * (cw + gap) - gap;
            let font = FontId::proportional(11.0);
            let t = p.layout_no_wrap(format!("{name} / {range}"), font, col::DIM);
            let bx = (x + t.size().x + 8.0).min(x + gw - 38.0).max(x);
            p.with_clip_rect(Rect::from_min_max(pos2(x, body.min.y), pos2(bx - 4.0, top))).galley(
                pos2(x, body.min.y + 2.0),
                t,
                col::DIM,
            );
            for (k, (sign, to)) in [("−", n - 1), ("+", n + 1)].into_iter().enumerate() {
                let r = Rect::from_min_size(pos2(bx + k as f32 * 20.0, body.min.y + 1.0), vec2(18.0, 14.0));
                let word = if k == 0 { "fewer" } else { "more" };
                if lay_button(ui, id(("lay", key, k)), r, sign, (lo..=hi).contains(&to), &format!("One {what} {word}"))
                {
                    cx.sink.act(&[("op", "layout"), (key, &to.to_string())]);
                }
            }
            for ch in first..first + n {
                let r = Rect::from_min_size(pos2(x, top), vec2(cw, body.max.y - top));
                self.channel(ui, &cx, s, ch, &s.ch[ch], r);
                x += cw + gap;
            }
        }
        let rx = body.max.x - rec_w;
        label(rx, "MULTITRACK RECORDER");
        self.recorder(ui, &cx, s, Rect::from_min_max(pos2(rx, top), body.max));
        self.overlays(ui, now, s, sink);
        self.editors(&ui.ctx().clone(), now, s, sink);
        self.first_start(s, sink);
        self.dialogs(&ui.ctx().clone(), s, sink);
    }

    fn header(&mut self, ui: &mut Ui, r: Rect, state: Option<&State>, online: bool, sink: &dyn Sink) {
        let p = ui.painter().clone();
        p.line_segment([r.left_bottom(), r.right_bottom()], Stroke::new(1.0, col::EDGE));
        p.text(
            pos2(r.min.x + 16.0, r.center().y),
            Align2::LEFT_CENTER,
            "BananaSplit.",
            FontId::proportional(18.0),
            col::TEXT,
        );
        let mut x = r.max.x - 16.0;
        let font = FontId::proportional(13.0);
        if let Some(s) = state {
            // the two menu buttons
            let scene = if s.scene.is_empty() { "None".to_string() } else { s.scene.clone() };
            for (which, label) in [(1, "Menu".to_string()), (0, format!("Scene / {scene}"))] {
                let g = p.layout_no_wrap(label.clone(), font.clone(), col::TEXT);
                let b = Rect::from_min_max(pos2(x - g.size().x - 34.0, r.min.y + 8.0), pos2(x, r.max.y - 8.0));
                let resp = ui.interact(b, id(("hbtn", which)), Sense::click());
                resp.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Button, true, if which == 1 { "Menu" } else { "Scene" })
                });
                p.rect_filled(b, 4.0, if resp.hovered() { col::BTN.gamma_multiply(1.4) } else { col::BTN });
                p.text(pos2(b.min.x + 10.0, b.center().y), Align2::LEFT_CENTER, label, font.clone(), col::TEXT);
                let (cx_, cy) = (b.max.x - 14.0, b.center().y);
                p.add(egui::Shape::convex_polygon(
                    vec![pos2(cx_ - 4.0, cy - 2.0), pos2(cx_ + 4.0, cy - 2.0), pos2(cx_, cy + 3.0)],
                    col::DIM,
                    Stroke::NONE,
                ));
                if resp.clicked() {
                    let open = if which == 1 { crate::menus::Open::Main(b) } else { crate::menus::Open::Scene(b) };
                    self.toggle_menu(open, sink);
                }
                x = b.min.x - 10.0;
            }
        }
        let mut right = |t: String, c: Color32| {
            let w = p.text(pos2(x, r.center().y), Align2::RIGHT_CENTER, t, font.clone(), c);
            x = w.min.x - 18.0;
            w
        };
        if let Some(s) = state {
            let main_ip = s.vban.ips.first().map(|a| a.ip.clone()).unwrap_or_default();
            let vt = if s.vban.on { format!("VBAN  {main_ip}") } else { "VBAN".to_string() };
            let w = right(vt, if s.vban.on { col::YELLOW } else { col::DIM });
            let vr = w.expand2(vec2(8.0, 6.0));
            let resp = ui.interact(vr, id("vbanbtn"), Sense::click());
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "VBAN"));
            if resp.hovered() {
                p.rect_stroke(vr, 4.0, Stroke::new(1.0, col::EDGE), StrokeKind::Inside);
            }
            if resp.clicked() {
                self.open_dialog(crate::dialogs::Dialog::Vban, sink);
            }
            right(format!("{} kHz · {:.2} ms", trim_khz(s.sr), s.period), col::DIM);
        }
        let (t, c) = if online { ("Engine online", col::GREEN) } else { ("Offline", col::RED) };
        let w = right(t.into(), col::DIM);
        p.circle_filled(pos2(w.min.x - 9.0, r.center().y), 4.0, c);
    }

    fn footer(&mut self, ui: &mut Ui, r: Rect, state: Option<&State>, online: bool, note: Option<&str>) {
        let p = ui.painter();
        p.line_segment([r.left_top(), r.right_top()], Stroke::new(1.0, col::EDGE));
        let font = FontId::proportional(12.0);
        let left = note.filter(|n| !n.is_empty()).map(str::to_string).or_else(|| state.map(|s| s.status.clone()));
        let mut stats_x = r.max.x - 16.0;
        if let (Some(s), true) = (state, online) {
            let t = format!("Round trip {:.1} ms · DSP {:.0}% · Xruns {} · Cables {}", s.rtt, s.cpu, s.xruns, s.cables);
            let w = p.text(pos2(r.max.x - 16.0, r.center().y), Align2::RIGHT_CENTER, t, font.clone(), col::DIM);
            stats_x = w.min.x - 16.0;
        }
        if let Some(t) = left {
            // the status gives way to the numbers: it is cut where they start
            let clip = Rect::from_min_max(r.min, pos2(stats_x.max(r.min.x), r.max.y));
            p.with_clip_rect(clip).text(pos2(r.min.x + 16.0, r.center().y), Align2::LEFT_CENTER, t, font, col::DIM);
        }
    }

    /// One strip or bus card.
    fn channel(&mut self, ui: &mut Ui, cx: &Ctx, s: &State, ch: usize, c: &Chan, r: Rect) {
        let strip = ch < STRIPS;
        let me = ch.wrapping_sub(STRIPS);
        let accent = if strip {
            col::GREEN
        } else if me < NV {
            col::BLUE
        } else {
            col::YELLOW
        };
        let p = ui.painter().clone();
        let silenced = c.mute || (strip && s.any_solo && !c.solo);
        p.rect_filled(r, 6.0, col::CARD);
        p.rect_stroke(
            r,
            6.0,
            Stroke::new(1.0, if strip { col::EDGE } else { accent.gamma_multiply(0.7) }),
            StrokeKind::Inside,
        );
        if !strip && listens(s.app.listen.as_deref(), &c.conn) {
            p.rect_stroke(r, 6.0, Stroke::new(2.0, col::LISTEN), StrokeKind::Inside);
        }
        p.line_segment(
            [pos2(r.min.x + 6.0, r.min.y + 1.0), pos2(r.max.x - 6.0, r.min.y + 1.0)],
            Stroke::new(2.0, accent),
        );
        let pad = 8.0;
        let inner = r.shrink(pad);
        let (x0, x1, w) = (inner.min.x, inner.max.x, inner.width());
        let mut y = inner.min.y;

        // name and its signal dot
        let name = if c.name.is_empty() { c.id.clone() } else { c.name.clone() };
        let name_r = Rect::from_min_max(pos2(x0, y), pos2(x1 - 12.0, y + 22.0));
        let renaming = self.ov.rename.as_ref().is_some_and(|(k, _)| *k == ch);
        if renaming {
            let focus = std::mem::take(&mut self.ov.focus_new);
            let text = &mut self.ov.rename.as_mut().expect("renaming").1;
            if let Some(done) = crate::menus::edit_field(ui, name_r, text, 32, focus, &format!("Name of {}", c.id)) {
                if let Some(new) = done.filter(|n| !n.is_empty() && *n != c.name) {
                    cx.sink.send(&format!("name{ch}"), &[("op", "name"), ("ch", &ch.to_string()), ("v", &new)]);
                }
                self.ov.rename = None;
            }
        } else {
            p.with_clip_rect(name_r).text(
                pos2(x0, y + 11.0),
                Align2::LEFT_CENTER,
                name.clone(),
                FontId::proportional(15.0),
                col::TEXT,
            );
            let resp = ui.interact(name_r, id(("name", ch)), Sense::click()).on_hover_text("Double-click to rename");
            if resp.double_clicked() {
                self.ov.rename = Some((ch, c.name.clone()));
                self.ov.focus_new = true;
            }
        }
        let live = c.m[0].max(c.m[1]) > -50.0 && !silenced;
        p.circle_filled(pos2(x1 - 4.0, y + 11.0), 3.5, if live { col::GREEN } else { col::FAINT });
        y += 26.0;

        // what it is connected to
        let dev = Rect::from_min_size(pos2(x0, y), vec2(w, 20.0));
        p.rect_filled(dev, 3.0, col::WELL);
        p.rect_stroke(dev, 3.0, Stroke::new(1.0, col::EDGE), StrokeKind::Inside);
        let tag = if strip { "IN" } else { "OUT" };
        let dev_text = if c.dev.is_empty() { "Not connected".to_string() } else { c.dev.clone() };
        p.with_clip_rect(dev.shrink(2.0)).text(
            pos2(dev.min.x + 6.0, dev.center().y),
            Align2::LEFT_CENTER,
            format!("{tag}  {dev_text}"),
            FontId::proportional(11.0),
            col::DIM,
        );
        let resp = ui.interact(dev, id(("dev", ch)), Sense::click()).on_hover_text(&c.conn);
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Connect {}", c.id)));
        if resp.clicked() {
            self.toggle_menu(crate::menus::Open::Chan(ch, dev), cx.sink);
        }
        y += 26.0;

        // GAIN, DYN, EQ
        let has_dyn = c.dynamics.is_some();
        let bw = if has_dyn { ((w - 4.0) / 2.0).clamp(18.0, 30.0) } else { 30.0_f32.min(w) };
        let pf_w = if c.pf.is_some() { 20.0 } else { 0.0 }; // the round Passion Fruit button and its gap
        let label_room = w - bw * if has_dyn { 2.0 } else { 1.0 } - 4.0 - pf_w;
        if label_room >= 30.0 {
            p.text(pos2(x0, y + 9.0), Align2::LEFT_CENTER, "GAIN", FontId::proportional(10.0), col::DIM);
        }
        let eq_key = format!("eq{ch}");
        let eq_on = self.flag(cx, &eq_key, c.eq.on);
        let eq = Rect::from_min_size(pos2(x1 - bw, y), vec2(bw, 18.0));
        let state = if eq_on { "on" } else { "off" };
        if button(ui, id(("eq", ch)), eq, "EQ", eq_on, col::GREEN)
            .on_hover_text(format!("EQ of {} is {state}: open the editor", c.id))
            .clicked()
        {
            self.open_editor(crate::editors::Editor::Eq(ch));
        }
        if let Some(d) = &c.dynamics {
            let dyn_r = Rect::from_min_size(pos2(x1 - 2.0 * bw - 2.0, y), vec2(bw, 18.0));
            if button(ui, id(("dyn", ch)), dyn_r, "DYN", d.any(), col::GREEN)
                .on_hover_text("Clean-up and dynamics (hum remover, noise suppressor, gate, compressor, ducker, clip guard): open the editor")
                .clicked()
            {
                self.open_editor(crate::editors::Editor::Dyn(ch));
            }
        }
        if let Some(pf) = c.pf {
            let right = x1 - bw * if has_dyn { 2.0 } else { 1.0 } - if has_dyn { 4.0 } else { 2.0 };
            let r = Rect::from_center_size(pos2(right - 9.0, y + 9.0), vec2(18.0, 18.0));
            let on = self.flag(cx, &format!("pf{ch}"), pf.on);
            let resp = ui.interact(r, id(("pf", ch)), Sense::click());
            resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, "Passion Fruit"));
            let fill = if on {
                col::PURPLE
            } else if resp.hovered() {
                col::BTN.gamma_multiply(1.4)
            } else {
                col::BTN
            };
            p.circle_filled(r.center(), 9.0, fill);
            p.circle_filled(r.center() + vec2(pf.x as f32, -pf.y as f32) * 5.0, 2.5, col::AMBER);
            let st = if on { "on" } else { "off" };
            if resp.on_hover_text(format!("Passion Fruit tone pad of {} is {st}: open it", c.id)).clicked() {
                self.open_editor(crate::editors::Editor::Passion(ch));
            }
        }
        y += 24.0;

        // input gain knob
        let tk = format!("trim{ch}");
        let trim = self.held(&tk, c.trim, cx.now);
        let kr = Rect::from_min_size(pos2(x0, y), vec2(30.0, 30.0));
        let label = format!("{} input gain", c.id);
        if let Some(v) = knob(ui, id(("trim", ch)), kr, trim, -24.0, 24.0, 0.0, (0.2, 0.5), accent, &label) {
            // held unrounded (only what is sent is rounded): else the steps
            // of a slow drag at high display scaling round away and it sticks
            self.hold(&tk, v, cx.now);
            cx.sink.send(&tk, &[("op", "trim"), ("ch", &ch.to_string()), ("v", &format!("{v:.1}"))]);
        }
        p.text(pos2(x0 + 38.0, y + 15.0), Align2::LEFT_CENTER, fmt_trim(trim), FontId::proportional(12.0), col::TEXT);
        y += 38.0;

        // bottom part, from the bottom up
        let mut yb = inner.max.y;
        let rb = 18.0;
        if strip {
            let buses: Vec<usize> = (0..BUSES).filter(|&b| s.in_use(STRIPS + b)).collect();
            let block = Rect::from_min_max(pos2(x0, yb - rows_h(buses.len(), ROW_MAX_BUSES, rb)), pos2(x1, yb));
            yb = block.min.y - 2.0;
            for (k, &b) in buses.iter().enumerate() {
                let key = format!("route{ch}_{b}");
                let on = self.flag(cx, &key, (c.routes >> b) & 1 == 1);
                let cr = route_cell(block, k, buses.len(), ROW_MAX_BUSES, 3.0);
                let tint = if b < NV { col::BLUE } else { col::PURPLE };
                let tip = format!("Send {} to {}", name_of(s, ch), name_of(s, STRIPS + b));
                if button(ui, id(("route", ch, b)), cr, BUS_IDS[b], on, tint).on_hover_text(tip).clicked() {
                    self.toggle(cx, &key, on, &[("op", "route"), ("ch", &ch.to_string()), ("bus", &b.to_string())]);
                }
            }
            p.text(pos2(x0, yb - 6.0), Align2::LEFT_CENTER, "TO", FontId::proportional(10.0), col::DIM);
            yb -= 16.0;
        } else {
            let mine = reach(s, me);
            let ins: Vec<usize> = (0..STRIPS).filter(|&i| s.in_use(i)).collect();
            let others: Vec<usize> = (0..BUSES).filter(|&b| b != me && s.in_use(STRIPS + b)).collect();
            // the inputs above the other buses, each in one row or two
            let row2 = Rect::from_min_max(pos2(x0 + 12.0, yb - rows_h(others.len(), ROW_MAX_BUSES, rb)), pos2(x1, yb));
            let row1 = Rect::from_min_max(
                pos2(x0 + 12.0, row2.min.y - ROW_GAP - rows_h(ins.len(), ROW_MAX_STRIPS, rb)),
                pos2(x1, row2.min.y - ROW_GAP),
            );
            yb = row1.min.y - 3.0;
            let srcs: Vec<(usize, Rect, String)> = ins
                .iter()
                .enumerate()
                .map(|(k, &i)| (i, route_cell(row1, k, ins.len(), ROW_MAX_STRIPS, 2.0), (i + 1).to_string()))
                .chain(others.iter().enumerate().map(|(k, &b)| {
                    (STRIPS + b, route_cell(row2, k, others.len(), ROW_MAX_BUSES, 2.0), BUS_IDS[b].to_string())
                }))
                .collect();
            for (src, cr, txt) in srcs {
                let key = format!("route{src}_{me}");
                let direct = self.flag(cx, &key, (c.from >> src) & 1 == 1);
                let via = (c.via >> src) & 1 == 1;
                let looped = src >= STRIPS && (mine >> (src - STRIPS)) & 1 == 1;
                let tint = if src < STRIPS {
                    col::GREEN
                } else if src - STRIPS < NV {
                    col::BLUE
                } else {
                    col::PURPLE
                };
                let (from, to) = (name_of(s, src), name_of(s, ch));
                let tip = if looped {
                    format!("{to} already feeds {from}, so {from} can't feed {to}")
                } else if direct {
                    format!("{from} goes straight into {to}. Click to stop sending it")
                } else {
                    format!("Click to send {from} straight into {to}")
                };
                let resp = button(ui, id(("from", ch, src)), cr, &txt, direct, tint).on_hover_text(tip);
                if via && !direct {
                    p.rect_stroke(cr, 3.0, Stroke::new(1.0, tint), StrokeKind::Inside);
                }
                if looped {
                    p.line_segment([cr.left_bottom(), cr.right_top()], Stroke::new(1.0, col::FAINT));
                }
                if resp.clicked() && !looped {
                    self.toggle(
                        cx,
                        &key,
                        direct,
                        &[("op", "route"), ("ch", &src.to_string()), ("bus", &me.to_string())],
                    );
                }
            }
            let lr = Rect::from_min_max(pos2(x0, row1.min.y), pos2(x0 + 10.0, row2.max.y));
            p.text(lr.center(), Align2::CENTER_CENTER, "F", FontId::proportional(9.0), col::DIM);
        }

        // MUTE, SOLO
        let row = Rect::from_min_max(pos2(x0, yb - 24.0), pos2(x1, yb));
        yb -= 30.0;
        let mk = format!("mute{ch}");
        let muted = self.flag(cx, &mk, c.mute);
        let mr = if strip { cell(row, 0, 2, 6.0) } else { row };
        if button(ui, id(("mute", ch)), mr, "MUTE", muted, col::MUTE).clicked() {
            self.toggle(cx, &mk, muted, &[("op", "mute"), ("ch", &ch.to_string())]);
        }
        if strip {
            let sk = format!("solo{ch}");
            let solo = self.flag(cx, &sk, c.solo);
            if button(ui, id(("solo", ch)), cell(row, 1, 2, 6.0), "SOLO", solo, col::SOLO).clicked() {
                self.toggle(cx, &sk, solo, &[("op", "solo"), ("ch", &ch.to_string())]);
            }
        }

        // PAN / BALANCE knob, MONO
        let pk = format!("pan{ch}");
        let pan = self.held(&pk, c.pan, cx.now);
        let kr = Rect::from_min_size(pos2(x0, yb - 30.0), vec2(30.0, 30.0));
        let label = format!("{} {}", c.id, if strip { "pan" } else { "balance" });
        if let Some(v) = knob(ui, id(("pan", ch)), kr, pan, -1.0, 1.0, 0.0, (0.01, 0.05), accent, &label) {
            self.hold(&pk, v, cx.now); // unrounded, as the input gain
            cx.sink.send(&pk, &[("op", "pan"), ("ch", &ch.to_string()), ("v", &format!("{v:.2}"))]);
        }
        p.text(pos2(x0 + 38.0, yb - 15.0), Align2::LEFT_CENTER, fmt_pan(pan), FontId::proportional(12.0), col::TEXT);
        yb -= 34.0;
        p.text(
            pos2(x0, yb - 9.0),
            Align2::LEFT_CENTER,
            if strip { "PAN" } else { "BALANCE" },
            FontId::proportional(10.0),
            col::DIM,
        );
        let mono_k = format!("mono{ch}");
        let mono = self.flag(cx, &mono_k, c.mono);
        let mono_r = Rect::from_min_size(pos2(x1 - 44.0, yb - 18.0), vec2(44.0, 18.0));
        if button(ui, id(("mono", ch)), mono_r, "MONO", mono, col::GREEN).clicked() {
            self.toggle(cx, &mono_k, mono, &[("op", "mono"), ("ch", &ch.to_string())]);
        }
        yb -= 26.0;

        // peak and fader value
        let lvl = if silenced { c.mi } else { c.m };
        let pk_db = self.peak(ch, lvl[0].max(lvl[1]), cx.now);
        let gk = format!("gain{ch}");
        let gain = self.held(&gk, c.gain, cx.now);
        p.text(pos2(x0, yb - 26.0), Align2::LEFT_TOP, "PK", FontId::proportional(9.0), col::FAINT);
        let pk_txt = if pk_db <= -59.9 { "-∞".to_string() } else { format!("{pk_db:.1}") };
        p.text(pos2(x0, yb - 14.0), Align2::LEFT_TOP, pk_txt, FontId::proportional(11.0), col::DIM);
        let vbox = Rect::from_min_size(pos2(x1 - 54.0, yb - 22.0), vec2(54.0, 20.0));
        p.rect_filled(vbox, 3.0, col::WELL);
        p.rect_stroke(vbox, 3.0, Stroke::new(1.0, col::EDGE), StrokeKind::Inside);
        p.text(vbox.center(), Align2::CENTER_CENTER, fmt_gain(gain), FontId::monospace(12.0), col::TEXT);
        yb -= 28.0;

        // meter and fader
        let area = Rect::from_min_max(pos2(x0, y + 6.0), pos2(x1, yb - 6.0));
        if area.height() > 40.0 {
            let mw = (w * 0.22).clamp(12.0, 22.0);
            let meter = Rect::from_min_size(area.min, vec2(mw, area.height()));
            draw_meter(&p, meter, lvl, silenced);
            let fader = Rect::from_min_max(pos2(meter.max.x + 6.0, area.min.y), pos2(x1, area.max.y));
            draw_scale(&p, fader);
            if let Some(v) = fader_ctl(ui, id(("gain", ch)), fader, gain, &format!("{} level", c.id)) {
                self.hold(&gk, v, cx.now);
                cx.sink.send(&gk, &[("op", "gain"), ("ch", &ch.to_string()), ("v", &format!("{v:.1}"))]);
            }
            if !strip {
                // the limiter: its box sits on its level; drag it, double-click for off
                let lk = format!("limit{ch}");
                let held = self.held(&lk, c.limit, cx.now);
                // a limit above 0 dB (the config, a scene, MIDI or the API) sits at 0 dB, as
                // on the page: else the first nudge of a drag reads as "past 0 dB: off"
                let box_at = |db: f64| {
                    let db = if db >= LIM_OFF - 0.05 { LIM_OFF } else { db.min(0.0) };
                    let ly = area.min.y + area.height() * db_to_frac(db) - 14.0;
                    Rect::from_min_size(pos2(meter.min.x - 1.0, ly.max(area.min.y)), vec2(mw + 10.0, 28.0))
                };
                let tip = if held >= LIM_OFF - 0.05 {
                    format!("Limiter of {0}: off. Drag it down to set a level {0} never goes over", c.id)
                } else {
                    format!(
                        "Limiter of {0}: {held:.1} dB. Nothing leaves {0} louder than this, whatever the fader \
                         says. Drag or use the arrow keys to change it; double-click or Home: off",
                        c.id
                    )
                };
                let resp = ui.interact(box_at(held), id(("lim", ch)), Sense::click_and_drag()).on_hover_text(tip);
                resp.widget_info(|| egui::WidgetInfo::slider(true, held, format!("{} limiter", c.id)));
                let grab = id(("limgrab", ch));
                if resp.drag_started()
                    && let Some(o) = ui.input(|i| i.pointer.press_origin())
                {
                    // the point grabbed stays under the pointer: the box does not jump
                    ui.data_mut(|d| d.insert_temp(grab, o.y - box_at(held).center().y));
                }
                let new = if resp.double_clicked() {
                    Some(LIM_OFF)
                } else if resp.dragged()
                    && let Some(pos) = resp.interact_pointer_pos()
                {
                    let y = pos.y - ui.data(|d| d.get_temp::<f32>(grab)).unwrap_or(0.0);
                    let v = frac_to_db((y - area.min.y) / area.height());
                    Some(if v > 1.0 { LIM_OFF } else { v.clamp(LIM_MIN, 0.0) }) // past 0 dB (and a bit): off
                } else {
                    slider_keys(ui, &resp, (1.0, 0.1), LIM_OFF, LIM_MIN, |d| lim_step(held, d))
                };
                let limit = match new.filter(|v| (v - held).abs() >= 0.05) {
                    Some(v) => {
                        self.hold(&lk, v, cx.now);
                        let t = if v >= LIM_OFF { "off".to_string() } else { format!("{v:.1}") };
                        cx.sink.send(&lk, &[("op", "limit"), ("ch", &ch.to_string()), ("v", &t)]);
                        v
                    }
                    None => held,
                };
                let off = limit >= LIM_OFF - 0.05;
                let t = if off { "LIM\noff".to_string() } else { format!("LIM\n{limit:.1}") };
                let lr = box_at(limit);
                let tint = if off { col::FAINT } else { col::AMBER };
                let limiting = !off && c.lim_gr > 0.5;
                p.rect_filled(lr, 3.0, if limiting { col::AMBER.gamma_multiply(0.35) } else { col::WELL });
                p.rect_stroke(lr, 3.0, Stroke::new(1.0, tint), StrokeKind::Inside);
                p.text(lr.center(), Align2::CENTER_CENTER, t, FontId::proportional(9.0), tint);
            }
        }
        if silenced && strip && s.any_solo && !c.solo {
            p.rect_filled(r, 6.0, Color32::from_black_alpha(90));
        }
    }

    fn recorder(&mut self, ui: &mut Ui, cx: &Ctx, s: &State, r: Rect) {
        let p = ui.painter().clone();
        p.rect_filled(r, 6.0, col::CARD);
        p.rect_stroke(r, 6.0, Stroke::new(1.0, col::EDGE), StrokeKind::Inside);
        let inner = r.shrink(14.0);
        let (x0, x1, w) = (inner.min.x, inner.max.x, inner.width());
        let mut y = inner.min.y;
        let rec_on = s.rec.on;
        let playing = s.player.state == "playing";
        let secs = if rec_on { s.rec.secs } else { s.player.pos };
        // the clock leaves room for the state tag next to it
        let clock = ((w - 84.0) / 6.8).clamp(16.0, 28.0);
        p.text(pos2(x0, y), Align2::LEFT_TOP, fmt_clock(secs), FontId::monospace(clock), col::TEXT);
        let (st, sc) = if rec_on {
            ("RECORDING", col::RED)
        } else if playing {
            ("PLAYING", col::GREEN)
        } else if s.player.state == "paused" {
            ("PAUSED", col::AMBER)
        } else {
            ("IDLE", col::FAINT)
        };
        let sr = p.text(pos2(x1, y + 14.0), Align2::RIGHT_CENTER, st, FontId::proportional(11.0), sc);
        p.circle_filled(pos2(sr.min.x - 8.0, sr.center().y), 3.5, sc);
        y += 40.0;
        let fmt = match s.rec.format.as_str() {
            "mp3" => format!("MP3 {} KBPS", s.rec.kbps),
            "wav16" => "WAV 16-BIT".into(),
            "wav24" => "WAV 24-BIT".into(),
            "wav32f" => "WAV 32-BIT FLOAT".into(),
            f => f.to_uppercase(),
        };
        p.text(
            pos2(x0, y),
            Align2::LEFT_TOP,
            format!("{} kHz · {fmt}", trim_khz(s.sr)),
            FontId::proportional(11.0),
            col::DIM,
        );
        // the card's two tabs, Recorder and Soundboard (P switches): the pads take the place
        // of the take and the recording settings; the clock and the transport stay
        let tabs = Rect::from_min_max(pos2(x1 - 190.0, y - 3.0), pos2(x1, y + 15.0));
        for (k, (t, pads)) in [("RECORDER", false), ("SOUNDBOARD", true)].into_iter().enumerate() {
            let tip = if pads { "The Soundboard pads (P switches)" } else { "The multitrack recorder (P switches)" };
            if button(ui, id(("tab", k)), cell(tabs, k, 2, 4.0), t, self.sb_pads == pads, col::GREEN)
                .on_hover_text(tip)
                .clicked()
            {
                self.sb_pads = pads;
            }
        }
        if !ui.ctx().egui_wants_keyboard_input() && ui.input(|i| i.key_pressed(egui::Key::P)) {
            self.sb_pads = !self.sb_pads;
        }
        y += 24.0;

        // the take: its name, the ones before and after, its waveform
        if !self.sb_pads {
            y = self.take_box(ui, cx, s, Rect::from_min_size(pos2(x0, y), vec2(w, 112.0)));
            y += 10.0;
        }

        // transport
        let row = Rect::from_min_size(pos2(x0, y), vec2(w, 34.0));
        let play_txt = if playing { "PAUSE" } else { "PLAY" };
        if button(ui, id("play"), cell(row, 0, 3, 6.0), play_txt, playing, col::GREEN).clicked() {
            cx.sink.send("play", &[("op", if playing { "pause" } else { "play" })]);
        }
        if button(ui, id("rec"), cell(row, 1, 3, 6.0), "REC", rec_on, col::RED).clicked() {
            cx.sink.send("rec", &[("op", "rec"), ("v", if rec_on { "0" } else { "1" })]);
        }
        if button(ui, id("stop"), cell(row, 2, 3, 6.0), "STOP", /* on = */ false, col::TEXT).clicked() {
            if rec_on {
                cx.sink.send("rec", &[("op", "rec"), ("v", "0")]);
            } else {
                cx.sink.send("stop", &[("op", "stop")]);
            }
        }
        y += 46.0;

        // (also above the pads: they play to these buses)
        p.text(pos2(x0, y + 9.0), Align2::LEFT_CENTER, "PLAY BACK ON", FontId::proportional(10.0), col::DIM);
        // the classic five buses' width, shared by the buses in use
        let row = Rect::from_min_max(pos2(x1 - 5.0 * 30.0, y), pos2(x1, y + 18.0));
        let buses: Vec<usize> = (0..BUSES).filter(|&b| s.in_use(STRIPS + b)).collect();
        for (k, &b) in buses.iter().enumerate() {
            let key = format!("playto{b}");
            let on = self.flag(cx, &key, (s.play_to >> b) & 1 == 1);
            if button(ui, id(("playto", b)), cell(row, k, buses.len(), 3.0), BUS_IDS[b], on, col::BLUE).clicked() {
                self.toggle(cx, &key, on, &[("op", "playto"), ("bus", &b.to_string())]);
            }
        }
        y += 30.0;

        if self.sb_pads {
            // pad n = the `soundboard` op with `pad`: the mixer plays it (a press of the pad
            // that plays stops it); names and icons come from its board, an empty name = an empty pad
            let path = "/api/soundboard";
            if self.sb_asked.is_none_or(|t| cx.now - t > 3.0) {
                self.sb_asked = Some(cx.now);
                cx.sink.fetch(path);
            }
            ui.ctx().request_repaint_after(std::time::Duration::from_secs(3));
            let pads = match cx.sink.got(path) {
                // lint-allow(result-to-default): an unreadable answer shows the plain numbers, and logging would repeat every few seconds
                Some(Ok(j)) => serde_json::from_str::<SbPads>(&j).map(|b| b.pads).unwrap_or_default(),
                _ => Vec::new(),
            };
            let side = ((inner.max.y - y - 12.0) / 3.0).min(w / 3.0).max(30.0);
            for n in 0..9 {
                let row = Rect::from_min_size(pos2(x0, y + (n / 3) as f32 * side), vec2(w, side - 6.0));
                let r = cell(row, n % 3, 3, 6.0);
                let pad = pads.get(n).filter(|p| !p.name.is_empty());
                let resp = button(ui, id(("sbpad", n)), r, "", /* on = */ false, col::TEXT);
                let name = pad.map_or_else(|| (n + 1).to_string(), |p| p.name.clone());
                let c = if pad.is_some() { col::TEXT } else { col::DIM };
                let clip = p.with_clip_rect(r);
                // shortcut: a picture icon ("art:horn", the web page's) shows only the name here; draw the PNG when the window gets an image loader
                match pad.filter(|p| !p.icon.is_empty() && !p.icon.starts_with("art:")) {
                    Some(pad) => {
                        clip.text(
                            r.center() - vec2(0.0, 8.0),
                            Align2::CENTER_CENTER,
                            &pad.icon,
                            FontId::proportional(24.0),
                            c,
                        );
                        clip.text(
                            r.center_bottom() - vec2(0.0, 9.0),
                            Align2::CENTER_CENTER,
                            &name,
                            FontId::proportional(10.0),
                            c,
                        );
                    }
                    None => {
                        clip.text(r.center(), Align2::CENTER_CENTER, &name, FontId::proportional(12.0), c);
                    }
                }
                let tip = match pad {
                    Some(p) => format!("Play {} · right-click: another sound or an icon", p.name),
                    None => format!("Pad {} is empty: right-click it to give it a sound", n + 1),
                };
                let resp = resp.on_hover_text(tip);
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
                if resp.secondary_clicked() {
                    self.sb_icon = pad.map(|p| p.icon.clone()).unwrap_or_default();
                    self.sb_file.clear();
                }
                let label = (n + 1).to_string();
                if resp.clicked() && pad.is_some() {
                    cx.sink.act(&[("op", "soundboard"), ("pad", &label)]);
                }
                resp.context_menu(|ui| {
                    ui.label("Sound file: the path of a WAV or MP3 (empty empties the pad)");
                    let edit = ui.add(egui::TextEdit::singleline(&mut self.sb_file).desired_width(260.0));
                    if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        cx.sink.act(&[("op", "soundboard"), ("pad", &label), ("file", &self.sb_file)]);
                        self.sb_asked = None; // show the new name at once
                        ui.close();
                    }
                    ui.label("Icon: an emoji or a few letters");
                    let edit =
                        ui.add(egui::TextEdit::singleline(&mut self.sb_icon).char_limit(16).desired_width(140.0));
                    if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        cx.sink.act(&[("op", "soundboard"), ("pad", &label), ("icon", &self.sb_icon)]);
                        ui.close();
                    }
                });
            }
            return;
        }

        p.text(pos2(x0, y + 9.0), Align2::LEFT_CENTER, "ARMED TRACKS", FontId::proportional(10.0), col::DIM);
        let mode = Rect::from_min_max(pos2(x1 - 90.0, y), pos2(x1, y + 18.0));
        for (k, m) in ["mix", "multi"].iter().enumerate() {
            let on = s.rec.mode == *m;
            let t = if k == 0 { "Mix" } else { "Multi" };
            if button(ui, id(("mode", k)), cell(mode, k, 2, 2.0), t, on, col::PURPLE).clicked() && !on {
                cx.sink.send("recmode", &[("op", "recset"), ("mode", m)]);
            }
        }
        y += 26.0;
        let armed: Vec<usize> = (0..STRIPS + BUSES).filter(|&i| s.in_use(i)).collect();
        let rows = armed.len().div_ceil(3);
        for (k, &i) in armed.iter().enumerate() {
            let c = &s.ch[i];
            let (rw, cl) = (k / 3, k % 3);
            let cr = cell(Rect::from_min_size(pos2(x0, y + rw as f32 * 26.0), vec2(w, 22.0)), cl, 3, 4.0);
            let key = format!("link{i}");
            let on = self.flag(cx, &key, c.link);
            let name = if c.name.is_empty() { c.id.clone() } else { c.name.clone() };
            if track(ui, id(("link", i)), cr, &c.id, &name, on).clicked() {
                self.toggle(cx, &key, on, &[("op", "link"), ("ch", &i.to_string())]);
            }
        }
        y += rows as f32 * 26.0 + 10.0;

        p.text(pos2(x0, y + 9.0), Align2::LEFT_CENTER, "FORMAT", FontId::proportional(10.0), col::DIM);
        y += 22.0;
        let row = Rect::from_min_size(pos2(x0, y), vec2(w, 20.0));
        for (k, (f, t)) in
            [("mp3", "MP3"), ("wav16", "16-bit"), ("wav24", "24-bit"), ("wav32f", "32f")].iter().enumerate()
        {
            let on = s.rec.format == *f;
            if button(ui, id(("fmt", k)), cell(row, k, 4, 3.0), t, on, col::PURPLE).clicked() && !on {
                cx.sink.send("recfmt", &[("op", "recset"), ("format", f)]);
            }
        }
        y += 30.0;

        // folder
        let fr = Rect::from_min_max(pos2(x0, y), pos2(x1 - 58.0, y + 22.0));
        if let Some(text) = self.ov.folder.as_mut() {
            let focus = std::mem::take(&mut self.ov.focus_new);
            if let Some(done) = crate::menus::edit_field(ui, fr, text, 1024, focus, "Recordings folder") {
                if let Some(new) = done.filter(|n| !n.is_empty() && *n != s.rec.folder) {
                    cx.sink.send("folder", &[("op", "recset"), ("folder", &new)]);
                }
                self.ov.folder = None;
            }
        } else {
            p.rect_filled(fr, 3.0, col::WELL);
            p.rect_stroke(fr, 3.0, Stroke::new(1.0, col::EDGE), StrokeKind::Inside);
            p.with_clip_rect(fr.shrink(2.0)).text(
                pos2(fr.min.x + 6.0, fr.center().y),
                Align2::LEFT_CENTER,
                &s.rec.folder,
                FontId::proportional(11.0),
                col::TEXT,
            );
            if ui.interact(fr, id("folder"), Sense::click()).on_hover_text("Click to change the folder").clicked() {
                self.ov.folder = Some(s.rec.folder.clone());
                self.ov.focus_new = true;
            }
        }
        let or = Rect::from_min_max(pos2(x1 - 52.0, y), pos2(x1, y + 22.0));
        if button(ui, id("open"), or, "OPEN", /* on = */ false, col::TEXT).clicked() {
            cx.sink.send("openfolder", &[("op", "openfolder")]);
        }
        y += 32.0;

        if let Some(d) = s.disk.as_ref().filter(|d| d.total > 0) {
            let pct = d.free as f64 / d.total as f64;
            let t = format!("DISK {} / {:.0}% FREE", fmt_bytes(d.total), pct * 100.0);
            p.text(
                pos2(x0, y),
                Align2::LEFT_TOP,
                t,
                FontId::proportional(10.0),
                if d.low { col::RED } else { col::DIM },
            );
            let bar = Rect::from_min_size(pos2(x0, y + 16.0), vec2(w, 4.0));
            p.rect_filled(bar, 2.0, col::WELL);
            let used = Rect::from_min_size(bar.min, vec2(w * (1.0 - pct as f32), 4.0));
            p.rect_filled(used, 2.0, if d.low { col::RED } else { col::BLUE });
            y += 28.0;
        }
        if let Some(e) = &s.rec.error {
            p.with_clip_rect(inner).text(pos2(x0, y), Align2::LEFT_TOP, e, FontId::proportional(11.0), col::RED);
        }
    }
}

/// A widget's id: the same every frame for the same `k`.
pub(crate) fn id(k: impl std::hash::Hash + std::fmt::Debug) -> Id {
    Id::NULL.with(k)
}

impl Mixer {
    /// The recorder's take box in `r`; returns the y under it.
    fn take_box(&mut self, ui: &mut Ui, cx: &Ctx, s: &State, r: Rect) -> f32 {
        use crate::state::Takes;
        const TAKES: &str = "/api/takes";
        let p = ui.painter().clone();
        p.rect_filled(r, 4.0, col::WELL);
        let failed = matches!(cx.sink.got(TAKES), Some(Err(_)));
        if refetch(self.takes_rev != Some(s.takes.rev), failed, self.takes_at, cx.now) {
            self.takes_rev = Some(s.takes.rev);
            self.takes_at = cx.now;
            cx.sink.fetch(TAKES);
        }
        let list: Vec<crate::state::Take> = match cx.sink.got(TAKES) {
            // lint-allow(result-to-default): an unreadable answer shows as an empty list, and logging would repeat every frame
            Some(Ok(j)) => serde_json::from_str::<Takes>(&j).map(|t| t.takes).unwrap_or_default(),
            _ => Vec::new(),
        };
        // the player's take only while it is in the list: one deleted, or left
        // behind by a changed folder, kept the box on "no recordings" for good
        let listed = |k: &String| list.iter().any(|t| &t.key == k);
        let cur_key = s.player.take.clone().filter(listed).or_else(|| s.takes.newest.clone());
        let at = cur_key.as_ref().and_then(|k| list.iter().position(|t| &t.key == k));
        let inner = r.shrink(8.0);
        let title = match at.map(|i| &list[i]) {
            Some(t) => format!("TAKE {:02} / {}", t.n, t.label.to_uppercase()),
            None => "NO RECORDINGS YET".to_string(),
        };
        p.with_clip_rect(Rect::from_min_max(inner.min, pos2(inner.max.x - 52.0, inner.min.y + 16.0))).text(
            inner.min,
            Align2::LEFT_TOP,
            title,
            FontId::proportional(10.5),
            col::TEXT,
        );
        for (k, step) in [-1i64, 1].iter().enumerate() {
            let b =
                Rect::from_min_size(pos2(inner.max.x - 46.0 + k as f32 * 24.0, inner.min.y - 2.0), vec2(20.0, 18.0));
            let name = if *step < 0 { "Previous recording" } else { "Next recording" };
            // not while recording (the take being written would play into the buses), as on the page
            let target =
                at.and_then(|i| usize::try_from(i as i64 + step).ok()).filter(|i| *i < list.len() && !s.rec.on);
            let resp = ui.interact(b, id(("takenav", k)), Sense::click());
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, target.is_some(), name));
            p.rect_filled(
                b,
                3.0,
                if resp.hovered() && target.is_some() { col::BTN.gamma_multiply(1.4) } else { col::BTN },
            );
            let (a0, a1) = if *step < 0 {
                (b.center().x + 2.0, b.center().x - 2.0)
            } else {
                (b.center().x - 2.0, b.center().x + 2.0)
            };
            let c = if target.is_some() { col::TEXT } else { col::FAINT };
            p.line_segment([pos2(a0, b.center().y - 4.0), pos2(a1, b.center().y)], Stroke::new(1.5, c));
            p.line_segment([pos2(a1, b.center().y), pos2(a0, b.center().y + 4.0)], Stroke::new(1.5, c));
            if resp.clicked()
                && let Some(i) = target
            {
                cx.sink.send("take", &[("op", "take"), ("key", &list[i].key)]);
            }
        }
        let wave = Rect::from_min_max(pos2(inner.min.x, inner.min.y + 20.0), pos2(inner.max.x, inner.max.y - 16.0));
        if let Some(t) = at.map(|i| &list[i]) {
            let path = format!("/api/wave?{}", crate::net::form(&[("key", &t.key), ("n", "240")]));
            let failed = matches!(cx.sink.got(&path), Some(Err(_)));
            if ask_wave(self.wave_asked.as_ref(), &path, t.secs, s.rec.on, failed, cx.now) {
                let tries = match &self.wave_asked {
                    Some(a) if a.path == path && a.secs == t.secs => a.tries + 1,
                    _ => 1,
                };
                self.wave_asked = Some(WaveAsked { path: path.clone(), secs: t.secs, at: cx.now, tries });
                cx.sink.fetch(&path);
            }
            #[derive(serde::Deserialize, Default)]
            #[serde(default)]
            struct Wave {
                peaks: Vec<f32>,
            }
            let peaks = match cx.sink.got(&path) {
                // lint-allow(result-to-default): an unreadable answer shows as no waveform, and logging would repeat every frame
                Some(Ok(j)) => serde_json::from_str::<Wave>(&j).map(|w| w.peaks).unwrap_or_default(),
                _ => Vec::new(),
            };
            let n = peaks.len().max(1) as f32;
            let played = if t.secs > 0.0 && s.player.take.as_deref() == Some(t.key.as_str()) {
                (s.player.pos / t.secs).clamp(0.0, 1.0) as f32
            } else {
                0.0
            };
            for (i, pk) in peaks.iter().enumerate() {
                let x = wave.min.x + (i as f32 + 0.5) * wave.width() / n;
                let h = (pk / 100.0).clamp(0.01, 1.0) * wave.height() / 2.0;
                let c = if (i as f32) / n < played { col::GREEN } else { col::DIM };
                p.line_segment([pos2(x, wave.center().y - h), pos2(x, wave.center().y + h)], Stroke::new(1.0, c));
            }
            if played > 0.0 {
                let x = wave.min.x + played * wave.width();
                p.line_segment([pos2(x, wave.min.y), pos2(x, wave.max.y)], Stroke::new(1.0, col::AMBER));
            }
            let resp = ui.interact(wave, id("wave"), Sense::click());
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, !s.rec.on, "Waveform"));
            if resp.clicked()
                && !s.rec.on
                && let Some(pos) = resp.interact_pointer_pos()
            {
                let from = f64::from((pos.x - wave.min.x) / wave.width()) * t.secs;
                cx.sink.send("play", &[("op", "play"), ("key", &t.key), ("from", &format!("{from:.2}"))]);
            }
            let when = t.when.as_deref().map_or(String::new(), |w| format!("{w} · "));
            let info = format!("{when}{} · {} kHz · {}", fmt_clock(t.secs), trim_khz(t.sr), t.fmt);
            p.with_clip_rect(inner).text(
                pos2(inner.min.x, inner.max.y),
                Align2::LEFT_BOTTOM,
                info,
                FontId::proportional(9.5),
                col::DIM,
            );
        }
        r.max.y
    }
}

/// The `i`th of `n` equal cells across `r`, with `gap` between them.
fn cell(r: Rect, i: usize, n: usize, gap: f32) -> Rect {
    let w = (r.width() - gap * (n as f32 - 1.0)) / n as f32;
    Rect::from_min_size(pos2(r.min.x + i as f32 * (w + gap), r.min.y), vec2(w, r.height()))
}

/// How many rows `n` route buttons take, `max` to a row.
fn rows_for(n: usize, max: usize) -> usize {
    n.div_ceil(max).max(1)
}

/// The height of `n` route buttons' rows, each `h` high.
fn rows_h(n: usize, max: usize, h: f32) -> f32 {
    rows_for(n, max) as f32 * (h + ROW_GAP) - ROW_GAP
}

/// The `i`th of `n` route buttons in `r`: one row `gap` apart, or, past
/// `max`, rows of equal cells (the first ones full) 1 point apart, as the
/// page's crowded rows.
fn route_cell(r: Rect, i: usize, n: usize, max: usize, gap: f32) -> Rect {
    let rows = rows_for(n, max);
    let cols = n.div_ceil(rows);
    let h = (r.height() - ROW_GAP * (rows - 1) as f32) / rows as f32;
    let row = Rect::from_min_size(pos2(r.min.x, r.min.y + (i / cols) as f32 * (h + ROW_GAP)), vec2(r.width(), h));
    cell(row, i % cols, cols, if rows > 1 { 1.0 } else { gap })
}

/// A push button: lit in `tint` when `on`.
fn button(ui: &mut Ui, id: Id, r: Rect, text: &str, on: bool, tint: Color32) -> Response {
    let resp = ui.interact(r, id, Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, text));
    let p = ui.painter();
    let fill = if on {
        tint
    } else if resp.hovered() {
        col::BTN.gamma_multiply(1.4)
    } else {
        col::BTN
    };
    p.rect_filled(r, 3.0, fill);
    let tc = if on { Color32::from_rgb(0x10, 0x12, 0x14) } else { col::TEXT };
    let size = if r.height() < 20.0 { 10.0 } else { 12.0 };
    let mut g = p.layout_no_wrap(text.into(), FontId::proportional(size), tc);
    let room = r.width() - 2.0;
    if g.size().x > room {
        // a narrow window's crowded route rows: the label shrinks to fit
        g = p.layout_no_wrap(text.into(), FontId::proportional(fit_font(size, g.size().x, room)), tc);
    }
    p.with_clip_rect(r).galley(r.center() - g.size() / 2.0, g, tc);
    resp
}

/// The font size that fits a label `width` wide at `size` into `room`
/// (text widens with its size), down to 6 points.
fn fit_font(size: f32, width: f32, room: f32) -> f32 {
    if width <= room { size } else { (size * room / width).max(6.0) }
}

/// A group's − or +: one channel fewer or more. Dimmed and dead when `ok`
/// is false (the layout's limit); true when clicked.
fn lay_button(ui: &mut Ui, id: Id, r: Rect, text: &str, ok: bool, label: &str) -> bool {
    let resp = ui.interact(r, id, if ok { Sense::click() } else { Sense::hover() });
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ok, label));
    let p = ui.painter();
    p.rect_stroke(r, 3.0, Stroke::new(1.0, col::EDGE), StrokeKind::Inside);
    let tc = if !ok {
        col::FAINT
    } else if resp.hovered() {
        col::TEXT
    } else {
        col::DIM
    };
    p.text(r.center(), Align2::CENTER_CENTER, text, FontId::proportional(11.0), tc);
    ok && resp.clicked()
}

/// An armed-track cell of the recorder: a dot (red when armed), id, name.
fn track(ui: &mut Ui, id: Id, r: Rect, ch_id: &str, name: &str, on: bool) -> Response {
    let resp = ui.interact(r, id, Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, on, format!("Arm {ch_id} {name}")));
    let p = ui.painter();
    p.rect_filled(r, 3.0, if resp.hovered() { col::BTN } else { col::WELL });
    p.circle_filled(pos2(r.min.x + 9.0, r.center().y), 3.0, if on { col::RED } else { col::FAINT });
    let t = format!("{ch_id}  {name}");
    p.with_clip_rect(r.shrink(1.0)).text(
        pos2(r.min.x + 18.0, r.center().y),
        Align2::LEFT_CENTER,
        t,
        FontId::proportional(11.0),
        if on { col::TEXT } else { col::DIM },
    );
    resp
}

/// A knob: drag up or down by `per_px` a pixel, double-click for `home`;
/// the arrow keys step by `step` (Shift: a fifth of it, the page's fine step).
/// Returns the new value while it is changed. `label` names it for screen
/// readers (the page's `aria-label`).
#[allow(clippy::too_many_arguments)]
fn knob(
    ui: &mut Ui,
    id: Id,
    r: Rect,
    v: f64,
    lo: f64,
    hi: f64,
    home: f64,
    (per_px, step): (f64, f64),
    tint: Color32,
    label: &str,
) -> Option<f64> {
    let resp = ui.interact(r, id, Sense::click_and_drag());
    let mut out = None;
    if resp.double_clicked() {
        out = Some(home);
    } else if resp.dragged() {
        let d = -f64::from(resp.drag_delta().y) + f64::from(resp.drag_delta().x);
        if d != 0.0 {
            out = Some((v + d * per_px).clamp(lo, hi));
        }
    } else {
        out = slider_keys(ui, &resp, (step, step / 5.0), hi, lo, |d| (v + d).clamp(lo, hi));
    }
    let shown = out.unwrap_or(v);
    resp.widget_info(|| egui::WidgetInfo::slider(true, shown, label));
    let p = ui.painter();
    let c = r.center();
    let rad = r.width().min(r.height()) / 2.0 - 1.0;
    p.circle_filled(c, rad, col::BTN);
    p.circle_stroke(c, rad, Stroke::new(1.5, col::EDGE));
    // -135° (lo) to +135° (hi), 0 straight up
    let t = ((shown - lo) / (hi - lo)) as f32;
    let a = (-135.0 + 270.0 * t).to_radians();
    let dir = vec2(a.sin(), -a.cos());
    p.line_segment([c + dir * (rad * 0.25), c + dir * (rad - 2.0)], Stroke::new(2.5, tint));
    out
}

/// The keys of a focused fader, knob or limiter, as on the page: the arrows
/// step by `step.0` (Shift: `step.1`), Page Up and Down by 6, Home and End go
/// to `home` and `end`; `by` makes the new value from a step. The arrows stay
/// with the control while it has the focus (they would move the focus on).
fn slider_keys(
    ui: &Ui,
    resp: &Response,
    step: (f64, f64),
    home: f64,
    end: f64,
    by: impl Fn(f64) -> f64,
) -> Option<f64> {
    if !resp.has_focus() {
        return None;
    }
    let arrows = egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() };
    ui.memory_mut(|m| m.set_focus_lock_filter(resp.id, arrows));
    ui.input(|i| {
        use egui::Key;
        let fine = if i.modifiers.shift { step.1 } else { step.0 };
        let steps = [
            (Key::ArrowUp, fine),
            (Key::ArrowRight, fine),
            (Key::ArrowDown, -fine),
            (Key::ArrowLeft, -fine),
            (Key::PageUp, 6.0),
            (Key::PageDown, -6.0),
        ];
        if let Some((_, d)) = steps.into_iter().find(|(k, _)| i.key_pressed(*k)) {
            Some(by(d))
        } else if i.key_pressed(Key::Home) {
            Some(home)
        } else if i.key_pressed(Key::End) {
            Some(end)
        } else {
            None
        }
    })
}

/// One arrow-key step `d` of a limit at `cur`, as the page's `limStep`: a
/// limit above 0 dB goes to 0 dB on a step down and off on a step up; past
/// 0 dB is off.
fn lim_step(cur: f64, d: f64) -> f64 {
    if cur > 0.0 {
        if d < 0.0 { 0.0 } else { LIM_OFF }
    } else if cur + d > 0.0 {
        LIM_OFF
    } else {
        (cur + d).max(LIM_MIN)
    }
}

/// The fader's grooves and its dB marks.
fn draw_scale(p: &egui::Painter, r: Rect) {
    let gx = r.max.x - 14.0;
    p.rect_filled(Rect::from_min_max(pos2(gx - 2.0, r.min.y), pos2(gx + 2.0, r.max.y)), 2.0, col::WELL);
    for db in [12.0, 0.0, -12.0, -24.0, -36.0] {
        let y = r.min.y + r.height() * db_to_frac(db);
        let t = if db > 0.0 { format!("+{db:.0}") } else { format!("{db:.0}") };
        p.text(pos2(r.min.x, y), Align2::LEFT_CENTER, t, FontId::proportional(9.0), col::FAINT);
        let w = if db == 0.0 { 12.0 } else { 6.0 };
        p.line_segment(
            [pos2(gx - w, y), pos2(gx + w, y)],
            Stroke::new(1.0, if db == 0.0 { col::DIM } else { col::EDGE }),
        );
    }
}

/// The fader's cap: drag it (or click on the groove) to set the gain,
/// double-click for 0 dB; the arrow keys step by 1 dB. Returns the new value
/// while it is changed. `label` names it for screen readers.
fn fader_ctl(ui: &mut Ui, id: Id, r: Rect, gain: f64, label: &str) -> Option<f64> {
    let resp = ui.interact(r, id, Sense::click_and_drag());
    let mut out = None;
    if resp.double_clicked() {
        out = Some(0.0);
    } else if (resp.dragged() || resp.clicked())
        && let Some(pos) = resp.interact_pointer_pos()
    {
        let v = frac_to_db((pos.y - r.min.y) / r.height());
        if (v - gain).abs() >= 0.05 {
            out = Some(v);
        }
    } else {
        out = slider_keys(ui, &resp, (1.0, 0.1), 12.0, -60.0, |d| (gain + d).clamp(-60.0, 12.0));
    }
    let shown = out.unwrap_or(gain);
    resp.widget_info(|| egui::WidgetInfo::slider(true, shown, label));
    let gx = r.max.x - 14.0;
    let y = r.min.y + r.height() * db_to_frac(shown);
    let cap = Rect::from_center_size(pos2(gx, y), vec2(30.0, 14.0));
    let p = ui.painter();
    p.rect_filled(cap, 3.0, Color32::from_rgb(0xd8, 0xdb, 0xe0));
    p.line_segment(
        [pos2(cap.min.x + 3.0, y), pos2(cap.max.x - 3.0, y)],
        Stroke::new(1.0, Color32::from_rgb(0x50, 0x55, 0x60)),
    );
    out
}

/// A stereo meter of segments: green, amber from -12 dB, red from -3 dB.
fn draw_meter(p: &egui::Painter, r: Rect, lvl: [f64; 2], silenced: bool) {
    p.rect_filled(r, 2.0, col::WELL);
    let n = ((r.height() / 6.0) as usize).max(4);
    let seg_h = r.height() / n as f32;
    let half = (r.width() - 3.0) / 2.0;
    for (k, db) in lvl.iter().enumerate() {
        let x = r.min.x + 1.0 + k as f32 * (half + 1.0);
        let lit_from = r.min.y + r.height() * db_to_frac(*db);
        for i in 0..n {
            let y0 = r.min.y + i as f32 * seg_h;
            let seg = Rect::from_min_size(Pos2::new(x, y0 + 1.0), Vec2::new(half, seg_h - 2.0));
            let mid_db = frac_to_db((i as f32 + 0.5) / n as f32);
            let base = if mid_db >= -3.0 {
                col::RED
            } else if mid_db >= -12.0 {
                col::AMBER
            } else {
                col::GREEN
            };
            let lit = y0 + seg_h * 0.5 >= lit_from && *db > -59.9;
            let c = match (lit, silenced) {
                (true, false) => base,
                (true, true) => col::DIM.gamma_multiply(0.6),
                (false, _) => base.gamma_multiply(0.08),
            };
            p.rect_filled(seg, CornerRadius::same(1), c);
        }
    }
}

pub(crate) fn trim_khz(sr: u32) -> String {
    let k = f64::from(sr) / 1000.0;
    if k.fract() == 0.0 { format!("{k:.0}") } else { format!("{k:.1}") }
}

/// `00:20:04.30`.
pub fn fmt_clock(secs: f64) -> String {
    let cs = (secs.max(0.0) * 100.0).round() as u64;
    format!("{:02}:{:02}:{:02}.{:02}", cs / 360_000, cs / 6000 % 60, cs / 100 % 60, cs % 100)
}

fn fmt_bytes(b: u64) -> String {
    let gb = b as f64 / 1e9;
    if gb >= 1000.0 { format!("{:.1} TB", gb / 1000.0) } else { format!("{gb:.0} GB") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_blue_border_needs_the_listened_output_itself() {
        assert!(listens(Some("Speakers"), "Buds + Speakers"));
        assert!(!listens(Some("Speakers"), "Speakers 2"));
        assert!(!listens(Some(""), ""));
        assert!(!listens(None, "Speakers"));
    }

    #[test]
    fn a_label_wider_than_its_button_shrinks() {
        assert_eq!(fit_font(12.0, 10.0, 20.0), 12.0, "it fits");
        assert_eq!(fit_font(12.0, 16.0, 8.0), 6.0, "half as wide: half the size");
        assert_eq!(fit_font(12.0, 13.0, 10.0), 12.0 * 10.0 / 13.0);
        assert_eq!(fit_font(12.0, 40.0, 5.0), 6.0, "not below 6 points");
    }

    #[test]
    fn a_limit_steps_as_on_the_page() {
        assert_eq!(lim_step(-3.0, -1.0), -4.0);
        assert_eq!(lim_step(-0.5, 1.0), LIM_OFF, "past 0 dB: off");
        assert_eq!(lim_step(6.0, -0.1), 0.0, "above 0 dB (the API set it): down to 0");
        assert_eq!(lim_step(LIM_OFF, -1.0), 0.0, "off: a step down sets 0 dB");
        assert_eq!(lim_step(LIM_OFF, 1.0), LIM_OFF);
        assert_eq!(lim_step(-39.5, -6.0), LIM_MIN);
    }

    #[test]
    fn the_scale_goes_both_ways() {
        assert_eq!(db_to_frac(12.0), 0.0);
        assert_eq!(db_to_frac(-60.0), 1.0);
        assert_eq!(db_to_frac(-80.0), 1.0);
        assert!((db_to_frac(0.0) - 0.2).abs() < 1e-6);
        for db in [-60.0, -42.5, -12.0, -3.4, 0.0, 6.2, 12.0] {
            assert_eq!(frac_to_db(db_to_frac(db)), db, "{db}");
        }
    }

    #[test]
    fn a_reset_lets_go_of_the_held_values_of_that_strip_only() {
        let mut m = Mixer::default();
        m.hold("band1/0/g", 6.0, 0.0);
        m.hold("band2/0/g", 3.0, 0.0);
        m.hold("dyn1/comp_ratio", 4.0, 0.0);
        m.drop_holds("band1/");
        assert_eq!(m.held("band1/0/g", 0.0, 0.1), 0.0, "the mixer's value shows again");
        assert_eq!(m.held("band2/0/g", 0.0, 0.1), 3.0, "another strip's stays");
        assert_eq!(m.held("dyn1/comp_ratio", 1.0, 0.1), 4.0);
    }

    #[test]
    fn values_read_as_on_the_page() {
        assert_eq!(fmt_trim(0.2), "0 dB");
        assert_eq!(fmt_trim(6.0), "+06 dB");
        assert_eq!(fmt_trim(-12.0), "-12 dB");
        assert_eq!(fmt_gain(0.0), "00.0");
        assert_eq!(fmt_gain(-3.0), "-03.0");
        assert_eq!(fmt_gain(-12.0), "-12.0");
        assert_eq!(fmt_gain(6.5), "+06.5");
        assert_eq!(fmt_pan(0.0), "C");
        assert_eq!(fmt_pan(-0.25), "L25");
        assert_eq!(fmt_pan(1.0), "R100");
        assert_eq!(fmt_clock(1204.3), "00:20:04.30");
    }

    #[test]
    fn a_bus_reaches_what_its_sends_reach() {
        let mut s = State { ch: vec![Chan::default(); STRIPS + BUSES], ..Default::default() };
        let (b1, b2) = (NV, NV + 1);
        s.ch[STRIPS].routes = 1 << b1; // V1 → B1
        s.ch[STRIPS + b1].routes = 1 << b2; // B1 → B2
        assert_eq!(reach(&s, 0), 1 << b1 | 1 << b2, "V1 reaches B1 and, through it, B2");
        assert_eq!(reach(&s, b1), 1 << b2);
        assert_eq!(reach(&s, b2), 0);
    }

    #[test]
    fn a_waveform_is_asked_again_when_its_take_grew_or_failed() {
        let p = "/api/wave?key=a&n=240";
        assert!(ask_wave(None, p, 3.0, false, false, 0.0), "first time");
        assert!(refetch(true, false, 0.0, 0.0), "changed: at once");
        assert!(!refetch(false, false, 0.0, 9.0), "answered: never again");
        assert!(!refetch(false, true, 5.0, 6.0) && refetch(false, true, 5.0, 7.0), "failed: after 2 s");
        let a = WaveAsked { path: p.into(), secs: 3.0, at: 0.0, tries: 1 };
        assert!(!ask_wave(Some(&a), p, 3.0, false, false, 10.0), "the same take, answered");
        assert!(ask_wave(Some(&a), p, 30.0, false, false, 10.0), "the recording stopped at 30 s");
        assert!(!ask_wave(Some(&a), p, 30.0, true, false, 10.0), "not while it records");
        assert!(!ask_wave(Some(&a), p, 3.0, false, true, 1.0), "a failure waits a little");
        assert!(ask_wave(Some(&a), p, 3.0, false, true, 2.5), "then it is asked again");
        let a = WaveAsked { tries: WAVE_TRIES, ..a };
        assert!(!ask_wave(Some(&a), p, 3.0, false, true, 60.0), "but not for ever");
        assert!(ask_wave(Some(&a), "/api/wave?key=b&n=240", 3.0, true, false, 60.0), "another take");
    }

    /// Menu actions (ticking three devices quickly) each keep a key of their
    /// own, so the sender's "only the last of one value" rule drops none.
    #[test]
    fn actions_have_keys_of_their_own() {
        struct Keys(std::cell::RefCell<Vec<String>>);
        impl Sink for Keys {
            fn send(&self, key: &str, _: &[(&str, &str)]) {
                self.0.borrow_mut().push(key.to_string());
            }
        }
        let k = Keys(Default::default());
        for c in ["A", "B", "C"] {
            k.act(&[("op", "dev"), ("ch", "0"), ("client", c), ("v", "1")]);
        }
        let keys = k.0.into_inner();
        assert_eq!(keys.len(), 3);
        assert!(keys[0] != keys[1] && keys[1] != keys[2], "{keys:?}");
    }
}
