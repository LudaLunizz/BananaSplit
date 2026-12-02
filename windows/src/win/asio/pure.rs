//! The parts of the ASIO host that make no Windows calls, so they are
//! unit-tested on every platform: the channel entries the menus show and
//! `connect =` lines name, and the sample conversions between a driver's
//! buffers and the mixer's `f32`.

use crate::win::route::{self, DevInfo};
use bananasplit::engine::BUS_IDS;

/// Every ASIO entry's [`DevInfo::id`] starts with this. WASAPI endpoint ids
/// look like `{0.0.1.00000000}.{guid}`, so the two never meet.
pub const ID_PREFIX: &str = "asio:";

/// Which driver channels one entry carries: `l` and `r` are 0-based driver
/// channel numbers, the same one twice for a mono entry ("ASIO In 1").
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Chans {
    pub l: usize,
    pub r: usize,
}

impl Chans {
    pub fn mono(&self) -> bool {
        self.l == self.r
    }
}

/// One menu entry of an ASIO driver: what the user ticks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub info: DevInfo,
    pub driver: String,
    pub chans: Chans,
}

/// The entries of one driver, for strips (`capture`) or for buses.
/// `count` is the driver's channel count in that direction once it has been
/// opened; before that (`None`) the entries every interface has are offered:
/// inputs 1, 2 and 1+2, outputs 1+2. Stereo pairs come first, then (inputs
/// only, and an odd last output) the single channels.
///
/// Names: "ASIO In 1+2 (Focusrite USB ASIO)", "ASIO In 3 (…)", "ASIO Out
/// 1+2 (…)". The part before " (" is what the page shows.
pub fn entries(driver: &str, count: Option<usize>, capture: bool) -> Vec<Entry> {
    let dir = if capture { "In" } else { "Out" };
    let mut chans: Vec<Chans> = Vec::new();
    match count {
        None if capture => chans.extend([Chans { l: 0, r: 1 }, Chans { l: 0, r: 0 }, Chans { l: 1, r: 1 }]),
        None => chans.push(Chans { l: 0, r: 1 }),
        Some(n) => {
            for k in (0..n / 2).map(|k| 2 * k) {
                chans.push(Chans { l: k, r: k + 1 });
            }
            if capture {
                chans.extend((0..n).map(|k| Chans { l: k, r: k }));
            } else if n % 2 == 1 {
                chans.push(Chans { l: n - 1, r: n - 1 });
            }
        }
    }
    chans
        .into_iter()
        .map(|c| {
            let which = if c.mono() { format!("{}", c.l + 1) } else { format!("{}+{}", c.l + 1, c.r + 1) };
            let io = if capture { "in" } else { "out" };
            Entry {
                info: DevInfo {
                    name: format!("ASIO {dir} {which} ({driver})"),
                    id: format!("{ID_PREFIX}{driver}:{io}:{}:{}", c.l, c.r),
                },
                driver: driver.to_string(),
                chans: c,
            }
        })
        .collect()
}

/// The drivers (indices into `drivers`) that `connect` entries name: an
/// entry ending in "(<driver>)", as the menus write them, any case.
pub fn named_drivers(connect: &[&str], drivers: &[&str]) -> Vec<usize> {
    let wanted: Vec<String> =
        connect.iter().map(|c| c.trim().to_lowercase()).filter(|c| c.starts_with("asio ")).collect();
    (0..drivers.len())
        .filter(|&k| {
            let tail = format!("({})", drivers[k].to_lowercase());
            wanted.iter().any(|c| c.ends_with(&tail))
        })
        .collect()
}

/// The driver channels a set of entries needs, each once, in order; and for
/// each entry its (left, right) position in that list.
pub fn active(chans: &[Chans]) -> (Vec<usize>, Vec<(usize, usize)>) {
    let mut list: Vec<usize> = chans.iter().flat_map(|c| [c.l, c.r]).collect();
    list.sort_unstable();
    list.dedup();
    let at = |ch: usize| list.iter().position(|&x| x == ch).expect("every channel was put in the list");
    let pos = chans.iter().map(|c| (at(c.l), at(c.r))).collect();
    (list, pos)
}

/// Which ASIO driver the graph opens, with which channels, and where each
/// strip's and bus's ASIO entries land in the driver's channel lists.
#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    pub driver: Option<String>,
    /// driver channels to open (0-based), inputs and outputs
    pub ins: Vec<usize>,
    pub outs: Vec<usize>,
    /// per strip: (left, right) places in `ins`
    pub strip_pos: Vec<Vec<(usize, usize)>>,
    /// (bus, left, right) places in `outs`
    pub bus_pos: Vec<(usize, usize, usize)>,
    pub errs: Vec<String>,
}

