//! Control the existing companion over its private loopback protocol. The
//! mixer does not load clips, decode audio, or alter the recorder or VBAN.
//!
//! In integrated mode the companion runs headless, started here and kept
//! alive by the pipe its parent holds open. A standalone companion that is
//! already running is used as it is. One engine, one window.
use super::{ApiError, Form, json, token};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

const MAX_REPLY: u64 = 64 * 1024;
/// How long a spawned companion has to leave its runtime note.
const START_TIMEOUT: Duration = Duration::from_millis(3000);

struct Managed {
    child: Child,
    _stdin: Option<ChildStdin>,
}

static MANAGED: Mutex<Option<Managed>> = Mutex::new(None);
static SPAWNING: Mutex<()> = Mutex::new(());
static AUTO: AtomicBool = AtomicBool::new(false);
static LAST_ERROR: Mutex<Option<String>> = Mutex::new(None);
/// The mixer's JACK client name, passed to the engine so "Set up in
/// BananaSplit" reads this mixer's note and token, not the default name.
static MIXER_CLIENT: Mutex<Option<String>> = Mutex::new(None);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn revision(form: &Form) -> Result<&str, ApiError> {
    let r = form.req("revision")?;
    if r.len() != 16 || !r.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("bad board revision".into());
    }
    Ok(r)
}

/// JSON that can travel in one line of the companion's protocol.
fn json_body(form: &Form, key: &str) -> Result<String, ApiError> {
    let raw = form.req(key)?;
    if raw.len() > 60_000 || raw.chars().any(char::is_control) {
        return Err("bad settings".into());
    }
    json::parse(raw).map_err(ApiError::from)?;
    Ok(raw.to_string())
}

fn request(form: &Form) -> Result<String, ApiError> {
    let op = form.req("op")?;
    match op {
        "panel" => {
            let bank: usize = form.req("bank")?.parse().map_err(|_| "bad bank")?;
            Ok(format!("panel {bank}"))
        }
        "pad" | "rename" | "assign" => {
            let pad: usize = form.req("number")?.parse().map_err(|_| "bad pad")?;
            if pad == 0 {
                return Err("bad pad".into());
            }
            let revision = revision(form)?;
            if op != "pad" {
                let name = form.req("name")?.trim();
                if name.is_empty() || name.chars().count() > 120 || name.chars().any(char::is_control) {
                    return Err("pad names must be 1–120 characters".into());
                }
                let mut cmd = if op == "assign" {
                    let id = form.req("id")?;
                    if !token::valid(id) {
                        return Err("bad sound selection".into());
                    }
                    format!("assign {pad} {revision} {id} ")
                } else {
                    format!("rename {pad} {revision} ")
                };
                super::jstr(&mut cmd, name);
                Ok(cmd)
            } else {
                Ok(format!("pad {pad} {revision}"))
            }
        }
        "save" => {
            let number: usize = form.req("number")?.parse().map_err(|_| "bad pad")?;
            let revision = revision(form)?;
            let settings = json_body(form, "json")?;
            Ok(format!("save {number} {revision} {settings}"))
        }
        "delete" => {
            let number: usize = form.req("number")?.parse().map_err(|_| "bad pad")?;
            if number == 0 {
                return Err("bad pad".into());
            }
            Ok(format!("delete {number} {}", revision(form)?))
        }
        "master" => {
            let db: f32 = form.req("db")?.parse().map_err(|_| "bad level")?;
            if !db.is_finite() {
                return Err("bad level".into());
            }
            Ok(format!("master {db}"))
        }
        "columns" => {
            let columns: usize = form.req("value")?.parse().map_err(|_| "bad columns")?;
            if !(1..=12).contains(&columns) {
                return Err("columns must be 1 to 12".into());
            }
            Ok(format!("columns {columns}"))
        }
        "outputs" => Ok(format!("outputs {}", json_body(form, "json")?)),
        "choose" => {
            let kind = form.get("kind").unwrap_or("file");
            if !matches!(kind, "file" | "files" | "folder") {
                return Err("bad picker kind".into());
            }
            Ok(format!("choose {kind}"))
        }
        "pickstatus" => {
            let id = form.req("id")?;
            if !token::valid(id) {
                return Err("bad sound selection".into());
            }
            Ok(format!("pickstatus {id}"))
        }
        "learn" => {
            let number: usize = form.req("number")?.parse().map_err(|_| "bad pad")?;
            if number == 0 {
                return Err("bad pad".into());
            }
            Ok(format!("learn {number}"))
        }
        "learncancel" => Ok("learncancel".into()),
        "learnstatus" => Ok("learnstatus".into()),
        "stop" => Ok("stop".into()),
        "rescan" => Ok("rescan".into()),
        "setup" => Ok("setup".into()),
        "settings" => Ok("settings".into()),
        _ => Err("unknown soundboard operation".into()),
    }
}

