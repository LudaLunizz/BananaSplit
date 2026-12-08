//! `bananasplit-soundboard`: the window, or a command for the running one.

#![cfg_attr(windows, windows_subsystem = "windows")]

use bananasplit_soundboard::{app, board, trigger};

const HELP: &str = "\
BananaSplit Soundboard: pads that play sound files into BananaSplit over VBAN.

Usage:
  bananasplit-soundboard              open the soundboard
  bananasplit-soundboard --headless   run the engine without a window (BananaSplit
                                      starts this itself)
  bananasplit-soundboard --play N     press pad N (1 = first) or the pad named N
                                      in the running soundboard
  bananasplit-soundboard --stop       stop every pad
  bananasplit-soundboard --load N     open the file picker for pad N in the running
                                      soundboard (past the last pad: a new pad)
  bananasplit-soundboard --set N FILE load FILE into pad N
  bananasplit-soundboard --icon N [TEXT]
                                      set the icon of pad N (an emoji or a few
                                      characters; no text clears it)
  bananasplit-soundboard --version

--play works from a desktop shortcut, a Stream Deck button or a script.
The board is saved in BananaSplit's config folder as soundboard.json.";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let remote = match args.first().map(String::as_str) {
        None => None,
        Some("--headless") => {
            headless();
            return;
        }
        Some("--play") => {
            let what = args[1..].join(" ");
            if what.trim().is_empty() {
                exit_with("--play needs a pad number or name", 2);
            }
            Some(trigger::Remote::Play(what.trim().to_string()))
        }
        Some("--stop") => Some(trigger::Remote::Stop),
        Some("--load") => Some(trigger::Remote::Load(pad_arg(&args))),
        Some("--set") => {
            let file = args
                .get(2)
                .filter(|f| !f.is_empty())
                .unwrap_or_else(|| exit_with("--set needs a pad number and a file", 2));
            // the running soundboard has another working folder
            let file = std::path::absolute(file).unwrap_or_else(|e| exit_with(&format!("{file}: {e}"), 2));
            Some(trigger::Remote::Set(pad_arg(&args), file.to_string_lossy().into_owned()))
        }
        Some("--icon") => Some(trigger::Remote::Icon(pad_arg(&args), args[2..].join(" "))),
        Some("--help" | "-h") => {
            println!("{HELP}");
            return;
        }
        Some("--version" | "-V") => {
            println!("bananasplit-soundboard {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        Some(other) => exit_with(&format!("unknown argument {other:?} (see --help)"), 2),
    };
    if let Some(cmd) = remote {
        if let Err(e) = trigger::send_remote(&cmd) {
            exit_with(&e, 1);
        }
        return;
    }
    if trigger::send_remote(&trigger::Remote::Ping).is_ok() {
        exit_with("the soundboard is already open", 1);
    }

    let path = board::board_path();
    let (b, load_error) = match board::load(&path) {
        Ok(b) => (b, None),
        Err(e) => {
            // Keep the unreadable file for the user; start empty.
            if let Err(e) = std::fs::copy(&path, path.with_extension("json.unreadable")) {
                eprintln!("bananasplit-soundboard: cannot keep the unreadable board: {e}");
            }
            (board::Board::default(), Some(e))
        }
    };
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("BananaSplit Soundboard")
            .with_app_id("bananasplit-soundboard")
            .with_inner_size([1000.0, 640.0])
            .with_min_inner_size([520.0, 360.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    let r = eframe::run_native(
        "BananaSplit Soundboard",
        options,
        Box::new(move |cc| {
            app::setup(&cc.egui_ctx);
            Ok(Box::new(app::App::new(&cc.egui_ctx, b, path, load_error)))
        }),
    );
    trigger::remove_note();
    if let Err(e) = r {
        exit_with(&format!("could not open the window: {e}"), 1);
    }
}

/// The pad number after the option (1 or more).
fn pad_arg(args: &[String]) -> usize {
    let opt = &args[0];
    args.get(1)
        .and_then(|n| n.parse::<usize>().ok())
        .filter(|&n| n >= 1)
        .unwrap_or_else(|| exit_with(&format!("{opt} needs a pad number (1 = first)"), 2))
}

/// The engine without a window, for BananaSplit's integrated panel.
///
/// The parent keeps our stdin open; when it goes away (a quit, a crash or a
/// kill), the read ends and the engine stops. That is the only lifecycle the
/// user has to know about: there is no second window.
fn headless() {
    if trigger::send_remote(&trigger::Remote::Ping).is_ok() {
        exit_with("the soundboard is already open", 1);
    }
    let path = board::board_path();
    let (b, load_error) = match board::load(&path) {
        Ok(b) => (b, None),
        Err(e) => {
            if let Err(e) = std::fs::copy(&path, path.with_extension("json.unreadable")) {
                eprintln!("bananasplit-soundboard: cannot keep the unreadable board: {e}");
            }
            (board::Board::default(), Some(e))
        }
    };
    let ctx = eframe::egui::Context::default();
    let mut app = app::App::new_headless(&ctx, b, path, load_error);
    let serve_error = match app.served() {
        Ok(()) => None,
        Err(why) => Some(why.to_string()),
    };
    if let Some(why) = serve_error {
        app.flush();
        trigger::remove_note();
        exit_with(&why, 1);
    }
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    // The mixer sets BANANASPLIT_HEADLESS_STDIN and holds a pipe: the engine
    // lives exactly as long as its parent. A manually started `--headless`
    // keeps running until SIGINT/SIGTERM (the same as `--headless` did before
    // integrated mode), so existing scripts and the e2e suite are not tied
    // to whatever stdin they happen to have.
    if std::env::var_os("BANANASPLIT_HEADLESS_STDIN").is_some() {
        let stop = stop.clone();
        std::thread::Builder::new()
            .name("parent-watch".into())
            .spawn(move || {
                use std::io::Read;
                let mut buf = [0u8; 64];
                let mut stdin = std::io::stdin();
                while stdin.read(&mut buf).is_ok_and(|n| n > 0) {}
                stop.store(true, std::sync::atomic::Ordering::SeqCst);
            })
            .ok();
    }
    while !stop.load(std::sync::atomic::Ordering::SeqCst) && !app.quit_requested() {
        app.tick();
        std::thread::sleep(std::time::Duration::from_millis(8));
    }
    app.flush();
    trigger::remove_note();
}

fn exit_with(msg: &str, code: i32) -> ! {
    eprintln!("bananasplit-soundboard: {msg}");
    std::process::exit(code)
}
