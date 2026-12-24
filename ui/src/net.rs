//! Talking to the app's own server on 127.0.0.1, as the page does: the state
//! comes in on `GET /api/events` (server-sent events), a change goes out as
//! `POST /api/cmd` (a form). The rules the server checks (docs/api.md, "What
//! it checks") are met here: the right `Host`, `X-BananaSplit: 1` on a POST,
//! and the token in `X-BananaSplit-Token`.
//!
//! Plain HTTP/1.1 on `TcpStream`s, no library: the event stream, the
//! commands one after another, and a `GET` for each list a dialog shows.

use crate::state::State;
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Where the server is and the key to its protected operations.
#[derive(Clone)]
pub struct Conn {
    /// The server's port on 127.0.0.1.
    pub port: u16,
    /// The token (64 hex digits), or empty (protected operations refused).
    pub token: String,
}

impl std::fmt::Debug for Conn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Conn").field("port", &self.port).field("token", &"<hidden>").finish()
    }
}

/// What the background threads have to tell the window.
#[derive(Default)]
pub struct Shared {
    /// The newest state, once one came.
    pub state: Option<State>,
    /// The event stream is connected.
    pub online: bool,
    /// The last answer to a command, or the last error (shown in the footer).
    pub note: Option<String>,
    /// Until when `note` shows, for a command's answer (a short note, as the
    /// page's toast: then the mixer's own status line is back); `None` for a
    /// connection error, which shows until the connection is back.
    pub note_until: Option<Instant>,
    /// Answers to `GET`s ([`Link::fetch`]), by path.
    pub fetched: std::collections::HashMap<String, Result<String, String>>,
    /// `GET`s on the way.
    pub fetching: std::collections::HashSet<String>,
}

/// A command waiting to go out: `key` says which value it sets, so that a
/// fader moved 50 times before the first answer sends only its last place.
struct Pending {
    key: String,
    body: String,
}

/// The connection to the mixer: the state and a way to send commands.
pub struct Link {
    /// What the threads found.
    pub shared: Arc<Mutex<Shared>>,
    tx: Sender<Pending>,
    conn: Conn,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Link {
    /// Start the two threads. `wake` is called when something new came (the
    /// window asks for a repaint).
    pub fn start(conn: Conn, wake: impl Fn() + Send + Sync + 'static) -> Link {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(wake);
        let (tx, rx) = channel();
        {
            let (conn, shared, wake) = (conn.clone(), shared.clone(), wake.clone());
            std::thread::Builder::new()
                .name("ui-events".into())
                .spawn(move || events(conn, shared, move || wake()))
                .expect("thread");
        }
        {
            let (conn, shared, wake) = (conn.clone(), shared.clone(), wake.clone());
            std::thread::Builder::new()
                .name("ui-cmd".into())
                .spawn(move || sender(conn, rx, shared, move || wake()))
                .expect("thread");
        }
        Link { shared, tx, conn, wake }
    }

    /// `GET path` in the background; the answer lands in
    /// [`Shared::fetched`]. A fetch of a path already on the way is dropped.
    pub fn fetch(&self, path: &str) {
        if !lock(&self.shared).fetching.insert(path.to_string()) {
            return;
        }
        let (conn, shared, wake, p) = (self.conn.clone(), self.shared.clone(), self.wake.clone(), path.to_string());
        let spawned = std::thread::Builder::new().name("ui-get".into()).spawn(move || {
            let r = get(&conn, &p);
            let mut g = lock(&shared);
            g.fetching.remove(&p);
            g.fetched.insert(p, r);
            drop(g);
            wake();
        });
        if spawned.is_err() {
            lock(&self.shared).fetching.remove(path);
        }
    }

    /// The last answer to `GET path`, if one came.
    pub fn got(&self, path: &str) -> Option<Result<String, String>> {
        lock(&self.shared).fetched.get(path).cloned()
    }

    /// Send `op` with its fields. A later command for the same `key` before
    /// this one has gone replaces it.
    pub fn send(&self, key: &str, fields: &[(&str, &str)]) {
        let body = form(fields);
        let _ = self.tx.send(Pending { key: key.to_string(), body });
    }
}

/// `a=1&b=x%20y`: a form body.
pub fn form(fields: &[(&str, &str)]) -> String {
    let mut out = String::new();
    for (i, (k, v)) in fields.iter().enumerate() {
        if i > 0 {
            out.push('&');
        }
        enc(&mut out, k);
        out.push('=');
        enc(&mut out, v);
    }
    out
}

fn enc(out: &mut String, s: &str) {
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
}

fn addr(port: u16) -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, port))
}

