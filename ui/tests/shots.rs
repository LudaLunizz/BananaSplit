//! The window drawn off screen (wgpu; lavapipe on a computer without a
//! graphics card), from the canned state the page's tests use, made busy:
//! levels, routes, a solo, a limiter. With `BS_UI_SHOTS=<folder>` the
//! pictures are saved there to look at.

use bananasplit_ui::state::State;
use bananasplit_ui::view::{Mixer, Sink};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use std::cell::RefCell;

#[derive(Default)]
struct Sent(RefCell<Vec<String>>);

impl Sink for Sent {
    fn send(&self, _key: &str, fields: &[(&str, &str)]) {
        self.0.borrow_mut().push(bananasplit_ui::net::form(fields));
    }
}

fn busy() -> State {
    let mut s = State::parse(include_str!("../../gui/tests/pages/canned/state.json")).unwrap();
    let names = ["Mic", "Discord", "Desktop", "Game", "Music", "Aux"];
    let levels = [-14.0, -22.0, -9.0, -18.0, -12.0, -60.0];
    let gains = [-3.0, -6.0, -4.5, 0.0, -12.0, 0.0];
    for i in 0..6 {
        let c = &mut s.ch[i];
        c.name = names[i].into();
        c.m = [levels[i], levels[i] - 1.5];
        c.mi = c.m;
        c.gain = gains[i];
        c.routes = [0b01001, 0b00011, 0b10011, 0b10011, 0b10011, 0b00001][i];
    }
    s.ch[0].trim = 6.0;
    s.ch[0].mono = true;
    if let Some(d) = s.ch[2].dynamics.as_mut() {
        d.gate = true;
    }
    s.ch[1].eq.on = true;
    let bus_names = ["Speakers", "Headphones", "Monitor", "Discord Mic", "Stream"];
    for b in 0..5 {
        let c = &mut s.ch[6 + b];
        c.name = bus_names[b].into();
        c.m = [-7.0 - b as f64, -8.0 - b as f64];
        c.limit = [-3.0, -3.0, 12.0, -4.2, -5.3][b];
        c.dev = ["Speakers", "Headphones", "Not connected", "vesktop", "obs"][b].into();
        let mut from = 0;
        for i in 0..6 {
            if (s.ch[i].routes >> b) & 1 == 1 {
                from |= 1 << i;
            }
        }
        s.ch[6 + b].from = from;
    }
    s.ch[6].lim_gr = 2.0;
    s.ch[6].routes = 0b01000; // V1 → B1: so B1 cannot send back to V1
    s.ch[9].from |= 1 << 6;
    s.ch[5].solo = true;
    s.any_solo = true;
    s.rec.secs = 1204.3;
    s.rec.on = true;
    s.ch[0].link = true;
    s.ch[1].link = true;
    s.scene = "Streaming".into();
    s.status = "Connected. Everything you change here is live.".into();
    s
}

fn harness<'a>(mixer: &'a RefCell<Mixer>, state: &'a State, sent: &'a Sent) -> Harness<'a> {
    Harness::builder().with_size([1920.0, 1080.0]).wgpu().build_ui(move |ui| {
        mixer.borrow_mut().show(ui, Some(state), true, None, sent);
    })
}

fn save(h: &mut Harness, name: &str) {
    let img = h.render().expect("render");
    assert!(img.width() == 1920 && img.height() == 1080);
    if let Some(dir) = std::env::var_os("BS_UI_SHOTS") {
        img.save(std::path::Path::new(&dir).join(name)).unwrap();
    }
}

#[test]
fn the_mixer_draws() {
    let (mixer, state, sent) = (RefCell::new(Mixer::default()), busy(), Sent::default());
    let mut h = harness(&mixer, &state, &sent);
    h.run();
    save(&mut h, "mixer.png");
    assert!(sent.0.borrow().is_empty(), "drawing sends nothing");
}

#[test]
fn a_click_sends_the_command() {
    let (mixer, state, sent) = (RefCell::new(Mixer::default()), busy(), Sent::default());
    let mut h = harness(&mixer, &state, &sent);
    h.run();
    h.get_all_by_label("MUTE").next().unwrap().click();
    h.run();
    h.get_all_by_label("V2").next().unwrap().click(); // strip 1 → V2
    h.run();
    h.get_all_by_label("REC").next().unwrap().click();
    h.run();
    assert_eq!(*sent.0.borrow(), ["op=mute&ch=0&v=1", "op=route&ch=0&bus=1&v=1", "op=rec&v=0"]);
}

#[test]
fn waiting_for_the_mixer_draws_too() {
    let (mixer, sent) = (RefCell::new(Mixer::default()), Sent::default());
    let mut h = Harness::builder().with_size([1280.0, 720.0]).wgpu().build_ui(|ui| {
        mixer.borrow_mut().show(ui, None, false, Some("cannot reach BananaSplit on port 8790"), &sent);
    });
    h.run();
    h.render().expect("render");
}
