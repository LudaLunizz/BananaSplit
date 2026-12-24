//! Levels per output device: each bus remembers its fader and limiter for
//! every set of devices it plays on, and puts them back when that set comes
//! back. Earbuds that play much louder than the speakers keep their own,
//! lower levels without the user turning them down each time.
//!
//! Kept in `device-levels` next to the config, one line per bus and set:
//! `<bus> <fader dB> <limit dB> <devices>`, the devices joined by ` + `
//! (sorted, without the sound server's `-<number>` suffix), for example:
//!
//! ```text
//! V1 -16.2 -23.5 OnePlus Nord Buds 3 Pro + Starship/Matisse HD Audio Controller Analog Stereo
//! ```
//!
//! Only real devices count (ports JACK flags as physical): an app's virtual
//! sink such as `vencord-sink` comes and goes with the app and would give
//! the bus other levels each time. A new set is used once it has held for
//! a second, so a device that connects one port at a time gets no entry of
//! its own for the half-connected set.
//!
//! While a set plays, what the user does with the fader and the limiter is
//! remembered for that set; a bus with nothing connected is left alone. The
//! menu item "Levels follow the output device" turns it off (`device_levels
//! = false` in `[gui]`): the levels then only move by hand.

use bananasplit::engine::{BUS_IDS, NUM_BUSES, bus_index};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const FILE: &str = "device-levels";

/// How long a new device set must hold before its levels are used.
const SETTLE: Duration = Duration::from_secs(1);

/// A bus's fader and limiter, dB.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Levels {
    pub gain_db: f32,
    pub limit_db: f32,
}

pub struct DeviceLevels {
    path: PathBuf,
    /// (bus, device set) → levels
    slots: BTreeMap<(usize, String), Levels>,
    /// The device set each bus plays on now (`None`: not seen yet).
    current: [Option<String>; NUM_BUSES],
    /// A new set each bus plays on, and since when (not used before [`SETTLE`]).
    pending: [Option<(String, Instant)>; NUM_BUSES],
    dirty: bool,
}

/// The key of the real devices a bus is connected to (`None`: none);
/// `physical` holds the JACK clients with physical ports.
pub fn key(clients: &[String], physical: &[String]) -> Option<String> {
    let mut names: Vec<&str> = clients.iter().filter(|c| physical.contains(c)).map(|c| strip_serial(c)).collect();
    names.sort_unstable();
    names.dedup();
    (!names.is_empty()).then(|| names.join(" + "))
}

/// `OnePlus Nord Buds 3 Pro-283` → `OnePlus Nord Buds 3 Pro`: the number
/// changes when the device reconnects. `HDMI-2` keeps its name.
fn strip_serial(c: &str) -> &str {
    crate::devices::numbered(c).unwrap_or(c)
}

fn parse(text: &str) -> BTreeMap<(usize, String), Levels> {
    let mut out = BTreeMap::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let mut it = line.splitn(4, ' ');
        let (Some(bus), Some(g), Some(l), Some(dev)) = (it.next(), it.next(), it.next(), it.next()) else { continue };
        let (Some(bus), Ok(gain_db), Ok(limit_db)) = (bus_index(bus), g.parse::<f32>(), l.parse::<f32>()) else {
            continue;
        };
        if gain_db.is_finite() && limit_db.is_finite() && !dev.trim().is_empty() {
            out.insert((bus, dev.trim().to_string()), Levels { gain_db, limit_db });
        }
    }
    out
}

fn render(slots: &BTreeMap<(usize, String), Levels>) -> String {
    let mut o = String::from("# BananaSplit: a bus's fader and limiter per set of output devices\n");
    for ((bus, dev), l) in slots {
        o.push_str(&format!("{} {:.1} {:.1} {dev}\n", BUS_IDS[*bus], l.gain_db, l.limit_db));
    }
    o
}

impl DeviceLevels {
    /// The levels next to the config file `config`.
    pub fn load(config: &Path) -> DeviceLevels {
        let path = config.parent().map_or_else(|| PathBuf::from(FILE), |d| d.join(FILE));
        let slots = match std::fs::read_to_string(&path) {
            Ok(t) => parse(&t),
            Err(e) => {
                if e.kind() != std::io::ErrorKind::NotFound {
                    eprintln!("bananasplit: {}: {e}; starting without saved device levels", path.display());
                }
                Default::default()
            }
        };
        DeviceLevels { path, slots, current: Default::default(), pending: Default::default(), dirty: false }
    }