fn lock(m: &Mutex<Shared>) -> std::sync::MutexGuard<'_, Shared> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Read the event stream for as long as the program runs; connect again a
/// second after it ends.
fn events(conn: Conn, shared: Arc<Mutex<Shared>>, wake: impl Fn()) {
    let mut lost = None;
    loop {
        events_once(&conn, &shared, &mut lost, &wake);
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// One connection's worth of [`events`]. `lost`: the note this thread put in
/// the footer when the connection failed, taken away by the first state that
/// comes again (else "cannot reach" stayed under an online header).
fn events_once(conn: &Conn, shared: &Mutex<Shared>, lost: &mut Option<String>, wake: &impl Fn()) {
    let r = read_events(conn, &mut |json| {
        match State::parse(json) {
            Ok(s) => {
                let mut g = lock(shared);
                g.state = Some(s);
                g.online = true;
                if let Some(l) = lost.take()
                    && g.note.as_ref() == Some(&l)
                {
                    g.note = None;
                }
            }
            Err(e) => {
                let mut g = lock(shared);
                (g.note, g.note_until) = (Some(e), None);
            }
        }
        wake();
    });
    {
        let mut g = lock(shared);
        g.online = false;
        if let Err(e) = r {
            (g.note, g.note_until) = (Some(e.clone()), None);
            *lost = Some(e);
        }
    }
    wake();
}

/// One connection to `/api/events`: every `data:` event goes to `on_data`.
fn read_events(conn: &Conn, on_data: &mut dyn FnMut(&str)) -> Result<(), String> {
    let mut s = TcpStream::connect_timeout(&addr(conn.port), Duration::from_secs(2))
        // lint-allow(flattened-error): the String is the crate's error type and shown to the user
        .map_err(|e| format!("cannot reach BananaSplit on port {}: {e}", conn.port))?;
    // The server sends a ping every second; three missed means it is gone.
    s.set_read_timeout(Some(Duration::from_secs(3))).ok();
    let req = format!("GET /api/events HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAccept: text/event-stream\r\n\r\n", conn.port);
    // lint-allow(flattened-error): the String is the crate's error type and shown to the user
    s.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    let mut r = BufReader::new(s);
    let status = head(&mut r)?;
    if status != 200 {
        return Err(format!("the state stream answered {status}"));
    }
    let mut data = String::new();
    let mut line = String::new();
    loop {
        line.clear();
        // lint-allow(flattened-error): the String is the crate's error type and shown to the user
        if r.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
            return Ok(()); // closed: the mixer quit
        }
        let l = line.trim_end_matches(['\r', '\n']);
        if l.is_empty() {
            if !data.is_empty() {
                on_data(&data);
                data.clear();
            }
        } else if let Some(d) = l.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(d.strip_prefix(' ').unwrap_or(d));
        }
        // `retry:`, `: ping` and anything else: nothing to do.
    }
}

/// Read the status line and the headers; returns the status code.
fn head(r: &mut impl BufRead) -> Result<u16, String> {
    let mut line = String::new();
    // lint-allow(flattened-error): the String is the crate's error type and shown to the user
    r.read_line(&mut line).map_err(|e| e.to_string())?;
    let code = line.split_whitespace().nth(1).and_then(|c| c.parse().ok()).ok_or("not an HTTP answer")?;
    loop {
        line.clear();
        // lint-allow(flattened-error): the String is the crate's error type and shown to the user
        if r.read_line(&mut line).map_err(|e| e.to_string())? == 0 || line.trim().is_empty() {
            return Ok(code);
        }
    }
}

/// Send the commands one after another, in order; of several waiting for
/// the same value only the last goes.
fn sender(conn: Conn, rx: Receiver<Pending>, shared: Arc<Mutex<Shared>>, wake: impl Fn()) {
    let mut queue: VecDeque<Pending> = VecDeque::new();
    while let Ok(first) = rx.recv() {
        queue.push_back(first);
        while let Ok(more) = rx.try_recv() {
            queue.push_back(more);
        }
        while let Some(p) = queue.pop_front() {
            if queue.iter().any(|q| q.key == p.key) {
                continue; // a newer one for the same value follows
            }
            let answer = post(&conn, "/api/cmd", &p.body);
            note_answer(&mut lock(&shared), &p.body, answer);
            wake();
            while let Ok(more) = rx.try_recv() {
                queue.push_back(more);
            }
        }
    }
}

