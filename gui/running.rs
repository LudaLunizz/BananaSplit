//! Finding and talking to a BananaSplit that is already running: its URL,
//! the port and token it notes in the per-user folder, and the small requests
//! (`--gui` again, `--quit`, show) sent to it.

use super::*;

pub fn url(port: u16) -> String {
    format!("http://127.0.0.1:{port}/")
}

/// Where a running GUI notes its port (`bananasplit/<client>.port` in the
/// system's per-user folder, `gui_platform::port_dir`), so that launching it
/// again and `--quit` find it when 8790 was busy.
fn port_file(client: &str) -> Option<PathBuf> {
    Some(portdir::file(&crate::gui_platform::port_dir()?, client))
}

/// The token file of the GUI for `client` (`bananasplit/<client>.token`, next
/// to the port note).
fn token_file(client: &str) -> Option<PathBuf> {
    Some(portdir::token_file(&crate::gui_platform::port_dir()?, client))
}

/// Note the port this GUI listens on, and its token (first, so that whoever
/// finds the port finds the token too). The token file is readable by this
/// user only from the moment it exists (`write_private_file`).
pub fn note_port(hub: &Hub, client: &str, port: u16) {
    let Some(f) = port_file(client) else { return };
    if let Some(d) = f.parent() {
        crate::gui_platform::create_private_dir(d);
    }
    if let Some(t) = token_file(client).filter(|_| !hub.api_token.is_empty()) {
        match crate::gui_platform::write_private_file(&t, &format!("{}\n", hub.api_token)) {
            Ok(()) => *lock(&hub.token_file) = Some(t),
            Err(e) => eprintln!("bananasplit: warning: cannot write {}: {e}", t.display()),
        }
    }
    let tmp = f.with_extension("port-tmp");
    if std::fs::write(&tmp, format!("{port}\n")).is_ok() && std::fs::rename(&tmp, &f).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// Remove the notes again, if they are still this GUI's.
pub fn forget_port(hub: &Hub, client: &str, port: u16) {
    if let Some(f) = port_file(client)
        && noted(&f) == Some(port)
    {
        let _ = std::fs::remove_file(&f);
    }
    if let Some(t) = token_file(client)
        && read_token_file(&t).is_some_and(|t| token::same(&t, &hub.api_token))
    {
        let _ = std::fs::remove_file(&t);
    }
}

fn read_token_file(f: &std::path::Path) -> Option<String> {
    token::parse_file(&std::fs::read_to_string(f).ok()?).map(str::to_string)
}

/// The token of the running GUI for `client`, from its file.
pub fn running_token(client: &str) -> Option<String> {
    read_token_file(&token_file(client)?)
}

/// The page of the running GUI for `client` on `port`, with its token if the
/// file has it: for a browser or window a second start opens. Never printed.
pub fn running_page_url(client: &str, port: u16) -> String {
    running_token(client).map_or_else(|| url(port), |t| token::with_fragment(&url(port), &t))
}

fn noted(f: &std::path::Path) -> Option<u16> {
    std::fs::read_to_string(f).ok()?.trim().parse().ok()
}

/// The port of a BananaSplit GUI that is already running for `client`:
/// `explicit` if given, else the noted port, else the default port.
pub fn find_running(client: &str, explicit: Option<u16>) -> Option<u16> {
    if let Some(p) = explicit {
        return probe(p, client).then_some(p);
    }
    let noted = port_file(client).and_then(|f| noted(&f)).filter(|&p| p != DEFAULT_PORT);
    noted.into_iter().chain([DEFAULT_PORT]).find(|&p| probe(p, client))
}

/// Is a BananaSplit GUI for JACK client `client` answering on this port?
/// (One that does not say which client it is, from before 2.6, counts.)
pub fn probe(port: u16, client: &str) -> bool {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let Ok(mut s) = TcpStream::connect_timeout(&addr, Duration::from_millis(300)) else { return false };
    if !peer_allowed(&s) {
        return false; // another user's program on this port: not ours
    }
    let _ = s.set_read_timeout(Some(Duration::from_millis(800)));
    let _ = s.set_write_timeout(Some(Duration::from_millis(800)));
    let req = format!("GET /api/ping HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    if s.write_all(req.as_bytes()).is_err() {
        return false;
    }
    let mut buf = Vec::new();
    let _ = s.take(4096).read_to_end(&mut buf);
    if !(buf.starts_with(b"HTTP/1.1 200") && buf.ends_with(b"\r\n\r\nbananasplit-gui")) {
        return false;
    }
    let text = String::from_utf8_lossy(&buf);
    let head = text.split("\r\n\r\n").next().unwrap_or("");
    let said = head.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.trim().eq_ignore_ascii_case("x-bananasplit-client").then(|| v.trim().to_string())
    });
    said.is_none_or(|c| c == url_encode(client))
}

/// Ask a running BananaSplit GUI to bring its window up. False if nothing
/// (or an older BananaSplit without this request) answered.
pub fn request_show(port: u16, token: &str) -> bool {
    post_cmd(port, &format!("op=show&token={}", url_encode(token)), None).is_some_and(|(code, _)| code == 200)
}

/// Ask the running BananaSplit GUI for `client` on `port` to quit, with the
/// token from its file.
pub fn request_quit(client: &str, port: u16) -> Option<(u16, String)> {
    post_cmd(port, "op=quit", running_token(client).as_deref())
}

pub(super) fn url_encode(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            o.push(b as char);
        } else {
            let _ = write!(o, "%{b:02X}");
        }
    }
    o
}

pub(super) fn post_cmd(port: u16, body: &str, api_token: Option<&str>) -> Option<(u16, String)> {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_millis(500)).ok()?;
    if !peer_allowed(&s) {
        return None; // never send requests (or a launch token) to another user
    }
    let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = s.set_write_timeout(Some(Duration::from_secs(2)));
    let key = api_token.filter(|t| token::valid(t)).map_or(String::new(), |t| format!("{}: {t}\r\n", token::HEADER));
    let req = format!(
        "POST /api/cmd HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-BananaSplit: 1\r\n{key}Content-Type: application/x-www-form-urlencoded\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    s.write_all(req.as_bytes()).ok()?;
    let mut buf = Vec::new();
    let _ = s.take(64 * 1024).read_to_end(&mut buf);
    let text = String::from_utf8_lossy(&buf);
    let code = text.strip_prefix("HTTP/1.1 ")?.get(..3)?.parse().ok()?;
    let body = text.split_once("\r\n\r\n").map_or("", |(_, b)| b).to_string();
    Some((code, body))
}
