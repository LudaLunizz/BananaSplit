//! The window drawn off screen (wgpu; lavapipe on a computer without a
//! graphics card), from the canned state the page's tests use, made busy:
//! levels, routes, a solo, a limiter. With `BS_UI_SHOTS=<folder>` the
//! pictures are saved there to look at.

use bananasplit_ui::state::{BUS_IDS, STRIPS, State};
use bananasplit_ui::view::{Mixer, Sink};
use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use std::cell::RefCell;

#[derive(Default)]
struct Sent(RefCell<Vec<String>>);

impl Sink for Sent {
    fn send(&self, _key: &str, fields: &[(&str, &str)]) {
        self.0.borrow_mut().push(bananasplit_ui::net::form(fields));
    }

    fn got(&self, path: &str) -> Option<Result<String, String>> {
        if path == "/api/devices" {
            return Some(Ok(include_str!("../../gui/tests/pages/canned/devices.json").to_string()));
        }
        if path == "/api/takes" {
            let take = |n: u64, key: &str, label: &str| {
                format!(
                    r#"{{"key":"{key}","n":{n},"when":"11.13 21:02","label":"{label}","tracks":[],"secs":3310.0,"sr":48000,"fmt":"MP3 320 kbit/s","bytes":1}}"#
                )
            };
            return Some(Ok(format!(r#"{{"rev":3,"takes":[{},{}]}}"#, take(1, "a", "Mix"), take(2, "b", "Mix"))));
        }
        if path.starts_with("/api/wave?") {
            let peaks: Vec<String> =
                (0..240).map(|i| format!("{:.0}", 30.0 + 50.0 * ((i as f64) * 0.21).sin().abs())).collect();
            return Some(Ok(format!(r#"{{"key":"b","n":240,"secs":3310.0,"peaks":[{}]}}"#, peaks.join(","))));
        }
        None
    }
}

/// A bus's place in the buses (its route bit), by its id.
fn bus(id: &str) -> usize {
    BUS_IDS.iter().position(|b| *b == id).unwrap()
}

/// The route bits of the buses `ids`.
fn bits(ids: &[&str]) -> u32 {
    ids.iter().fold(0, |m, id| m | 1 << bus(id))
}

fn busy() -> State {
    let mut s = State::parse(include_str!("../../gui/tests/pages/canned/state.json")).unwrap();
    // The canned state has the classic 11 channels (6 strips, V1-V3, B1-B2):
    // strips 7-8, V4-V5 and B3 put in, as a mixer with the classic layout sends them.
    let like = |c: &bananasplit_ui::state::Chan, id: &str| bananasplit_ui::state::Chan { id: id.into(), ..c.clone() };
    let (s6, v3, b2) = (s.ch[5].clone(), s.ch[8].clone(), s.ch[10].clone());
    s.ch.splice(9..9, [like(&v3, "V4"), like(&v3, "V5")]);
    s.ch.splice(6..6, [like(&s6, "7"), like(&s6, "8")]);
    s.ch.push(like(&b2, "B3"));
    let names = ["Mic", "Discord", "Desktop", "Game", "Music", "Aux"];
    let levels = [-14.0, -22.0, -9.0, -18.0, -12.0, -60.0];
    let gains = [-3.0, -6.0, -4.5, 0.0, -12.0, 0.0];
    let routes: [&[&str]; 6] =
        [&["V1", "B1"], &["V1", "V2"], &["V1", "V2", "B2"], &["V1", "V2", "B2"], &["V1", "V2", "B2"], &["V1"]];
    for i in 0..6 {
        let c = &mut s.ch[i];
        c.name = names[i].into();
        c.m = [levels[i], levels[i] - 1.5];
        c.mi = c.m;
        c.gain = gains[i];
        c.routes = bits(routes[i]);
    }
    for c in s.ch.iter_mut().take(STRIPS) {
        c.pf = Some(bananasplit_ui::state::Pf::default());
    }
    s.ch[0].pf = Some(bananasplit_ui::state::Pf { on: true, x: -0.35, y: 0.5 });
    s.ch[0].trim = 6.0;
    s.ch[0].mono = true;
    if let Some(d) = s.ch[2].dynamics.as_mut() {
        d.gate = true;
    }
    s.ch[1].eq.on = true;
    s.ch[0].eq.on = true;
    s.ch[0].eq.b[0] = bananasplit_ui::state::Band(1, "lowcut".into(), 90.0, 0.0, 0.71);
    s.ch[0].eq.b[2] = bananasplit_ui::state::Band(1, "bell".into(), 1200.0, 4.5, 1.4);
    s.ch[0].eq.b[5] = bananasplit_ui::state::Band(1, "highshelf".into(), 9000.0, -3.0, 0.71);
    if let Some(d) = s.ch[0].dynamics.as_mut() {
        d.comp = true;
        d.cgr = -4.2;
        d.hum = 50;
        d.dk = true;
        d.k = vec![2.0, -40.0, -15.0, 30.0, 300.0, 800.0];
        d.kgr = -12.5;
        d.cg = true;
        d.cgs = vec![-1.0];
        d.cggr = 3.5;
    }
    let bus_names = ["Speakers", "Headphones", "Monitor", "Discord Mic", "Stream"];
    for (k, id) in ["V1", "V2", "V3", "B1", "B2"].into_iter().enumerate() {
        let b = bus(id);
        let c = &mut s.ch[STRIPS + b];
        c.name = bus_names[k].into();
        c.m = [-7.0 - k as f64, -8.0 - k as f64];
        c.limit = [-3.0, -3.0, 12.0, -4.2, -5.3][k];
        c.dev = ["Speakers", "Headphones", "Not connected", "vesktop", "obs"][k].into();
        let mut from = 0;
        for i in 0..6 {
            if (s.ch[i].routes >> b) & 1 == 1 {
                from |= 1 << i;
            }
        }
        s.ch[STRIPS + b].from = from;
    }
    s.ch[STRIPS].lim_gr = 2.0;
    s.ch[STRIPS].routes = bits(&["B1"]); // V1 → B1: so B1 cannot send back to V1
    s.ch[STRIPS + bus("B1")].from |= 1 << STRIPS;
    s.ch[5].solo = true;
    s.any_solo = true;
    s.rec.secs = 1204.3;
    s.takes.rev = 3;
    s.takes.count = 2;
    s.takes.newest = Some("b".into());
    s.rec.on = true;
    s.ch[0].link = true;
    s.ch[1].link = true;
    s.app.listen = Some(String::new()); // asked already: no first-start question
    s.scene = "Streaming".into();
    s.scenes = vec!["Streaming".into(), "Podcast".into(), "Gaming night".into()];
    s.status = "Connected. Everything you change here is live.".into();
    s
}

fn harness<'a>(mixer: &'a RefCell<Mixer>, state: &'a State, sent: &'a Sent) -> Harness<'a> {
    Harness::builder().with_context_setup(bananasplit_ui::setup).with_size([1920.0, 1080.0]).wgpu().build_ui(
        move |ui| {
            mixer.borrow_mut().show(ui, Some(state), true, None, sent);
        },
    )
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

/// The classic layout (6 / 3 / 2) shows no strip 7-8, V4, V5 or B3; B1 is
/// route bit 5; + and − send the layout, and stop at its limits.
#[test]
fn only_the_channels_in_use_show() {
    let (mixer, state, sent) = (RefCell::new(Mixer::default()), busy(), Sent::default());
    let mut h = harness(&mixer, &state, &sent);
    h.run();
    for c in ["7", "8", "V4", "V5", "B3"] {
        assert!(h.query_by_label(&format!("Connect {c}")).is_none(), "{c} is not in use");
    }
    assert!(h.query_all_by_label("V4").next().is_none(), "no route or send button to V4 either");
    h.get_all_by_label("B1").next().unwrap().click(); // strip 1 → B1, on in `busy`
    h.run();
    h.get_by_label("One input strip more").click();
    h.run();
    h.get_by_label("One B bus fewer").click(); // B1-B2 is the least: nothing goes
    h.run();
    assert_eq!(*sent.0.borrow(), ["op=route&ch=0&bus=5&v=0", "op=layout&strips=7"]);
}

#[test]
fn waiting_for_the_mixer_draws_too() {
    let (mixer, sent) = (RefCell::new(Mixer::default()), Sent::default());
    let mut h =
        Harness::builder().with_context_setup(bananasplit_ui::setup).with_size([1280.0, 720.0]).wgpu().build_ui(|ui| {
            mixer.borrow_mut().show(ui, None, false, Some("cannot reach BananaSplit on port 8790"), &sent);
        });
    h.run();
    h.render().expect("render");
}

#[test]
fn the_menus_open_and_act() {
    let (mixer, state, sent) = (RefCell::new(Mixer::default()), busy(), Sent::default());
    let mut h = harness(&mixer, &state, &sent);
    h.run();
    // strip 2's channel menu, from the canned device list
    h.get_by_label("Connect 2").click();
    h.run_steps(4);
    save(&mut h, "menu-channel.png");
    h.get_by_label("Firefox").click();
    h.run();
    assert_eq!(sent.0.borrow().last().unwrap(), "op=dev&ch=1&client=Firefox&v=0", "Firefox was connected: off");
    h.get_by_label("Disconnect all").click();
    h.run();
    assert_eq!(sent.0.borrow().last().unwrap(), "op=devnone&ch=1");
    // the scene menu (the channel menu closes: a click elsewhere)
    h.get_by_label("Scene").click();
    h.run_steps(4);
    save(&mut h, "menu-scene.png");
    h.get_by_label("Podcast").click();
    h.run();
    assert_eq!(sent.0.borrow().last().unwrap(), "op=scene&act=load&name=Podcast");
    // the main menu: quitting takes two clicks
    h.get_by_label("Menu").click();
    h.run_steps(4);
    save(&mut h, "menu-main.png");
    h.get_by_label("Quit BananaSplit").click();
    h.step();
    h.step();
    assert_ne!(sent.0.borrow().last().unwrap(), "op=quit", "one click does not quit");
    h.get_by_label("Click again to quit").click();
    h.step();
    assert_eq!(sent.0.borrow().last().unwrap(), "op=quit");
}

/// No virtual cable installed (macOS without BlackHole): the channel menu's
/// cable line opens the window that explains them, as on the page.
#[test]
fn the_cable_line_explains_cables_when_none_are_installed() {
    struct NoCables(Sent, RefCell<Vec<String>>);
    impl Sink for NoCables {
        fn send(&self, key: &str, fields: &[(&str, &str)]) {
            self.0.send(key, fields);
        }
        fn fetch(&self, path: &str) {
            self.1.borrow_mut().push(path.to_string());
        }
        fn got(&self, path: &str) -> Option<Result<String, String>> {
            let r = self.0.got(path)?;
            Some(r.map(|j| {
                j.replace(
                    r#""cables":{"ok":false,"why":"virtual cables are off (create_cables = false in the config)"}"#,
                    r#""cables":{"ok":false,"none":true,"why":"No virtual cables are installed"}"#,
                )
            }))
        }
    }
    let (mixer, state) = (RefCell::new(Mixer::default()), busy());
    let sink = NoCables(Sent::default(), RefCell::default());
    let mut h = Harness::builder()
        .with_context_setup(bananasplit_ui::setup)
        .with_size([1920.0, 1080.0])
        .wgpu()
        .build_ui(|ui| mixer.borrow_mut().show(ui, Some(&state), true, None, &sink));
    h.run();
    h.get_by_label("Connect 1").click();
    h.run_steps(3);
    sink.1.borrow_mut().clear();
    h.get_by_label("BananaSplit-In1-Mic").click();
    h.run_steps(2);
    assert!(
        sink.1.borrow().iter().any(|p| p == "/api/cables"),
        "the Virtual cables window opened: {:?}",
        sink.1.borrow()
    );
    assert!(!sink.0.0.borrow().iter().any(|c| c.starts_with("op=cable")), "nothing switched");
}

#[test]
fn a_channel_is_renamed() {
    let (mixer, state, sent) = (RefCell::new(Mixer::default()), busy(), Sent::default());
    let mut h = harness(&mixer, &state, &sent);
    h.run();
    h.get_by_label("Connect 1").click();
    h.run_steps(3);
    h.get_by_label("Rename…").click();
    h.run_steps(2);
    h.event(egui::Event::Key {
        key: egui::Key::A,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    });
    h.event(egui::Event::Text("Voice".into()));
    h.step();
    h.event(egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Default::default(),
    });
    h.run_steps(2);
    assert_eq!(sent.0.borrow().last().map(String::as_str), Some("op=name&ch=0&v=Voice"), "{:?}", sent.0.borrow());
}

/// A sink that also keeps the key of every command.
struct Keys(Sent, RefCell<Vec<String>>);

impl Sink for Keys {
    fn send(&self, key: &str, fields: &[(&str, &str)]) {
        self.1.borrow_mut().push(key.to_string());
        self.0.send(key, fields);
    }
    fn got(&self, path: &str) -> Option<Result<String, String>> {
        self.0.got(path)
    }
}

/// Resetting the EQ of two strips quickly: two commands with keys of their
/// own (one shared key let the second replace the first while it waited).
#[test]
fn two_resets_both_go() {
    let (mixer, state) = (RefCell::new(Mixer::default()), busy());
    let sink = Keys(Sent::default(), RefCell::default());
    let mut h = Harness::builder()
        .with_context_setup(bananasplit_ui::setup)
        .with_size([1920.0, 1080.0])
        .wgpu()
        .build_ui(|ui| mixer.borrow_mut().show(ui, Some(&state), true, None, &sink));
    h.run();
    for k in 0..2 {
        h.get_all_by_label("EQ").nth(k).unwrap().click();
        h.run_steps(4);
        h.get_by_label("Reset bands").click();
        h.step();
        h.get_by_label("Close").click();
        h.run_steps(3);
    }
    let resets: Vec<String> = sink.1.borrow().iter().filter(|k| k.contains("eqreset")).cloned().collect();
    assert_eq!(resets.len(), 2, "{resets:?}");
    assert_ne!(resets[0], resets[1], "each strip's reset has a key of its own");
}

#[test]
fn the_editors_open_and_send() {
    let (mixer, state, sent) = (RefCell::new(Mixer::default()), busy(), Sent::default());
    let mut h = harness(&mixer, &state, &sent);
    h.run();
    h.get_all_by_label("EQ").next().unwrap().click();
    h.run_steps(4);
    save(&mut h, "editor-eq.png");
    h.get_by_label("Reset bands").click();
    h.step();
    assert_eq!(sent.0.borrow().last().unwrap(), "op=eqreset&ch=0");
    h.get_by_label("Close").click();
    h.run_steps(3);
    h.get_all_by_label("Passion Fruit").next().unwrap().click();
    h.run_steps(4);
    save(&mut h, "editor-passion.png");
    h.get_by_label("Centre").click();
    h.step();
    assert_eq!(sent.0.borrow().last().unwrap(), "op=passion&ch=0&on=1&x=0.00&y=0.00");
    h.get_by_label("Close").click();
    h.run_steps(3);
    h.get_all_by_label("DYN").next().unwrap().click();
    h.run_steps(4);
    save(&mut h, "editor-dyn.png");
    h.get_by_label("60 Hz").click();
    h.step();
    assert_eq!(sent.0.borrow().last().unwrap(), "op=hum&ch=0&v=60");
    sent.0.borrow_mut().clear();
    h.get_by_label("Voice preset").click();
    h.step();
    assert_eq!(
        *sent.0.borrow(),
        [
            "op=hum&ch=0&v=50",
            "op=denoise&ch=0&v=1",
            "op=dynset&ch=0&key=denoise_amount&v=100",
            "op=band&ch=0&band=0&on=1&type=lowcut&f=100&q=0.71",
            "op=band&ch=0&band=5&on=1&type=highcut&f=16000&q=0.71",
            "op=eq&ch=0&v=1",
        ]
    );
}

#[test]
fn a_first_start_asks_which_output_you_listen_on() {
    let (mixer, mut state, sent) = (RefCell::new(Mixer::default()), busy(), Sent::default());
    state.app.listen = None;
    let mut h = harness(&mixer, &state, &sent);
    h.run_steps(4);
    save(&mut h, "dialog-listen.png");
    h.get_by_label("system").click();
    h.step();
    h.get_by_label("OK").click();
    h.step();
    assert_eq!(sent.0.borrow().last().unwrap(), "op=listen&v=system");
}

#[test]
fn the_vban_and_midi_windows_open() {
    let (mixer, mut state, sent) = (RefCell::new(Mixer::default()), busy(), Sent::default());
    state.vban.on = true;
    state.vban.port = 6980;
    state.vban.ips = vec![bananasplit_ui::state::VbanIp { iface: "eth0".into(), ip: "192.168.1.20".into() }];
    let mut h = harness(&mixer, &state, &sent);
    h.run();
    h.get_by_label("VBAN").click();
    h.run_steps(4);
    save(&mut h, "dialog-vban.png");
    h.get_by_label("Incoming stream 1 on").click();
    h.step();
    assert_eq!(sent.0.borrow().last().unwrap(), "op=vbanin&slot=0&on=1");
    h.get_by_label("Close").click();
    h.run_steps(3);
    h.get_by_label("Menu").click();
    h.run_steps(3);
    h.get_by_label("MIDI controllers…").click();
    h.run_steps(4);
    save(&mut h, "dialog-midi.png");
}

#[test]
fn the_takes_browse_and_play() {
    // while it records, the take box neither steps nor plays (as on the page)
    let (mixer, state, sent) = (RefCell::new(Mixer::default()), busy(), Sent::default());
    assert!(state.rec.on);
    let mut h = harness(&mixer, &state, &sent);
    h.run();
    h.get_by_label("Previous recording").click();
    h.get_by_label("Waveform").click();
    h.step();
    assert!(!sent.0.borrow().iter().any(|c| c.starts_with("op=take") || c.starts_with("op=play")), "{:?}", sent.0);
    drop(h);

    let mut state = busy();
    state.rec.on = false;
    let (mixer, sent) = (RefCell::new(Mixer::default()), Sent::default());
    let mut h = harness(&mixer, &state, &sent);
    h.run();
    h.get_by_label("Previous recording").click();
    h.step();
    assert_eq!(sent.0.borrow().last().unwrap(), "op=take&key=a");
    h.get_by_label("Waveform").click();
    h.step();
    let last = sent.0.borrow().last().unwrap().clone();
    assert!(last.starts_with("op=play&key=b&from=1655"), "the middle of 3310 s: {last}");
}

/// The bus limiter is set in the window too: its box dragged down the meter
/// lowers it, a double-click turns it off (as on the page).
#[test]
fn the_limiter_is_dragged_and_turned_off() {
    let (mixer, state, sent) = (RefCell::new(Mixer::default()), busy(), Sent::default());
    let mut h = harness(&mixer, &state, &sent);
    h.run();
    let from = h.get_by_label("V1 limiter").rect().center(); // -3 dB in `busy`
    h.hover_at(from);
    h.drag_at(from);
    h.step();
    for k in 1..=6 {
        h.hover_at(from + egui::vec2(0.0, 10.0 * k as f32));
        h.step();
    }
    h.drop_at(from + egui::vec2(0.0, 60.0));
    h.run();
    let last = sent.0.borrow().last().cloned().unwrap_or_default();
    let db: f64 = last.strip_prefix("op=limit&ch=8&v=").and_then(|v| v.parse().ok()).expect(&last);
    assert!((-40.0..-4.0).contains(&db), "dragged 60 points down from -3 dB: {last}");
    drop(h);

    // a window of its own (the dragged level is held a moment, which moves
    // the box), at 60 frames a second: two clicks 0.3 s apart are no double-click
    let (mixer, sent) = (RefCell::new(Mixer::default()), Sent::default());
    let mut h = Harness::builder()
        .with_context_setup(bananasplit_ui::setup)
        .with_size([1920.0, 1080.0])
        .with_step_dt(1.0 / 60.0)
        .wgpu()
        .build_ui(|ui| mixer.borrow_mut().show(ui, Some(&state), true, None, &sent));
    h.run();
    let lim = h.get_by_label("V1 limiter");
    lim.click();
    lim.click();
    h.run();
    assert_eq!(*sent.0.borrow(), ["op=limit&ch=8&v=off"]);
}

/// Every channel in use (8 strips, V1-V5, B1-B3): the TO and FROM buttons
/// wrap into two rows, so each stays wide enough for its label.
#[test]
fn the_route_buttons_fit_with_every_channel() {
    let (mixer, mut state, sent) = (RefCell::new(Mixer::default()), busy(), Sent::default());
    state.layout = bananasplit_ui::state::Layout::MAX;
    let mut h = harness(&mixer, &state, &sent);
    h.run();
    save(&mut h, "max.png");
    let mut n = 0;
    for label in (1..=STRIPS).map(|i| i.to_string()).chain(BUS_IDS.map(String::from)) {
        for b in h.get_all_by_label(&label) {
            assert!(b.rect().width() >= 14.0, "{label}: {} points wide", b.rect().width());
            n += 1;
        }
    }
    // 8 strips x 8 TO, and 8 buses x (8 inputs + the 7 other buses)
    assert!(n >= 8 * 8 + 8 * 15, "{n} route buttons");
}

/// Escape in a VBAN field gives up what was typed (it saved it); Enter
/// sends it.
#[test]
fn escape_in_a_vban_field_gives_it_up() {
    let (mixer, mut state, sent) = (RefCell::new(Mixer::default()), busy(), Sent::default());
    state.vban.port = 6980;
    let mut h = harness(&mixer, &state, &sent);
    h.run();
    for key in [egui::Key::Escape, egui::Key::Enter] {
        h.get_by_label("VBAN").click();
        h.run_steps(4);
        h.get_all_by_value("6980").next().unwrap().click(); // UDP PORT
        h.step();
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.event(egui::Event::Text("7000".into()));
        h.step();
        h.key_press(key);
        h.run_steps(4);
        if key == egui::Key::Escape {
            assert!(!sent.0.borrow().iter().any(|c| c.starts_with("op=vbanport")), "{:?}", sent.0.borrow());
            if let Some(close) = h.query_by_label("Close") {
                close.click(); // (Escape may have closed it already)
                h.run_steps(3);
            }
        }
    }
    assert_eq!(sent.0.borrow().last().map(String::as_str), Some("op=vbanport&v=7000"));
}

/// A slow drag still turns the pan knob: at 250 % display scaling one pixel
/// is 0.4 points, a step of 0.004 that rounding to 0.01 used to undo.
#[test]
fn a_slow_drag_turns_the_pan_knob() {
    let (mixer, state, sent) = (RefCell::new(Mixer::default()), busy(), Sent::default());
    let mut h = harness(&mixer, &state, &sent);
    h.run();
    let from = h.get_by_label("1 pan").rect().center();
    h.drag_at(from);
    h.step();
    for k in 1..=60 {
        h.hover_at(from - egui::vec2(0.0, 0.4 * k as f32)); // up: to the right
        h.step();
    }
    h.drop_at(from - egui::vec2(0.0, 24.0));
    h.run();
    let last = sent.0.borrow().last().cloned().unwrap_or_default();
    let pan: f64 = last.strip_prefix("op=pan&ch=0&v=").and_then(|v| v.parse().ok()).expect(&last);
    assert!(pan >= 0.1, "24 points up in 0.4-point steps: {last}");
}

/// A small screen (the CI runner's 1024x768): nothing may overlap or run out
/// of its card; the picture is looked at by eye (BS_UI_SHOTS), the test
/// keeps it from panicking.
#[test]
fn a_small_screen_draws() {
    let (mixer, state, sent) = (RefCell::new(Mixer::default()), busy(), Sent::default());
    let mut h = Harness::builder()
        .with_context_setup(bananasplit_ui::setup)
        .with_size([1024.0, 768.0])
        .wgpu()
        .build_ui(|ui| mixer.borrow_mut().show(ui, Some(&state), true, None, &sent));
    h.run_steps(4);
    assert!(h.ctx.zoom_factor() < 0.9, "the layout scaled down to fit: {}", h.ctx.zoom_factor());
    let img = h.render().expect("render");
    if let Some(dir) = std::env::var_os("BS_UI_SHOTS") {
        img.save(std::path::Path::new(&dir).join("small.png")).unwrap();
    }
}

/// The fader has a name for screen readers, and a focused limiter takes the
/// arrow keys (as on the page).
#[test]
fn the_fader_is_named_and_the_limiter_takes_keys() {
    let (mixer, state, sent) = (RefCell::new(Mixer::default()), busy(), Sent::default());
    let mut h = harness(&mixer, &state, &sent);
    h.run();
    assert!(h.query_by_label("1 level").is_some(), "strip 1's fader");
    assert!(h.query_by_label("Arm 1 Mic").is_some(), "the armed-track toggle");
    h.get_by_label("V1 limiter").focus(); // -3 dB in `busy`
    h.run_steps(2);
    h.key_press(egui::Key::ArrowDown);
    h.run_steps(2);
    h.key_press(egui::Key::ArrowDown);
    h.run_steps(2);
    assert_eq!(*sent.0.borrow(), ["op=limit&ch=8&v=-4.0", "op=limit&ch=8&v=-5.0"], "the focus stayed on it");
}

/// A limit above 0 dB (set by a scene or the API) sits at 0 dB: a small drag
/// sets a level, it does not turn the limiter off.
#[test]
fn a_limit_above_0_db_is_not_turned_off_by_a_nudge() {
    let (mixer, mut state, sent) = (RefCell::new(Mixer::default()), busy(), Sent::default());
    state.ch[STRIPS].limit = 6.0;
    let mut h = harness(&mixer, &state, &sent);
    h.run();
    let from = h.get_by_label("V1 limiter").rect().center();
    h.hover_at(from);
    h.drag_at(from);
    h.step();
    for k in 1..=2 {
        h.hover_at(from + egui::vec2(0.0, 5.0 * k as f32)); // (past the drag threshold)
        h.step();
    }
    h.drop_at(from + egui::vec2(0.0, 10.0));
    h.run();
    let last = sent.0.borrow().last().cloned().unwrap_or_default();
    let db: f64 = last.strip_prefix("op=limit&ch=8&v=").and_then(|v| v.parse().ok()).expect(&last);
    assert!(db <= 0.0, "dragged 10 points down: {last}");
}

/// "Release page" and then "Check now" both go: each is a command of its own.
#[test]
fn the_update_buttons_do_not_replace_each_other() {
    let (mixer, mut state) = (RefCell::new(Mixer::default()), busy());
    state.update = Some(bananasplit_ui::state::Update { phase: "idle".into(), ..Default::default() });
    let sink = Keys(Sent::default(), RefCell::default());
    let mut h = Harness::builder()
        .with_context_setup(bananasplit_ui::setup)
        .with_size([1920.0, 1080.0])
        .wgpu()
        .build_ui(|ui| mixer.borrow_mut().show(ui, Some(&state), true, None, &sink));
    h.run();
    h.get_by_label("Menu").click();
    h.run_steps(3);
    h.get_by_label("Check for updates…").click();
    h.run_steps(4);
    h.get_by_label("Release page").click();
    h.step();
    h.get_by_label("Check now").click();
    h.step();
    assert_eq!(*sink.0.0.borrow(), ["op=update&a=page", "op=update&a=check"]);
    let keys = sink.1.borrow();
    assert_ne!(keys[0], keys[1], "{keys:?}");
}

/// The device list did not come: the listening question says why instead
/// of "Loading…" for good.
#[test]
fn a_list_that_did_not_come_shows_why() {
    struct Broken(Sent);
    impl Sink for Broken {
        fn send(&self, key: &str, fields: &[(&str, &str)]) {
            self.0.send(key, fields);
        }
        fn got(&self, path: &str) -> Option<Result<String, String>> {
            if path == "/api/devices" { Some(Err("boom".into())) } else { self.0.got(path) }
        }
    }
    let (mixer, mut state) = (RefCell::new(Mixer::default()), busy());
    state.app.listen = None;
    let sink = Broken(Sent::default());
    let mut h = Harness::builder()
        .with_context_setup(bananasplit_ui::setup)
        .with_size([1920.0, 1080.0])
        .wgpu()
        .build_ui(|ui| mixer.borrow_mut().show(ui, Some(&state), true, None, &sink));
    h.run_steps(4);
    assert!(h.query_all_by_value("boom").next().is_some(), "the error shows");
    assert!(h.query_all_by_value("Loading…").next().is_none());
}

/// The arrows move the Passion Fruit point again and again: the focus stays
/// on the pad.
#[test]
fn the_arrows_keep_moving_the_passion_point() {
    let (mixer, state, sent) = (RefCell::new(Mixer::default()), busy(), Sent::default());
    let mut h = harness(&mixer, &state, &sent);
    h.run();
    h.get_all_by_label("Passion Fruit").next().unwrap().click();
    h.run_steps(4);
    h.get_by_role_and_label(egui::accesskit::Role::Slider, "warm 35 %, presence and echo 50 %").focus();
    h.run_steps(2);
    sent.0.borrow_mut().clear();
    for _ in 0..2 {
        h.key_press(egui::Key::ArrowUp);
        h.run_steps(2);
    }
    let moves = sent.0.borrow().iter().filter(|c| c.starts_with("op=passion")).count();
    assert_eq!(moves, 2, "{:?}", sent.0.borrow());
}

/// A mixer of another version that sends 7 EQ bands: the editor shows six
/// and does not panic.
#[test]
fn an_eq_with_more_bands_than_columns_opens() {
    let (mixer, mut state, sent) = (RefCell::new(Mixer::default()), busy(), Sent::default());
    let extra = state.ch[0].eq.b[5].clone();
    state.ch[0].eq.b.push(extra);
    let mut h = harness(&mixer, &state, &sent);
    h.run();
    h.get_all_by_label("EQ").next().unwrap().click();
    h.run_steps(4);
    assert!(h.query_by_label("Reset bands").is_some(), "the editor is open");
}