/// The plan for the resolved device indices: an index past the WASAPI
/// devices (`n_caps`, `n_rens`) is an ASIO entry. The first driver named
/// (strips first, then buses) is the one; entries of another driver are
/// left out with a note, since ASIO runs one driver at a time.
pub fn plan(
    strip_devs: &[Vec<usize>],
    bus_devs: &[Vec<usize>],
    n_caps: usize,
    n_rens: usize,
    asio_caps: &[Entry],
    asio_rens: &[Entry],
) -> Plan {
    let mut plan = Plan { strip_pos: vec![Vec::new(); strip_devs.len()], ..Plan::default() };
    let mut strip_chans: Vec<(usize, Chans)> = Vec::new();
    let mut bus_chans: Vec<(usize, Chans)> = Vec::new();
    let rows = strip_devs
        .iter()
        .enumerate()
        .flat_map(|(s, v)| v.iter().filter_map(move |&i| i.checked_sub(n_caps).map(|k| (true, s, k))))
        .chain(
            bus_devs
                .iter()
                .enumerate()
                .flat_map(|(b, v)| v.iter().filter_map(move |&i| i.checked_sub(n_rens).map(|k| (false, b, k)))),
        );
    for (strip, ch, k) in rows {
        let e = if strip { &asio_caps[k] } else { &asio_rens[k] };
        match &plan.driver {
            None => plan.driver = Some(e.driver.clone()),
            Some(d) if *d != e.driver => {
                let row = if strip { format!("strip {}", ch + 1) } else { format!("bus {}", BUS_IDS[ch]) };
                plan.errs.push(format!(
                    "{row}: {} is left out: {d} is the ASIO driver in use, and ASIO runs one driver at a time",
                    route::short_name(&e.info.name)
                ));
                continue;
            }
            Some(_) => {}
        }
        if strip {
            strip_chans.push((ch, e.chans));
        } else {
            bus_chans.push((ch, e.chans));
        }
    }
    let (ins, pos) = active(&strip_chans.iter().map(|x| x.1).collect::<Vec<_>>());
    for ((s, _), p) in strip_chans.iter().zip(pos) {
        plan.strip_pos[*s].push(p);
    }
    let (outs, pos) = active(&bus_chans.iter().map(|x| x.1).collect::<Vec<_>>());
    plan.bus_pos = bus_chans.iter().zip(pos).map(|((b, _), (l, r))| (*b, l, r)).collect();
    plan.ins = ins;
    plan.outs = outs;
    plan
}

// ------------------------------------------------------------------ samples

/// `ASIOSampleType`: how one channel's buffer holds its samples. Windows
/// drivers use the little-endian ("LSB") kinds; the big-endian ones are for
/// old Macs and are refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleType {
    Int16,
    /// 3 bytes per sample, packed.
    Int24,
    Int32,
    Float32,
    Float64,
    /// 32-bit containers holding a 16, 18, 20 or 24-bit value in the low
    /// bits (sign-extended): the value's bit count.
    Int32In(u32),
}

impl SampleType {
    /// From the driver's `ASIOChannelInfo::type`.
    pub fn from_raw(t: i32) -> Option<SampleType> {
        Some(match t {
            16 => SampleType::Int16,
            17 => SampleType::Int24,
            18 => SampleType::Int32,
            19 => SampleType::Float32,
            20 => SampleType::Float64,
            24 => SampleType::Int32In(16),
            25 => SampleType::Int32In(18),
            26 => SampleType::Int32In(20),
            27 => SampleType::Int32In(24),
            _ => return None,
        })
    }

    pub fn bytes(self) -> usize {
        match self {
            SampleType::Int16 => 2,
            SampleType::Int24 => 3,
            SampleType::Int32 | SampleType::Float32 | SampleType::Int32In(_) => 4,
            SampleType::Float64 => 8,
        }
    }

    /// Full scale of an integer kind: the value +1.0 maps to.
    fn scale(self) -> f64 {
        match self {
            SampleType::Int16 => 32_768.0,
            SampleType::Int24 => 8_388_608.0,
            SampleType::Int32 => 2_147_483_648.0,
            SampleType::Int32In(bits) => (1u64 << (bits - 1)) as f64,
            SampleType::Float32 | SampleType::Float64 => 1.0,
        }
    }
}

