//! Proves the audio callback path never touches the heap: a counting global
//! allocator wraps the system allocator and we assert zero allocations and
//! zero frees across thousands of process() cycles with parameters changing
//! underneath (as the UI thread does).

use bananasplit::engine::{Engine, NUM_BUSES, NUM_STRIPS, Shared, guard_cycle};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

struct Counting;
thread_local! {
    // Only the test's own thread is counted: the test harness's main
    // thread may allocate while it waits.
    static ARMED: Cell<bool> = const { Cell::new(false) };
}
fn armed() -> bool {
    ARMED.try_with(Cell::get).unwrap_or(false)
}
static EVENTS: AtomicUsize = AtomicUsize::new(0);

// SAFETY: forwards to System unchanged, so the GlobalAlloc contract is System's; counting
// only touches an atomic and a const thread-local Cell, neither of which allocates.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        if armed() {
            EVENTS.fetch_add(1, SeqCst);
        }
        // SAFETY: forwarded with the caller's arguments, which meet System's same contract.
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        if armed() {
            EVENTS.fetch_add(1, SeqCst);
        }
        // SAFETY: forwarded with the caller's arguments, which meet System's same contract.
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        if armed() {
            EVENTS.fetch_add(1, SeqCst);
        }
        // SAFETY: forwarded with the caller's arguments, which meet System's same contract.
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

#[test]
fn process_never_allocates() {
    let sh = Shared::new();
    sh.off.store(0); // every channel in use: strips 7-8, V4, V5 and B3 too
    let mut eng = Engine::new(sh.clone());
    let input = vec![0.25f32; 4096];
    let mut outs_store = vec![vec![0.0f32; 4096]; NUM_BUSES * 2];
    // Soundboard pads on every bus, topped up as the loop goes (and running dry in between)
    let pad = vec![0.1f32; 2 * 8192];
    sh.pads.routes.store(0xFF, SeqCst);
    sh.pads.test_run(true, false);

    ARMED.set(true);
    for cycle in 0..5000usize {
        let n = [64usize, 128, 256, 4096, 1][cycle % 5];
        // mutate parameters like the UI would
        let s = cycle % NUM_STRIPS;
        sh.strips[s].gain_db.store(-((cycle % 60) as f32));
        sh.strips[s].mute.store(cycle % 7 == 0, SeqCst);
        sh.strips[s].solo.store(cycle % 11 == 0, SeqCst);
        sh.strips[s].mono.store(cycle % 3 == 0, SeqCst);
        // the Passion Fruit pad: on and off, its echo fading in and out
        let y = [1.0, 0.0, -0.6, 0.4][cycle % 4];
        sh.strips[s].passion.apply(&bananasplit::passion::PassionSettings { on: cycle % 9 != 0, x: 0.5 - y, y });
        sh.strips[s].routes.store((cycle % 256) as u8, SeqCst);
        sh.buses[cycle % NUM_BUSES].mute.store(cycle % 5 == 0, SeqCst);
        // bus sends, loops included (the engine must keep them open), and
        // the server changing its sample rate under the EQs
        sh.buses[cycle % NUM_BUSES].routes.store((cycle.wrapping_mul(13) % 256) as u8, SeqCst);
        // bus limiters switching on, off and moving
        sh.buses[cycle % NUM_BUSES].limit.store([-6.0, -30.0, 12.0, 0.0, -0.5][cycle % 5]);
        if cycle % 250 == 0 {
            sh.sample_rate.store([44_100, 48_000, 96_000, 0][cycle / 250 % 4], SeqCst);
            sh.strips[s].eq.on.store(true, SeqCst);
            sh.buses[cycle % NUM_BUSES].eq.on.store(true, SeqCst);
        }
        // gate and compressor switching and moving (opening, closing, gliding)
        let d = &sh.strips[s].dynamics;
        d.gate_on.store(cycle % 4 != 0, SeqCst);
        d.comp_on.store(cycle % 6 != 1, SeqCst);
        d.gate[0].store(-((cycle % 70) as f32));
        d.comp[1].store(1.0 + (cycle % 19) as f32);
        d.comp[5].store((cycle % 12) as f32);
        let _ = (d.gate_gr.load(), d.comp_gr.load());
        // ducker (keyed by another strip, or by itself) and clip guard
        d.duck_on.store(cycle % 5 != 2, SeqCst);
        d.duck[0].store(((cycle / 3) % NUM_STRIPS + 1) as f32);
        d.duck[1].store(-((cycle % 80) as f32));
        d.duck[4].store((cycle % 4) as f32 * 10.0);
        d.guard_on.store(cycle % 3 != 1, SeqCst);
        d.guard[0].store(-((cycle % 25) as f32));
        let _ = (d.duck_gr.load(), d.guard_gr.load());
        if cycle % 40 == 0 {
            let _ = sh.pads.test_push(&pad);
        }
        for st in 0..NUM_STRIPS {
            eng.load_input(st, 0, &input[..n]);
            eng.clear_input(st, 1, n);
        }
        let mut it = outs_store.iter_mut();
        let mut outs: [[&mut [f32]; 2]; NUM_BUSES] = std::array::from_fn(|_| {
            let l = &mut it.next().unwrap()[..n];
            let r = &mut it.next().unwrap()[..n];
            [l, r]
        });
        // behind the panic guard, as the JACK callback runs it
        assert!(guard_cycle(&sh.panics, || eng.process(&mut outs)));
        let _ = (sh.strips[s].peak[0].take(), sh.strips[s].input_peak[1].take());
        assert!(
            outs.iter().flatten().all(|ch| ch.iter().all(|x| x.is_finite() && x.abs() < 1e6)),
            "bounded at cycle {cycle}"
        );
    }
    ARMED.set(false);
    assert!(sh.pads.test_played() > 0, "the pads played");
    assert_eq!(EVENTS.load(SeqCst), 0, "heap was touched in the real-time path");
}

