//! BananaSplit Soundboard: a grid of pads that play sound files into
//! BananaSplit over VBAN. A companion app: it runs on its own and needs
//! nothing from the mixer except an incoming VBAN stream on a strip.

pub mod app;
pub mod board;
pub mod bsapi;
pub mod decode;
/// The system's fonts (the window builds none in): the same file as the mixer's window.
#[path = "../../ui/src/fonts.rs"]
pub mod fonts;
pub mod look;
pub mod mix;
pub mod send;
pub mod trigger;
