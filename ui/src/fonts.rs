//! The window's fonts: the system's own, read at start. None is built into
//! the program (egui's default fonts are under the OFL and the Ubuntu Font
//! Licence, which deny.toml does not allow next to the GPL). Glyphs a font
//! lacks come from the other fonts of the system (eframe's `system_fonts`).

use eframe::egui::{self, FontData, FontDefinitions, FontFamily};
use std::path::PathBuf;
use std::sync::Arc;

/// The first file that exists, for the text and the numbers.
fn candidates() -> (Vec<PathBuf>, Vec<PathBuf>) {
    let p = |v: &[&str]| v.iter().map(PathBuf::from).collect::<Vec<_>>();
    if cfg!(windows) {
        let dir = std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        let f = |v: &[&str]| v.iter().map(|n| dir.join("Fonts").join(n)).collect::<Vec<_>>();
        (f(&["segoeui.ttf", "arial.ttf", "tahoma.ttf"]), f(&["consola.ttf", "cour.ttf"]))
    } else if cfg!(target_os = "macos") {
        (
            p(&[
                "/System/Library/Fonts/SFNS.ttf",
                "/System/Library/Fonts/Helvetica.ttc",
                "/System/Library/Fonts/Supplemental/Arial.ttf",
            ]),
            p(&[
                "/System/Library/Fonts/SFNSMono.ttf",
                "/System/Library/Fonts/Menlo.ttc",
                "/System/Library/Fonts/Supplemental/Courier New.ttf",
            ]),
        )
    } else {
        let mut sans = p(&[
            "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
            "/usr/share/fonts/noto/NotoSans-Regular.ttf",
            "/usr/share/fonts/google-noto/NotoSans-Regular.ttf",
            "/usr/share/fonts/google-noto-vf/NotoSans[wght].ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/TTF/DejaVuSans.ttf",
            "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans.ttf",
            "/usr/share/fonts/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/ubuntu/Ubuntu-R.ttf",
            "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
        ]);
        let mut mono = p(&[
            "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
            "/usr/share/fonts/TTF/DejaVuSansMono.ttf",
            "/usr/share/fonts/dejavu-sans-mono-fonts/DejaVuSansMono.ttf",
            "/usr/share/fonts/dejavu/DejaVuSansMono.ttf",
            "/usr/share/fonts/truetype/noto/NotoSansMono-Regular.ttf",
            "/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf",
        ]);
        // what fontconfig picks, last: a system with none of the above
        sans.extend(fc_match("sans-serif"));
        mono.extend(fc_match("monospace"));
        (sans, mono)
    }
}

/// `fc-match`'s file for `pattern` (Linux and the BSDs), if it has one.
fn fc_match(pattern: &str) -> Option<PathBuf> {
    let out = std::process::Command::new("fc-match").args(["-f", "%{file}", pattern]).output().ok()?;
    let f = String::from_utf8(out.stdout).ok()?;
    (out.status.success() && !f.trim().is_empty()).then(|| PathBuf::from(f.trim()))
}

fn load(list: &[PathBuf]) -> Option<(String, FontData)> {
    list.iter().find_map(|f| {
        let bytes = match std::fs::read(f) {
            Ok(b) => b,
            Err(e) => {
                if e.kind() != std::io::ErrorKind::NotFound {
                    eprintln!("bananasplit window: cannot read font {}: {e}", f.display());
                }
                return None;
            }
        };
        Some((f.display().to_string(), FontData::from_owned(bytes)))
    })
}

/// The fonts to use: the system's text font and its monospaced one (each
/// falls back to the other). `None` if the system has neither.
pub fn definitions() -> Option<FontDefinitions> {
    let (sans, mono) = candidates();
    let (s, m) = (load(&sans), load(&mono));
    if s.is_none() && m.is_none() {
        return None;
    }
    let mut defs = FontDefinitions::empty();
    let mut names = Vec::new();
    for (name, data) in [s, m].into_iter().flatten() {
        names.push(name.clone());
        defs.font_data.insert(name, Arc::new(data));
    }
    let (first, last) = (names[0].clone(), names[names.len() - 1].clone());
    defs.families.insert(FontFamily::Proportional, vec![first.clone(), last.clone()]);
    defs.families.insert(FontFamily::Monospace, vec![last, first]);
    Some(defs)
}

/// Give `ctx` the system's fonts. Without any, text shows as boxes (egui's
/// own fallback) instead of the program stopping.
pub fn install(ctx: &egui::Context) {
    match definitions() {
        Some(defs) => ctx.set_fonts(defs),
        None => eprintln!("bananasplit window: no system font found; text may show as boxes"),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn this_system_has_a_font() {
        let d = super::definitions().expect("a system font");
        assert!(!d.families[&super::FontFamily::Proportional].is_empty());
        assert!(!d.families[&super::FontFamily::Monospace].is_empty());
    }
}
