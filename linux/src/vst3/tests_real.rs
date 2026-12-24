//! Tests against real VST 3 plug-ins, which CI does not have: they run only
//! with `BS_VST3_TEST=<folder with .vst3 bundles>` set (and `--ignored`),
//! e.g. Ubuntu's lsp-plugins-vst3 and dragonfly-reverb-vst3 unpacked into a
//! sandbox. Each plug-in is loaded in this test process.

use super::module::{ClassInfo, Module};
use super::plugin::{BLOCK, Instance};
use super::*;
use bananasplit::engine::{Engine, NUM_BUSES};
use bananasplit::insert::Insert;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

fn test_dir() -> Option<PathBuf> {
    std::env::var_os("BS_VST3_TEST").map(PathBuf::from)
}

/// The effects in the test folder whose name has one of `names` (all with an empty list).
fn effects(names: &[&str]) -> Vec<(PathBuf, Arc<Module>, ClassInfo)> {
    let dir = test_dir().expect("BS_VST3_TEST");
    let mut out = Vec::new();
    for b in scan::bundles(&[dir]) {
        let m = Module::open(&b).unwrap_or_else(|e| panic!("{}: {e}", b.display()));
        for c in m.classes() {
            if c.is_effect() && (names.is_empty() || names.iter().any(|n| c.name.contains(n))) {
                out.push((b.clone(), m.clone(), c));
            }
        }
    }
    out
}

