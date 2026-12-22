//! Discord's local connection: a named pipe carrying [opcode u32][length u32][JSON] frames.
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::io::AsRawHandle;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Pipes::PeekNamedPipe;

const HANDSHAKE: u32 = 0;
const FRAME: u32 = 1;
const CLOSE: u32 = 2;
const PING: u32 = 3;
const PONG: u32 = 4;

/// One app's status. Closing the connection clears it, so dropping this is enough to stop showing it.
#[derive(Default)]
pub struct Presence {
    id: String,
    pipe: Option<File>,
    sent: Option<Value>,
    sent_at: Option<Instant>,
    retry_at: Option<Instant>,
    pub error: Option<String>,
}

impl Presence {
    /// Makes Discord show `activity` (or nothing) under the application `id`. True when it's showing.
    pub fn sync(&mut self, id: &str, activity: Option<Value>) -> bool {
        if self.id != id {
            *self = Presence { id: id.to_string(), ..Default::default() };
        }
        if id.is_empty() {
            return false;
        }
        if let Err(e) = self.try_sync(activity) {
            self.pipe = None;
            self.sent = None;
            let absent = e.kind() == io::ErrorKind::NotFound;
            self.retry_at = Some(Instant::now() + Duration::from_secs(if absent { 1 } else { 10 }));
            // Discord not running is shown at the bottom of the window instead.
            self.error = (!absent).then(|| e.to_string());
        }
        self.sent.is_some()
    }

    fn try_sync(&mut self, activity: Option<Value>) -> io::Result<()> {
        if self.pipe.is_none() {
            if self.retry_at.is_some_and(|t| Instant::now() < t) {
                return Ok(());
            }
            self.pipe = Some(connect(&self.id)?);
            self.error = None;
        }
        let pipe = self.pipe.as_mut().unwrap();
        // Answers pings, and notices that Discord closed.
        while waiting(pipe)? > 0 {
            receive(pipe)?;
        }
        // Discord limits how often a status may change, so skipping through songs sends only some of them.
        if activity == self.sent || self.sent_at.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
            return Ok(());
        }
        let command = json!({ "cmd": "SET_ACTIVITY", "nonce": "1", "args": { "pid": std::process::id(), "activity": activity } });
        send(pipe, FRAME, &command)?;
        let reply = receive(pipe)?;
        if reply["evt"] == "ERROR" {
            return Err(io::Error::other(message(&reply["data"])));
        }
        self.sent = activity;
        self.sent_at = Some(Instant::now());
        Ok(())
    }
}

pub fn is_running() -> bool {
    std::fs::read_dir(r"\\.\pipe\").is_ok_and(|d| d.flatten().any(|e| e.file_name().to_string_lossy().starts_with("discord-ipc-")))
}

fn connect(id: &str) -> io::Result<File> {
    let mut pipe = (0..10)
        .find_map(|n| OpenOptions::new().read(true).write(true).open(format!(r"\\.\pipe\discord-ipc-{n}")).ok())
        .ok_or(io::ErrorKind::NotFound)?;
    send(&mut pipe, HANDSHAKE, &json!({ "v": 1, "client_id": id }))?;
    receive(&mut pipe)?;
    Ok(pipe)
}

fn message(v: &Value) -> String {
    format!("Discord said: {}", v["message"].as_str().unwrap_or("unknown error"))
}

fn encode(op: u32, body: &Value) -> Vec<u8> {
    let body = body.to_string();
    [&op.to_le_bytes(), &(body.len() as u32).to_le_bytes(), body.as_bytes()].concat()
}

fn send(pipe: &mut File, op: u32, body: &Value) -> io::Result<()> {
    pipe.write_all(&encode(op, body))
}

fn waiting(pipe: &File) -> io::Result<u32> {
    let mut n = 0;
    unsafe { PeekNamedPipe(HANDLE(pipe.as_raw_handle()), None, 0, None, Some(&mut n), None) }
        .map_err(|_| io::Error::from(io::ErrorKind::NotFound))?;
    Ok(n)
}

/// The next message, waiting at most 5 seconds so a stuck Discord can't freeze the app.
fn receive(pipe: &mut File) -> io::Result<Value> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        while waiting(pipe)? < 8 {
            if Instant::now() > deadline {
                return Err(io::Error::other("Discord didn't answer"));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let mut head = [0u8; 8];
        pipe.read_exact(&mut head)?;
        let op = u32::from_le_bytes(head[..4].try_into().unwrap());
        let len = u32::from_le_bytes(head[4..].try_into().unwrap());
        if len > 1 << 20 {
            return Err(io::Error::other("Discord sent something unexpected"));
        }
        let mut body = vec![0; len as usize];
        pipe.read_exact(&mut body)?;
        let body: Value = serde_json::from_slice(&body)?;
        match op {
            PING => send(pipe, PONG, &body)?,
            CLOSE => return Err(io::Error::other(message(&body))),
            _ => return Ok(body),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_are_opcode_length_then_json() {
        assert_eq!(encode(1, &json!({ "a": "é" })), b"\x01\0\0\0\x0a\0\0\0{\"a\":\"\xc3\xa9\"}");
    }

    /// Needs Discord running: cargo test -- --ignored --nocapture
    #[test]
    #[ignore]
    fn a_made_up_id_is_refused_with_a_reason() {
        let mut p = Presence::default();
        assert!(!p.sync("1", Some(json!({ "details": "test" }))));
        println!("{:?}", p.error);
        assert!(p.error.is_some());
    }
}
