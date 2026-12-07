//! The lifecycle BananaSplit relies on: the engine starts without a window,
//! answers its private remote, and stops when the pipe from its parent closes.
//!
//! Linux only: the test isolates itself with XDG_RUNTIME_DIR/XDG_CONFIG_HOME.
#![cfg(target_os = "linux")]

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn wait_until(mut what: impl FnMut() -> bool, limit: Duration) -> bool {
    let start = Instant::now();
    while start.elapsed() < limit {
        if what() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

#[test]
fn headless_engine_starts_answers_and_stops_with_its_parent_pipe() {
    let scratch = bananasplit_core::scratch::Scratch::new("sb-headless");
    let run = scratch.join("run");
    let config = scratch.join("config");
    std::fs::create_dir_all(&run).unwrap();
    std::fs::create_dir_all(&config).unwrap();
    let note = run.join("bananasplit").join("soundboard.remote");
    fn env(c: &mut Command, run: &std::path::Path, config: &std::path::Path) {
        c.env("XDG_RUNTIME_DIR", run).env("XDG_CONFIG_HOME", config).env("BANANASPLIT_HEADLESS_STDIN", "1");
    }
    let mut child = {
        let mut c = Command::new(env!("CARGO_BIN_EXE_bananasplit-soundboard"));
        c.arg("--headless").stdin(Stdio::piped()).stdout(Stdio::null());
        env(&mut c, &run, &config);
        c.spawn().expect("start the headless soundboard")
    };
    assert!(wait_until(|| note.is_file(), Duration::from_secs(15)), "the engine left its remote note");
    // The private remote answers; --stop is the same path the panel uses.
    let mut stop = Command::new(env!("CARGO_BIN_EXE_bananasplit-soundboard"));
    stop.arg("--stop");
    env(&mut stop, &run, &config);
    let answer = stop.output().expect("run --stop");
    assert!(answer.status.success(), "{}", String::from_utf8_lossy(&answer.stderr));
    // Closing the parent's pipe is the shutdown signal.
    drop(child.stdin.take());
    let exited = wait_until(|| child.try_wait().ok().flatten().is_some(), Duration::from_secs(10));
    if !exited {
        let _ = child.kill();
        let _ = child.wait();
        panic!("the engine did not stop when its parent pipe closed");
    }
    assert!(child.try_wait().unwrap().unwrap().success());
    assert!(wait_until(|| !note.exists(), Duration::from_secs(2)), "the note went away with the engine");
}

fn spawn(run: &std::path::Path, config: &std::path::Path) -> std::process::Child {
    let mut c = Command::new(env!("CARGO_BIN_EXE_bananasplit-soundboard"));
    c.arg("--headless").stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
    c.env("XDG_RUNTIME_DIR", run).env("XDG_CONFIG_HOME", config).env("BANANASPLIT_HEADLESS_STDIN", "1");
    c.spawn().expect("start the headless soundboard")
}

#[test]
fn an_exiting_engine_does_not_delete_another_instances_note() {
    let scratch = bananasplit_core::scratch::Scratch::new("sb-note-owner");
    let run = scratch.join("run");
    let config = scratch.join("config");
    std::fs::create_dir_all(&run).unwrap();
    std::fs::create_dir_all(&config).unwrap();
    let note = run.join("bananasplit").join("soundboard.remote");
    let mut child = spawn(&run, &config);
    assert!(wait_until(|| note.is_file(), Duration::from_secs(15)));
    // Another engine's note wins: on exit ours must leave it alone.
    let other = "12345 00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff\n";
    std::fs::write(&note, other).unwrap();
    drop(child.stdin.take());
    assert!(wait_until(|| child.try_wait().ok().flatten().is_some(), Duration::from_secs(10)));
    assert_eq!(std::fs::read_to_string(&note).unwrap(), other);
    std::fs::remove_file(&note).unwrap();
}

#[test]
fn a_second_engine_does_not_join_a_running_one() {
    let scratch = bananasplit_core::scratch::Scratch::new("sb-singleton");
    let run = scratch.join("run");
    let config = scratch.join("config");
    std::fs::create_dir_all(&run).unwrap();
    std::fs::create_dir_all(&config).unwrap();
    let note = run.join("bananasplit").join("soundboard.remote");
    let mut first = spawn(&run, &config);
    assert!(wait_until(|| note.is_file(), Duration::from_secs(15)));
    let mut second = spawn(&run, &config);
    assert!(wait_until(|| second.try_wait().ok().flatten().is_some(), Duration::from_secs(10)));
    assert!(!second.try_wait().unwrap().unwrap().success(), "the second engine exits");
    drop(first.stdin.take());
    assert!(wait_until(|| first.try_wait().ok().flatten().is_some(), Duration::from_secs(10)));
    assert!(first.try_wait().unwrap().unwrap().success());
}
