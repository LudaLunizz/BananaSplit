//! Same guarantee as `realtime_no_alloc.rs`, with the hum remover and the
//! noise suppressor (RNNoise) working on every strip: switched on and off,
//! 50 <-> 60 Hz, the amount moving, strips muted and unmuted. A counting
//! global allocator asserts that the audio path never touches the heap,
//! not even the first time a suppressor runs on the thread.
//!
//! (Separate test binary with its own counting allocator, which counts
//! the test's own thread.)

use bananasplit::dynamics::D_AMOUNT;
use bananasplit::engine::{Engine, NUM_BUSES, NUM_STRIPS, Shared};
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
fn cleanup_never_allocates() {
    let sh = Shared::new();
    sh.off.store(0); // every channel in use: strips 7-8, V4, V5 and B3 too
    let mut eng = Engine::new(sh.clone());
    eng.set_sample_rate(48_000);
    for s in 0..NUM_STRIPS {
        sh.strips[s].routes.store(1, SeqCst);
    }
    // noise and a tone, so RNNoise never takes its silence shortcut
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let input: Vec<f32> = (0..4096)
        .map(|i| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            0.05 * ((seed >> 40) as f32 / (1u64 << 24) as f32 - 0.5) + 0.2 * (i as f32 * 0.03).sin()
        })
        .collect();
    let mut outs_store = vec![vec![0.0f32; 4096]; NUM_BUSES * 2];

    ARMED.set(true);
    for cycle in 0..4000usize {
        let n = [64usize, 128, 256, 4096, 1, 480][cycle % 6];
        let s = cycle % NUM_STRIPS;
        let d = &sh.strips[s].dynamics;
        d.hum.store([0u16, 50, 60][cycle / 7 % 3], SeqCst);
        d.denoise_on.store(cycle / 11 % 4 != 0, SeqCst);
        d.denoise[D_AMOUNT].store((cycle % 101) as f32);
        sh.strips[s].mono.store(cycle % 5 == 0, SeqCst);
        sh.strips[s].mute.store(cycle % 23 == 0, SeqCst);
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
        eng.process(&mut outs);
        assert!(outs.iter().all(|b| b[0].iter().chain(b[1].iter()).all(|v| v.is_finite())));
    }
    ARMED.set(false);
    assert_eq!(EVENTS.load(SeqCst), 0, "heap was touched in the real-time path");
    assert!(sh.strips.iter().any(|s| s.dynamics.denoise_gr.load() < 0.0), "the suppressor ran");
}
