//! BananaSplit's mixer core, shared by the Linux, Windows and macOS apps.
//!
//! Everything that touches audio samples (`engine`, the 6-band `eq` on
//! every strip and bus, the gate and compressor (`dynamics`) on every strip,
//! the hum remover and noise suppressor (`cleanup`, with the copy of RNNoise
//! in `rnnoise`) in front of them, the hand-over of a strip's plug-in
//! effect to the audio thread (`insert`), the brickwall `limiter` at the end of every
//! bus, the `recorder` that captures them to MP3 or WAV, its own `mp3` encoder and
//! decoder, the `player` that plays recordings back, `ring`, which carries
//! audio between devices' clocks and rates on Windows and macOS, and `vban`,
//! network audio compatible with Voicemeeter), everything that touches
//! persistent state (`config`, `scenes`), the terminal view (`tui`) and the
//! updater (`release`: release list, checksums, signatures, versions; `update`:
//! download, check and install, with the app handing over its few system
//! calls) is plain, dependency-free Rust that can be
//! unit-tested without an audio device. The touch deck page (`deck.html`,
//! [`DECK_PAGE`]) is kept here too: it is the same on every platform.
//!
//! Each platform crate (`linux/`, `windows/`, `macos/`) re-exports these
//! modules from its own library, so its code keeps using
//! `bananasplit::engine::...`, and adds the audio backend, the virtual
//! cables, the GUI and the updater's `Host`. The few differences between the systems
//! (where the config folder is, how `~` expands, the wording of the
//! `connect =` hints) are `cfg(target_os)` branches here.

pub mod cleanup;
pub mod clock;
pub mod config;
pub mod dynamics;
pub mod engine;
pub mod eq;
pub mod error;
pub mod insert;
pub mod limiter;
pub mod mp3;
pub mod passion;
pub mod player;
pub mod recorder;
pub mod release;
pub mod ring;
pub mod rnnoise;
pub mod scenes;
#[doc(hidden)]
pub mod scratch;
pub mod tui;
pub mod update;
mod util;
pub mod vban;

/// The touch deck at `/deck`: the everyday controls (faders, mute, solo,
/// routes, record) sized for a small touchscreen, on the same API as the
/// main page. The same page on every platform; the shared GUI layer (`gui/`)
/// serves it with the theme filled in.
pub const DECK_PAGE: &str = include_str!("deck.html");
