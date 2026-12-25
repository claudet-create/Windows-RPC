//! What's particular to Linux: media players over D-Bus (MPRIS), and autostart.
use std::io;
use std::sync::Mutex;
use std::time::Duration;

use serde_json::{Map, Value};
use zbus::blocking::{Connection, connection, fdo::DBusProxy};
use zbus::zvariant::{OwnedValue, Value as Variant};

use crate::media::{Now, OpenApp, now_ms};
pub use crate::system_unix::*;

/// There's no Apple Music for Linux.
pub const MUSIC: &str = "com.apple.Music";
/// For an app without an icon of its own.
pub const ICON: &str = "linux";
const PREFIX: &str = "org.mpris.MediaPlayer2.";

static BUS: Mutex<Option<Connection>> = Mutex::new(None);

/// Kept open, and opened again after it breaks. A player that hangs is given up on.
fn bus() -> zbus::Result<Connection> {
    let mut open = BUS.lock().unwrap();
    if open.as_ref().is_none_or(|c| c.unique_name().is_none()) {
        *open = Some(connection::Builder::session()?.method_timeout(Duration::from_secs(1)).build()?);
    }
    Ok(open.clone().unwrap())
}

fn to_json(v: &Variant) -> Value {
    match v {
        Variant::Str(s) => s.as_str().into(),
        Variant::Bool(b) => (*b).into(),
        Variant::I32(n) => (*n).into(),
        Variant::U32(n) => (*n).into(),
        Variant::I64(n) => (*n).into(),
        Variant::U64(n) => (*n).into(),
        Variant::F64(n) => (*n).into(),
        Variant::Value(v) => to_json(v),
        Variant::Array(a) => a.iter().map(to_json).collect(),
        Variant::Dict(d) => Value::Object(d.iter().filter_map(|(k, v)| Some((to_json(k).as_str()?.to_string(), to_json(v)))).collect::<Map<_, _>>()),
        _ => Value::Null,
    }
}

/// Every player's name on the bus, without playerctld, which repeats the others.
fn players() -> zbus::Result<Vec<String>> {
    let names = match DBusProxy::new(&bus()?)?.list_names() {
        Ok(names) => names,
        Err(e) => {
            *BUS.lock().unwrap() = None;
            return Err(e.into());
        }
    };
    Ok(names.iter().filter_map(|n| n.strip_prefix(PREFIX)).filter(|n| *n != "playerctld").map(String::from).collect())
}

fn properties(player: &str, interface: &str) -> zbus::Result<Value> {
    let reply = bus()?.call_method(Some(format!("{PREFIX}{player}").as_str()), "/org/mpris/MediaPlayer2", Some("org.freedesktop.DBus.Properties"), "GetAll", &(interface,))?;
    let all: std::collections::HashMap<String, OwnedValue> = reply.body().deserialize()?;
    Ok(Value::Object(all.iter().map(|(k, v)| (k.clone(), to_json(v))).collect()))
}

/// "vlc" for vlc.instance1234, so the settings know it again.
fn plain(player: &str) -> &str {
    player.split(".instance").next().unwrap_or(player)
}

/// What's playing or paused, by player.
pub fn sessions() -> Vec<(String, Now)> {
    let read = |p: &String| Some((p.clone(), read_player(p, &properties(p, "org.mpris.MediaPlayer2.Player").ok()?, now_ms())?));
    players().unwrap_or_default().iter().filter_map(read).collect()
}

