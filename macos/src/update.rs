//! The updater of this app: `bananasplit::update` (`core/src/update.rs`) does
//! the work, the same on every system. This file hands it what only the
//! app knows (its version, the program's file, whether a process runs).

pub use bananasplit::update::*;

/// This app's version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Hand the updater what it needs of this app. Call once, first thing in `main`.
pub fn register() {
    init(Host {
        version: VERSION,
        before_spawn: crate::sys::cloexec_all,
        program_path: crate::desktop::program_path,
        process_alive: crate::sys::process_exists,
        stdin_is_tty: crate::sys::stdin_is_tty,
        // the macOS app does not install itself (`method` says so): nothing below is asked
        is_flatpak: || false,
        is_system_path: |_| false,
        installed_program: || None,
    });
}
