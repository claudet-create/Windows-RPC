//! What Linux and macOS share: Discord's socket, lookups through curl, and telling sites by their address.
use std::collections::HashMap;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Mutex;

use serde_json::Value;

use crate::media::Now;
use crate::sites::{Site, by_host, video_id};

/// Tells a start at sign-in from one by hand.
pub const STARTUP_ARG: &str = "--startup";

pub type Pipe = UnixStream;

/// Where Discord puts its socket, also as a Flatpak or Snap.
fn sockets() -> Vec<PathBuf> {
    let dirs = ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"].iter().filter_map(std::env::var_os).map(PathBuf::from).chain(["/tmp".into()]);
    dirs.flat_map(|d| ["", "app/com.discordapp.Discord", "app/com.discordapp.DiscordCanary", "snap.discord"].map(|sub| d.join(sub))).collect()
}

pub fn open_pipe(n: u32) -> Option<Pipe> {
    sockets().iter().find_map(|d| UnixStream::connect(d.join(format!("discord-ipc-{n}"))).ok())
}

pub fn discord_is_running() -> bool {
    sockets().iter().any(|d| (0..10).any(|n| d.join(format!("discord-ipc-{n}")).exists()))
}

/// How many bytes can be read without waiting. An error once Discord has closed its end.
pub fn waiting(pipe: &Pipe) -> io::Result<u32> {
    let (mut n, mut poll) = (0 as libc::c_int, libc::pollfd { fd: pipe.as_raw_fd(), events: libc::POLLIN, revents: 0 });
    let ok = unsafe { libc::ioctl(poll.fd, libc::FIONREAD, &mut n) == 0 && libc::poll(&mut poll, 1, 0) >= 0 };
    // Readable with nothing to read means closed. Asked again, as something may have come in between the two.
    if !ok || (n == 0 && poll.revents != 0 && unsafe { libc::ioctl(poll.fd, libc::FIONREAD, &mut n) != 0 || n == 0 }) {
        return Err(io::ErrorKind::NotFound.into());
    }
    Ok(n as u32)
}

fn curl(args: &[&str]) -> Option<String> {
    let out = Command::new("curl").args(["--silent", "--location", "--proto", "=https", "--max-time", "10"]).args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Reads JSON from `url` with `term` added to its end.
pub fn get_json(url: &str, term: &str) -> Option<Value> {
    let term: String = term.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    serde_json::from_str(&curl(&["--fail", &format!("{url}{term}")])?).ok()
}

/// Whether there's a file at `url`, or None when it couldn't ask.
pub fn exists(url: &str) -> Option<bool> {
    curl(&["--head", "--output", "/dev/null", "--write-out", "%{http_code}", url]).map(|code| code == "200")
}

pub fn init() {}

/// The page uses its own default.
pub fn accent() -> Option<String> {
    None
}

/// Since when each player has been where it is. Players here don't say how long they've been paused.
static SINCE: Mutex<Option<HashMap<String, (String, i64, i64)>>> = Mutex::new(None);

/// What a player says, as `Now`. `pos` and `len` are in milliseconds.
pub fn now_from(id: &str, title: &str, pos: i64, len: i64, paused: bool, ms: i64) -> Now {
    let mut since = SINCE.lock().unwrap();
    let entry = since.get_or_insert_default().entry(id.into()).or_default();
    if entry.0 != title || entry.1 != pos {
        *entry = (title.into(), pos, ms);
    }
    // From when it was first seen there, as some players seldom or never say how far they are.
    let start = entry.2 - pos;
    Now { title: title.into(), start, end: (len > 0).then_some(start + len), paused: paused.then_some(pos), ..Default::default() }
}

/// Works out which site a browser is playing: only from an address, as other programs' windows can't be read here.
#[derive(Default)]
pub struct Pages;

impl Pages {
    /// The site, and the video's ID on YouTube.
    pub fn recognise(&mut self, _id: &str, now: &Now, _windows: &[crate::system::Window]) -> Option<(&'static Site, Option<String>)> {
        let url = now.link.as_deref().unwrap_or_default();
        let site = url.split('/').nth(2).and_then(by_host).or_else(|| by_host(&now.subtitle))?;
        Some((site, video_id(url).map(String::from)))
    }
}

/// The program to start at sign-in. An AppImage runs from a temporary folder, but says where it is itself.
#[cfg_attr(target_os = "macos", allow(unused))]
pub fn program() -> io::Result<PathBuf> {
    std::env::var_os("APPIMAGE").map_or_else(std::env::current_exe, |p| Ok(p.into()))
}

/// Writes or removes the file that starts this at sign-in.
pub fn startup_file(file: PathBuf, text: Option<String>) -> io::Result<()> {
    match text {
        Some(text) => {
            std::fs::create_dir_all(file.parent().unwrap_or(&file))?;
            std::fs::write(file, text)
        }
        None => match std::fs::remove_file(file) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        },
    }
}

pub fn home() -> io::Result<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from).ok_or_else(|| io::Error::other("no home folder"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn a_closed_socket_is_noticed() {
        let (us, mut discord) = UnixStream::pair().unwrap();
        assert_eq!(waiting(&us).unwrap(), 0);
        discord.write_all(b"12345678").unwrap();
        assert_eq!(waiting(&us).unwrap(), 8);
        drop(discord);
        // What it still said can be read first.
        assert_eq!(waiting(&us).unwrap(), 8);
        (&us).read_exact(&mut [0; 8]).unwrap();
        assert_eq!(waiting(&us).unwrap_err().kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn a_pause_starts_once_and_silent_players_count_up() {
        let start = |pos, paused, ms| now_from("test", "Song", pos, 0, paused, ms).start;
        assert_eq!([start(5_000, false, 100_000), start(6_000, true, 101_000), start(6_000, true, 109_000)], [95_000, 95_000, 95_000]);
        assert_eq!([start(0, false, 200_000), start(0, false, 209_000)], [200_000, 200_000]);
        assert_eq!([start(7_000, false, 300_000), start(7_000, false, 309_000)], [293_000, 293_000]);
    }

    #[test]
    fn addresses_give_the_site_and_video() {
        let on = |link: &str, artist: &str| Pages.recognise("firefox", &Now { link: Some(link.into()), subtitle: artist.into(), ..Default::default() }, &[]).map(|(s, v)| (s.name, v));
        assert_eq!(on("https://www.youtube.com/watch?v=hzD97L_BATM", "Someone"), Some(("YouTube", Some("hzD97L_BATM".into()))));
        assert_eq!(on("https://soundcloud.com/a/b", "Someone"), Some(("SoundCloud", None)));
        assert_eq!(on("", "www.netflix.com"), Some(("Netflix", None)));
        assert_eq!(on("file:///home/me/youtube.com/a.mp3", "Someone"), None);
    }
}
