//! The soundboard's window drawn off screen (wgpu; lavapipe on a computer
//! without a graphics card), with real files loading. With
//! `SB_SHOTS=<folder>` the pictures are saved there to look at.

use bananasplit_soundboard::app::App;
use bananasplit_soundboard::board::{Board, MidiBind, Output, Pad};
use egui_kittest::Harness;
use std::cell::RefCell;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// A short 16-bit stereo WAV tone.
fn wav(path: &Path, secs: f32) {
    let rate = 48_000u32;
    let frames = (secs * rate as f32) as u32;
    let mut h = Vec::new();
    let data = frames * 4;
    h.extend_from_slice(b"RIFF");
    h.extend_from_slice(&(36 + data).to_le_bytes());
    h.extend_from_slice(b"WAVEfmt ");
    h.extend_from_slice(&16u32.to_le_bytes());
    for v in [1u16, 2] {
        h.extend_from_slice(&v.to_le_bytes());
    }
    for v in [rate, rate * 4] {
        h.extend_from_slice(&v.to_le_bytes());
    }
    for v in [4u16, 16] {
        h.extend_from_slice(&v.to_le_bytes());
    }
    h.extend_from_slice(b"data");
    h.extend_from_slice(&data.to_le_bytes());
    for i in 0..frames {
        let s = ((i as f32 * 0.05).sin() * 8000.0) as i16;
        h.extend_from_slice(&s.to_le_bytes());
        h.extend_from_slice(&s.to_le_bytes());
    }
    std::fs::File::create(path).unwrap().write_all(&h).unwrap();
}

fn board(dir: &Path) -> Board {
    let mut b = Board::default();
    b.outputs.push(Output::local("JustMe", 5));
    let names = ["Air horn", "Applause", "Sad trombone", "Drum roll", "Rimshot", "Crickets", "Bruh", "Victory"];
    for (i, n) in names.iter().enumerate() {
        let p: PathBuf = dir.join(format!("{n}.wav"));
        wav(&p, 0.5 + i as f32 * 0.7);
        b.pads.push(Pad::for_file(&p));
    }
    b.pads[0].midi = Some(MidiBind::Note { channel: 9, note: 36 });
    b.pads[1].hotkey = Some("ctrl+alt+F2".into());
    b.pads[2].outputs = vec![0, 1];
    b.pads.push(Pad::for_file(&dir.join("missing.flac")));
    b
}

#[test]
fn the_board_draws() {
    let dir = std::env::temp_dir().join(format!("sb-shots-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let b = board(&dir);
    let app: RefCell<Option<App>> = RefCell::new(None);
    let mut h = Harness::builder().with_size([1280.0, 760.0]).wgpu().build_ui(|ui| {
        let mut a = app.borrow_mut();
        let a = a.get_or_insert_with(|| {
            bananasplit_soundboard::app::setup(ui.ctx());
            App::offline(ui.ctx(), b.clone(), dir.join("soundboard.json"))
        });
        a.show(ui);
    });
    let t = Instant::now();
    while !app.borrow().as_ref().is_some_and(App::loaded) {
        assert!(t.elapsed() < Duration::from_secs(20), "files did not load");
        std::thread::sleep(Duration::from_millis(20));
        h.run_steps(1);
    }
    {
        let mut a = app.borrow_mut();
        let a = a.as_mut().unwrap();
        a.press(2);
        a.select(2);
        a.show_outputs(true);
    }
    h.run_steps(3);
    let img = h.render().expect("render");
    assert_eq!((img.width(), img.height()), (1280, 760));
    if let Some(d) = std::env::var_os("SB_SHOTS") {
        img.save(Path::new(&d).join("soundboard.png")).unwrap();
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
