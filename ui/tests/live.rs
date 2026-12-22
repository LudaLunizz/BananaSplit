//! The window against a real BananaSplit (ignored unless asked for):
//! `BS_UI_PORT=<port> BS_UI_TOKEN=<token> cargo test --test live -- --ignored`.
//! It reads the state over the real event stream, mutes strip 2 by clicking,
//! sees the mixer's state follow, unmutes it, and renders what it showed
//! (to `BS_UI_SHOTS` if set). Run it against a test mixer (the e2e suite's
//! mock JACK), never the one you use: `tests/live.sh` starts one and runs
//! it (CI does, in the Linux GUI job).

use bananasplit_ui::net::{Conn, Link};
use bananasplit_ui::state::{BUSES, STRIPS};
use bananasplit_ui::view::Mixer;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use std::cell::RefCell;
use std::time::{Duration, Instant};

fn wait(link: &Link, what: &str, ok: impl Fn(&bananasplit_ui::state::State) -> bool) {
    let t = Instant::now();
    loop {
        if let Some(s) = link.shared.lock().unwrap().state.as_ref()
            && ok(s)
        {
            return;
        }
        assert!(t.elapsed() < Duration::from_secs(10), "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
#[ignore = "needs a running test mixer: BS_UI_PORT"]
fn against_a_running_mixer() {
    let port: u16 = std::env::var("BS_UI_PORT").expect("BS_UI_PORT").parse().unwrap();
    let token = std::env::var("BS_UI_TOKEN").unwrap_or_default();
    let link = Link::start(Conn { port, token }, || {});
    wait(&link, "the first state", |s| s.ch.len() == STRIPS + BUSES);
    assert!(link.shared.lock().unwrap().online);
    wait(&link, "strip 2 unmuted at the start", |s| !s.ch[1].mute);

    let mixer = RefCell::new(Mixer::default());
    let mut h =
        Harness::builder().with_context_setup(bananasplit_ui::setup).with_size([1920.0, 1080.0]).wgpu().build_ui(
            |ui| {
                let (state, online, note) = {
                    let g = link.shared.lock().unwrap();
                    (g.state.clone(), g.online, g.note.clone())
                };
                mixer.borrow_mut().show(ui, state.as_ref(), online, note.as_deref(), &link);
            },
        );
    h.run_steps(4);
    // a mixer never told which output you listen on asks first
    if let Some(later) = h.query_by_label("Ask me later") {
        later.click();
        h.run_steps(2);
    }
    h.get_all_by_label("MUTE").nth(1).unwrap().click();
    h.run();
    wait(&link, "the mixer to mute strip 2", |s| s.ch[1].mute);
    assert_eq!(link.shared.lock().unwrap().note.as_deref(), Some("ok"));
    // a protected operation: the token goes with it
    h.get_all_by_label("REC").next().unwrap().click();
    h.run();
    let t = Instant::now();
    let note = loop {
        let n = link.shared.lock().unwrap().note.clone().unwrap_or_default();
        if n != "ok" || t.elapsed() > Duration::from_secs(5) {
            break n;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(!note.contains("X-BananaSplit-Token"), "the token was refused: {note}");
    std::thread::sleep(Duration::from_millis(1000)); // past the hold
    h.run();
    let img = h.render().unwrap();
    if let Some(dir) = std::env::var_os("BS_UI_SHOTS") {
        img.save(std::path::Path::new(&dir).join("live.png")).unwrap();
    }
    eprintln!("answer to REC: {note}");
    // the channel menu: the device list comes over GET /api/devices
    h.get_by_label("Connect 2").click();
    h.step();
    let t = Instant::now();
    while link.got("/api/devices").is_none() {
        assert!(t.elapsed() < Duration::from_secs(5), "no device list");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(link.got("/api/devices").unwrap().is_ok(), "{:?}", link.got("/api/devices"));
    h.run_steps(4);
    h.get_by_label("Firefox");
    if let Some(dir) = std::env::var_os("BS_UI_SHOTS") {
        h.render().unwrap().save(std::path::Path::new(&dir).join("live-menu.png")).unwrap();
    }
    h.get_by_label("Connect 2").click();
    h.run();
    // put it back
    h.get_all_by_label("REC").next().unwrap().click();
    h.get_all_by_label("MUTE").nth(1).unwrap().click();
    h.run();
    wait(&link, "strip 2 unmuted again", |s| !s.ch[1].mute);
}