/// The command's answer is JSON, not just `ok`.
fn returns_json(cmd: &str) -> bool {
    [
        "panel ",
        "choose",
        "pickstatus ",
        "settings",
        "save ",
        "delete ",
        "learnstatus",
        "outputs ",
        "master ",
        "columns ",
        "rescan",
        "setup",
    ]
    .iter()
    .any(|p| cmd.starts_with(p))
}

fn unavailable() -> ApiError {
    if let Some(e) = lock(&LAST_ERROR).as_deref() {
        return ApiError::new(503, e.to_string());
    }
    ApiError::new(
        503,
        "The integrated soundboard engine is not running. Install BananaSplit Soundboard, or set BANANASPLIT_SOUNDBOARD to its program.",
    )
}

fn note_path() -> Option<PathBuf> {
    crate::gui_platform::port_dir().map(|d| d.join("bananasplit").join("soundboard.remote"))
}

fn note_address(note: &Path) -> Result<(SocketAddr, String), ApiError> {
    let text = std::fs::read_to_string(note).map_err(|_| unavailable())?;
    let (port, key) = text.trim().split_once(' ').ok_or_else(unavailable)?;
    let port: u16 = port.parse().map_err(|_| unavailable())?;
    if !token::valid(key) {
        return Err(unavailable());
    }
    Ok((SocketAddr::from((Ipv4Addr::LOCALHOST, port)), key.to_string()))
}

fn exchange(note: &Path, cmd: &str) -> Result<String, ApiError> {
    let (addr, key) = note_address(note)?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(500)).map_err(|_| unavailable())?;
    if !super::peer_allowed(&stream) {
        return Err(unavailable());
    }
    stream.set_read_timeout(Some(Duration::from_secs(1))).map_err(|_| unavailable())?;
    stream.set_write_timeout(Some(Duration::from_secs(1))).map_err(|_| unavailable())?;
    stream.write_all(format!("{key} {cmd}\n").as_bytes()).map_err(|_| unavailable())?;
    let mut answer = String::new();
    BufReader::new(stream.take(MAX_REPLY)).read_line(&mut answer).map_err(|_| unavailable())?;
    if !answer.ends_with('\n') {
        return Err(unavailable());
    }
    let answer = answer.trim();
    if answer == "ok" {
        return Ok(r#"{"ok":true}"#.into());
    }
    if let Some(message) = answer.strip_prefix("error: ") {
        return Err(if message == "unknown command" { unavailable() } else { ApiError::new(400, message) });
    }
    if returns_json(cmd) && json::parse(answer).is_ok() {
        return Ok(answer.into());
    }
    Err(unavailable())
}

fn alive(note: &Path) -> bool {
    exchange(note, "ping").is_ok()
}

/// The companion program: the same folder as the mixer, then PATH. An
/// explicit `BANANASPLIT_SOUNDBOARD` wins for development and packaging.
fn program() -> Option<PathBuf> {
    program_in(
        std::env::var_os("BANANASPLIT_SOUNDBOARD").map(PathBuf::from),
        std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)),
        std::env::var_os("PATH"),
    )
}

fn program_in(
    explicit: Option<PathBuf>,
    exe_dir: Option<PathBuf>,
    path: Option<std::ffi::OsString>,
) -> Option<PathBuf> {
    let name = format!("bananasplit-soundboard{}", std::env::consts::EXE_SUFFIX);
    if let Some(p) = explicit.filter(|p| p.is_file()) {
        return Some(p);
    }
    if let Some(p) = exe_dir.map(|d| d.join(&name)).filter(|p| p.is_file()) {
        return Some(p);
    }
    path.and_then(|paths| std::env::split_paths(&paths).map(|d| d.join(&name)).find(|p| p.is_file()))
}

/// Enable integrated mode for this mixer. The engine itself starts on the
/// first `/api/soundboard` request, so a mixer where the panel is never used
/// pays no soundboard process cost. A running standalone companion is used.
///
/// Trade-off: MIDI bindings and global shortcuts in the board are listened
/// for after the panel has been opened once in this session (or when a
/// standalone companion is already running). Those threads live in the
/// engine, not the mixer.
pub(crate) fn start_managed(client: &str) {
    AUTO.store(true, Ordering::SeqCst);
    *lock(&MIXER_CLIENT) = Some(client.to_string());
}

pub(crate) fn ensure_running() -> bool {
    let Some(note) = note_path() else { return false };
    ensure_running_at(&note, program(), AUTO.load(Ordering::SeqCst))
}