/// A stand-in for a plug-in: scales the strip (and allocates nothing itself).
struct Scale(f32);
impl bananasplit::insert::Insert for Scale {
    fn process(&mut self, l: &mut [f32], r: &mut [f32], _rate: u32) {
        for x in l.iter_mut().chain(r.iter_mut()) {
            *x *= self.0;
        }
    }
}

#[test]
fn inserts_come_and_go_without_the_audio_thread_allocating() {
    use bananasplit::insert::InsertTap;
    let sh = Shared::new();
    sh.off.store(0); // every channel in use: strips 7-8, V4, V5 and B3 too
    let tap = InsertTap::new();
    let mut eng = Engine::new(sh.clone());
    eng.attach_inserts(tap.clone());
    for s in 0..NUM_STRIPS {
        sh.strips[s].routes.store(1, SeqCst);
        sh.strips[s].trim_db.store(6.0);
    }
    let input = vec![0.25f32; 512];
    let mut outs_store = vec![vec![0.0f32; 512]; NUM_BUSES * 2];
    for cycle in 0..3000usize {
        // the control thread's side (it may allocate): offer, take back, drop
        let s = cycle % NUM_STRIPS;
        if let Some(old) = tap.take_retired(s) {
            drop(old);
        }
        if cycle % 3 == 0 {
            let next: bananasplit::insert::Slot =
                if cycle % 2 == 0 { Some(Box::new(Scale(0.5 + (cycle % 7) as f32 * 0.1))) } else { None };
            let _ = tap.offer(s, next);
        }
        sh.strips[s].mute.store(cycle % 13 == 0, SeqCst);
        // the audio thread's side: counted
        ARMED.set(true);
        let n = [64usize, 128, 512, 1][cycle % 4];
        for st in 0..NUM_STRIPS {
            eng.load_input(st, 0, &input[..n]);
            eng.load_input(st, 1, &input[..n]);
        }
        let mut it = outs_store.iter_mut();
        let mut outs: [[&mut [f32]; 2]; NUM_BUSES] = std::array::from_fn(|_| {
            let l = &mut it.next().unwrap()[..n];
            let r = &mut it.next().unwrap()[..n];
            [l, r]
        });
        assert!(guard_cycle(&sh.panics, || eng.process(&mut outs)));
        ARMED.set(false);
        assert!(outs[0][0].iter().all(|x| x.is_finite()), "cycle {cycle}");
    }
    assert_eq!(EVENTS.load(SeqCst), 0, "heap was touched in the real-time path");
}
