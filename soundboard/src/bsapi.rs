//! "Set up in BananaSplit": turns on VBAN in the running mixer and points one
//! incoming stream per output at its strip, through the mixer's own API on
//! 127.0.0.1 (the same calls as its window). Those calls need the token
//! BananaSplit leaves in a file for this user.

use crate::board::Output;
use serde_json::Value;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::Duration;

/// BananaSplit's API port when no port note is found.
pub const DEFAULT_PORT: u16 = 8790;
/// Incoming streams BananaSplit has.
pub const SLOTS: usize = 8;

/// The mixer's note/token name: the integrated panel passes its JACK client
/// name; a standalone soundboard uses BananaSplit's default.
fn mixer_name() -> String {
    mixer_name_from(std::env::var("BANANASPLIT_MIXER_CLIENT").ok().as_deref())
}

fn mixer_name_from(given: Option<&str>) -> String {
    let name = given.map(str::trim).filter(|n| !n.is_empty()).unwrap_or("BananaSplit");
    name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect()
}

/// Where BananaSplit leaves its port note and token.
fn note_dir() -> PathBuf {
    #[cfg(not(any(windows, target_os = "macos")))]
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")));
    #[cfg(windows)]
    let base = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()).map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library").join("Caches"));
    base.unwrap_or_else(std::env::temp_dir).join("bananasplit")
}

/// The running mixer's port and token.
#[derive(Clone)]
pub struct Mixer {
    port: u16,
    token: String,
}

impl std::fmt::Debug for Mixer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Mixer").field("port", &self.port).field("token", &"<hidden>").finish()
    }
}

impl Mixer {
    /// Find the running BananaSplit.
    ///
    /// # Errors
    /// Its token file is missing (it is not running).
    pub fn find() -> Result<Mixer, String> {
        let dir = note_dir();
        let client = mixer_name();
        let port = match std::fs::read_to_string(dir.join(format!("{client}.port"))) {
            Ok(t) => t.trim().parse().unwrap_or_else(|e| {
                eprintln!("bananasplit-soundboard: BananaSplit's port file is damaged: {e}");
                DEFAULT_PORT
            }),
            Err(e) => {
                if e.kind() != std::io::ErrorKind::NotFound {
                    eprintln!("bananasplit-soundboard: cannot read BananaSplit's port file: {e}");
                }
                DEFAULT_PORT
            }
        };
        let token = std::fs::read_to_string(dir.join(format!("{client}.token")))
            .map_err(|_| "BananaSplit is not running (no token file)".to_string())?
            .trim()
            .to_string();
        Ok(Mixer { port, token })
    }