fn read_player(player: &str, p: &Value, ms: i64) -> Option<Now> {
    let paused = match p["PlaybackStatus"].as_str()? {
        "Playing" => false,
        "Paused" => true,
        _ => return None,
    };
    let (m, text) = (&p["Metadata"], |v: &Value| v.as_str().unwrap_or_default().to_string());
    let title = text(&m["xesam:title"]);
    if title.is_empty() {
        return None;
    }
    // Microseconds, which some players send as a fraction.
    let time = |v: &Value| v.as_f64().unwrap_or_default() as i64 / 1000;
    let artists: Vec<&str> = m["xesam:artist"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    Some(Now {
        subtitle: artists.join(", "),
        album: text(&m["xesam:album"]),
        art: Some(text(&m["mpris:artUrl"])).filter(|u| u.starts_with("https://")),
        link: Some(text(&m["xesam:url"])).filter(|u| u.starts_with("https://")),
        ..now_from(player, &title, time(&p["Position"]), time(&m["mpris:length"]), paused, ms)
    })
}

/// An open media player. Other programs' windows can't be listed on every desktop.
pub struct Window {
    player: String,
    pub path: String,
}

impl Window {
    fn new(player: String) -> Self {
        // With an ending like a program's, as names such as org.gnome.Music have dots of their own.
        Self { path: format!("{}.mpris", plain(&player)), player }
    }

    /// The player's name in lower case, which is how the settings remember it.
    pub fn exe(&self) -> String {
        plain(&self.player).to_lowercase()
    }
}

pub fn windows() -> Vec<Window> {
    players().unwrap_or_default().into_iter().map(Window::new).collect()
}

/// When the player was started, in Unix milliseconds.
pub fn started(window: &Window) -> Option<i64> {
    let name = format!("{PREFIX}{}", window.player);
    let pid = DBusProxy::new(&bus().ok()?).ok()?.get_connection_unix_process_id(name.as_str().try_into().ok()?).ok()?;
    let made = std::fs::metadata(format!("/proc/{pid}")).ok()?.modified().ok()?;
    Some(made.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as i64)
}

/// The media players that are open, once each.
pub fn open_apps() -> Vec<OpenApp> {
    let mut apps: Vec<OpenApp> = Vec::new();
    for w in windows() {
        if !apps.iter().any(|a| a.exe == w.exe()) {
            let name = properties(&w.player, "org.mpris.MediaPlayer2").ok().and_then(|p| Some(p["Identity"].as_str()?.to_string()));
            apps.push(OpenApp { name: name.filter(|n| !n.trim().is_empty()).unwrap_or(w.exe()), exe: w.exe() });
        }
    }
    apps.sort_by_key(|a| a.name.to_lowercase());
    apps
}

/// There's no Apple TV for Linux.
#[derive(Default)]
pub struct Tv;

impl Tv {
    pub fn read(&mut self, _windows: &[Window], _with_art: bool) -> Option<Now> {
        None
    }
}

pub fn start_at_sign_in(name: &str, on: bool) -> io::Result<()> {
    let dir = std::env::var_os("XDG_CONFIG_HOME").map_or_else(|| Ok(home()?.join(".config")), |d| io::Result::Ok(d.into()))?;
    let text = if on { Some(autostart(&program()?.to_string_lossy())) } else { None };
    startup_file(dir.join("autostart").join(format!("{name}.desktop")), text)
}

fn autostart(program: &str) -> String {
    // The desktop entry format's own escapes, inside its strings' escapes.
    let quoted: String = program.chars().flat_map(|c| if "\"`$\\".contains(c) { vec!['\\', '\\', c] } else if c == '%' { vec!['%', '%'] } else { vec![c] }).collect();
    format!("[Desktop Entry]\nType=Application\nName=Windows RPC\nExec=\"{quoted}\" {STARTUP_ARG}\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::belongs;
    use serde_json::json;

    #[test]
    fn players_are_read() {
        let p = json!({ "PlaybackStatus": "Playing", "Position": 61_000_000, "Metadata": { "xesam:title": "3005", "xesam:artist": ["Childish Gambino", "Someone"], "xesam:album": "Because the Internet", "mpris:length": 234_000_000u64, "mpris:artUrl": "file:///tmp/cover.png", "xesam:url": "https://soundcloud.com/a/b" } });
        let n = read_player("vlc", &p, 100_000).unwrap();
        assert_eq!((n.title.as_str(), n.subtitle.as_str(), n.album.as_str(), n.start, n.end), ("3005", "Childish Gambino, Someone", "Because the Internet", 39_000, Some(273_000)));
        assert_eq!((n.art, n.link.as_deref(), n.paused), (None, Some("https://soundcloud.com/a/b"), None));
        assert_eq!(read_player("vlc", &json!({ "PlaybackStatus": "Stopped", "Metadata": { "xesam:title": "3005" } }), 0), None);
        assert_eq!(read_player("vlc", &json!({ "PlaybackStatus": "Playing", "Metadata": {} }), 0), None);
        assert_eq!((plain("vlc.instance42"), plain("firefox.instance_1_42"), plain("spotify")), ("vlc", "firefox", "spotify"));
        let gnome = Window::new("org.gnome.Music".into());
        assert!(gnome.exe() == "org.gnome.music" && belongs("org.gnome.Music", &gnome.path) && !belongs("org.gnome.Lollypop", &gnome.path));
        assert!(belongs("vlc.instance42", &Window::new("vlc.instance42".into()).path));
    }

    #[test]
    fn autostart_survives_odd_paths() {
        assert!(autostart("/home/me/My $Apps/100%.AppImage").contains("Exec=\"/home/me/My \\\\$Apps/100%%.AppImage\" --startup\n"));
    }

    /// Needs a player that's playing "Test title" by "Test artist": see .github/workflows/release.yml
    #[test]
    #[ignore]
    fn live() {
        let (all, first) = (sessions(), now_ms());
        println!("{all:?}\n{:?}", open_apps());
        let (id, now) = all.iter().find(|(_, n)| n.title == "Test title").expect("the player");
        assert_eq!(now.subtitle, "Test artist");
        assert!(now.paused.is_none() && now.end.is_some() && first - now.start < 60_000);
        let window = windows().into_iter().find(|w| belongs(id, &w.path)).expect("its window");
        assert!((0..120_000).contains(&(now_ms() - started(&window).unwrap())));
        // Two looks a moment apart agree on when it began.
        std::thread::sleep(Duration::from_millis(1500));
        let again = sessions().into_iter().find(|(i, _)| i == id).unwrap().1;
        assert!((again.start - now.start).abs() < 700, "{} {}", again.start, now.start);
    }
}