/// A driver's name for a raw sample type the host can't use, for the error.
pub fn type_name(t: i32) -> String {
    match t {
        0 => "Int16MSB".into(),
        1 => "Int24MSB".into(),
        2 => "Int32MSB".into(),
        3 => "Float32MSB".into(),
        4 => "Float64MSB".into(),
        8..=11 => format!("Int32MSB{}", [16, 18, 20, 24][(t - 8) as usize]),
        32 => "DSDInt8LSB1".into(),
        33 => "DSDInt8MSB1".into(),
        40 => "DSDInt8NER8".into(),
        _ => format!("type {t}"),
    }
}

/// One driver buffer (`src`, `dst.len()` samples of type `t`) to `f32`.
pub fn to_f32(t: SampleType, src: &[u8], dst: &mut [f32]) {
    let w = t.bytes();
    let k = 1.0 / t.scale();
    for (d, s) in dst.iter_mut().zip(src.chunks_exact(w)) {
        *d = match t {
            SampleType::Float32 => f32::from_le_bytes([s[0], s[1], s[2], s[3]]),
            SampleType::Float64 => f64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]) as f32,
            SampleType::Int16 => (i16::from_le_bytes([s[0], s[1]]) as f64 * k) as f32,
            // the 3 bytes into the top of an i32, shifted back down: sign-extended
            SampleType::Int24 => ((i32::from_le_bytes([0, s[0], s[1], s[2]]) >> 8) as f64 * k) as f32,
            SampleType::Int32 | SampleType::Int32In(_) => {
                (i32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f64 * k) as f32
            }
        };
    }
}

/// `src` to one driver buffer (`dst`, `src.len()` samples of type `t`).
/// Integer kinds are clipped at full scale; a NaN becomes silence.
pub fn from_f32(t: SampleType, src: &[f32], dst: &mut [u8]) {
    let w = t.bytes();
    let top = t.scale();
    // the largest value an integer kind holds: one step under full scale
    let int = |x: f32| -> i32 {
        let x = if x.is_nan() { 0.0 } else { x as f64 };
        (x * top).round().clamp(-top, top - 1.0) as i32
    };
    for (s, d) in src.iter().zip(dst.chunks_exact_mut(w)) {
        match t {
            SampleType::Float32 => d.copy_from_slice(&s.to_le_bytes()),
            SampleType::Float64 => d.copy_from_slice(&(*s as f64).to_le_bytes()),
            SampleType::Int16 => d.copy_from_slice(&(int(*s) as i16).to_le_bytes()),
            SampleType::Int24 => d.copy_from_slice(&int(*s).to_le_bytes()[..3]),
            SampleType::Int32 | SampleType::Int32In(_) => d.copy_from_slice(&int(*s).to_le_bytes()),
        }
    }
}

/// `ASIOError` values, as text for the notes.
pub fn error_text(e: i32) -> String {
    let what = match e {
        -1000 => "no input/output present",
        -999 => "hardware is not working",
        -998 => "invalid parameter",
        -997 => "not allowed in this state",
        -996 => "the hardware is not running",
        -995 => "no clock",
        -994 => "out of memory",
        _ => return format!("error {e}"),
    };
    format!("{what} ({e})")
}

#[cfg(test)]
mod tests {
    use super::*;
    use bananasplit::engine::{NUM_BUSES, NUM_STRIPS};

    fn names(v: &[Entry]) -> Vec<&str> {
        v.iter().map(|e| e.info.name.as_str()).collect()
    }

    #[test]
    fn a_driver_not_opened_yet_offers_the_first_channels() {
        let ins = entries("Focusrite USB ASIO", None, true);
        assert_eq!(
            names(&ins),
            ["ASIO In 1+2 (Focusrite USB ASIO)", "ASIO In 1 (Focusrite USB ASIO)", "ASIO In 2 (Focusrite USB ASIO)"]
        );
        assert_eq!(ins[0].info.id, "asio:Focusrite USB ASIO:in:0:1");
        assert_eq!(ins[1].chans, Chans { l: 0, r: 0 });
        let outs = entries("Focusrite USB ASIO", None, false);
        assert_eq!(names(&outs), ["ASIO Out 1+2 (Focusrite USB ASIO)"]);
        assert_eq!(outs[0].info.id, "asio:Focusrite USB ASIO:out:0:1");
    }