/// Put a command's answer in the footer. The channel menu's operations
/// answer with the whole device list (JSON, not words): that is the menu's
/// new list, not a note.
fn note_answer(g: &mut Shared, body: &str, answer: Result<String, String>) {
    match answer {
        Ok(t) if t.starts_with('{') => {
            let op = body.split('&').next().unwrap_or("");
            if matches!(op, "op=cable" | "op=dev" | "op=devdefault" | "op=devpattern" | "op=devnone") {
                g.fetched.insert("/api/devices".into(), Ok(t));
            }
            g.note = None;
        }
        Ok(t) | Err(t) => (g.note, g.note_until) = (Some(t), Some(Instant::now() + NOTE_SHOWN)),
    }
}

/// How long a command's answer shows in the footer.
pub const NOTE_SHOWN: Duration = Duration::from_secs(4);

impl Shared {
    /// The footer's note at `now` (an answer's goes after [`NOTE_SHOWN`]), and
    /// how long until it goes (to draw the footer again then).
    pub fn note_at(&mut self, now: Instant) -> (Option<String>, Option<Duration>) {
        match self.note_until {
            Some(t) if now >= t => {
                (self.note, self.note_until) = (None, None);
                (None, None)
            }
            Some(t) => (self.note.clone(), Some(t - now)),
            None => (self.note.clone(), None),
        }
    }
}

/// `GET path` (JSON wanted); the body, or the refusal.
pub fn get(conn: &Conn, path: &str) -> Result<String, String> {
    // lint-allow(flattened-error): the String is the crate's error type and shown to the user
    let mut s = TcpStream::connect_timeout(&addr(conn.port), Duration::from_secs(2)).map_err(|e| e.to_string())?;
    s.set_read_timeout(Some(Duration::from_secs(10))).ok();
    let mut req = format!(
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAccept: application/json\r\nConnection: close\r\n",
        conn.port
    );
    if !conn.token.is_empty() {
        req.push_str(&format!("X-BananaSplit-Token: {}\r\n", conn.token));
    }
    req.push_str("\r\n");
    // lint-allow(flattened-error): the String is the crate's error type and shown to the user
    s.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    let mut r = BufReader::new(s);
    let code = head(&mut r)?;
    let mut text = String::new();
    // lint-allow(flattened-error): the String is the crate's error type and shown to the user
    r.read_to_string(&mut text).map_err(|e| e.to_string())?;
    if code == 200 { Ok(text) } else { Err(error_text(&text)) }
}

/// A refusal's message: `{"error": "..."}` or the plain text.
fn error_text(body: &str) -> String {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(str::to_string))
        // lint-allow(result-to-default): a refusal that is not JSON is plain text and used as it is
        .unwrap_or_else(|| body.trim().to_string())
}

