//! The Milky Way look's pause: the page's moving sky stands still when the
//! user presses pause, or by itself while the graphics card is busy with
//! something else (a game, a video export), so the sky never takes the GPU
//! from real work. Ported from our Planner app, which has the same sky.
//!
//! The rules (all in `Governor`, which knows nothing about files or clocks,
//! so it can be tested):
//! * moving: when the load averaged over `BUSY_WINDOW` is at least `BUSY_AT`
//!   (60 %), pause;
//! * paused because busy: stay paused at least `HOLD`, and after that until
//!   the load averaged over `IDLE_WINDOW` is at most `IDLE_AT` (a still sky
//!   costs the card nothing, so the load measured then is everybody else's);
//! * the play button during such a pause moves the sky at once and keeps the
//!   automatic pause away for another `HOLD`.
//!
//! The load: amdgpu's `gpu_busy_percent` (Linux). Other cards and systems
//! report none: there the sky only pauses by hand.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::time::{Duration, Instant};

/// Shortest time a sky paused by the automatic pause stays paused.
pub const HOLD: Duration = Duration::from_secs(300);
/// Load (percent, averaged over `BUSY_WINDOW`) from which the sky pauses.
pub const BUSY_AT: f32 = 60.0;
const BUSY_WINDOW: Duration = Duration::from_secs(5);
/// Load (percent, averaged over `IDLE_WINDOW`) at or below which the card
/// counts as idle again. An idle desktop sits at 20-40 % on an amdgpu, so
/// this is not near zero.
const IDLE_AT: f32 = 40.0;
const IDLE_WINDOW: Duration = Duration::from_secs(10);
/// Time between two readings while the load matters.
const POLL: Duration = Duration::from_secs(1);

/// Highest load of every card that reports one, in percent; `None` when no
/// card does (nouveau, Intel, a virtual machine, Windows, macOS).
#[cfg(target_os = "linux")]
pub fn read_busy() -> Option<u32> {
    let mut best = None;
    for entry in std::fs::read_dir("/sys/class/drm").ok()?.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        // `card1`, not `card1-DP-1` and not the render nodes (the same card again)
        if !name.starts_with("card") || name.contains('-') {
            continue;
        }
        if let Ok(text) = std::fs::read_to_string(entry.path().join("device/gpu_busy_percent"))
            && let Ok(v) = text.trim().parse::<u32>()
        {
            best = best.max(Some(v.min(100)));
        }
    }
    best
}

#[cfg(not(target_os = "linux"))]
pub fn read_busy() -> Option<u32> {
    None
}

/// Why the sky stands still.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Paused {
    /// The user pressed pause: stays until play is pressed.
    Manual,
    /// The card is busy; `since` is when the pause began.
    Busy { since: Instant },
}

#[derive(Debug, Default)]
pub struct Governor {
    state: Option<Paused>,
    /// (when, load) readings, newest last; only as many as the longer window needs.
    samples: VecDeque<(Instant, u32)>,
    /// No automatic pause before this time (after the user pressed play).
    quiet_until: Option<Instant>,
    /// The latest reading.
    last: Option<u32>,
    /// When the last reading was taken.
    last_at: Option<Instant>,
}

impl Governor {
    #[cfg(test)]
    pub fn paused(&self) -> Option<Paused> {
        self.state
    }

    /// The pause and play buttons. Play during an automatic pause keeps the
    /// automatic pause off for another `HOLD`.
    pub fn set_paused(&mut self, now: Instant, on: bool) {
        match (self.state, on) {
            (_, true) => self.state = Some(Paused::Manual),
            (Some(Paused::Busy { .. }), false) => {
                self.state = None;
                self.quiet_until = Some(now + HOLD);
            }
            (_, false) => self.state = None,
        }
        self.samples.clear();
    }

