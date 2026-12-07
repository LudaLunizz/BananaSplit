//! The window in the colours of the mixer's look (Menu › Theme in
//! BananaSplit), so the Soundboard looks like the mixer it plays into. The
//! colours are gui/gui.html's CSS variables; Milky Way's see-through glass
//! is drawn as the solid colour it shows over its night sky.

use crate::bsapi;
use eframe::egui::{self, Color32, CornerRadius, Theme, ThemePreference};
use std::time::Duration;

/// The colours of one look in dark or light.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    /// The window (`--card`).
    pub card: Color32,
    /// Text fields and slider rails (`--sunk`).
    pub sunk: Color32,
    /// Buttons and pads (`--raised`).
    pub raised: Color32,
    /// Their border (`--raised-edge`).
    pub edge: Color32,
    /// Separators (`--card-edge`).
    pub line: Color32,
    /// Body text: names, values and labels (`--text`).
    pub text: Color32,
    /// Quiet text (`--muted`).
    pub muted: Color32,
    /// A playing pad, the chosen button (the colour the look plays in).
    pub accent: Color32,
    /// Errors and Stop all (`--red`).
    pub red: Color32,
    /// The pad being edited (`--focus`).
    pub focus: Color32,
    /// Corner radius of the pads; buttons get half.
    pub radius: u8,
}