    fn request(&self, method: &str, path: &str, body: &str) -> Result<String, String> {
        let mut s = TcpStream::connect_timeout(&([127, 0, 0, 1], self.port).into(), Duration::from_secs(2))
            // lint-allow(flattened-error): the String is the API's error type and shown to the user
            .map_err(|e| format!("cannot reach BananaSplit on port {}: {e}", self.port))?;
        let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
        let req = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nX-BananaSplit: 1\r\nX-BananaSplit-Token: {}\r\n\
             Content-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            self.port,
            self.token,
            body.len()
        );
        // lint-allow(flattened-error): the String is the API's error type and shown to the user
        s.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
        let mut resp = Vec::new();
        // lint-allow(flattened-error): the String is the API's error type and shown to the user
        s.read_to_end(&mut resp).map_err(|e| e.to_string())?;
        let resp = String::from_utf8_lossy(&resp);
        let (head, body) = resp.split_once("\r\n\r\n").unwrap_or((&resp, ""));
        let status: u16 = head.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
        let body = if head.to_ascii_lowercase().contains("transfer-encoding: chunked") {
            dechunk(body)
        } else {
            body.to_string()
        };
        if status == 200 { Ok(body) } else { Err(format!("BananaSplit answered {status}: {}", body.trim())) }
    }

    fn cmd(&self, fields: &[(&str, &str)]) -> Result<(), String> {
        let body = fields.iter().map(|(k, v)| format!("{k}={}", form(v))).collect::<Vec<_>>().join("&");
        self.request("POST", "/api/cmd", &body).map(|_| ())
    }

    /// The mixer's VBAN state (`vban` in `/api/state`) and its strip names.
    ///
    /// # Errors
    /// The mixer cannot be reached or answers something else.
    pub fn vban_state(&self) -> Result<(Value, Vec<String>), String> {
        let text = self.request("GET", "/api/state", "")?;
        // lint-allow(flattened-error): the String is the API's error type and shown to the user
        let v: Value = serde_json::from_str(&text).map_err(|e| format!("BananaSplit's state: {e}"))?;
        let names = v["ch"]
            .as_array()
            .map(|a| a.iter().take(6).map(|c| c["name"].as_str().unwrap_or("").to_string()).collect())
            .unwrap_or_default();
        Ok((v["vban"].clone(), names))
    }

    /// The mixer's look and theme (`app.look`, `app.theme` in `/api/state`), e.g. `("classic", "dark")`.
    ///
    /// # Errors
    /// The mixer cannot be reached or answers something else.
    pub fn look(&self) -> Result<(String, String), String> {
        let text = self.request("GET", "/api/state", "")?;
        // lint-allow(flattened-error): the String is the API's error type
        let v: Value = serde_json::from_str(&text).map_err(|e| format!("BananaSplit's state: {e}"))?;
        let app = |k: &str| v["app"][k].as_str().unwrap_or("").to_string();
        Ok((app("look"), app("theme")))
    }

    /// Turn VBAN on and set one incoming stream per output (name, sender
    /// 127.0.0.1, strip, on). Returns a line per output saying what was done.
    ///
    /// # Errors
    /// The mixer cannot be reached, refuses, or has no free stream left.
    pub fn set_up(&self, outputs: &[Output]) -> Result<Vec<String>, String> {
        let (vban, strips) = self.vban_state()?;
        let slots = plan(&vban, outputs)?;
        if vban["on"].as_bool() != Some(true) {
            self.cmd(&[("op", "vban"), ("v", "1")])?;
        }
        let mut done = Vec::new();
        for (o, slot) in outputs.iter().zip(slots) {
            let strip = o.strip.to_string();
            let slot_s = slot.to_string();
            self.cmd(&[
                ("op", "vbanin"),
                ("slot", &slot_s),
                ("name", &o.name),
                ("from", "127.0.0.1"),
                ("strip", &strip),
                ("on", "1"),
            ])?;
            let sname = strips.get(o.strip as usize - 1).map(|s| format!(" ({s})")).unwrap_or_default();
            done.push(format!("{} → incoming stream {} → strip {}{sname}", o.name, slot + 1, o.strip));
        }
        Ok(done)
    }
}

/// Which incoming stream each output takes: the one that already has its
/// name, else the first one that is off and not taken.
///
/// # Errors
/// Not enough free streams.
pub fn plan(vban: &Value, outputs: &[Output]) -> Result<Vec<usize>, String> {
    let ins: Vec<&Value> = vban["in"].as_array().map(|a| a.iter().collect()).unwrap_or_default();
    let n = ins.len().min(SLOTS);
    let mut taken = vec![false; n];
    let mut slots = vec![None; outputs.len()];
    for (i, o) in outputs.iter().enumerate() {
        if let Some(s) =
            (0..n).find(|&s| !taken[s] && ins[s]["name"].as_str().is_some_and(|x| x.eq_ignore_ascii_case(&o.name)))
        {
            taken[s] = true;
            slots[i] = Some(s);
        }
    }
    for slot in slots.iter_mut().filter(|s| s.is_none()) {
        let s = (0..n)
            .find(|&s| !taken[s] && ins[s]["on"].as_bool() != Some(true))
            .ok_or("BananaSplit has no free incoming VBAN stream left")?;
        taken[s] = true;
        *slot = Some(s);
    }
    Ok(slots.into_iter().flatten().collect())
}