/// `POST path` with a form body; the answer's text, or the refusal.
pub fn post(conn: &Conn, path: &str, body: &str) -> Result<String, String> {
    // lint-allow(flattened-error): the String is the crate's error type and shown to the user
    let mut s = TcpStream::connect_timeout(&addr(conn.port), Duration::from_secs(2)).map_err(|e| e.to_string())?;
    s.set_read_timeout(Some(Duration::from_secs(10))).ok();
    let mut req = format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nX-BananaSplit: 1\r\n\
         Content-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\nConnection: close\r\n",
        conn.port,
        body.len()
    );
    if !conn.token.is_empty() {
        req.push_str(&format!("X-BananaSplit-Token: {}\r\n", conn.token));
    }
    req.push_str("\r\n");
    req.push_str(body);
    // lint-allow(flattened-error): the String is the crate's error type and shown to the user
    s.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    let mut r = BufReader::new(s);
    let code = head(&mut r)?;
    let mut text = String::new();
    // lint-allow(flattened-error): the String is the crate's error type and shown to the user
    r.read_to_string(&mut text).map_err(|e| e.to_string())?;
    let text = text.trim().to_string();
    if code == 200 { Ok(text) } else { Err(text) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn the_token_stays_out_of_debug_output() {
        let c = Conn { port: 8790, token: "s3cret-token".into() };
        let shown = format!("{c:?}");
        assert!(!shown.contains("s3cret-token"), "{shown}");
        assert!(shown.contains("<hidden>") && shown.contains("8790"), "{shown}");
    }

    #[test]
    fn a_form_is_encoded() {
        assert_eq!(form(&[("op", "gain"), ("ch", "2"), ("v", "-3.5")]), "op=gain&ch=2&v=-3.5");
        assert_eq!(form(&[("name", "Mic & Co")]), "name=Mic%20%26%20Co");
    }

    /// A stand-in server: two events, split the way a stream may split them.
    #[test]
    fn events_are_read_from_the_stream() {
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        let srv = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut buf = [0u8; 1024];
            let n = s.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\nretry: 1000\n\n").unwrap();
            s.write_all(b"data: {\"client\":\"a\"}\n\n: ping\n\ndata: {\"cli").unwrap();
            s.write_all(b"ent\":\"b\",\"sr\":48000}\n\n").unwrap();
            req
        });
        let mut got = Vec::new();
        let conn = Conn { port, token: String::new() };
        read_events(&conn, &mut |d| got.push(State::parse(d).unwrap())).unwrap();
        let req = srv.join().unwrap();
        assert!(req.starts_with("GET /api/events ") && req.contains(&format!("Host: 127.0.0.1:{port}")));
        assert_eq!(got.len(), 2);
        assert_eq!((got[0].client.as_str(), got[1].client.as_str(), got[1].sr), ("a", "b", 48000));
    }

    #[test]
    fn a_command_carries_the_headers_and_its_answer_comes_back() {
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        let srv = std::thread::spawn(move || {
            let mut got = Vec::new();
            for answer in ["HTTP/1.1 200 OK\r\n\r\n-3.5 dB", "HTTP/1.1 400 Bad Request\r\n\r\nch is missing"] {
                let (mut s, _) = l.accept().unwrap();
                let mut buf = [0u8; 2048];
                let n = s.read(&mut buf).unwrap();
                got.push(String::from_utf8_lossy(&buf[..n]).to_string());
                s.write_all(answer.as_bytes()).unwrap();
            }
            got
        });
        let conn = Conn { port, token: "ab".repeat(32) };
        assert_eq!(post(&conn, "/api/cmd", "op=gain&ch=1&v=-3.5"), Ok("-3.5 dB".into()));
        assert_eq!(post(&conn, "/api/cmd", "op=gain"), Err("ch is missing".into()));
        let reqs = srv.join().unwrap();
        assert!(reqs[0].contains("X-BananaSplit: 1\r\n"));
        assert!(reqs[0].contains(&format!("X-BananaSplit-Token: {}\r\n", "ab".repeat(32))));
        assert!(reqs[0].ends_with("\r\n\r\nop=gain&ch=1&v=-3.5"));
    }

    /// The channel menu's answer is the new device list, not a footer note.
    #[test]
    fn a_device_list_answer_is_the_menus_list_not_a_note() {
        let mut g = Shared::default();
        note_answer(&mut g, "op=dev&ch=0&client=A&v=1", Ok(r#"{"cables":{}}"#.into()));
        assert_eq!(g.note, None);
        assert_eq!(g.fetched.get("/api/devices"), Some(&Ok(r#"{"cables":{}}"#.to_string())));
        note_answer(&mut g, "op=gain&ch=0&v=-3", Ok("-3.0 dB".into()));
        assert_eq!(g.note.as_deref(), Some("-3.0 dB"));
    }

    /// An answer shows for a few seconds, then the mixer's status line is
    /// back (a click on MUTE left "ok" in the footer for good); a connection
    /// error stays until the connection is back.
    #[test]
    fn an_answer_goes_from_the_footer_a_connection_error_stays() {
        let mut g = Shared::default();
        note_answer(&mut g, "op=mute&ch=0&v=1", Ok("ok".into()));
        let now = Instant::now();
        let (n, left) = g.note_at(now);
        assert_eq!(n.as_deref(), Some("ok"));
        assert!(left.is_some_and(|d| d <= NOTE_SHOWN));
        assert_eq!(g.note_at(now + NOTE_SHOWN + Duration::from_millis(10)), (None, None), "gone");
        (g.note, g.note_until) = (Some("cannot reach BananaSplit".into()), None);
        assert_eq!(g.note_at(now + Duration::from_secs(600)).0.as_deref(), Some("cannot reach BananaSplit"));
    }

    /// "cannot reach" goes once the state comes again.
    #[test]
    fn the_cannot_reach_note_goes_when_the_state_is_back() {
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        drop(l); // nothing listens: the first try fails
        let conn = Conn { port, token: String::new() };
        let shared = Mutex::new(Shared::default());
        let mut lost = None;
        events_once(&conn, &shared, &mut lost, &|| {});
        assert!(lock(&shared).note.as_deref().unwrap_or("").contains("cannot reach"));
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).unwrap();
        let srv = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut buf = [0u8; 1024];
            let _ = s.read(&mut buf).unwrap();
            s.write_all(b"HTTP/1.1 200 OK\r\n\r\ndata: {\"client\":\"a\"}\n\n").unwrap();
        });
        events_once(&conn, &shared, &mut lost, &|| {});
        srv.join().unwrap();
        assert!(lock(&shared).state.is_some());
        assert_eq!(lock(&shared).note, None, "the connection note is gone");
    }
}
