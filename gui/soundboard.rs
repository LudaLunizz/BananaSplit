//! The Soundboard: its board file (`soundboard.json`), the starter sounds, the
//! pad pictures and the pad actions.

use super::*;

/// How many pads the Soundboard has (the 3 × 3 in the recorder card).
pub(crate) const SB_PADS: usize = 9;

/// One Soundboard pad: its name, icon and sound file (empty path = an empty pad).
#[derive(Debug, Clone, Default, PartialEq)]
struct SbPad {
    name: String,
    icon: String,
    path: String,
}

/// The Soundboard's board, `soundboard.json` next to the config (the format
/// the separate Soundboard app up to 2.9.37 wrote, so its boards still load).
fn sb_board_path() -> PathBuf {
    Config::default_path().with_file_name("soundboard.json")
}

/// The starter sounds (name, icon, file), CC0, by STINKWIND and Freesound
/// makers: see `gui/pad-sounds/README.md`. The first 9 fill a new board.
const STARTER: [(&str, &str, &str, &[u8]); 12] = [
    ("BananaShplit", "art:banana", "01-BananaShplit.mp3", include_bytes!("pad-sounds/01-BananaShplit.mp3")),
    ("Fart", "art:fart", "02-Fart.mp3", include_bytes!("pad-sounds/02-Fart.mp3")),
    ("Ba-dum-tss", "art:drum", "03-Ba-Dum-Tss.mp3", include_bytes!("pad-sounds/03-Ba-Dum-Tss.mp3")),
    ("Crickets", "art:crickets", "04-Crickets-Short.mp3", include_bytes!("pad-sounds/04-Crickets-Short.mp3")),
    ("Applause", "art:clap", "05-Applause.mp3", include_bytes!("pad-sounds/05-Applause.mp3")),
    ("Air horn", "art:horn", "06-Air-Horn.mp3", include_bytes!("pad-sounds/06-Air-Horn.mp3")),
    ("Wrong answer", "art:wrong", "07-Wrong-Answer.mp3", include_bytes!("pad-sounds/07-Wrong-Answer.mp3")),
    ("Record scratch", "art:scratch", "08-Record-Scratch.mp3", include_bytes!("pad-sounds/08-Record-Scratch.mp3")),
    ("Toilet flush", "art:flush", "09-Toilet-Flush.mp3", include_bytes!("pad-sounds/09-Toilet-Flush.mp3")),
    ("Crowd booing", "art:boo", "10-Crowd-Booing.mp3", include_bytes!("pad-sounds/10-Crowd-Booing.mp3")),
    ("Monkey scream", "art:chimp", "11-Monkey-Scream.mp3", include_bytes!("pad-sounds/11-Monkey-Scream.mp3")),
    ("Censored bleep", "art:censor", "12-Censored-Bleep.mp3", include_bytes!("pad-sounds/12-Censored-Bleep.mp3")),
];

/// No board yet: write the starter sounds into a `soundboard` folder next to
/// `board` and a board with the first 9 of them. An existing board is never touched.
fn sb_seed(board: &std::path::Path) -> std::io::Result<()> {
    if board.exists() {
        return Ok(());
    }
    let dir = board.with_file_name("soundboard");
    std::fs::create_dir_all(&dir)?;
    let mut pads = Vec::new();
    for (name, icon, file, bytes) in STARTER {
        let path = dir.join(file);
        if !path.exists() {
            std::fs::write(&path, bytes)?;
        }
        pads.push(SbPad { name: name.into(), icon: icon.into(), path: path.to_string_lossy().into_owned() });
    }
    pads.truncate(SB_PADS);
    let tmp = board.with_extension("json.tmp");
    std::fs::write(&tmp, sb_text(&pads))?;
    std::fs::rename(&tmp, board)
}

/// The 9 pads of the board (empty ones for a missing or unreadable board).
fn sb_read() -> Vec<SbPad> {
    let path = sb_board_path();
    if let Err(e) = sb_seed(&path) {
        eprintln!("BananaSplit: starter soundboard not written: {e}");
    }
    let text =
        std::fs::metadata(&path).ok().filter(|m| m.len() <= 4 << 20).and_then(|_| std::fs::read_to_string(&path).ok());
    sb_parse(text.as_deref())
}