    /// Forget which devices each bus was on (after the feature was off: the
    /// next look puts back the levels of what plays then).
    pub fn reset(&mut self) {
        self.current = Default::default();
        self.pending = Default::default();
    }

    /// Drop the sets that hold `client`, a bus's connection that is no real
    /// device (versions before 2.9.51 kept levels for those too).
    pub fn forget(&mut self, client: &str) {
        let name = strip_serial(client);
        let before = self.slots.len();
        self.slots.retain(|(_, dev), _| !dev.split(" + ").any(|d| d == name));
        self.dirty |= self.slots.len() != before;
    }

    /// Bus `bus` plays on the devices `dev` with the levels `now`. Returns the
    /// levels to put on the bus when the devices changed to a set with
    /// levels of its own; otherwise remembers `now` for this set. `at` is
    /// the time of this look.
    pub fn step(&mut self, bus: usize, dev: Option<String>, now: Levels, at: Instant) -> Option<Levels> {
        let dev = dev?; // nothing connected (or not yet): leave it alone
        if self.current[bus].as_ref() == Some(&dev) {
            self.pending[bus] = None;
            let slot = self.slots.entry((bus, dev)).or_insert(now);
            if *slot != now {
                *slot = now;
                self.dirty = true;
            }
            return None;
        }
        // a new set: used once it has held for SETTLE, remembered by nothing before
        match &self.pending[bus] {
            Some((p, since)) if *p == dev => {
                if at.saturating_duration_since(*since) < SETTLE {
                    return None;
                }
            }
            _ => {
                self.pending[bus] = Some((dev, at));
                return None;
            }
        }
        self.pending[bus] = None;
        self.current[bus] = Some(dev.clone());
        match self.slots.get(&(bus, dev.clone())) {
            Some(l) if *l != now => Some(*l),
            Some(_) => None,
            None => {
                self.slots.insert((bus, dev), now);
                self.dirty = true;
                None
            }
        }
    }

    /// Remember `now` for bus `bus` on the devices `dev` (`None`: nothing),
    /// set where the devices are not followed (the terminal view), so it
    /// is what the next start with the window puts back for them.
    pub fn keep(&mut self, bus: usize, dev: Option<String>, now: Levels) {
        if let Some(dev) = dev
            && self.slots.insert((bus, dev), now) != Some(now)
        {
            self.dirty = true;
        }
    }