    /// Time to take a reading now (none while paused by hand, while the
    /// hold of a busy pause runs, or while play keeps the pause away).
    pub fn due(&self, now: Instant) -> bool {
        let wanted = match self.state {
            Some(Paused::Manual) => false,
            Some(Paused::Busy { since }) => now >= since + HOLD,
            None => self.quiet_until.is_none_or(|q| now >= q),
        };
        wanted && self.last_at.is_none_or(|t| now.duration_since(t) >= POLL)
    }

    /// The automatic pause is switched off (or the sky is not shown): let go of it.
    pub fn release_busy(&mut self) {
        if matches!(self.state, Some(Paused::Busy { .. })) {
            self.state = None;
        }
        self.samples.clear();
        self.last_at = None;
    }

    /// Feed one reading (`None` = this machine cannot tell: never pauses by itself).
    pub fn sample(&mut self, now: Instant, busy: Option<u32>) {
        self.last_at = Some(now);
        self.last = busy;
        let Some(busy) = busy else {
            if matches!(self.state, Some(Paused::Busy { .. })) {
                self.state = None; // cannot tell when it ends: do not stay paused forever
            }
            return;
        };
        self.samples.push_back((now, busy));
        let keep = BUSY_WINDOW.max(IDLE_WINDOW);
        while self.samples.front().is_some_and(|(t, _)| now.duration_since(*t) > keep) {
            self.samples.pop_front();
        }
        match self.state {
            Some(Paused::Manual) => {}
            None => {
                if self.quiet_until.is_some_and(|q| now < q) {
                    return;
                }
                if self.average(now, BUSY_WINDOW).is_some_and(|avg| avg >= BUSY_AT) {
                    self.state = Some(Paused::Busy { since: now });
                    self.samples.clear(); // judge the idle phase on readings taken while paused
                }
            }
            Some(Paused::Busy { since }) => {
                if now >= since + HOLD && self.average(now, IDLE_WINDOW).is_some_and(|avg| avg <= IDLE_AT) {
                    self.state = None;
                    self.samples.clear();
                }
            }
        }
    }

    /// Average of the readings of the last `window`, once they cover most of it.
    fn average(&self, now: Instant, window: Duration) -> Option<f32> {
        let recent: Vec<(Instant, u32)> =
            self.samples.iter().copied().filter(|(t, _)| now.duration_since(*t) <= window).collect();
        let oldest = recent.first()?.0;
        // readings from (nearly) the whole window, not just the latest spike
        if now.duration_since(oldest) + POLL + POLL < window {
            return None;
        }
        Some(recent.iter().map(|(_, v)| *v).sum::<u32>() as f32 / recent.len() as f32)
    }