/// [`sb_read`] from the board's text.
fn sb_parse(board: Option<&str>) -> Vec<SbPad> {
    let board = board.and_then(|t| json::parse(t).ok());
    let mut pads = vec![SbPad::default(); SB_PADS];
    if let Some(json::Value::Arr(list)) = board.as_ref().and_then(|b| b.get("pads")) {
        for (pad, p) in pads.iter_mut().zip(list) {
            let text = |k| p.get(k).and_then(json::Value::as_str).unwrap_or("").to_string();
            *pad = SbPad { name: text("name"), icon: text("icon"), path: text("path") };
        }
    }
    pads
}

/// The board as `soundboard.json` keeps it.
fn sb_text(pads: &[SbPad]) -> String {
    let mut o = String::from("{\"pads\":[");
    for (i, p) in pads.iter().enumerate() {
        o.push_str(if i == 0 { "\n{\"name\":" } else { ",\n{\"name\":" });
        jstr(&mut o, &p.name);
        o.push_str(",\"icon\":");
        jstr(&mut o, &p.icon);
        o.push_str(",\"path\":");
        jstr(&mut o, &p.path);
        o.push('}');
    }
    o.push_str("\n]}\n");
    o
}

/// Change pad `n` (1 = first) of the board with `edit` and save it (written
/// next to it, then moved over it, so a crash never leaves half a board).
fn sb_edit(n: u8, edit: impl FnOnce(&mut SbPad)) -> Result<(), String> {
    let mut pads = sb_read();
    edit(&mut pads[usize::from(n) - 1]);
    let path = sb_board_path();
    let tmp = path.with_extension("json.tmp");
    // lint-allow(flattened-error): the String is shown to the user as the toast
    std::fs::write(&tmp, sb_text(&pads)).and_then(|()| std::fs::rename(&tmp, &path)).map_err(|e| e.to_string())
}

/// `GET /api/soundboard`: the pads' names and icons, `{"pads":[{"name":"Air horn","icon":"📣"},...]}`
/// (9 of them; an empty pad has an empty name).
pub(super) fn soundboard_pads_json() -> String {
    pads_json(&sb_read())
}

/// [`soundboard_pads_json`] for these pads.
fn pads_json(pads: &[SbPad]) -> String {
    let mut o = String::from("{\"pads\":[");
    for (i, p) in pads.iter().enumerate() {
        o.push_str(if i == 0 { "{\"name\":" } else { ",{\"name\":" });
        jstr(&mut o, if p.path.is_empty() { "" } else { &p.name });
        o.push_str(",\"icon\":");
        jstr(&mut o, if p.path.is_empty() { "" } else { &p.icon });
        o.push('}');
    }
    o.push_str("]}");
    o
}

/// `op=soundboard` with `pad` `n` (1-9): play the pad (or stop it, when it is
/// the one playing), give it a sound file, or set its icon. The toast's text.
pub(crate) fn soundboard_pad(hub: &Hub, n: u8, act: &cmd::SbAct) -> Result<String, String> {
    match act {
        cmd::SbAct::Play => {
            let pad = sb_read().swap_remove(usize::from(n) - 1);
            if pad.path.is_empty() {
                return Err(format!("pad {n} is empty: right-click it to load a sound"));
            }
            // shortcut: one pad sounds at a time (a press cuts the last one), add voices if users ask
            let p = hub.pads.get_or_init(|| Player::new(hub.shared.pads.clone(), hub.player.rate()));
            if hub.pad_now.load(std::sync::atomic::Ordering::Relaxed) == n
                && p.status().state == player::PlayState::Playing
            {
                p.stop()?;
                return Ok(format!("{} stopped", pad.name));
            }
            // the pads play to the buses the recorder's player plays to ("Play to")
            p.set_routes(hub.player.routes());
            p.play(&TakeInfo::of_file(std::path::Path::new(&pad.path))?, 0.0, true)?;
            hub.pad_now.store(n, std::sync::atomic::Ordering::Relaxed);
            Ok(format!("playing {}", pad.name))
        }
        cmd::SbAct::File(f) if f.is_empty() => {
            sb_edit(n, |p| *p = SbPad::default())?;
            Ok(format!("pad {n} is empty now"))
        }
        cmd::SbAct::File(f) => {
            let path = std::path::Path::new(f);
            TakeInfo::of_file(path).map_err(|e| format!("{f}: {e}"))?;
            let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("sound").to_string();
            sb_edit(n, |p| {
                p.name = name.clone();
                p.path = f.clone();
            })?;
            Ok(format!("pad {n}: {name}"))
        }
        cmd::SbAct::Icon(t) => {
            sb_edit(n, |p| p.icon = t.clone())?;
            Ok(format!("pad {n}'s icon set"))
        }
    }
}