fn ensure_running_at(note: &Path, program: Option<PathBuf>, auto: bool) -> bool {
    if alive(note) {
        lock(&LAST_ERROR).take();
        return true;
    }
    if !auto {
        return false;
    }
    let _one = lock(&SPAWNING);
    if alive(note) {
        return true;
    }
    {
        let mut managed = lock(&MANAGED);
        if let Some(m) = managed.as_mut() {
            match m.child.try_wait() {
                Ok(Some(_)) => {
                    *managed = None;
                }
                Ok(None) => {
                    // Still starting: wait below.
                }
                Err(_) => *managed = None,
            }
        }
        if managed.is_none() {
            let Some(program) = program else {
                lock(&LAST_ERROR).replace(
                    "BananaSplit Soundboard was not found. Install it, or set BANANASPLIT_SOUNDBOARD to the program."
                        .into(),
                );
                return false;
            };
            let mut spawn = Command::new(&program);
            spawn.arg("--headless").env("BANANASPLIT_HEADLESS_STDIN", "1");
            if let Some(client) = lock(&MIXER_CLIENT).as_deref() {
                spawn.env("BANANASPLIT_MIXER_CLIENT", client);
            }
            let spawned = spawn.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::inherit()).spawn();
            match spawned {
                Ok(mut child) => {
                    let stdin = child.stdin.take();
                    *managed = Some(Managed { child, _stdin: stdin });
                    lock(&LAST_ERROR).take();
                }
                Err(e) => {
                    lock(&LAST_ERROR).replace(format!("Could not start {}: {e}", program.display()));
                    return false;
                }
            }
        }
    }
    let deadline = std::time::Instant::now() + START_TIMEOUT;
    while std::time::Instant::now() < deadline {
        if alive(note) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    lock(&LAST_ERROR).replace("The soundboard engine did not start within 3 seconds.".into());
    false
}

/// Stop the engine this mixer started. A standalone companion is never
/// touched: only the child whose pipe we hold is ours.
pub(crate) fn shutdown() {
    if let Some(note) = note_path() {
        shutdown_at(&note);
    }
}

