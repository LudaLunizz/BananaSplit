//! Windows console: Ctrl-C and window-close handling, and borrowing the
//! console of the terminal BananaSplit was run from.

use super::ffi::*;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

/// Set by Ctrl-C / Ctrl-Break / closing the window (and by `q` in the UI).
pub static QUIT: AtomicBool = AtomicBool::new(false);
/// Set once `main` has saved and released the audio devices.
pub static CLEAN_EXIT: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn on_ctrl(kind: u32) -> BOOL {
    QUIT.store(true, SeqCst);
    if matches!(kind, CTRL_CLOSE_EVENT | CTRL_LOGOFF_EVENT | CTRL_SHUTDOWN_EVENT) {
        // Windows kills the process as soon as this handler returns, so
        // give the main loop (which polls every ~33 ms) time to save the
        // config and stop the devices. Windows allows up to 5 s.
        for _ in 0..90 {
            if CLEAN_EXIT.load(SeqCst) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
    1 // handled
}

/// Catch Ctrl+C, closing the console, logging off and shutting down, so
/// the mixer saves and quits cleanly instead of being killed.
pub fn install_signal_handlers() {
    // SAFETY: `on_ctrl` is a `extern "system"` HandlerRoutine that lives for the whole program.
    unsafe { SetConsoleCtrlHandler(Some(on_ctrl), 1) };
}

fn handle(which: u32) -> HANDLE {
    // SAFETY: GetStdHandle takes a plain constant; the handle is only passed to console calls.
    unsafe { GetStdHandle(which) }
}

/// Are input and output both a console window (so the terminal view can run)?
pub fn stdin_is_tty() -> bool {
    let mut m = 0u32;
    // SAFETY: `m` is a local u32 out-pointer; a non-console handle just makes GetConsoleMode fail.
    unsafe {
        GetConsoleMode(handle(STD_INPUT_HANDLE), &mut m) != 0 && GetConsoleMode(handle(STD_OUTPUT_HANDLE), &mut m) != 0
    }
}

/// Is this the only process in its console? Then Windows opened that
/// console window for it (a double-click, a shortcut, the autostart entry);
/// it is not running in somebody's terminal (cmd, PowerShell).
fn owns_console() -> bool {
    let mut pids = [0u32; 4];
    // SAFETY: the buffer holds `pids.len()` process ids.
    unsafe { GetConsoleProcessList(pids.as_mut_ptr(), pids.len() as u32) == 1 }
}

/// When BananaSplit was started by double-clicking it, its console window
/// closes the moment it exits, so an error message would flash by unread.
/// Keep the window open until a key is pressed in that case.
pub fn pause_on_error() {
    if owns_console() {
        eprintln!("\nPress Enter to close this window.");
        let mut s = String::new();
        let _ = std::io::stdin().read_line(&mut s);
    }
}

/// Set once BananaSplit borrowed the console of the terminal it was run from.
static ATTACHED: AtomicBool = AtomicBool::new(false);

/// A standard handle that goes somewhere: a console, a file or a pipe.
fn usable(which: u32) -> bool {
    // SAFETY: plain Win32 calls on this process's standard handles.
    unsafe {
        let h = GetStdHandle(which);
        !h.is_null() && h != INVALID_HANDLE_VALUE && GetFileType(h) != FILE_TYPE_UNKNOWN
    }
}

/// BananaSplit is a Windows (GUI) program, so Windows gives it no console
/// window. Run from a terminal (cmd, PowerShell) for a command-line option
/// (`--help`, `--list-devices`, `--headless` …), it borrows that terminal's
/// console for what it prints and for Ctrl-C. Output that is already
/// redirected (to a file or a pipe) stays where it goes. True if it is
/// now attached to a console.
pub fn attach_parent() -> bool {
    if usable(STD_OUTPUT_HANDLE) && usable(STD_ERROR_HANDLE) {
        return false;
    }
    // SAFETY: plain Win32 calls; the handles opened here live as long as
    // the process (they are its standard handles from now on).
    unsafe {
        if AttachConsole(ATTACH_PARENT_PROCESS) == 0 {
            return false;
        }
        for (which, name) in
            [(STD_INPUT_HANDLE, "CONIN$"), (STD_OUTPUT_HANDLE, "CONOUT$"), (STD_ERROR_HANDLE, "CONOUT$")]
        {
            if usable(which) {
                continue;
            }
            let n = wide(name);
            let h = CreateFileW(
                n.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null_mut(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            );
            if h != INVALID_HANDLE_VALUE {
                SetStdHandle(which, h);
            }
        }
    }
    ATTACHED.store(true, SeqCst);
    // The terminal printed its prompt already (it does not wait for a
    // Windows program): start on a line of our own.
    eprintln!();
    true
}

/// Is there someone to read what BananaSplit prints? (It borrowed a
/// terminal's console, or its output is redirected.) If not, an error that
/// stops it is shown in a dialog.
pub fn has_output() -> bool {
    ATTACHED.load(SeqCst) || usable(STD_ERROR_HANDLE)
}