/// The Soundboard pad pictures (`art:<name>` as a pad's icon), served at
/// `/pad-art/<name>.png`. CC0, by STINKWIND: see `gui/pad-art/README.md`.
const PAD_ART: [(&str, &[u8]); 12] = [
    ("banana", include_bytes!("pad-art/banana.png")),
    ("fart", include_bytes!("pad-art/fart.png")),
    ("drum", include_bytes!("pad-art/drum.png")),
    ("crickets", include_bytes!("pad-art/crickets.png")),
    ("clap", include_bytes!("pad-art/clap.png")),
    ("horn", include_bytes!("pad-art/horn.png")),
    ("wrong", include_bytes!("pad-art/wrong.png")),
    ("scratch", include_bytes!("pad-art/scratch.png")),
    ("flush", include_bytes!("pad-art/flush.png")),
    ("boo", include_bytes!("pad-art/boo.png")),
    ("chimp", include_bytes!("pad-art/chimp.png")),
    ("censor", include_bytes!("pad-art/censor.png")),
];

/// The picture for `/pad-art/<name>.png`, if `name` is one of [`PAD_ART`].
pub(super) fn pad_art(path: &str) -> Option<&'static [u8]> {
    let name = path.strip_prefix("/pad-art/")?.strip_suffix(".png")?;
    PAD_ART.iter().find(|(n, _)| *n == name).map(|(_, b)| *b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pad_pictures_are_pngs_and_only_they_are_served() {
        for (name, png) in PAD_ART {
            assert!(png.starts_with(b"\x89PNG"), "{name}");
            assert_eq!(pad_art(&format!("/pad-art/{name}.png")), Some(png));
        }
        for bad in ["/pad-art/horn", "/pad-art/../gui.html", "/pad-art/nope.png", "/pad-art/.png"] {
            assert_eq!(pad_art(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_soundboard_board_reads_writes_and_lists() {
        let empty = r#"{"name":"","icon":""}"#;
        assert_eq!(pads_json(&sb_parse(None)), format!(r#"{{"pads":[{}]}}"#, [empty; 9].join(",")), "no board");
        assert_eq!(sb_parse(Some("not json")), vec![SbPad::default(); 9]);
        // a board of the old separate app: extra fields are fine, a pad without a file is empty
        let board = r#"{"pads":[{"name":"Air \"horn\"","icon":"🎺","path":"/x.wav","volume_db":-3},{"name":"Boo"}]}"#;
        let pads = sb_parse(Some(board));
        assert_eq!(pads[0], SbPad { name: "Air \"horn\"".into(), icon: "🎺".into(), path: "/x.wav".into() });
        assert!(pads_json(&pads).starts_with(r#"{"pads":[{"name":"Air \"horn\"","icon":"🎺"},{"name":"","icon":""},"#));
        assert_eq!(sb_parse(Some(&sb_text(&pads))), pads, "what is written reads back the same");
        let many = format!(r#"{{"pads":[{}]}}"#, [r#"{"name":"a","path":"/a.wav"}"#; 12].join(","));
        assert_eq!(sb_parse(Some(&many)).len(), 9, "the first 9");
    }

    #[test]
    fn a_missing_board_gets_the_starter_sounds_and_a_board_is_never_overwritten() {
        let dir = std::env::temp_dir().join(format!("bs-seed-{}", std::process::id()));
        let board = dir.join("soundboard.json");
        sb_seed(&board).unwrap();
        let pads = sb_parse(std::fs::read_to_string(&board).ok().as_deref());
        assert_eq!((pads[0].name.as_str(), pads[8].icon.as_str()), ("BananaShplit", "art:flush"));
        for p in &pads {
            assert!(TakeInfo::of_file(std::path::Path::new(&p.path)).is_ok(), "{} plays", p.path);
            assert!(pad_art(&format!("/pad-art/{}.png", &p.icon[4..])).is_some(), "{} has a picture", p.icon);
        }
        assert!(dir.join("soundboard/12-Censored-Bleep.mp3").exists(), "all 12 are there to load by hand");
        std::fs::write(&board, "{\"pads\":[]}").unwrap();
        sb_seed(&board).unwrap();
        assert_eq!(std::fs::read_to_string(&board).unwrap(), "{\"pads\":[]}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
