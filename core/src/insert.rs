//! Inserts: one effect per input strip, between its Passion Fruit pad (after
//! the EQ) and its fader.
//!
//! The effect itself (on Linux a VST3 plug-in) lives in the app: `core`
//! knows it only as an [`Insert`], something that changes a stereo block in
//! place. [`InsertTap`] hands inserts to the audio thread and takes them
//! back, with no allocation, free, lock or system call on the audio thread:
//!
//! * The control thread [`InsertTap::offer`]s a new insert (or `None`, to
//!   take the strip's insert out). It is boxed on the control thread.
//! * At the start of its next cycle the engine swaps the offered insert with
//!   the one it was running, and leaves the old one (or `None`) in the same
//!   box for the control thread.
//! * The control thread [`InsertTap::take_retired`]s the old one and drops
//!   it there, so a plug-in is never shut down on the audio thread.
//!
//! A strip with an insert applies its input gain (the GAIN knob) before the
//! insert, so the effect sees the level the strip's meter shows; without one,
//! the input gain stays with the fader as before (bit for bit unchanged).

use crate::engine::NUM_STRIPS;
use std::array;
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicPtr, Ordering};

/// An effect on one strip, run by the audio thread once per cycle.
pub trait Insert: Send {
    /// Change one cycle of the strip (`l` and `r` have the same length) in
    /// place. `rate` is the mixer's sample rate now: an insert that was set
    /// up for another rate must leave the signal as it is.
    ///
    /// Called on the audio thread: no allocation, locks or system calls.
    fn process(&mut self, l: &mut [f32], r: &mut [f32], rate: u32);

    /// A cycle of `frames` frames in which the strip is silent (muted or
    /// soloed out) and [`Insert::process`] is not called: a chance to take in
    /// settings changed meanwhile, or to let a tail die out unheard. Same
    /// rules as `process`.
    fn idle(&mut self, _frames: usize, _rate: u32) {}
}

/// What a strip runs: an insert or nothing.
pub type Slot = Option<Box<dyn Insert>>;

/// The hand-over of inserts between the control thread and the audio thread
/// (see the module documentation). One control thread offers and takes
/// back; one engine swaps.
pub struct InsertTap {
    /// Per strip: an offered slot the engine has not taken yet, or null.
    pending: [AtomicPtr<Slot>; NUM_STRIPS],
    /// Per strip: the slot the engine swapped out, until the control thread
    /// takes it back, or null.
    retired: [AtomicPtr<Slot>; NUM_STRIPS],
}

impl std::fmt::Debug for InsertTap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InsertTap").finish_non_exhaustive()
    }
}

impl InsertTap {
    /// A tap with nothing offered, to attach to the engine
    /// ([`crate::engine::Engine::attach_inserts`]).
    pub fn new() -> Arc<Self> {
        Arc::new(InsertTap {
            pending: array::from_fn(|_| AtomicPtr::new(ptr::null_mut())),
            retired: array::from_fn(|_| AtomicPtr::new(ptr::null_mut())),
        })
    }

    /// Hand `slot` (an insert, or `None` to take the strip's insert out) to
    /// the engine for strip `strip`. It is given back when the engine has
    /// not taken the last offer yet, or its swapped-out insert has not been
    /// taken back ([`InsertTap::take_retired`]); a strip out of range gives
    /// it back too.
    pub fn offer(&self, strip: usize, slot: Slot) -> Result<(), Slot> {
        if strip >= NUM_STRIPS
            || !self.pending[strip].load(Ordering::Acquire).is_null()
            || !self.retired[strip].load(Ordering::Acquire).is_null()
        {
            return Err(slot);
        }
        let p = Box::into_raw(Box::new(slot));
        match self.pending[strip].compare_exchange(ptr::null_mut(), p, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => Ok(()),
            Err(_) => {
                // SAFETY: `p` came from Box::into_raw above and was never published.
                let b = unsafe { Box::from_raw(p) };
                Err(*b)
            }
        }
    }

    /// Has the engine taken the last offer for `strip` (or was there none)?
    pub fn taken(&self, strip: usize) -> bool {
        strip >= NUM_STRIPS || self.pending[strip].load(Ordering::Acquire).is_null()
    }

    /// What the engine swapped out of `strip` for the last offer: `Some(slot)`
    /// once, then `None` until the next swap. Drop it on the calling thread.
    pub fn take_retired(&self, strip: usize) -> Option<Slot> {
        if strip >= NUM_STRIPS {
            return None;
        }
        let p = self.retired[strip].swap(ptr::null_mut(), Ordering::AcqRel);
        // SAFETY: a non-null `retired` is a Box the engine handed back; the
        // swap made this thread its only owner.
        (!p.is_null()).then(|| *unsafe { Box::from_raw(p) })
    }

