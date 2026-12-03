//! The player: which pads sound right now, mixed into one stereo signal per
//! output. It knows nothing of the network; [`crate::send`] asks it for
//! each packet's worth of frames.

use crate::board::{self, Board, Retrigger};
use crate::decode::{Clip, RATE};
use std::sync::Arc;

/// Frames of the fade when a pad is stopped (5 ms), so it does not click.
pub const FADE: usize = (RATE as usize) / 200;
/// Most voices at once; a press beyond it drops the oldest.
pub const MAX_VOICES: usize = 64;

/// What the player knows of one pad.
#[derive(Clone, Default)]
struct PadMix {
    clip: Option<Arc<Clip>>,
    gain: f32,
    /// Bit `o` set = plays into output `o`.
    outputs: u32,
    retrigger: Retrigger,
    looped: bool,
}

#[derive(Clone)]
struct Voice {
    pad: usize,
    clip: Arc<Clip>,
    /// Next frame.
    pos: usize,
    /// Frames of fade left once stopping; `None` while playing.
    fade: Option<usize>,
}

/// Every pad's sound and the voices playing.
#[derive(Default)]
pub struct Player {
    pads: Vec<PadMix>,
    voices: Vec<Voice>,
    master: f32,
    outputs: usize,
}

impl Player {
    /// A player for `board` with no clips loaded yet.
    pub fn new(board: &Board) -> Player {
        let mut p = Player::default();
        p.sync(board);
        p
    }

    /// Take over the board's volumes, outputs and play modes. Clips stay,
    /// pads past the board's end are dropped (with their voices).
    pub fn sync(&mut self, board: &Board) {
        self.pads.resize_with(board.pads.len(), PadMix::default);
        for (m, p) in self.pads.iter_mut().zip(&board.pads) {
            m.gain = board::gain(p.volume_db);
            m.outputs = p.outputs.iter().filter(|&&o| o < 32).fold(0, |a, &o| a | 1 << o);
            m.retrigger = p.retrigger;
            m.looped = p.looped;
        }
        let n = self.pads.len();
        self.voices.retain(|v| v.pad < n);
        self.master = board::gain(board.master_db);
        self.outputs = board.outputs.len();
    }

    /// Set (or clear) the sound of pad `pad`; its voices stop.
    pub fn set_clip(&mut self, pad: usize, clip: Option<Arc<Clip>>) {
        if pad >= self.pads.len() {
            self.pads.resize_with(pad + 1, PadMix::default);
        }
        self.voices.retain(|v| v.pad != pad);
        self.pads[pad].clip = clip;
    }

    /// Pad `pad` was removed from the board: its voices stop and the pads
    /// after it move down one.
    pub fn remove_pad(&mut self, pad: usize) {
        if pad >= self.pads.len() {
            return;
        }
        self.pads.remove(pad);
        self.voices.retain(|v| v.pad != pad);
        for v in &mut self.voices {
            if v.pad > pad {
                v.pad -= 1;
            }
        }
    }

    /// Pads `a` and `b` swapped places on the board.
    pub fn swap_pads(&mut self, a: usize, b: usize) {
        if a >= self.pads.len() || b >= self.pads.len() {
            return;
        }
        self.pads.swap(a, b);
        for v in &mut self.voices {
            if v.pad == a {
                v.pad = b;
            } else if v.pad == b {
                v.pad = a;
            }
        }
    }

    /// Whether pad `pad` has a sound loaded.
    pub fn has_clip(&self, pad: usize) -> bool {
        self.pads.get(pad).is_some_and(|p| p.clip.is_some())
    }

    /// A press on pad `pad`. Returns whether it plays after the press.
    pub fn trigger(&mut self, pad: usize) -> bool {
        let Some(m) = self.pads.get(pad) else { return false };
        let Some(clip) = m.clip.clone() else { return false };
        let playing = self.voices.iter().any(|v| v.pad == pad && v.fade.is_none());
        match (playing, m.retrigger) {
            (true, Retrigger::Stop) => {
                self.stop(pad);
                return false;
            }
            (true, Retrigger::Restart) => self.stop(pad),
            _ => {}
        }
        if self.voices.len() >= MAX_VOICES {
            self.voices.remove(0);
        }
        self.voices.push(Voice { pad, clip, pos: 0, fade: None });
        true
    }

