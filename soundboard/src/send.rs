//! The sending thread: every [`PACKET_FRAMES`] frames' worth of time it asks
//! the [`Player`] for the next frames and sends one VBAN packet per output
//! (32-bit float stereo, 48 kHz). It sends silence while nothing plays, so
//! BananaSplit's receiver keeps its buffer level and a press sounds at once.

use crate::board::Output;
use crate::decode::RATE;
use crate::mix::Player;
use bananasplit_core::vban::proto::{self, AudioHeader, HEADER_LEN, MAX_PACKET, SampleFormat};
use std::net::{SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Frames per packet: 128 at 48 kHz is 2.7 ms.
pub const PACKET_FRAMES: usize = 128;
/// The sample format sent.
pub const FORMAT: SampleFormat = SampleFormat::F32;

/// Where and as what one output is sent; [`Sender::set_outputs`] replaces them.
#[derive(Debug, Clone, PartialEq)]
struct Dest {
    to: SocketAddr,
    name: [u8; proto::NAME_LEN],
}

/// Counters the window shows.
#[derive(Default)]
pub struct Stats {
    /// Packets sent since start.
    pub sent: AtomicU64,
    /// Packets the system refused to send.
    pub errors: AtomicU64,
}

/// The running sender. Dropping it stops the thread.
pub struct Sender {
    stop: Arc<AtomicBool>,
    dests: Arc<Mutex<Vec<Dest>>>,
    /// Counters.
    pub stats: Arc<Stats>,
    thread: Option<JoinHandle<()>>,
}

impl Sender {
    /// Start sending `player`'s outputs to `outputs`.
    ///
    /// # Errors
    /// No UDP socket could be opened.
    pub fn start(player: Arc<Mutex<Player>>, outputs: &[Output]) -> Result<Sender, String> {
        // lint-allow(flattened-error): the String is the crate's error type and shown to the user
        let sock = UdpSocket::bind("0.0.0.0:0").map_err(|e| format!("cannot open a UDP socket: {e}"))?;
        let stop = Arc::new(AtomicBool::new(false));
        let dests = Arc::new(Mutex::new(dests(outputs)));
        let stats = Arc::new(Stats::default());
        let thread = {
            let (stop, dests, stats) = (stop.clone(), dests.clone(), stats.clone());
            std::thread::Builder::new()
                .name("vban-send".into())
                .spawn(move || run(&sock, &player, &dests, &stop, &stats))
                // lint-allow(flattened-error): the String is the crate's error type and shown to the user
                .map_err(|e| e.to_string())?
        };
        Ok(Sender { stop, dests, stats, thread: Some(thread) })
    }

    /// The board's outputs changed.
    pub fn set_outputs(&self, outputs: &[Output]) {
        let d = dests(outputs);
        let mut cur = self.dests.lock().unwrap_or_else(|e| e.into_inner());
        if *cur != d {
            *cur = d;
        }
    }
}

impl Drop for Sender {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn dests(outputs: &[Output]) -> Vec<Dest> {
    outputs
        .iter()
        .map(|o| Dest { to: SocketAddr::V4(SocketAddrV4::new(o.host, o.port)), name: proto::name_field(&o.name) })
        .collect()
}

/// Build one packet: header plus `frames` (stereo) as [`FORMAT`]; returns its length.
pub fn packet(out: &mut [u8; MAX_PACKET], name: [u8; proto::NAME_LEN], frame: u32, frames: &[f32]) -> usize {
    let samples = frames.len() / 2;
    let h =
        AudioHeader { sr_index: proto::sr_index(RATE).unwrap_or(3), samples, channels: 2, format: FORMAT, name, frame };
    proto::write_header(&mut out[..], &h);
    HEADER_LEN + proto::encode(frames, 2, FORMAT, &mut out[HEADER_LEN..])
}

fn run(sock: &UdpSocket, player: &Mutex<Player>, dests: &Mutex<Vec<Dest>>, stop: &AtomicBool, stats: &Stats) {
    let period = Duration::from_nanos(PACKET_FRAMES as u64 * 1_000_000_000 / RATE as u64);
    let mut outs: Vec<Vec<f32>> = Vec::new();
    let mut buf = [0u8; MAX_PACKET];
    let mut counters: Vec<u32> = Vec::new();
    let mut start = Instant::now();
    let mut n: u32 = 0;
    while !stop.load(Ordering::Relaxed) {
        let due = start + period * n;
        let now = Instant::now();
        if due > now {
            std::thread::sleep(due - now);
        } else if now - due > Duration::from_millis(200) {
            // Asleep (suspend, a stalled machine): start the clock again
            // instead of sending a burst.
            start = now;
            n = 0;
        }
        let d = dests.lock().unwrap_or_else(|e| e.into_inner()).clone();
        outs.resize_with(d.len(), Vec::new);
        counters.resize(d.len(), 0);
        player.lock().unwrap_or_else(|e| e.into_inner()).render(PACKET_FRAMES, &mut outs);
        for ((dest, frames), count) in d.iter().zip(&outs).zip(&mut counters) {
            let len = packet(&mut buf, dest.name, *count, frames);
            *count = count.wrapping_add(1);
            match sock.send_to(&buf[..len], dest.to) {
                Ok(_) => stats.sent.fetch_add(1, Ordering::Relaxed),
                Err(_) => stats.errors.fetch_add(1, Ordering::Relaxed),
            };
        }
        n = n.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{Board, Pad};
    use crate::decode::{Clip, Via};
    use bananasplit_core::vban::proto::Packet;
    use std::net::Ipv4Addr;

    #[test]
    fn a_packet_parses_back_to_its_samples() {
        let frames: Vec<f32> = (0..2 * PACKET_FRAMES).map(|i| i as f32 / 1000.0 - 0.1).collect();
        let mut buf = [0u8; MAX_PACKET];
        let len = packet(&mut buf, proto::name_field("Soundboard"), 7, &frames);
        let Ok(Packet::Audio(h, data)) = proto::parse(&buf[..len]) else { panic!("not audio") };
        assert_eq!(h.sample_rate(), 48_000);
        assert_eq!((h.samples, h.channels, h.frame), (PACKET_FRAMES, 2, 7));
        assert!(proto::name_matches(h.name_bytes(), "soundboard"));
        let mut back = Vec::new();
        proto::decode_stereo(data, 2, h.format, &mut back);
        assert_eq!(back, frames);
        assert!(PACKET_FRAMES <= proto::max_samples(2, FORMAT));
    }

    #[test]
    fn the_thread_sends_a_pressed_pad_to_the_right_stream() {
        let rx = UdpSocket::bind("127.0.0.1:0").unwrap();
        rx.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let port = rx.local_addr().unwrap().port();
        let mut b = Board::default();
        b.outputs[0].host = Ipv4Addr::LOCALHOST;
        b.outputs[0].port = port;
        b.pads.push(Pad::for_file(std::path::Path::new("x.wav")));
        let player = Arc::new(Mutex::new(Player::new(&b)));
        {
            let mut p = player.lock().unwrap();
            p.set_clip(0, Some(Arc::new(Clip { frames: vec![0.25; 2 * 48_000], via: Via::Symphonia })));
        }
        let s = Sender::start(player.clone(), &b.outputs).unwrap();
        let mut buf = [0u8; MAX_PACKET];
        // Silence first.
        let n = rx.recv(&mut buf).unwrap();
        let Ok(Packet::Audio(h, data)) = proto::parse(&buf[..n]) else { panic!() };
        assert!(proto::name_matches(h.name_bytes(), "Soundboard"));
        let mut v = Vec::new();
        proto::decode_stereo(data, 2, h.format, &mut v);
        assert!(v.iter().all(|&x| x == 0.0));
        player.lock().unwrap().trigger(0);
        let mut heard = false;
        for _ in 0..200 {
            let n = rx.recv(&mut buf).unwrap();
            let Ok(Packet::Audio(_, data)) = proto::parse(&buf[..n]) else { panic!() };
            v.clear();
            proto::decode_stereo(data, 2, FORMAT, &mut v);
            if v.contains(&0.25) {
                heard = true;
                break;
            }
        }
        assert!(heard, "the pad's sound arrived");
        // The sender counts a packet after send_to returns, so the count can
        // lag the packet just received by a moment: wait up to a second.
        let t = std::time::Instant::now();
        while s.stats.sent.load(Ordering::Relaxed) < 2 && t.elapsed() < std::time::Duration::from_secs(1) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(s.stats.sent.load(Ordering::Relaxed) > 1);
        drop(s);
    }
}