    /// The state's `sky` object: `paused` (`""`, `manual`, `busy`), `auto`,
    /// `gpu` (the last reading in percent, or `null`), `left` (seconds of a
    /// busy pause's hold still to run).
    pub fn json(&self, o: &mut String, now: Instant, auto: bool) {
        let (paused, left) = match self.state {
            None => ("", 0),
            Some(Paused::Manual) => ("manual", 0),
            Some(Paused::Busy { since }) => ("busy", (since + HOLD).saturating_duration_since(now).as_secs()),
        };
        let gpu = self.last.map_or("null".to_string(), |g| g.to_string());
        let _ =
            write!(o, "{{\"paused\":\"{paused}\",\"auto\":{auto},\"gpu\":{gpu},\"left\":{left},\"busyAt\":{BUSY_AT}}}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feed `busy` once a second for `secs` seconds after `t0`; returns the time after.
    fn feed(g: &mut Governor, t0: Instant, secs: u64, busy: u32) -> Instant {
        let mut t = t0;
        for _ in 0..secs {
            t += POLL;
            if g.due(t) {
                g.sample(t, Some(busy));
            }
        }
        t
    }

    #[test]
    fn an_idle_desktop_does_not_pause() {
        let mut g = Governor::default();
        feed(&mut g, Instant::now(), 60, 35);
        assert_eq!(g.paused(), None);
    }

    #[test]
    fn a_short_spike_does_not_pause() {
        let mut g = Governor::default();
        let t = feed(&mut g, Instant::now(), 20, 30);
        let t = feed(&mut g, t, 2, 100);
        feed(&mut g, t, 3, 30);
        assert_eq!(g.paused(), None);
    }

    #[test]
    fn sixty_percent_pauses_for_five_minutes_then_until_idle() {
        let mut g = Governor::default();
        let t = feed(&mut g, Instant::now(), 2, 60);
        assert_eq!(g.paused(), None, "not before the window is (nearly) full");
        let t = feed(&mut g, t, 4, 60);
        let Some(Paused::Busy { since }) = g.paused() else { panic!("not paused at 60 %") };
        // idle at once, but the hold runs first
        let t = feed(&mut g, t, 290, 10);
        assert!(matches!(g.paused(), Some(Paused::Busy { .. })));
        // still busy after the hold: stays paused
        let t = feed(&mut g, t.max(since + HOLD), 30, 80);
        assert!(matches!(g.paused(), Some(Paused::Busy { .. })));
        feed(&mut g, t, 12, 30);
        assert_eq!(g.paused(), None);
    }

    #[test]
    fn just_under_sixty_percent_keeps_moving() {
        let mut g = Governor::default();
        feed(&mut g, Instant::now(), 30, 59);
        assert_eq!(g.paused(), None);
    }

    #[test]
    fn play_during_a_busy_pause_keeps_it_off_for_a_while() {
        let mut g = Governor::default();
        let t = feed(&mut g, Instant::now(), 8, 95);
        assert!(matches!(g.paused(), Some(Paused::Busy { .. })));
        g.set_paused(t, false);
        let t2 = feed(&mut g, t, 200, 95);
        assert_eq!(g.paused(), None, "within the hold after play");
        feed(&mut g, t2, 120, 95);
        assert!(matches!(g.paused(), Some(Paused::Busy { .. })), "busy again after the hold");
    }

    #[test]
    fn a_manual_pause_stays_whatever_the_load() {
        let mut g = Governor::default();
        let t = Instant::now();
        g.set_paused(t, true);
        assert!(!g.due(t + POLL));
        g.sample(t + POLL, Some(5));
        assert_eq!(g.paused(), Some(Paused::Manual));
        g.set_paused(t + POLL, false);
        assert_eq!(g.paused(), None);
        assert!(g.due(t + POLL + POLL), "play by hand: readings again (no hold)");
    }

    #[test]
    fn no_reading_never_pauses_and_never_sticks() {
        let mut g = Governor::default();
        let t = feed(&mut g, Instant::now(), 8, 95);
        assert!(matches!(g.paused(), Some(Paused::Busy { .. })));
        g.sample(t + HOLD, None);
        assert_eq!(g.paused(), None);
        let mut h = Governor::default();
        let t = Instant::now();
        for k in 1..60 {
            h.sample(t + POLL * k, None);
        }
        assert_eq!(h.paused(), None);
    }

    #[test]
    fn switching_auto_off_lets_go_of_a_busy_pause_only() {
        let mut g = Governor::default();
        feed(&mut g, Instant::now(), 8, 95);
        g.release_busy();
        assert_eq!(g.paused(), None);
        let t = Instant::now();
        g.set_paused(t, true);
        g.release_busy();
        assert_eq!(g.paused(), Some(Paused::Manual));
    }

    #[test]
    fn json_says_why() {
        let mut g = Governor::default();
        let t = Instant::now();
        let mut o = String::new();
        g.json(&mut o, t, true);
        assert_eq!(o, r#"{"paused":"","auto":true,"gpu":null,"left":0,"busyAt":60}"#);
        feed(&mut g, t, 6, 70);
        let Some(Paused::Busy { since }) = g.paused() else { panic!("not paused") };
        o.clear();
        g.json(&mut o, since, true);
        assert_eq!(o, r#"{"paused":"busy","auto":true,"gpu":70,"left":300,"busyAt":60}"#);
        g.set_paused(since, true);
        o.clear();
        g.json(&mut o, since, false);
        assert_eq!(o, r#"{"paused":"manual","auto":false,"gpu":70,"left":0,"busyAt":60}"#);
    }
}