    /// Stop pad `pad` (a short fade).
    pub fn stop(&mut self, pad: usize) {
        for v in &mut self.voices {
            if v.pad == pad && v.fade.is_none() {
                v.fade = Some(FADE);
            }
        }
    }

    /// Stop every pad (a short fade).
    pub fn stop_all(&mut self) {
        for v in &mut self.voices {
            if v.fade.is_none() {
                v.fade = Some(FADE);
            }
        }
    }

    /// How far pad `pad` is, 0 to 1, if it plays (the newest voice).
    pub fn progress(&self, pad: usize) -> Option<f32> {
        self.voices
            .iter()
            .rev()
            .find(|v| v.pad == pad && v.fade.is_none())
            .map(|v| v.pos as f32 / v.clip.len().max(1) as f32)
    }

    /// Whether anything plays.
    pub fn busy(&self) -> bool {
        !self.voices.is_empty()
    }

    /// Mix the next `frames` frames: `outs[o]` gets output `o`'s stereo
    /// frames (`2 * frames` samples, overwritten). Outputs past
    /// `outs.len()` are not mixed.
    pub fn render(&mut self, frames: usize, outs: &mut [Vec<f32>]) {
        for o in outs.iter_mut() {
            o.clear();
            o.resize(2 * frames, 0.0);
        }
        let master = self.master;
        let pads = &self.pads;
        self.voices.retain_mut(|v| {
            let Some(m) = pads.get(v.pad) else { return false };
            let len = v.clip.len();
            let g = m.gain * master;
            let mut i = 0;
            while i < frames {
                if v.pos >= len {
                    if m.looped && v.fade.is_none() && len > 0 {
                        v.pos = 0;
                    } else {
                        return false;
                    }
                }
                let n = (frames - i).min(len - v.pos);
                let src = &v.clip.frames[2 * v.pos..2 * (v.pos + n)];
                for (o, buf) in outs.iter_mut().enumerate() {
                    if o >= 32 || m.outputs & (1 << o) == 0 {
                        continue;
                    }
                    let dst = &mut buf[2 * i..2 * (i + n)];
                    match v.fade {
                        None => {
                            for (d, s) in dst.iter_mut().zip(src) {
                                *d += s * g;
                            }
                        }
                        Some(left) => {
                            for (k, (d, s)) in
                                dst.as_chunks_mut::<2>().0.iter_mut().zip(src.as_chunks::<2>().0).enumerate()
                            {
                                let f = left.saturating_sub(k) as f32 / FADE as f32;
                                d[0] += s[0] * g * f;
                                d[1] += s[1] * g * f;
                            }
                        }
                    }
                }
                v.pos += n;
                i += n;
                if let Some(left) = &mut v.fade {
                    *left = left.saturating_sub(n);
                    if *left == 0 {
                        return false;
                    }
                }
            }
            true
        });
    }