const fn rgb(c: u32) -> Color32 {
    Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

/// A palette from its colours in the order of [`Palette`]'s fields.
const fn pal(c: [u32; 10], radius: u8) -> Palette {
    let [card, sunk, raised, edge, line, text, muted, accent, red, focus] = c;
    Palette {
        card: rgb(card),
        sunk: rgb(sunk),
        raised: rgb(raised),
        edge: rgb(edge),
        line: rgb(line),
        text: rgb(text),
        muted: rgb(muted),
        accent: rgb(accent),
        red: rgb(red),
        focus: rgb(focus),
        radius,
    }
}

#[rustfmt::skip]
const CLASSIC: [Palette; 2] = [
    pal([0x151d23, 0x0b1115, 0x20292f, 0x34424a, 0x293840, 0xe7eef0, 0x829198, 0x31d6bf, 0xff616e, 0x7aa7ff], 9),
    pal([0xfbfcfd, 0xdde4e8, 0xeef2f4, 0xc5d0d6, 0xd0d9de, 0x0f171c, 0x56656d, 0x0e9585, 0xd6303f, 0x2f6fed], 9),
];
#[rustfmt::skip]
const CONSOLE: [Palette; 2] = [
    pal([0x1c1d1f, 0x090a0b, 0x2a2c2f, 0x404347, 0x313437, 0xe8e9ea, 0x9a9ea2, 0x4fc884, 0xf2555f, 0x7aa7ff], 4),
    pal([0xfafafa, 0xdddfe1, 0xeeeeef, 0xc3c6c9, 0xcfd1d4, 0x131416, 0x595d61, 0x17945f, 0xd6303f, 0x2f6fed], 4),
];
#[rustfmt::skip]
const MILKY_WAY: [Palette; 2] = [
    pal([0x0d1126, 0x03050f, 0x20243a, 0x383e56, 0x2d324b, 0xf1f3ff, 0xb3bbe0, 0xa6e4ff, 0xff9fb0, 0xb8c8ff], 9),
    pal([0xbec0ca, 0x9ba0b8, 0xe6e7eb, 0xa4a9c1, 0xa4a9c1, 0x121731, 0x4a5379, 0x1673a6, 0xc92c48, 0x3557e0], 9),
];
/// STINKY.WAY by StinkWind (gui/themes/stinkyway.css): dark only, square.
#[rustfmt::skip]
const STINKY_WAY: [Palette; 2] =
    [pal([0x010401, 0x000000, 0x061006, 0x59864c, 0x315b2c, 0xc9eac2, 0x91bc83, 0x54ff3d, 0xeea25d, 0xb1ff68], 0); 2];

/// The dark and light palettes of `look` (the mixer's `app.look`).
// shortcut: a community theme without a row here gets Classic; add its row when it is merged
pub fn palettes(look: &str) -> [Palette; 2] {
    match look {
        "console" => CONSOLE,
        "milkyway" => MILKY_WAY,
        "stinkyway" => STINKY_WAY,
        _ => CLASSIC,
    }
}

/// Dark, light or the desktop's, from the mixer's `app.theme`; a dark-only look stays dark.
pub fn preference(look: &str, theme: &str) -> ThemePreference {
    let [dark, light] = palettes(look);
    match theme {
        "light" if dark != light => ThemePreference::Light,
        "auto" if dark != light => ThemePreference::System,
        _ => ThemePreference::Dark,
    }
}

fn id() -> egui::Id {
    egui::Id::unique("bananasplit-look")
}

/// Colour the window as `look` in `theme` (both as BananaSplit names them).
pub fn apply(ctx: &egui::Context, look: &str, theme: &str) {
    let pals = palettes(look);
    for (t, p, base) in [(Theme::Dark, pals[0], egui::Visuals::dark()), (Theme::Light, pals[1], egui::Visuals::light())]
    {
        ctx.set_visuals_of(t, visuals(base, &p));
    }
    ctx.data_mut(|d| d.insert_temp(id(), pals));
    ctx.set_theme(preference(look, theme));
}

/// The palette the window is drawn in now.
pub fn current(ctx: &egui::Context) -> Palette {
    let pals = ctx.data(|d| d.get_temp::<[Palette; 2]>(id())).unwrap_or(CLASSIC);
    pals[usize::from(ctx.theme() == Theme::Light)]
}

/// A pressed button and a playing pad: the accent through the button, as the mixer's pads do.
pub fn pressed(p: &Palette) -> Color32 {
    p.raised.lerp_to_gamma(p.accent, 0.24)
}

fn visuals(mut v: egui::Visuals, p: &Palette) -> egui::Visuals {
    v.panel_fill = p.card;
    v.window_fill = p.card;
    v.window_stroke.color = p.edge;
    v.extreme_bg_color = p.sunk;
    v.text_edit_bg_color = Some(p.sunk);
    v.code_bg_color = p.sunk;
    v.faint_bg_color = p.raised;
    v.hyperlink_color = p.focus;
    v.error_fg_color = p.red;
    v.weak_text_color = Some(p.muted);
    v.selection.bg_fill = p.accent;
    v.selection.stroke.color = p.card;
    let r = CornerRadius::same(p.radius / 2);
    v.window_corner_radius = r;
    v.menu_corner_radius = r;
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = p.card;
    w.noninteractive.weak_bg_fill = p.card;
    w.noninteractive.bg_stroke.color = p.line;
    w.noninteractive.fg_stroke.color = p.text;
    let states = [
        (&mut w.inactive, p.raised, p.edge),
        (&mut w.hovered, p.raised, p.accent),
        (&mut w.active, pressed(p), p.accent),
        (&mut w.open, p.raised, p.edge),
    ];
    for (s, bg, edge) in states {
        s.bg_fill = bg;
        s.weak_bg_fill = bg;
        s.bg_stroke = egui::Stroke::new(1.0, edge);
        s.fg_stroke.color = p.text;
        s.corner_radius = r;
        s.expansion = 0.0; // a hovered or pressed button keeps its size, as in the mixer
    }
    v
}

/// Follow the running mixer's look: asked every few seconds, because a look
/// picked in its menu reaches its config file only at "Save settings".
pub fn follow_mixer(ctx: egui::Context) {
    let r = std::thread::Builder::new().name("look".into()).spawn(move || {
        let mut shown: Option<(String, String)> = None;
        loop {
            if let Ok(now) = bsapi::Mixer::find().and_then(|m| m.look())
                && shown.as_ref() != Some(&now)
            {
                apply(&ctx, &now.0, &now.1);
                ctx.request_repaint();
                shown = Some(now);
            }
            std::thread::sleep(Duration::from_secs(3));
        }
    });
    if let Err(e) = r {
        eprintln!("bananasplit-soundboard: the window will not follow BananaSplit's theme: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_look_gets_its_colours() {
        assert_eq!(palettes("console")[0].accent, rgb(0x4fc884));
        assert_eq!(palettes("milkyway")[1].text, rgb(0x121731));
        assert_eq!(palettes("someones-new-theme"), CLASSIC, "unknown: Classic");
        assert_eq!(preference("classic", "light"), ThemePreference::Light);
        assert_eq!(preference("console", "auto"), ThemePreference::System);
        assert_eq!(preference("classic", "dark"), ThemePreference::Dark);
        assert_eq!(preference("stinkyway", "light"), ThemePreference::Dark, "dark only");
    }

    #[test]
    fn the_window_takes_the_look() {
        let ctx = egui::Context::default();
        assert_eq!(current(&ctx), CLASSIC[0], "before any look");
        apply(&ctx, "console", "light");
        assert_eq!(ctx.theme(), Theme::Light);
        assert_eq!(current(&ctx), CONSOLE[1]);
        assert_eq!(ctx.style_of(Theme::Light).visuals.panel_fill, CONSOLE[1].card);
        assert_eq!(ctx.style_of(Theme::Dark).visuals.widgets.hovered.expansion, 0.0);
    }
}