    /// Write the file if something changed.
    pub fn save(&mut self) -> Result<(), String> {
        if !self.dirty {
            return Ok(());
        }
        crate::desktop::write_atomic(&self.path, render(&self.slots).as_bytes())
            .map_err(|e| format!("cannot save {}: {e}", self.path.display()))?; // lint-allow(flattened-error): the error type here is a String shown to the user
        self.dirty = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lv(gain_db: f32, limit_db: f32) -> Levels {
        Levels { gain_db, limit_db }
    }

    /// `step`, looked at twice a settling time apart (a new set is used then).
    fn settled(d: &mut DeviceLevels, bus: usize, dev: Option<String>, now: Levels) -> Option<Levels> {
        let t = Instant::now();
        d.step(bus, dev.clone(), now, t);
        d.step(bus, dev, now, t + SETTLE)
    }

    #[test]
    fn the_key_drops_the_serial_and_sorts() {
        let devs: Vec<String> = vec!["Starship Analog".into(), "OnePlus Nord Buds 3 Pro-283".into()];
        let k = key(&devs, &devs);
        assert_eq!(k.as_deref(), Some("OnePlus Nord Buds 3 Pro + Starship Analog"));
        assert_eq!(key(&[], &devs), None);
        assert_eq!(strip_serial("USB-"), "USB-");
        assert_eq!(strip_serial("-12"), "-12");
        let hdmi: Vec<String> = vec!["HDMI-1".into(), "HDMI-2".into()];
        assert_eq!(key(&hdmi[..1], &hdmi), Some("HDMI-1".into()), "two outputs, two slots");
    }

    #[test]
    fn virtual_sinks_are_no_devices() {
        let phys: Vec<String> = vec!["Spk".into()];
        let with: Vec<String> = vec!["Spk".into(), "vencord-sink".into()];
        assert_eq!(key(&with, &phys), key(&phys, &phys));
        assert_eq!(key(&["vencord-sink".into()], &phys), None);
        let mut d = DeviceLevels {
            path: PathBuf::new(),
            slots: parse("B2 0 -7.1 vencord-sink\nB2 0 -9.6 Spk + vencord-sink\nB2 0 1 Spk\n"),
            current: Default::default(),
            pending: Default::default(),
            dirty: false,
        };
        d.forget("vencord-sink-12");
        assert_eq!(d.slots.len(), 1);
        assert!(d.dirty);
    }

    #[test]
    fn a_set_that_does_not_hold_for_a_second_changes_nothing() {
        let t = Instant::now();
        let ms = |n| t + Duration::from_millis(n);
        let mut d = DeviceLevels {
            path: PathBuf::new(),
            slots: BTreeMap::new(),
            current: Default::default(),
            pending: Default::default(),
            dirty: false,
        };
        let (a, ab) = (Some("A".to_string()), Some("A + B".to_string()));
        d.step(0, ab.clone(), lv(0.0, 0.0), ms(0));
        d.step(0, ab.clone(), lv(0.0, 0.0), ms(1000)); // A + B in use
        d.slots.insert((0, "A".into()), lv(-20.0, -20.0));
        // B drops out for half a second
        assert_eq!(d.step(0, a.clone(), lv(0.0, 0.0), ms(2000)), None);
        assert_eq!(d.step(0, a.clone(), lv(5.0, 5.0), ms(2500)), None);
        assert_eq!(d.step(0, ab.clone(), lv(5.0, 5.0), ms(2600)), None);
        assert_eq!(d.slots[&(0, "A".to_string())], lv(-20.0, -20.0)); // A's levels untouched
        assert_eq!(d.slots[&(0, "A + B".to_string())], lv(5.0, 5.0)); // the change stays with A + B
        // B gone for good: A's levels after a second
        assert_eq!(d.step(0, a.clone(), lv(5.0, 5.0), ms(3000)), None);
        assert_eq!(d.step(0, a, lv(5.0, 5.0), ms(4000)), Some(lv(-20.0, -20.0)));
    }

    #[test]
    fn buds_get_their_own_levels_and_the_speakers_theirs_back() {
        let dir = bananasplit_core::scratch::Scratch::new("devlevels");
        let mut d = DeviceLevels::load(&dir.join("bananasplit.ini"));
        let (spk, both) = (Some("Spk".to_string()), Some("Buds + Spk".to_string()));
        assert_eq!(settled(&mut d, 0, None, lv(0.0, 12.0)), None); // nothing connected yet
        assert_eq!(settled(&mut d, 0, spk.clone(), lv(4.0, -6.0)), None); // first seen: remembered
        assert_eq!(settled(&mut d, 0, both.clone(), lv(4.0, -6.0)), None); // new set starts from the same
        assert_eq!(settled(&mut d, 0, both.clone(), lv(-16.0, -23.0)), None); // turned down with the buds on
        assert_eq!(settled(&mut d, 0, spk.clone(), lv(-16.0, -23.0)), Some(lv(4.0, -6.0))); // buds gone
        assert_eq!(settled(&mut d, 0, spk.clone(), lv(4.0, -6.0)), None);
        assert_eq!(settled(&mut d, 0, both.clone(), lv(4.0, -6.0)), Some(lv(-16.0, -23.0))); // buds back
        d.save().unwrap();
        // the file reads back the same
        let mut e = DeviceLevels::load(&dir.join("bananasplit.ini"));
        assert_eq!(e.slots, d.slots);
        assert_eq!(settled(&mut e, 0, both, lv(0.0, 12.0)), Some(lv(-16.0, -23.0))); // at the start too
    }

    #[test]
    fn levels_set_in_the_terminal_view_win_at_the_next_start() {
        let dir = bananasplit_core::scratch::Scratch::new("devlevels-keep");
        let ini = dir.join("bananasplit.ini");
        std::fs::write(dir.join(FILE), "V1 -16.0 -23.0 Spk\n").unwrap();
        let mut t = DeviceLevels::load(&ini);
        t.keep(0, None, lv(1.0, 1.0)); // nothing connected: nothing kept
        t.keep(0, Some("Spk".into()), lv(-30.0, -40.0));
        t.save().unwrap();
        let mut g = DeviceLevels::load(&ini);
        assert_eq!(settled(&mut g, 0, Some("Spk".into()), lv(-30.0, -40.0)), None, "nothing put back over it");
    }

    #[test]
    fn bad_lines_are_skipped() {
        let s = parse("# c\nV9 1 2 X\nV1 a 2 X\nV2 1 2\nB1 -3.5 12 Dev - 1 + Other\n");
        assert_eq!(s.len(), 1);
        assert_eq!(s[&(5, "Dev - 1 + Other".to_string())], lv(-3.5, 12.0));
    }
}