    /// How many outputs the board has.
    pub fn outputs(&self) -> usize {
        self.outputs
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{Output, Pad};
    use crate::decode::Via;
    use std::path::Path;

    fn clip(frames: usize, v: f32) -> Arc<Clip> {
        Arc::new(Clip { frames: vec![v; 2 * frames], via: Via::Symphonia })
    }

    fn board(pads: usize) -> Board {
        let mut b = Board::default();
        b.outputs.push(Output::local("Me", 5));
        for i in 0..pads {
            b.pads.push(Pad::for_file(Path::new(&format!("{i}.wav"))));
        }
        b
    }

    fn render(p: &mut Player, frames: usize) -> Vec<Vec<f32>> {
        let mut outs = vec![Vec::new(); p.outputs()];
        p.render(frames, &mut outs);
        outs
    }

    #[test]
    fn a_pad_plays_into_its_outputs_only_and_ends() {
        let mut b = board(1);
        b.pads[0].outputs = vec![1];
        let mut p = Player::new(&b);
        p.set_clip(0, Some(clip(100, 0.5)));
        assert!(p.trigger(0));
        let o = render(&mut p, 64);
        assert!(o[0].iter().all(|&s| s == 0.0));
        assert!(o[1].iter().all(|&s| s == 0.5));
        let o = render(&mut p, 64);
        assert!(o[1][..72].iter().all(|&s| s == 0.5), "36 frames left");
        assert!(o[1][72..].iter().all(|&s| s == 0.0));
        assert!(!p.busy());
    }

    #[test]
    fn volumes_multiply_and_pads_add() {
        let mut b = board(2);
        b.pads[0].volume_db = -6.0;
        b.master_db = -6.0;
        let mut p = Player::new(&b);
        p.set_clip(0, Some(clip(10, 1.0)));
        p.set_clip(1, Some(clip(10, 0.25)));
        p.trigger(0);
        p.trigger(1);
        let o = render(&mut p, 4);
        let want = board::gain(-6.0) * board::gain(-6.0) + 0.25 * board::gain(-6.0);
        assert!((o[0][0] - want).abs() < 1e-6, "{} vs {want}", o[0][0]);
    }

    #[test]
    fn retrigger_modes() {
        let mut b = board(3);
        b.pads[1].retrigger = Retrigger::Restart;
        b.pads[2].retrigger = Retrigger::Overlap;
        let mut p = Player::new(&b);
        for i in 0..3 {
            p.set_clip(i, Some(clip(10_000, 0.1)));
        }
        // Stop: second press stops.
        assert!(p.trigger(0));
        assert!(!p.trigger(0));
        render(&mut p, FADE + 1);
        assert_eq!(p.progress(0), None);
        assert!(!p.busy());
        // Restart: back to the start.
        p.trigger(1);
        render(&mut p, 1000);
        assert!(p.trigger(1));
        assert_eq!(p.progress(1), Some(0.0));
        // Overlap: two copies add up.
        p.stop_all();
        render(&mut p, FADE + 1);
        p.trigger(2);
        p.trigger(2);
        let o = render(&mut p, 1);
        assert!((o[0][0] - 0.2).abs() < 1e-6);
    }

    #[test]
    fn stop_fades_instead_of_cutting() {
        let b = board(1);
        let mut p = Player::new(&b);
        p.set_clip(0, Some(clip(10_000, 1.0)));
        p.trigger(0);
        render(&mut p, 10);
        p.stop(0);
        let o = render(&mut p, FADE + 10);
        let l: Vec<f32> = o[0].iter().step_by(2).copied().collect();
        assert!((l[0] - 1.0).abs() < 1e-6);
        assert!(l.windows(2).all(|w| w[1] <= w[0]), "falls steadily");
        assert!(l[FADE / 2] > 0.3 && l[FADE / 2] < 0.7);
        assert_eq!(l[FADE], 0.0);
        assert!(!p.busy());
    }

    #[test]
    fn a_loop_wraps_until_stopped() {
        let mut b = board(1);
        b.pads[0].looped = true;
        let mut p = Player::new(&b);
        p.set_clip(0, Some(clip(10, 0.5)));
        p.trigger(0);
        let o = render(&mut p, 35);
        assert!(o[0].iter().all(|&s| s == 0.5));
        assert!(p.busy());
        assert!((p.progress(0).unwrap() - 0.5).abs() < 1e-6);
    }

    #[test]
    fn removing_and_swapping_pads_keeps_voices_right() {
        let b = board(3);
        let mut p = Player::new(&b);
        for i in 0..3 {
            p.set_clip(i, Some(clip(1000, 0.1)));
        }
        p.trigger(0);
        p.trigger(2);
        p.remove_pad(0);
        assert!(p.progress(1).is_some(), "pad 2 is now pad 1");
        assert!(p.progress(0).is_none());
        p.swap_pads(0, 1);
        assert!(p.progress(0).is_some());
        assert!(p.has_clip(1));
        assert!(!p.trigger(7), "no such pad");
    }

    #[test]
    fn voices_are_capped() {
        let mut b = board(1);
        b.pads[0].retrigger = Retrigger::Overlap;
        let mut p = Player::new(&b);
        p.set_clip(0, Some(clip(10, 0.01)));
        for _ in 0..MAX_VOICES + 10 {
            p.trigger(0);
        }
        assert_eq!(p.voices.len(), MAX_VOICES);
    }
}
