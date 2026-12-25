//! What's particular to macOS: Music and TV through their scripting, open apps, and starting at login.
use std::collections::HashMap;
use std::io::{self, BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::{Mutex, Once};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::media::{Lookup, Now, OpenApp, Track, now_ms, with_poster};
pub use crate::system_unix::*;

/// Apple Music's app ID.
pub const MUSIC: &str = "com.apple.Music";
/// For an app without an icon of its own.
pub const ICON: &str = "apple";
const TV: &str = "com.apple.TV";

/// Prints what Music and TV are doing twice a second. One script that keeps running costs far less than
/// starting one each time. It ends by itself when nobody reads it any more.
const SCRIPT: &str = r#"
ObjC.import("Foundation");
const out = $.NSFileHandle.fileHandleWithStandardOutput;
const or = (f, other) => { try { return f() ?? other; } catch (e) { return other; } };
const look = (id) => or(() => {
  const app = Application(id);
  if (!app.running()) return null;
  const state = app.playerState();
  if (state !== "playing" && state !== "paused") return null;
  const t = app.currentTrack;
  return {
    paused: state === "paused", at: app.playerPosition(), title: t.name(), length: or(() => t.duration(), 0),
    artist: or(() => t.artist(), ""), album: or(() => t.album(), ""),
    show: or(() => t.show(), ""), season: or(() => t.seasonNumber(), 0), episode: or(() => t.episodeNumber(), 0),
  };
}, null);
for (;;) {
  const line = JSON.stringify({ "com.apple.Music": look("com.apple.Music"), "com.apple.TV": look("com.apple.TV") }) + "\n";
  out.writeData($(line).dataUsingEncoding($.NSUTF8StringEncoding));
  delay(0.5);
}
"#;

/// The script's last line, and when it came.
static LATEST: Mutex<(Value, i64)> = Mutex::new((Value::Null, 0));

fn latest(app: &str) -> Option<Now> {
    static START: Once = Once::new();
    START.call_once(|| {
        std::thread::spawn(|| {
            loop {
                let _ = listen();
                *LATEST.lock().unwrap() = (Value::Null, 0);
                std::thread::sleep(Duration::from_secs(5));
            }
        });
    });
    let (all, ms) = LATEST.lock().unwrap().clone();
    // A script that hangs, such as on a permission question, isn't believed for long.
    if now_ms() - ms > 5000 { None } else { read_app(app, &all[app], ms) }
}

fn listen() -> io::Result<()> {
    let mut script = Command::new("/usr/bin/osascript").args(["-l", "JavaScript", "-e", SCRIPT]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    for line in BufReader::new(script.stdout.take().expect("piped")).lines() {
        *LATEST.lock().unwrap() = (serde_json::from_str(&line?).unwrap_or_default(), now_ms());
    }
    script.wait().map(drop)
}

fn read_app(app: &str, v: &Value, ms: i64) -> Option<Now> {
    let text = |k: &str| v[k].as_str().unwrap_or_default();
    let (title, show) = (text("title"), text("show"));
    if title.is_empty() {
        return None;
    }
    let time = |k: &str| (v[k].as_f64().unwrap_or_default() * 1000.0) as i64;
    let now = |title: &str| now_from(app, title, time("at"), time("length"), v["paused"] == true, ms);
    if app == MUSIC {
        return Some(Now { subtitle: text("artist").into(), album: text("album").into(), ..now(title) });
    }
    if show.is_empty() {
        return Some(now(title));
    }
    let number = |k: &str| v[k].as_i64().unwrap_or_default();
    let place = if number("episode") > 0 { format!("S{}, E{} · ", number("season"), number("episode")) } else { String::new() };
    Some(Now { subtitle: format!("{place}{title}"), ..now(show) })
}

/// What's playing or paused, by app ID.
pub fn sessions() -> Vec<(String, Now)> {
    latest(MUSIC).map(|n| (MUSIC.to_string(), n)).into_iter().collect()
}

#[derive(Default)]
pub struct Tv {
    track: Track,
    lookup: Lookup,
}

impl Tv {
    pub fn read(&mut self, _windows: &[Window], with_art: bool) -> Option<Now> {
        let now = latest(TV).filter(|n| n.paused.is_none())?;
        Some(with_poster(self.track.steady(now), &mut self.lookup, with_art))
    }
}

/// An open app. `path` is its program's.
#[derive(Clone)]
pub struct Window {
    pid: u32,
    since: i64,
    pub path: String,
}

impl Window {
    /// The app's name in lower case, which is how the settings remember it.
    pub fn exe(&self) -> String {
        self.name().to_lowercase()
    }

    fn name(&self) -> &str {
        self.path.split(".app/").next().unwrap_or_default().rsplit('/').next().unwrap_or_default()
    }
}

/// The open apps from the Applications folders, looked up every 2 seconds.
pub fn windows() -> Vec<Window> {
    static OPEN: Mutex<(Option<Instant>, Vec<Window>)> = Mutex::new((None, Vec::new()));
    let mut open = OPEN.lock().unwrap();
    if open.0.is_none_or(|t| t.elapsed() > Duration::from_secs(2)) {
        let out = Command::new("/bin/ps").args(["-axo", "pid=,etime=,comm="]).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        // The time a program has been open is in whole seconds, so the first answer is kept.
        let before: HashMap<u32, i64> = open.1.iter().map(|w| (w.pid, w.since)).collect();
        let mut now: Vec<Window> = out.lines().filter_map(|l| read_process(l, now_ms())).collect();
        now.iter_mut().for_each(|w| w.since = before.get(&w.pid).copied().unwrap_or(w.since));
        *open = (Some(Instant::now()), now);
    }
    open.1.clone()
}

/// "  501 01-02:03:04 /Applications/Blender.app/Contents/MacOS/Blender"; None for what isn't an app of its own.
fn read_process(line: &str, ms: i64) -> Option<Window> {
    let (pid, rest) = line.trim().split_once(' ')?;
    let (open, path) = rest.trim().split_once(' ')?;
    let path = path.trim();
    let (folder, inside) = path.split_once(".app/")?;
    if !folder.contains("/Applications/") || folder.starts_with("/System/") || !inside.starts_with("Contents/MacOS/") {
        return None;
    }
    let (days, time) = open.split_once('-').unwrap_or(("0", open));
    let seconds = time.split(':').try_fold(0, |t, part| Some(t * 60 + part.parse::<i64>().ok()?))? + days.parse::<i64>().ok()? * 86_400;
    Some(Window { pid: pid.parse().ok()?, since: ms - seconds * 1000, path: path.into() })
}

/// When the app was started, in Unix milliseconds.
pub fn started(window: &Window) -> Option<i64> {
    Some(window.since)
}

/// The apps that can be added: open now, once each, without this one.
pub fn open_apps() -> Vec<OpenApp> {
    let mut apps: Vec<OpenApp> = Vec::new();
    for w in windows() {
        if w.pid != std::process::id() && !apps.iter().any(|a| a.exe == w.exe()) {
            apps.push(OpenApp { exe: w.exe(), name: w.name().into() });
        }
    }
    apps.sort_by_key(|a| a.name.to_lowercase());
    apps
}

pub fn start_at_sign_in(name: &str, on: bool) -> io::Result<()> {
    let text = if on { Some(launch_agent(name, &std::env::current_exe()?.to_string_lossy())) } else { None };
    startup_file(home()?.join("Library/LaunchAgents").join(format!("{name}.plist")), text)
}

fn launch_agent(name: &str, program: &str) -> String {
    let safe = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>Label</key><string>{}</string>
<key>ProgramArguments</key><array><string>{}</string><string>{STARTUP_ARG}</string></array>
<key>RunAtLoad</key><true/>
</dict></plist>
"#,
        safe(name),
        safe(program)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn music_and_shows_are_read() {
        let v = json!({ "paused": false, "at": 61.5, "title": "Pilot", "length": 1800.0, "artist": "Someone", "album": "An album", "show": "Still Up", "season": 1, "episode": 4 });
        let tv = read_app(TV, &v, 100_000).unwrap();
        assert_eq!((tv.title.as_str(), tv.subtitle.as_str(), tv.start, tv.end), ("Still Up", "S1, E4 · Pilot", 38_500, Some(1_838_500)));
        let song = read_app(MUSIC, &v, 100_000).unwrap();
        assert_eq!((song.title.as_str(), song.subtitle.as_str(), song.album.as_str()), ("Pilot", "Someone", "An album"));
        assert_eq!(read_app(TV, &json!({ "title": "A film", "at": 1 }), 5000).unwrap().subtitle, "");
        assert_eq!(read_app(MUSIC, &Value::Null, 0), None);
    }

    #[test]
    fn apps_are_told_from_their_helpers() {
        let w = read_process("  501 01-02:03:04 /Applications/Visual Studio Code.app/Contents/MacOS/Code Helper", 1_000_000_000).unwrap();
        assert_eq!((w.pid, w.exe().as_str(), w.name(), w.since), (501, "visual studio code", "Visual Studio Code", 1_000_000_000 - 93_784_000));
        assert!(read_process("7 00:01 /Applications/Brave.app/Contents/Frameworks/B.framework/Helpers/H.app/Contents/MacOS/H", 0).is_none());
        assert!(read_process("7 00:01 /System/Applications/Music.app/Contents/MacOS/Music", 0).is_none());
        assert!(read_process("7 00:01 /usr/sbin/cron", 0).is_none());
    }

    /// The script runs on this Mac and answers, whether or not Music and TV are open.
    #[test]
    #[ignore]
    fn live() {
        let _ = sessions();
        let answered = (0..60).any(|_| {
            std::thread::sleep(Duration::from_millis(250));
            LATEST.lock().unwrap().1 > 0
        });
        // Copied, as sessions() needs the lock too.
        let (last, _) = LATEST.lock().unwrap().clone();
        println!("{last:?}\n{:?}\n{:?}", sessions(), open_apps());
        assert!(answered && last.get(MUSIC).is_some());
    }

    /// Needs Music to be playing "Test title" by "Test artist". Not run on GitHub, where Music stops answering.
    #[test]
    #[ignore]
    fn live_music() {
        let found = (0..60).find_map(|_| {
            std::thread::sleep(Duration::from_millis(250));
            sessions().pop()
        });
        println!("{found:?} {:?}", LATEST.lock().unwrap());
        let (_, now) = found.expect("Music's song");
        assert_eq!((now.title.as_str(), now.subtitle.as_str()), ("Test title", "Test artist"));
    }
}