fn sine(n: usize, at: usize) -> Vec<f32> {
    (0..n).map(|i| 0.25 * ((at + i) as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin()).collect()
}

fn rms(x: &[f32]) -> f32 {
    (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
}

#[test]
#[ignore = "needs real plug-ins: BS_VST3_TEST=<folder>"]
fn real_plugins_process_params_state_bypass() {
    let list = effects(&[
        "Dragonfly",
        "Compressor Stereo",
        "Parametric Equalizer x16 Stereo",
        "Limiter Stereo",
        "Gate Stereo",
        "Delay",
    ]);
    assert!(list.len() >= 6, "found only {}", list.len());
    for (_, m, c) in list {
        let name = c.name.clone();
        let inst = Instance::new(m.clone(), c.clone(), 48_000, None).unwrap_or_else(|e| panic!("{name}: {e}"));
        let params = inst.params();
        let mut audio = inst.audio_half();
        // a second of a sine, in JACK-sized cycles, then one longer than a block
        let (mut changed, mut at) = (0.0f32, 0);
        for k in [256usize; 187].into_iter().chain([BLOCK + 300]) {
            let (mut l, mut r) = (sine(k, at), sine(k, at));
            let dry = l.clone();
            audio.process(&mut l, &mut r, 48_000);
            assert!(l.iter().chain(&r).all(|x| x.is_finite()), "{name}: not finite");
            changed = changed.max(l.iter().zip(&dry).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max));
            at += k;
        }
        // a parameter: set, seen by the controller, kept through the state
        let p =
            params.iter().find(|p| p.flags & abi::kIsReadOnly == 0 && p.flags & abi::kIsBypass == 0 && p.steps == 0);
        if let Some(p) = p {
            let v = if (p.value - 0.3).abs() > 0.1 { 0.3 } else { 0.7 };
            inst.set_param(p.id, v).unwrap();
            let (mut l, mut r) = (sine(256, at), sine(256, at));
            audio.process(&mut l, &mut r, 48_000);
            let now = inst.params().into_iter().find(|q| q.id == p.id).unwrap().value;
            assert!((now - v).abs() < 0.02, "{name}: {} is {now}, set {v}", p.title);
            let (cs, ks) = inst.state();
            assert!(!cs.is_empty(), "{name}: empty state");
            let again = Instance::new(m.clone(), c.clone(), 48_000, Some((&cs, &ks))).unwrap();
            let back = again.params().into_iter().find(|q| q.id == p.id).unwrap().value;
            assert!((back - v).abs() < 0.02, "{name}: {} came back as {back}, saved {v}", p.title);
            drop(again);
        }
        // bypass: one cycle fades out, then the strip passes exactly
        inst.ctl.bypass.store(true, Relaxed);
        for _ in 0..2 {
            let (mut l, mut r) = (sine(256, at), sine(256, at));
            let dry = l.clone();
            audio.process(&mut l, &mut r, 48_000);
            at += 256;
            if l == dry {
                break;
            }
        }
        let (mut l, mut r) = (sine(256, at), sine(256, at));
        let dry = l.clone();
        audio.process(&mut l, &mut r, 48_000);
        assert_eq!(l, dry, "{name}: bypassed but changed");
        // a parameter moved while bypassed reaches the processor (its state) all the same
        if let Some(p) = p {
            let v = if (p.value - 0.6).abs() > 0.1 { 0.6 } else { 0.4 };
            inst.set_param(p.id, v).unwrap();
            let (mut l, mut r) = (sine(256, at), sine(256, at));
            audio.process(&mut l, &mut r, 48_000);
            let (cs, ks) = inst.state();
            let again = Instance::new(m.clone(), c.clone(), 48_000, Some((&cs, &ks))).unwrap();
            let back = again.params().into_iter().find(|q| q.id == p.id).unwrap().value;
            assert!((back - v).abs() < 0.02, "{name}: {} set while bypassed came back as {back}, set {v}", p.title);
            // the controller was given the component state, then its own: check the component held it
            let comp_only = Instance::new(m.clone(), c.clone(), 48_000, Some((&cs, &[]))).unwrap();
            let back = comp_only.params().into_iter().find(|q| q.id == p.id).unwrap().value;
            assert!((back - v).abs() < 0.02, "{name}: the processor's state lost {} (got {back}, set {v})", p.title);
        }
        // another rate: passes as it is (the host makes a new one)
        inst.ctl.bypass.store(false, Relaxed);
        let (mut l, mut r) = (sine(256, at), sine(256, at));
        audio.process(&mut l, &mut r, 44_100);
        assert_eq!(l, sine(256, at), "{name}: ran at the wrong rate");
        eprintln!("{name}: {} params, latency {}, largest change {changed:.3}", params.len(), inst.latency);
        drop(audio);
        drop(inst);
    }
}

#[test]
#[ignore = "needs real plug-ins: BS_VST3_TEST=<folder>"]
fn real_plugin_on_a_running_engine() {
    let (bundle, _, c) = effects(&["Dragonfly Hall Reverb"]).into_iter().next().expect("Dragonfly Hall Reverb");
    let shared = Shared::new();
    shared.sample_rate.store(48_000, Relaxed);
    shared.strips[0].routes.store(1, Relaxed);
    let tap = InsertTap::new();
    let mut eng = Engine::new(shared.clone());
    eng.set_sample_rate(48_000);
    eng.attach_inserts(tap.clone());
    // the "audio thread": 256-frame cycles of a sine on strip 1, V1 kept
    let stop = Arc::new(AtomicBool::new(false));
    let out_rms = Arc::new(Mutex::new(Vec::<f32>::new()));
    let audio = {
        let (stop, out_rms) = (stop.clone(), out_rms.clone());
        std::thread::spawn(move || {
            let mut bufs = vec![vec![0.0f32; 256]; NUM_BUSES * 2];
            let mut at = 0;
            while !stop.load(Relaxed) {
                let s = sine(256, at);
                eng.load_input(0, 0, &s);
                eng.load_input(0, 1, &s);
                for st in 1..NUM_STRIPS {
                    eng.clear_input(st, 0, 256);
                    eng.clear_input(st, 1, 256);
                }
                let mut it = bufs.iter_mut();
                let mut outs: [[&mut [f32]; 2]; NUM_BUSES] =
                    std::array::from_fn(|_| [it.next().unwrap().as_mut_slice(), it.next().unwrap().as_mut_slice()]);
                eng.process(&mut outs);
                assert!(outs[0][0].iter().all(|x| x.is_finite()));
                out_rms.lock().unwrap().push(rms(outs[0][0]));
                at += 256;
                std::thread::sleep(Duration::from_millis(2));
            }
            drop(eng); // what is still on the strip goes with the engine
        })
    };
    let scratch = bananasplit_core::scratch::Scratch::new("vst3-host");
    let dir = scratch.path();
    let mut h = Host::new(tap.clone(), shared.clone(), dir.to_path_buf());
    let saved = Saved { bundle, cid: c.cid, name: c.name.clone(), bypass: false, blocked: false };
    // on, off and on again, with the engine running all the time
    for round in 0..3 {
        let inst = Host::make(&saved, 48_000, None).unwrap();
        h.change(0, Some(inst)).unwrap();
        h.strips[0].saved = Some(saved.clone());
        std::thread::sleep(Duration::from_millis(150));
        h.tick();
        assert!(h.strips[0].leaving.is_empty(), "round {round}: the old one came back");
        assert!(h.strips[0].live.is_some());
        let j = h.strip_json(0);
        assert!(j.contains("\"running\":true") && j.contains("\"params\":[{"), "{j}");
        if round == 1 {
            h.change(0, None).unwrap();
            h.tick();
            assert!(h.strips[0].live.is_none() && h.strips[0].leaving.is_empty());
        }
    }
    // saved, and read back
    h.strips[0].dirty = Some(Instant::now());
    h.save();
    let list = std::fs::read_to_string(dir.join("strips.ini")).unwrap();
    assert_eq!(parse_list(&list)[0].as_ref(), Some(&saved));
    let st = parse_state(&std::fs::read(dir.join("strip1.state")).unwrap()).unwrap();
    assert!(!st.0.is_empty());
    // a new rate: set up again, with the same state
    shared.sample_rate.store(44_100, Relaxed);
    h.tick();
    std::thread::sleep(Duration::from_millis(50));
    h.tick();
    assert_eq!(h.strips[0].live.as_ref().map(|i| i.rate), Some(44_100));
    shared.sample_rate.store(48_000, Relaxed);
    h.tick();
    h.shutdown();
    assert!(h.strips[0].live.is_none() && h.strips[0].leaving.is_empty(), "shut down while the engine ran");
    stop.store(true, Relaxed);
    audio.join().unwrap();
    let r = out_rms.lock().unwrap();
    assert!(r.len() > 100 && r.iter().all(|x| x.is_finite()));
    // the plug-in was heard: some cycles differ from the plain sine's level
    let plain = rms(&sine(256, 0));
    assert!(r.iter().any(|x| (x - plain).abs() > 0.01), "the reverb never changed the strip");
}

/// A reverb muted right after a sound lets its tail die out unheard: heard
/// again, it starts from silence, not from where it was stopped.
#[test]
#[ignore = "needs real plug-ins: BS_VST3_TEST=<folder>"]
fn a_tail_dies_out_while_the_strip_is_muted() {
    let (_, m, c) = effects(&["Dragonfly Hall"]).into_iter().next().expect("Dragonfly Hall Reverb");
    let inst = Instance::new(m, c, 48_000, None).unwrap();
    let mut audio = inst.audio_half();
    let mut at = 0;
    for _ in 0..94 {
        let (mut l, mut r) = (sine(256, at), sine(256, at));
        audio.process(&mut l, &mut r, 48_000);
        at += 256;
    }
    // muted for 6 s: longer than any flush
    for _ in 0..6 * 48_000 / 256 {
        audio.idle(256, 48_000);
    }
    let (mut l, mut r) = (vec![0.0f32; 256], vec![0.0f32; 256]);
    audio.process(&mut l, &mut r, 48_000);
    assert!(rms(&l).max(rms(&r)) < 1e-4, "the old tail plays: rms {} {}", rms(&l), rms(&r));
}
