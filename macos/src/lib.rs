//! BananaSplit — an 8-strip / 8-bus virtual audio mixer for macOS.
//!
//! The mixer itself (engine, EQ, dynamics, recorder, release, player, MP3, VBAN,
//! scenes, config and the terminal view) is the shared, dependency-free
//! `bananasplit-core` crate in `../core`, re-exported here so every path
//! stays `bananasplit::engine::...`. The binary (`main.rs`) adds
//! the Core Audio backend, virtual cable handling, the app (`--gui`) and the updater.

pub use bananasplit_core::{
    DECK_PAGE, clock, config, dynamics, engine, eq, limiter, mp3, passion, player, recorder, release, ring, scenes,
    tui, update, vban,
};

/// The Core Audio backend's decisions as plain functions (tested on every
/// platform).
pub mod pure;
