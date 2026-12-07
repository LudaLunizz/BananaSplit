//! Control the existing companion over its private loopback protocol. The
//! mixer does not load clips, decode audio, or alter the recorder or VBAN.
use super::{ApiError, Form, json, token};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::Path;
use std::time::Duration;

const MAX_REPLY: u64 = 64 * 1024;

fn request(form: &Form) -> Result<String, ApiError> {
    match form.req("op")? {
        "panel" => {
            let bank: usize = form.req("bank")?.parse().map_err(|_| "bad bank")?;
            Ok(format!("panel {bank}"))
        }
        "pad" | "rename" | "assign" => {
            let pad: usize = form.req("number")?.parse().map_err(|_| "bad pad")?;
            if pad == 0 {
                return Err("bad pad".into());
            }
            let revision = form.req("revision")?;
            if revision.len() != 16 || !revision.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err("bad board revision".into());
            }
            if form.req("op")? != "pad" {
                let name = form.req("name")?.trim();
                if name.is_empty() || name.chars().count() > 120 || name.chars().any(char::is_control) {
                    return Err("pad names must be 1–120 characters".into());
                }
                let mut cmd = if form.req("op")? == "assign" {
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
        "choose" => Ok("choose".into()),
        "pickstatus" => {
            let id = form.req("id")?;
            if !token::valid(id) {
                return Err("bad sound selection".into());
            }
            Ok(format!("pickstatus {id}"))
        }
        "stop" => Ok("stop".into()),
        "manage" => Ok("manage".into()),
        _ => Err("unknown soundboard operation".into()),
    }
}

fn unavailable() -> ApiError {
    ApiError::new(503, "Open the matching BananaSplit Soundboard companion, then try again.")
}

fn exchange(note: &Path, cmd: &str) -> Result<String, ApiError> {
    let text = std::fs::read_to_string(note).map_err(|_| unavailable())?;
    let (port, key) = text.trim().split_once(' ').ok_or_else(unavailable)?;
    let port: u16 = port.parse().map_err(|_| unavailable())?;
    if !token::valid(key) {
        return Err(unavailable());
    }
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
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
    if (cmd.starts_with("panel ")
        || cmd.starts_with("rename ")
        || cmd.starts_with("assign ")
        || cmd.starts_with("pickstatus ")
        || cmd == "choose")
        && json::parse(answer).is_ok()
    {
        return Ok(answer.into());
    }
    Err(unavailable())
}

pub(super) fn command(form: &Form) -> Result<String, ApiError> {
    let cmd = request(form)?;
    let dir = crate::gui_platform::port_dir().ok_or_else(unavailable)?;
    exchange(&dir.join("bananasplit").join("soundboard.remote"), &cmd)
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
        assert_eq!(r("op=manage").unwrap(), "manage");
        for bad in ["op=pad&number=0", "op=pad&number=1%0Astop", "op=panel&bank=-1", "op=exec", "op=pad"] {
            assert!(r(bad).is_err(), "{bad}");
        }
    }
}
