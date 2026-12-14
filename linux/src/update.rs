//! The updater of this app: `bananasplit::update` (`core/src/update.rs`) does
//! the work, the same on every system. This file hands it what only the
//! app knows (its version, the program's file, whether a process runs).

use std::path::Path;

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
        is_flatpak: || crate::desktop::flatpak_id().is_some(),
        is_system_path: |p: &Path| crate::desktop::is_system_path(p),
        installed_program: crate::desktop::installed_program,
    });
}

fn alive(pid: u32) -> bool {
    // a zombie (exited, not yet reaped by its parent) is gone
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| {
        s.rsplit_once(')').and_then(|(_, r)| r.trim_start().chars().next()).is_some_and(|c| c != 'Z' && c != 'X')
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use std::time::{Duration, Instant};

    #[test]
    fn a_zombie_is_not_waited_for() {
        assert!(alive(std::process::id()));
        let mut c = Command::new("sh").arg("-c").arg("exit 0").spawn().unwrap();
        let pid = c.id();
        let t0 = Instant::now();
        while alive(pid) && t0.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!alive(pid), "exited, not yet reaped");
        c.wait().unwrap();
        assert!(!alive(pid));
    }
}
