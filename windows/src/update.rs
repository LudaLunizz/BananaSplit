//! The updater of this app: `bananasplit::update` (`core/src/update.rs`) does
//! the work, the same on every system. This file hands it what only the
//! app knows (its version, the program's file, whether a process runs).

use crate::win::ffi::{CloseHandle, OpenProcess, WaitForSingleObject};

pub use bananasplit::update::*;

/// This app's version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Hand the updater what it needs of this app. Call once, first thing in `main`.
pub fn register() {
    init(Host {
        version: VERSION,
        before_spawn: crate::sys::cloexec_all,
        program_path: crate::desktop::program_path,
        process_alive: alive,
        stdin_is_tty: crate::sys::stdin_is_tty,
        // Linux only
        is_flatpak: || false,
        is_system_path: |_| false,
        installed_program: || None,
    });
}

fn alive(pid: u32) -> bool {
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const WAIT_TIMEOUT: u32 = 0x102;
    // SAFETY: a handle we open and close; a zero wait only asks.
    unsafe {
        let h = OpenProcess(SYNCHRONIZE, 0, pid);
        if h.is_null() {
            return false;
        }
        let running = WaitForSingleObject(h, 0) == WAIT_TIMEOUT;
        CloseHandle(h);
        running
    }
}