/// Form-encode a value.
fn form(v: &str) -> String {
    v.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn dechunk(body: &str) -> String {
    let mut out = String::new();
    let mut rest = body;
    while let Some((size, tail)) = rest.split_once("\r\n") {
        // lint-allow(swallowed-error): a malformed chunk size ends the body, keeping what was read
        let Ok(n) = usize::from_str_radix(size.trim(), 16) else { break };
        if n == 0 || tail.len() < n {
            break;
        }
        out.push_str(&tail[..n]);
        rest = tail[n..].trim_start_matches("\r\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn vban(ins: &[(&str, bool)]) -> Value {
        json!({"on": true, "in": ins.iter().map(|(n, on)| json!({"name": n, "on": on})).collect::<Vec<_>>()})
    }

    #[test]
    fn outputs_keep_their_stream_or_take_a_free_one() {
        let v = vban(&[("Stream1", true), ("Stream2", false), ("soundboard", true), ("Stream4", false)]);
        let outs = [Output::local("Soundboard", 6), Output::local("Me", 5)];
        assert_eq!(plan(&v, &outs).unwrap(), vec![2, 1]);
        let full = vban(&[("A", true), ("B", true)]);
        assert!(plan(&full, &outs).is_err());
        assert_eq!(plan(&vban(&[("Me", true), ("x", false)]), &outs).unwrap(), vec![1, 0]);
    }

    #[test]
    fn the_mixer_name_is_sanitized_for_its_files() {
        assert_eq!(mixer_name_from(None), "BananaSplit");
        assert_eq!(mixer_name_from(Some("  ")), "BananaSplit");
        assert_eq!(mixer_name_from(Some("BananaSplit Demo/2")), "BananaSplit_Demo_2");
        assert_eq!(mixer_name_from(Some("BananaSplitDemo")), "BananaSplitDemo");
    }

    #[test]
    fn form_and_chunks() {
        assert_eq!(form("Sound board&1"), "Sound%20board%261");
        assert_eq!(dechunk("5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n"), "hello world");
    }

    /// A fake mixer: answers `/api/state` with `state`, records every POST body.
    fn fake(state: Value, requests: usize) -> (Mixer, std::thread::JoinHandle<Vec<String>>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let h = std::thread::spawn(move || {
            let mut posts = Vec::new();
            for _ in 0..requests {
                let (mut c, _) = l.accept().unwrap();
                let mut buf = vec![0u8; 8192];
                let mut got = 0;
                // Read until the body (Content-Length) is complete.
                loop {
                    let n = c.read(&mut buf[got..]).unwrap();
                    got += n;
                    let t = String::from_utf8_lossy(&buf[..got]).to_string();
                    if let Some((head, body)) = t.split_once("\r\n\r\n") {
                        let len: usize = head
                            .lines()
                            .find_map(|l| l.strip_prefix("Content-Length: "))
                            .and_then(|v| v.trim().parse().ok())
                            .unwrap_or(0);
                        if body.len() >= len {
                            assert!(head.contains("X-BananaSplit: 1"));
                            assert!(head.contains("X-BananaSplit-Token: tok"));
                            let answer = if head.starts_with("GET /api/state") {
                                state.to_string()
                            } else {
                                posts.push(body.to_string());
                                "ok".to_string()
                            };
                            let r = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{answer}", answer.len());
                            c.write_all(r.as_bytes()).unwrap();
                            break;
                        }
                    }
                    if n == 0 {
                        break;
                    }
                }
            }
            posts
        });
        (Mixer { port, token: "tok".into() }, h)
    }

    #[test]
    fn the_look_is_read_from_the_state() {
        let (m, h) = fake(json!({"app": {"look": "console", "theme": "light"}}), 1);
        assert_eq!(m.look().unwrap(), ("console".to_string(), "light".to_string()));
        h.join().unwrap();
    }

    #[test]
    fn the_token_stays_out_of_debug_output() {
        let m = Mixer { port: 8790, token: "s3cret-token".into() };
        let shown = format!("{m:?}");
        assert!(!shown.contains("s3cret-token"), "{shown}");
        assert!(shown.contains("<hidden>") && shown.contains("8790"), "{shown}");
    }

    #[test]
    fn set_up_turns_vban_on_and_points_a_stream_at_the_strip() {
        let mut state = json!({"ch": [{"name": "Mic"}, {"name": "Discord"}, {"name": "Desktop"}, {"name": "Game"}, {"name": "Music"}, {"name": "Aux"}]});
        state["vban"] = vban(&[("Stream1", true), ("Stream2", false)]);
        state["vban"]["on"] = json!(false);
        let (m, h) = fake(state, 3);
        let lines = m.set_up(&[Output::local("Soundboard", 6)]).unwrap();
        assert_eq!(lines, ["Soundboard → incoming stream 2 → strip 6 (Aux)"]);
        let posts = h.join().unwrap();
        assert_eq!(posts, ["op=vban&v=1", "op=vbanin&slot=1&name=Soundboard&from=127.0.0.1&strip=6&on=1"]);
    }
}