    #[test]
    fn known_counts_give_every_pair_and_channel() {
        let ins = entries("X", Some(3), true);
        assert_eq!(names(&ins), ["ASIO In 1+2 (X)", "ASIO In 1 (X)", "ASIO In 2 (X)", "ASIO In 3 (X)"]);
        let outs = entries("X", Some(5), false);
        assert_eq!(names(&outs), ["ASIO Out 1+2 (X)", "ASIO Out 3+4 (X)", "ASIO Out 5 (X)"]);
        assert_eq!(outs[2].chans, Chans { l: 4, r: 4 });
        assert!(entries("X", Some(0), true).is_empty());
        assert!(entries("X", Some(0), false).is_empty());
        // ids are unique per driver and direction
        let mut ids: Vec<_> = ins.iter().chain(&outs).map(|e| e.info.id.clone()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), ins.len() + outs.len());
    }

    #[test]
    fn short_names_are_the_part_the_page_shows() {
        let e = &entries("Realtek ASIO", None, true)[0];
        assert_eq!(crate::win::route::short_name(&e.info.name), "ASIO In 1+2");
        assert!(crate::win::route::is_asio(&e.info));
    }

    #[test]
    fn drivers_named_by_connect_entries() {
        let drivers = ["Focusrite USB ASIO", "Realtek ASIO", "ASIO4ALL v2"];
        let connect =
            ["@default", "asio in 3+4 (focusrite usb asio)", "Speakers (Realtek ASIO)", "ASIO Out 1+2 (ASIO4ALL v2) "];
        // "Speakers (…)" is a Windows device that happens to end alike: not an ASIO entry
        assert_eq!(named_drivers(&connect, &drivers), [0, 2]);
        assert!(named_drivers(&["ASIO In 1 (Other)"], &drivers).is_empty());
        assert!(named_drivers(&[], &drivers).is_empty());
    }

    #[test]
    fn active_channels_each_once_with_their_places() {
        let (list, pos) = active(&[Chans { l: 2, r: 3 }, Chans { l: 0, r: 0 }, Chans { l: 3, r: 3 }]);
        assert_eq!(list, [0, 2, 3]);
        assert_eq!(pos, [(1, 2), (0, 0), (2, 2)]);
        let (list, pos) = active(&[]);
        assert!(list.is_empty() && pos.is_empty());
    }

    #[test]
    fn the_asio_plan_opens_one_driver_with_the_channels_used() {
        // two WASAPI capture devices, one render device, then two drivers
        let caps: Vec<_> =
            entries("Focusrite", Some(4), true).into_iter().chain(entries("Realtek ASIO", None, true)).collect();
        let rens: Vec<_> =
            entries("Focusrite", Some(4), false).into_iter().chain(entries("Realtek ASIO", None, false)).collect();
        let at = |list: &[Entry], name: &str, wasapi: usize| {
            wasapi + list.iter().position(|e| e.info.name == name).expect(name)
        };
        let mut strips = vec![Vec::new(); NUM_STRIPS];
        strips[0] = vec![0, at(&caps, "ASIO In 1 (Focusrite)", 2)];
        strips[1] = vec![at(&caps, "ASIO In 3+4 (Focusrite)", 2)];
        strips[2] = vec![at(&caps, "ASIO In 1+2 (Realtek ASIO)", 2)];
        let mut buses = vec![Vec::new(); NUM_BUSES];
        buses[0] = vec![0, at(&rens, "ASIO Out 3+4 (Focusrite)", 1)];
        buses[3] = vec![at(&rens, "ASIO Out 3+4 (Focusrite)", 1)];
        let p = plan(&strips, &buses, 2, 1, &caps, &rens);
        assert_eq!(p.driver.as_deref(), Some("Focusrite"));
        assert_eq!(p.ins, [0, 2, 3]);
        assert_eq!(p.strip_pos[0], [(0, 0)]);
        assert_eq!(p.strip_pos[1], [(1, 2)]);
        assert!(p.strip_pos[2].is_empty(), "the second driver is left out");
        assert_eq!(p.outs, [2, 3]);
        assert_eq!(p.bus_pos, [(0, 0, 1), (3, 0, 1)]);
        assert_eq!(p.errs.len(), 1);
        assert!(
            p.errs[0].starts_with("strip 3: ASIO In 1+2 is left out: Focusrite is the ASIO driver in use"),
            "{}",
            p.errs[0]
        );

        // only WASAPI devices: nothing to open
        let p = plan(&[vec![0, 1]], &[vec![0]], 2, 1, &caps, &rens);
        assert_eq!(p, Plan { strip_pos: vec![Vec::new()], ..Plan::default() });
    }

    #[test]
    fn raw_types() {
        for (raw, t, bytes) in [
            (16, SampleType::Int16, 2),
            (17, SampleType::Int24, 3),
            (18, SampleType::Int32, 4),
            (19, SampleType::Float32, 4),
            (20, SampleType::Float64, 8),
            (24, SampleType::Int32In(16), 4),
            (27, SampleType::Int32In(24), 4),
        ] {
            assert_eq!(SampleType::from_raw(raw), Some(t));
            assert_eq!(t.bytes(), bytes);
        }
        for raw in [0, 1, 2, 3, 4, 8, 11, 21, 32, 40, -1] {
            assert_eq!(SampleType::from_raw(raw), None, "{raw}");
        }
        assert_eq!(type_name(2), "Int32MSB");
        assert_eq!(type_name(10), "Int32MSB20");
        assert_eq!(type_name(99), "type 99");
    }

    #[test]
    fn integer_kinds_read_known_values() {
        let mut out = [0.0f32; 3];
        to_f32(SampleType::Int16, &[0x00, 0x80, 0x00, 0x40, 0xff, 0x7f], &mut out);
        assert_eq!(out[0], -1.0);
        assert_eq!(out[1], 0.5);
        assert!((out[2] - 32767.0 / 32768.0).abs() < 1e-7);
        // 24-bit packed: -0.5 = 0xC00000, 0.25 = 0x200000, -1 step = 0xFFFFFF
        to_f32(SampleType::Int24, &[0x00, 0x00, 0xC0, 0x00, 0x00, 0x20, 0xff, 0xff, 0xff], &mut out);
        assert_eq!(out[0], -0.5);
        assert_eq!(out[1], 0.25);
        assert!((out[2] + 1.0 / 8_388_608.0).abs() < 1e-12);
        // 24 bits in a 32-bit container, sign-extended: 0x00400000 = +0.5, 0xFFC00000 = -0.5
        let mut two = [0.0f32; 2];
        to_f32(SampleType::Int32In(24), &[0x00, 0x00, 0x40, 0x00, 0x00, 0x00, 0xC0, 0xff], &mut two);
        assert_eq!(two, [0.5, -0.5]);
        to_f32(SampleType::Int32, &[0, 0, 0, 0x40, 0, 0, 0, 0x80], &mut two);
        assert_eq!(two, [0.5, -1.0]);
    }

    #[test]
    fn every_kind_round_trips() {
        let src = [0.0f32, 0.5, -0.5, 0.25, -0.999, 0.123_456, -0.000_1];
        for t in [
            SampleType::Int16,
            SampleType::Int24,
            SampleType::Int32,
            SampleType::Float32,
            SampleType::Float64,
            SampleType::Int32In(16),
            SampleType::Int32In(18),
            SampleType::Int32In(20),
            SampleType::Int32In(24),
        ] {
            let mut raw = vec![0xAAu8; src.len() * t.bytes()];
            from_f32(t, &src, &mut raw);
            let mut back = [9.0f32; 7];
            to_f32(t, &raw, &mut back);
            let step = (1.0 / t.scale()) as f32;
            for (a, b) in src.iter().zip(back) {
                assert!((a - b).abs() <= step, "{t:?}: {a} came back as {b}");
            }
        }
    }

    #[test]
    fn writing_clips_and_silences_nan() {
        let mut raw = [0u8; 8];
        from_f32(SampleType::Int16, &[1.5, -3.0, f32::NAN, 1.0], &mut raw);
        let v: Vec<i16> = raw.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect();
        assert_eq!(v, [i16::MAX, i16::MIN, 0, i16::MAX]);
        let mut raw = [0u8; 6];
        from_f32(SampleType::Int24, &[2.0, -2.0], &mut raw);
        assert_eq!(raw, [0xff, 0xff, 0x7f, 0x00, 0x00, 0x80]);
        let mut raw = [0u8; 4];
        from_f32(SampleType::Int32In(16), &[1.0], &mut raw);
        assert_eq!(i32::from_le_bytes(raw), 32767, "a 16-bit value in the low bits");
        from_f32(SampleType::Int32, &[1.0], &mut raw);
        assert_eq!(i32::from_le_bytes(raw), i32::MAX);
        // the samples past the end of a short buffer are left alone
        let mut raw = [7u8; 4];
        from_f32(SampleType::Int16, &[0.0], &mut raw);
        assert_eq!(raw, [0, 0, 7, 7]);
    }

    #[test]
    fn error_texts() {
        assert_eq!(error_text(-1000), "no input/output present (-1000)");
        assert_eq!(error_text(-994), "out of memory (-994)");
        assert_eq!(error_text(5), "error 5");
    }
}