    /// The engine's side: swap every offered slot into `running`, and leave
    /// what ran before for [`InsertTap::take_retired`]. A strip whose last
    /// swapped-out slot has not been taken back yet waits for the next cycle.
    /// No allocation, free, lock or system call.
    pub(crate) fn swap_in(&self, running: &mut [Slot; NUM_STRIPS]) {
        for (s, run) in running.iter_mut().enumerate() {
            let p = self.pending[s].load(Ordering::Acquire);
            if p.is_null() || !self.retired[s].load(Ordering::Acquire).is_null() {
                continue;
            }
            // SAFETY: the control thread published `p` (a Box) with Release
            // and gave up owning it; only this thread takes from `pending`,
            // and it hands the box on below without freeing it.
            std::mem::swap(run, unsafe { &mut *p });
            self.retired[s].store(p, Ordering::Release);
            self.pending[s].store(ptr::null_mut(), Ordering::Release);
        }
    }
}

impl Drop for InsertTap {
    fn drop(&mut self) {
        for a in self.pending.iter_mut().chain(self.retired.iter_mut()) {
            let p = std::mem::replace(a.get_mut(), ptr::null_mut());
            if !p.is_null() {
                // SAFETY: a non-null pointer here is a Box nobody else holds
                // any more (the tap is being dropped).
                drop(unsafe { Box::from_raw(p) });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    struct Gain(f32, Arc<AtomicUsize>);
    impl Insert for Gain {
        fn process(&mut self, l: &mut [f32], r: &mut [f32], _rate: u32) {
            for x in l.iter_mut().chain(r.iter_mut()) {
                *x *= self.0;
            }
        }
    }
    impl Drop for Gain {
        fn drop(&mut self) {
            self.1.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[test]
    fn offer_swap_take_back() {
        let tap = InsertTap::new();
        let drops = Arc::new(AtomicUsize::new(0));
        let mut running: [Slot; NUM_STRIPS] = array::from_fn(|_| None);
        assert!(tap.offer(2, Some(Box::new(Gain(2.0, drops.clone())))).is_ok());
        assert!(!tap.taken(2));
        // a second offer before the engine took the first is given back
        let back = tap.offer(2, None).unwrap_err();
        assert!(back.is_none());
        tap.swap_in(&mut running);
        assert!(tap.taken(2));
        assert!(running[2].is_some());
        // what ran before (nothing) comes back once
        assert!(matches!(tap.take_retired(2), Some(None)));
        assert!(tap.take_retired(2).is_none());
        // replacing: the old insert comes back to this thread, not dropped by the engine
        assert!(tap.offer(2, Some(Box::new(Gain(3.0, drops.clone())))).is_ok());
        tap.swap_in(&mut running);
        assert_eq!(drops.load(Ordering::Relaxed), 0);
        let old = tap.take_retired(2).unwrap();
        assert!(old.is_some());
        drop(old);
        assert_eq!(drops.load(Ordering::Relaxed), 1);
        let (mut l, mut r) = ([1.0f32; 4], [1.0f32; 4]);
        running[2].as_mut().unwrap().process(&mut l, &mut r, 48_000);
        assert_eq!(l, [3.0; 4]);
    }

    #[test]
    fn retired_must_be_taken_before_the_next_swap() {
        let tap = InsertTap::new();
        let drops = Arc::new(AtomicUsize::new(0));
        let mut running: [Slot; NUM_STRIPS] = array::from_fn(|_| None);
        assert!(tap.offer(0, Some(Box::new(Gain(2.0, drops.clone())))).is_ok());
        tap.swap_in(&mut running);
        // not taken back: a new offer is refused
        assert!(tap.offer(0, None).is_err());
        assert!(tap.take_retired(0).is_some());
        assert!(tap.offer(0, None).is_ok());
        tap.swap_in(&mut running);
        assert!(running[0].is_none());
        let old = tap.take_retired(0).unwrap();
        assert!(old.is_some());
        drop(old);
        assert_eq!(drops.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn out_of_range_and_drop_frees_everything() {
        let tap = InsertTap::new();
        let drops = Arc::new(AtomicUsize::new(0));
        assert!(tap.offer(NUM_STRIPS, Some(Box::new(Gain(1.0, drops.clone())))).is_err());
        assert!(tap.taken(NUM_STRIPS));
        assert!(tap.take_retired(NUM_STRIPS).is_none());
        let mut running: [Slot; NUM_STRIPS] = array::from_fn(|_| None);
        assert!(tap.offer(1, Some(Box::new(Gain(1.0, drops.clone())))).is_ok());
        tap.swap_in(&mut running);
        tap.take_retired(1);
        assert!(tap.offer(1, Some(Box::new(Gain(1.0, drops.clone())))).is_ok());
        assert!(tap.offer(4, Some(Box::new(Gain(1.0, drops.clone())))).is_ok());
        tap.swap_in(&mut running);
        // strip 1's old insert and strip 4's (nothing) wait in `retired`
        drop(tap);
        drop(running);
        // the refused one, strip 1's two and strip 4's
        assert_eq!(drops.load(Ordering::Relaxed), 4);
    }
}