fn shutdown_at(note: &Path) {
    let mut managed = lock(&MANAGED);
    let Some(m) = managed.as_mut() else { return };
    if m.child.try_wait().ok().flatten().is_none() {
        let _ = exchange(note, "quit");
    }
    m._stdin.take();
    let deadline = std::time::Instant::now() + Duration::from_millis(600);
    while std::time::Instant::now() < deadline {
        if m.child.try_wait().ok().flatten().is_some() {
            *managed = None;
            return;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let _ = m.child.kill();
    let _ = m.child.wait();
    *managed = None;
}

pub(super) fn command(form: &Form) -> Result<String, ApiError> {
    let cmd = request(form)?;
    let note = note_path().ok_or_else(unavailable)?;
    match exchange(&note, &cmd) {
        Ok(reply) => Ok(reply),
        Err(e) if e.status != 503 => Err(e),
        Err(_) if !ensure_running() => Err(unavailable()),
        Err(_) => exchange(&note, &cmd),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_typed_commands_are_forwarded() {
        let r = |s| request(&Form::parse(s).unwrap());
        assert_eq!(r("op=panel&bank=1").unwrap(), "panel 1");
        assert_eq!(r("op=pad&number=12&revision=0123456789abcdef").unwrap(), "pad 12 0123456789abcdef");
        assert_eq!(r("op=stop").unwrap(), "stop");
        assert_eq!(
            r("op=rename&number=1&revision=0123456789abcdef&name=Fart+1").unwrap(),
            "rename 1 0123456789abcdef \"Fart 1\""
        );
        assert!(
            r("op=rename&number=1&revision=0123456789abcdef&name=%0Astop").is_ok(),
            "leading whitespace is trimmed"
        );
        assert!(r("op=rename&number=1&revision=0123456789abcdef&name=x%0Astop").is_err());
        assert!(r("op=rename&number=1&revision=0123456789abcdef&name=").is_err());
        assert_eq!(
            r("op=save&number=0&revision=0123456789abcdef&json=%7B%22slot%22%3A1%7D").unwrap(),
            "save 0 0123456789abcdef {\"slot\":1}"
        );
        assert_eq!(r("op=delete&number=2&revision=0123456789abcdef").unwrap(), "delete 2 0123456789abcdef");
        assert_eq!(r("op=master&db=-3.5").unwrap(), "master -3.5");
        assert_eq!(r("op=columns&value=4").unwrap(), "columns 4");
        assert_eq!(r("op=choose&kind=folder").unwrap(), "choose folder");
        assert_eq!(r("op=learn&number=3").unwrap(), "learn 3");
        assert_eq!(r("op=settings").unwrap(), "settings");
        for bad in [
            "op=pad&number=0",
            "op=pad&number=1%0Astop",
            "op=panel&bank=-1",
            "op=exec",
            "op=pad",
            "op=save&number=1&revision=0123456789abcdef&json=%7B%22slot%22%3A1%7D%0Astop",
            "op=save&number=1&revision=bad&json=%7B%7D",
            "op=master&db=NaN",
            "op=columns&value=13",
            "op=choose&kind=everything",
            "op=outputs&json=%5B",
        ] {
            assert!(r(bad).is_err(), "{bad}");
        }
        assert!(returns_json("settings"));
        assert!(returns_json("save 1 0123456789abcdef {}"));
        assert!(returns_json("master -3"));
        assert!(returns_json("columns 4"));
        assert!(returns_json("setup"));
        assert!(!returns_json("stop"));
    }

    #[test]
    fn the_program_is_found_outside_the_current_folder() {
        // An explicit setting is the packaging and development route.
        let dir = bananasplit_core::scratch::Scratch::new("gui-sb-program");
        let p = dir.join(format!("bananasplit-soundboard{}", std::env::consts::EXE_SUFFIX));
        std::fs::write(&p, b"#!/bin/sh\n").unwrap();
        assert_eq!(program_in(Some(p.clone()), None, None).as_deref(), Some(p.as_path()));
        let other = dir.join("not-a-program");
        assert_eq!(program_in(Some(other), Some(dir.path().to_path_buf()), None).as_deref(), Some(p.as_path()));
        assert_eq!(program_in(None, None, Some(dir.path().as_os_str().to_owned())).as_deref(), Some(p.as_path()));
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn the_managed_companion_starts_reuses_and_stops() {
        use std::os::unix::fs::PermissionsExt;
        use std::time::Instant;

        static LIFECYCLE: Mutex<()> = Mutex::new(());
        let _guard = lock(&LIFECYCLE);
        let dir = bananasplit_core::scratch::Scratch::new("gui-sb-lifecycle");
        let note = dir.join("soundboard.remote");
        let spawned = dir.join("spawned");
        let script = dir.join("stub.py");
        let token = "ab".repeat(32);
        std::fs::write(
            &script,
            format!(
                r#"import os, socket, sys, threading
note = {note:?}
spawned = {spawned:?}
token = {token:?}
s = socket.socket()
s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s.bind(("127.0.0.1", 0))
s.listen(8)
with open(note, "w") as f:
    f.write("%d %s\n" % (s.getsockname()[1], token))
os.chmod(note, 0o600)
with open(spawned, "a") as f:
    f.write("%d\n" % os.getpid())
def watch():
    sys.stdin.buffer.read()
    try: os.remove(note)
    except OSError: pass
    os._exit(0)
threading.Thread(target=watch, daemon=True).start()
while True:
    c, _ = s.accept()
    line = c.makefile("rb").readline().decode("utf-8", "replace").strip()
    cmd = line.split(" ", 1)[1] if " " in line else ""
    c.sendall(b"ok\n")
    c.close()
    if cmd == "quit":
        break
try: os.remove(note)
except OSError: pass
"#
            ),
        )
        .unwrap();
        let launcher = dir.join("stub");
        std::fs::write(&launcher, format!("#!/bin/sh\nexec python3 '{}' \"$@\"\n", script.display())).unwrap();
        std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o755)).unwrap();
        let wait = |path: &Path| {
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(5) {
                if path.is_file() {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            false
        };
        start_managed("lifecycle-test");
        assert!(lock(&MANAGED).is_none(), "enabling integrated mode alone does not spawn");
        assert!(ensure_running_at(&note, Some(launcher.clone()), true), "the stub started");
        assert_eq!(std::fs::read_to_string(&spawned).unwrap().lines().count(), 1);
        assert!(ensure_running_at(&note, Some(launcher.clone()), true), "the running engine is reused");
        assert_eq!(std::fs::read_to_string(&spawned).unwrap().lines().count(), 1, "no duplicate process");
        shutdown_at(&note);
        assert!(!note.exists(), "shutdown removed the note");
        assert!(!alive(&note));
        assert!(!ensure_running_at(&note, Some(dir.join("does-not-exist")), true), "a missing program is reported");
        let mut manual = Command::new(&launcher)
            .arg("--headless")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        assert!(wait(&note), "the standalone stub started");
        assert!(ensure_running_at(&note, Some(dir.join("does-not-exist")), true), "a standalone engine is reused");
        assert_eq!(std::fs::read_to_string(&spawned).unwrap().lines().count(), 2, "no managed duplicate");
        assert_eq!(exchange(&note, "quit").unwrap(), r#"{"ok":true}"#);
        drop(manual.stdin.take());
        let _ = manual.wait();
        assert!(!note.exists(), "the standalone stub removed its note");
    }
}
