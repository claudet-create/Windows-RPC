//! What Apple Music, Apple TV and other apps are playing, read once a second.
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde_json::{Value, json};
use windows::Foundation::Uri;
use windows::Media::Control::{GlobalSystemMediaTransportControlsSession as Session, GlobalSystemMediaTransportControlsSessionManager as Sessions, GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status};
use windows::Web::Http::HttpClient;
use windows::Win32::Foundation::{CloseHandle, FILETIME, HWND, LPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Media::Audio::{AudioSessionStateActive, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender};
use windows::Win32::Storage::EnhancedStorage::PKEY_FileDescription;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation, TreeScope_Descendants, UIA_AutomationIdPropertyId};
use windows::Win32::UI::Shell::{IShellItem2, SHCreateItemFromParsingName};
use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible};
use windows::core::{BOOL, HSTRING, Interface, PWSTR, Result};

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Now {
    /// Empty when all that's known is that the app is open.
    pub title: String,
    /// The artist, or the season and episode.
    pub subtitle: String,
    pub album: String,
    /// Unix milliseconds.
    pub start: i64,
    pub end: Option<i64>,
    /// How far in it was paused, in milliseconds.
    pub paused: Option<i64>,
    pub art: Option<String>,
    /// The app's or service's own picture.
    pub icon: Option<String>,
    /// Where others can watch or listen to it.
    pub link: Option<String>,
}

impl Now {
    fn same_track(&self, o: &Now) -> bool {
        (&self.title, &self.subtitle, &self.album) == (&o.title, &o.subtitle, &o.album)
    }

    /// Discord's activity. `kind` is 0 for Playing, 2 for Listening, 3 for Watching.
    /// `headline` is what stands under your name: 0 the app, 1 the artist or episode, 2 the title, 3 both.
    pub fn activity(&self, app: &str, kind: u8, headline: u8) -> Value {
        let mut a = json!({ "name": field(app), "type": kind });
        let headline = if self.title.is_empty() || (headline == 1 && self.subtitle.is_empty()) { 0 } else { headline };
        // Discord can only put one line there, so both share the first.
        let both = headline == 3 && !self.subtitle.is_empty();
        if both {
            a["details"] = field(&format!("{} - {}", self.title, self.subtitle)).into();
        } else if !self.title.is_empty() {
            a["details"] = field(&self.title).into();
        }
        if headline > 0 {
            a["status_display_type"] = headline.min(2).into();
        }
        let state = [if self.paused.is_some() { "Paused" } else { "" }, if both { "" } else { &self.subtitle }].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
        if !state.is_empty() {
            a["state"] = field(&state).into();
        }
        // Discord would keep counting while it's paused.
        if self.paused.is_none() {
            a["timestamps"] = json!({ "start": self.start });
            if let Some(end) = self.end {
                a["timestamps"]["end"] = end.into();
            }
        }
        // The icon goes in the corner of the artwork, or takes its place.
        if let Some(large) = self.art.as_ref().or(self.icon.as_ref()) {
            a["assets"] = json!({ "large_image": large });
            if !self.album.is_empty() {
                a["assets"]["large_text"] = field(&self.album).into();
            }
            if let (Some(_), Some(icon)) = (&self.art, &self.icon) {
                a["assets"]["small_image"] = icon.as_str().into();
                a["assets"]["small_text"] = field(app).into();
            }
        }
        if let Some(link) = self.link.as_ref().filter(|l| l.starts_with("https://") && l.len() <= 512) {
            let label = format!("{} on {app}", if kind == 2 { "Listen" } else { "Watch" });
            a["buttons"] = json!([{ "label": label, "url": link }]);
        }
        a
    }
}

/// Discord refuses text shorter than 2 characters or longer than 128.
fn field(s: &str) -> String {
    let mut s: String = s.chars().take(128).collect();
    while s.chars().count() < 2 {
        s.push('\u{200b}');
    }
    s
}

/// Windows counts 100 ns steps from 1601; this is Unix milliseconds.
fn unix_ms(windows: i64) -> i64 {
    windows / 10_000 - 11_644_473_600_000
}

pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as i64
}

/// Apple Music puts "Artist — Album" in the artist field.
fn split_artist(s: &str) -> (&str, &str) {
    s.split_once(" — ").unwrap_or((s, ""))
}

/// A picture and a page for what's playing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    pub art: Option<String>,
    pub link: Option<String>,
}

/// Looks something up once, in the background, each time what's playing changes.
#[derive(Default)]
pub struct Lookup {
    of: Option<Now>,
    asked: Option<Instant>,
    /// None until there's an answer, even if that is "nothing found".
    found: Arc<Mutex<Option<Found>>>,
}

impl Lookup {
    /// `find` gives None when it couldn't ask, such as offline, and is then tried again.
    pub fn get(&mut self, n: &Now, find: fn(&Now) -> Option<Found>) -> Found {
        let retry = self.found.lock().unwrap().is_none() && self.asked.is_some_and(|t| t.elapsed() > Duration::from_secs(30));
        if retry || !self.of.as_ref().is_some_and(|o| o.same_track(n)) {
            self.asked = Some(Instant::now());
            self.of = Some(n.clone());
            self.found = Arc::default();
            let (found, n) = (self.found.clone(), n.clone());
            std::thread::spawn(move || {
                let result = find(&n);
                *found.lock().unwrap() = result;
            });
        }
        self.found.lock().unwrap().clone().unwrap_or_default()
    }
}

/// Longer than this and it's no longer a break in listening.
const PAUSED_FOR: i64 = 15 * 60 * 1000;

/// Everything playing, then everything just paused, in apps that tell Windows about it, with the app's ID.
pub fn playing() -> Vec<(String, Now)> {
    let mut found = sessions(|status| status == Status::Playing || status == Status::Paused);
    found.retain(|(_, n)| n.paused.is_none_or(|at| now_ms() - (n.start + at) < PAUSED_FOR));
    found.sort_by_key(|(_, n)| n.paused.is_some());
    found
}

/// Kept open, because Windows never frees what each new one costs it.
/// Renewed now and then, in case Windows restarted its media service.
static MANAGER: Mutex<Option<(Instant, Sessions)>> = Mutex::new(None);

fn all_sessions() -> Result<Vec<Session>> {
    let mut open = MANAGER.lock().unwrap();
    let manager = match open.take().filter(|(since, _)| since.elapsed() < Duration::from_secs(600)) {
        Some(m) => m,
        None => (Instant::now(), Sessions::RequestAsync()?.get()?),
    };
    let found = manager.1.GetSessions()?.into_iter().collect();
    *open = Some(manager);
    Ok(found)
}

pub fn sessions(wanted: fn(Status) -> bool) -> Vec<(String, Now)> {
    all_sessions().unwrap_or_default().iter().filter_map(|s| read_session(s, wanted).ok().flatten()).collect()
}

fn read_session(s: &Session, wanted: fn(Status) -> bool) -> Result<Option<(String, Now)>> {
    let status = s.GetPlaybackInfo()?.PlaybackStatus()?;
    if !wanted(status) {
        return Ok(None);
    }
    let p = s.TryGetMediaPropertiesAsync()?.get()?;
    let title = p.Title()?.to_string_lossy();
    if title.is_empty() {
        return Ok(None); // between songs
    }
    let t = s.GetTimelineProperties()?;
    let (pos, len) = (t.Position()?.Duration / 10_000, t.EndTime()?.Duration / 10_000);
    let as_of = unix_ms(t.LastUpdatedTime()?.UniversalTime);
    let paused = (status == Status::Paused).then_some(pos);
    let start = if as_of > 0 || paused.is_some() { as_of } else { now_ms() } - pos;
    let now = Now { title, subtitle: p.Artist()?.to_string_lossy(), album: p.AlbumTitle()?.to_string_lossy(), start, end: (len > 0).then_some(start + len), paused, ..Default::default() };
    Ok(Some((s.SourceAppUserModelId()?.to_string_lossy(), now)))
}

/// One app's media from second to second.
#[derive(Default)]
pub struct Track {
    last: Option<Now>,
    lookup: Lookup,
}

impl Track {
    pub fn music(&mut self, playing: &[(String, Now)], with_art: bool) -> Option<Now> {
        let (_, now) = playing.iter().find(|(id, _)| id.starts_with("AppleInc.AppleMusicWin_"))?;
        let (artist, album) = split_artist(&now.subtitle);
        let mut now = self.steady(Now { subtitle: artist.into(), album: album.into(), ..now.clone() });
        if with_art {
            Found { art: now.art, link: now.link } = self.lookup.get(&now, find_cover);
        }
        now.icon = Some(icon_url("apple-music"));
        Some(now)
    }

    /// Any other app: its media if it shares some and `media` is on, else how long it has been open.
    /// Something paused only counts when `listening`.
    pub fn app(&mut self, exe: &str, name: &str, media: bool, listening: bool, with_art: bool, playing: &[(String, Now)], windows: &[Window]) -> Option<Now> {
        let window = windows.iter().find(|w| w.exe() == exe)?;
        let mut now = match playing.iter().find(|(id, n)| media && (listening || n.paused.is_none()) && belongs(id, &window.path)) {
            Some((_, now)) => self.steady(now.clone()),
            None => Now { start: started(window.pid)?, ..Default::default() },
        };
        let names = Now { title: name.into(), subtitle: exe.trim_end_matches(".exe").into(), ..Default::default() };
        let own = if with_art { self.lookup.get(&names, find_icon).art } else { None };
        now.icon = Some(own.unwrap_or_else(|| icon_url("windows-11")));
        Some(now)
    }

    /// Keeps the same times until there are better ones, so Discord isn't updated over a wobble.
    pub fn steady(&mut self, mut now: Now) -> Now {
        let same = |l: &&Now| l.same_track(&now) && l.end.is_some() == now.end.is_some() && same_start(l.start, now.start);
        if let Some(last) = self.last.as_ref().filter(same).filter(|_| now.paused.is_none()) {
            (now.start, now.end) = (last.start, last.end);
        }
        // Resuming starts afresh: a short pause would pass for a wobble.
        self.last = Some(now.clone()).filter(|n| n.paused.is_none());
        now
    }
}

/// Players tell time in whole seconds, so a start is up to a second late and the earliest one is the truest.
/// Much later than that, it was a seek or a stall.
fn same_start(last: i64, new: i64) -> bool {
    (-200..1500).contains(&(new - last))
}

/// Whether a media session's app ID ("Brave", "Spotify.exe", "Name_publisher!App") is the program at `path`.
pub fn belongs(id: &str, path: &str) -> bool {
    let (id, path) = (id.to_lowercase(), path.to_lowercase());
    if let Some((name, _)) = id.split_once('!').and_then(|(family, _)| family.rsplit_once('_')) {
        return path.contains(&format!(r"\{name}_"));
    }
    let stem = Path::new(&path).file_stem().unwrap_or_default().to_string_lossy();
    id.strip_prefix(&*stem).is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

/// Reads JSON from `url` with `term` added to its end.
fn search(url: &str, term: &str) -> Option<Value> {
    let term = Uri::EscapeComponent(&HSTRING::from(term)).ok()?;
    let url = Uri::CreateUri(&HSTRING::from(format!("{url}{term}"))).ok()?;
    let body = HttpClient::new().ok()?.GetStringAsync(&url).ok()?.get().ok()?;
    serde_json::from_str(&body.to_string_lossy()).ok()
}

fn is(v: &Value, want: &str) -> bool {
    v.as_str().is_some_and(|s| s.to_lowercase() == want.to_lowercase())
}

/// Icons by name, from the open Dashboard Icons collection.
pub fn icon_url(name: &str) -> String {
    format!("https://cdn.jsdelivr.net/gh/homarr-labs/dashboard-icons/png/{name}.png")
}

/// The icon a site uses for itself, through Google. For services whose icon above is a bare black logo, or missing.
pub fn site_icon(host: &str) -> String {
    format!("https://www.google.com/s2/favicons?domain={host}&sz=128")
}

/// "Visual Studio Code" is visual-studio-code there.
fn icon_name(app: &str) -> String {
    app.to_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join("-")
}

/// An icon with exactly the app's name (the title), or its file's name (the subtitle).
fn find_icon(n: &Now) -> Option<Found> {
    let exists = |url: &String| -> Result<bool> { HttpClient::new()?.GetAsync(&Uri::CreateUri(&HSTRING::from(url))?)?.get()?.IsSuccessStatusCode() };
    let names = [icon_name(&n.title), icon_name(&n.subtitle)];
    for url in names.iter().filter(|n| !n.is_empty()).map(|n| icon_url(n)) {
        if exists(&url).ok()? {
            return Some(Found { art: Some(url), link: None });
        }
    }
    Some(Found::default())
}

/// A show's poster and official page from TVmaze's public API. It has no films.
pub fn find_poster(n: &Now) -> Option<Found> {
    Some(pick_poster(&search("https://api.tvmaze.com/search/shows?q=", &n.title)?, &n.title).unwrap_or_default())
}

/// Only a show with exactly this name, and Apple's own if several share it.
fn pick_poster(found: &Value, title: &str) -> Option<Found> {
    let shows = || found.as_array().into_iter().flatten().map(|r| &r["show"]).filter(|s| is(&s["name"], title));
    let apples = shows().find(|s| s["webChannel"]["name"].as_str().is_some_and(|c| c.starts_with("Apple TV")));
    let show = apples.or_else(|| shows().next())?;
    let text = |v: &Value| v.as_str().map(String::from);
    Some(Found { art: text(&show["image"]["original"]), link: text(&show["officialSite"]) })
}

/// Cover art from Apple's public search.
/// shortcut: searches the US store, pass the user's country if songs sold only elsewhere lack covers
fn find_cover(n: &Now) -> Option<Found> {
    Some(pick_cover(&search("https://itunes.apple.com/search?entity=song&limit=25&term=", &format!("{} {}", n.title, n.subtitle))?, n).unwrap_or_default())
}

/// The same album's cover, else one from the same song by the same artist. No cover beats a wrong one.
fn pick_cover(found: &Value, n: &Now) -> Option<Found> {
    let songs = found["results"].as_array()?;
    let by_artist = || songs.iter().filter(|r| is(&r["artistName"], &n.subtitle));
    let album = by_artist().find(|r| is(&r["collectionName"], &n.album));
    let song = by_artist().find(|r| is(&r["trackName"], &n.title) && is(&r["collectionName"], &n.album)).or_else(|| by_artist().find(|r| is(&r["trackName"], &n.title)));
    let art = album.or(song)?["artworkUrl100"].as_str()?.replace("100x100", "512x512");
    // The album's address points at whichever of its songs was found; without that part it's the album.
    let link = match song {
        Some(r) => r["trackViewUrl"].as_str(),
        None => album.and_then(|r| r["collectionViewUrl"].as_str()?.split('?').next()),
    };
    Some(Found { art: Some(art), link: link.map(String::from) })
}

#[derive(Default)]
pub struct Tv {
    now: Option<Now>,
    seen: Option<Instant>,
    lookup: Lookup,
}

/// What Apple TV's player controls say. Times are in milliseconds.
#[derive(Clone, Debug, PartialEq)]
struct Controls {
    subtitle: String,
    played: i64,
    left: Option<i64>,
}

impl Tv {
    pub fn read(&mut self, windows: &[Window], with_art: bool) -> Option<Now> {
        let player = if tv_has_sound().unwrap_or(false) { tv_player(windows) } else { None };
        let mut now = self.step(player.map(|w| w.title.as_str()), player.and_then(|w| tv_controls(w.hwnd).ok()), Instant::now(), now_ms())?;
        if with_art {
            // By the show alone, so the poster stays when the episode changes.
            let found = self.lookup.get(&Now { title: now.title.clone(), ..Default::default() }, find_poster);
            now.art = found.art;
            now.link = found.link.filter(|l| l.starts_with("https://tv.apple.com/"));
        }
        now.icon = Some(site_icon("tv.apple.com"));
        Some(now)
    }

    /// The controls are only readable while they're on screen, which includes every seek and pause.
    /// In between, this counts on by itself, leaving out the time spent paused.
    fn step(&mut self, title: Option<&str>, controls: Option<Controls>, at: Instant, ms: i64) -> Option<Now> {
        let gap = self.seen.map(|s| at - s).unwrap_or_default();
        let Some(title) = title else {
            // Seeking and buffering are silent too, so the status outlives a short silence.
            return self.now.clone().filter(|_| gap <= Duration::from_secs(5));
        };
        self.seen = Some(at);
        let mut n = match self.now.take() {
            Some(n) if n.title == title => n,
            _ => Now { title: title.into(), start: ms, ..Default::default() },
        };
        if gap > Duration::from_secs(1) {
            n.start += gap.as_millis() as i64;
            n.end = n.end.map(|e| e + gap.as_millis() as i64);
        }
        if let Some(c) = controls {
            let start = ms - c.played;
            if n.subtitle != c.subtitle || n.end.is_some() != c.left.is_some() || !same_start(n.start, start) {
                n = Now { title: n.title, subtitle: c.subtitle, start, end: c.left.map(|left| ms + left), ..Default::default() };
            }
        }
        // The next episode started and its controls haven't been seen yet: better no episode than the old one.
        if let Some(end) = n.end.filter(|e| ms > e + 3000) {
            n = Now { title: n.title, start: end, ..Default::default() };
        }
        self.now = Some(n);
        self.now.clone()
    }
}

/// "1:02:33", "00:47" or "-26:35" in milliseconds.
fn clock(s: &str) -> Option<i64> {
    let digits: String = s.chars().filter(|c| c.is_ascii_digit() || *c == ':').collect();
    digits.split(':').try_fold(0, |t, part| Some(t * 60 + part.parse::<i64>().ok()?)).map(|s| s * 1000)
}

fn tv_controls(player: HWND) -> Result<Controls> {
    unsafe {
        let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_ALL)?;
        let root = uia.ElementFromHandle(player)?;
        let text = |id: &str| -> Result<String> {
            let named = uia.CreatePropertyCondition(UIA_AutomationIdPropertyId, &VARIANT::from(id))?;
            Ok(root.FindFirst(TreeScope_Descendants, &named)?.CurrentName()?.to_string())
        };
        // Without a time these are the "next episode" buttons, which name an episode that isn't on yet.
        let played = clock(&text("PlaybackTimeTextBlock")?).ok_or_else(windows::core::Error::empty)?;
        let left = text("TimeRemainingTextBlock").ok().and_then(|t| clock(&t));
        Ok(Controls { subtitle: text("SubtitleTextBlock").unwrap_or_default(), played, left })
    }
}

/// The player's window is named after what's on; the browsing one is just "Apple TV".
fn tv_player(windows: &[Window]) -> Option<&Window> {
    windows.iter().find(|w| w.exe() == "appletv.exe" && w.title != "Apple TV")
}

/// Apple TV has no Windows media session, but its package has an active audio stream while it plays.
/// shortcut: only the default output device, check every device if people send Apple TV elsewhere
fn tv_has_sound() -> Result<bool> {
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let manager: IAudioSessionManager2 = devices.GetDefaultAudioEndpoint(eRender, eConsole)?.Activate(CLSCTX_ALL, None)?;
        let sessions = manager.GetSessionEnumerator()?;
        for i in 0..sessions.GetCount()? {
            let s = sessions.GetSession(i)?;
            if s.GetState()? == AudioSessionStateActive && exe_path(s.cast::<IAudioSessionControl2>()?.GetProcessId()?).contains(r"\AppleInc.AppleTVWin_") {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

pub struct Window {
    pub hwnd: HWND,
    pid: u32,
    pub title: String,
    pub path: String,
}

impl Window {
    /// The program's file name in lower case, which is how the settings remember it.
    pub fn exe(&self) -> String {
        Path::new(&self.path).file_name().unwrap_or_default().to_string_lossy().to_lowercase()
    }
}

/// Every visible window with a title.
pub fn windows() -> Vec<Window> {
    unsafe extern "system" fn each(hwnd: HWND, out: LPARAM) -> BOOL {
        unsafe {
            let (mut text, mut pid, mut cloaked) = ([0u16; 512], 0, 0u32);
            let n = GetWindowTextW(hwnd, &mut text) as usize;
            // Windows keeps suspended Store apps around as invisible ("cloaked") windows.
            let _ = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &mut cloaked as *mut _ as _, 4);
            if n > 0 && cloaked == 0 && IsWindowVisible(hwnd).as_bool() {
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
                (*(out.0 as *mut Vec<Window>)).push(Window { hwnd, pid, title: String::from_utf16_lossy(&text[..n]), path: exe_path(pid) });
            }
            true.into()
        }
    }
    let mut found: Vec<Window> = Vec::new();
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&mut found as *mut _ as isize)) };
    found
}

#[derive(Debug, Serialize)]
pub struct OpenApp {
    exe: String,
    name: String,
}

/// The apps that can be added: open now, once each, without Apple's two, this one or Windows' own shell.
/// shortcut: older Store apps all run in applicationframehost.exe, look inside its windows if people want those
pub fn open_apps() -> Vec<OpenApp> {
    let me = std::env::current_exe().unwrap_or_default().file_name().unwrap_or_default().to_string_lossy().to_lowercase();
    let mut apps: Vec<OpenApp> = Vec::new();
    for w in windows() {
        let exe = w.exe();
        let skip = ["", "applemusic.exe", "appletv.exe", "applicationframehost.exe", "explorer.exe", "textinputhost.exe", &me];
        if !skip.contains(&exe.as_str()) && !apps.iter().any(|a| a.exe == exe) {
            let stem = Path::new(&w.path).file_stem().unwrap_or_default().to_string_lossy().into_owned();
            let name = description(&w.path).ok().filter(|d| !d.trim().is_empty()).unwrap_or(stem);
            apps.push(OpenApp { name: name.trim_end_matches(".exe").to_string(), exe });
        }
    }
    apps.sort_by_key(|a| a.name.to_lowercase());
    apps
}

/// The name a program gives itself, such as "Visual Studio Code" for Code.exe.
fn description(path: &str) -> Result<String> {
    unsafe {
        let item: IShellItem2 = SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
        let text = item.GetString(&PKEY_FileDescription)?;
        let name = String::from_utf16_lossy(text.as_wide());
        CoTaskMemFree(Some(text.0 as _));
        Ok(name)
    }
}

/// When a program was started, in Unix milliseconds.
fn started(pid: u32) -> Option<i64> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let (mut start, mut other) = (FILETIME::default(), [FILETIME::default(); 3]);
        let [exit, kernel, user] = &mut other;
        let ok = GetProcessTimes(process, &mut start, exit, kernel, user);
        let _ = CloseHandle(process);
        ok.ok()?;
        Some(unix_ms((start.dwHighDateTime as i64) << 32 | start.dwLowDateTime as i64))
    }
}

fn exe_path(pid: u32) -> String {
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return String::new() };
        let mut path = [0u16; 1024];
        let mut len = path.len() as u32;
        let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut len);
        let _ = CloseHandle(process);
        if ok.is_ok() { String::from_utf16_lossy(&path[..len as usize]) } else { String::new() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song() -> Now {
        Now { title: "3005".into(), subtitle: "Childish Gambino".into(), album: "Because the Internet".into(), start: 1000, end: Some(235_000), ..Default::default() }
    }

    #[test]
    fn artist_and_album_are_split() {
        assert_eq!(split_artist("Childish Gambino — Because the Internet"), ("Childish Gambino", "Because the Internet"));
        assert_eq!(split_artist("Someone"), ("Someone", ""));
    }

    #[test]
    fn text_fits_discords_limits() {
        assert_eq!(field("7").chars().count(), 2);
        assert_eq!(field(&"é".repeat(200)).chars().count(), 128);
    }

    #[test]
    fn activity_leaves_out_what_is_unknown() {
        let tv = Now { title: "Still Up".into(), start: 5, ..Default::default() };
        assert_eq!(tv.activity("Apple TV", 3, 0), json!({ "name": "Apple TV", "type": 3, "details": "Still Up", "timestamps": { "start": 5 } }));
        assert_eq!(Now { start: 5, ..Default::default() }.activity("Blender", 0, 0), json!({ "name": "Blender", "type": 0, "timestamps": { "start": 5 } }));
        assert_eq!(song().activity("Apple Music", 2, 0)["timestamps"], json!({ "start": 1000, "end": 235_000 }));
    }

    #[test]
    fn art_comes_from_the_right_album_or_not_at_all() {
        let r = |artist: &str, album: &str, url: &str| json!({ "artistName": artist, "collectionName": album, "trackName": "V. 3005", "artworkUrl100": url, "trackViewUrl": "https://song", "collectionViewUrl": "https://album?i=1" });
        let found = json!({ "results": [r("Cover Band", "Because the Internet", "bad"), r("Childish Gambino", "Kauai", "other"), r("Childish Gambino", "because the internet", "https://x/100x100bb.jpg")] });
        let hit = pick_cover(&found, &song()).unwrap();
        assert_eq!((hit.art.as_deref(), hit.link.as_deref()), (Some("https://x/512x512bb.jpg"), Some("https://album")));
        assert_eq!(pick_cover(&found, &Now { title: "V. 3005".into(), ..song() }).unwrap().link.as_deref(), Some("https://song"));
        assert_eq!(pick_cover(&json!({ "results": [r("Cover Band", "Because the Internet", "bad")] }), &song()), None);
    }

    #[test]
    fn posters_need_the_exact_name_and_prefer_apples_show() {
        let r = |name: &str, channel: &str, url: &str| json!({ "show": { "name": name, "webChannel": { "name": channel }, "image": { "original": url } } });
        let art = |found: Value| pick_poster(&found, "Still Up").and_then(|f| f.art);
        let found = json!([r("Still Up Late", "Apple TV", "bad"), r("still up", "Netflix", "other"), r("Still Up", "Apple TV", "right")]);
        assert_eq!(art(found).as_deref(), Some("right"));
        assert_eq!(art(json!([r("Still Up", "Netflix", "other")])).as_deref(), Some("other"));
        assert_eq!(art(json!([r("Still Up Late", "Apple TV", "bad")])), None);
        assert_eq!(art(json!([{ "show": { "name": "Still Up", "webChannel": null, "image": null } }])), None);
    }

    #[test]
    fn icons_and_buttons_are_sent() {
        let both = Now { art: Some("https://art".into()), icon: Some("https://icon".into()), link: Some("https://page".into()), ..song() }.activity("Apple Music", 2, 0);
        assert_eq!(both["assets"], json!({ "large_image": "https://art", "large_text": "Because the Internet", "small_image": "https://icon", "small_text": "Apple Music" }));
        assert_eq!(both["buttons"], json!([{ "label": "Listen on Apple Music", "url": "https://page" }]));
        let plain = Now { icon: Some("https://icon".into()), link: Some("javascript:alert(1)".into()), ..Default::default() }.activity("Netflix", 3, 0);
        assert_eq!((&plain["assets"], &plain["buttons"]), (&json!({ "large_image": "https://icon" }), &Value::Null));
        assert_eq!(icon_name("Visual Studio  Code"), "visual-studio-code");
    }

    #[test]
    fn clocks_are_read() {
        assert_eq!((clock("00:47"), clock("-26:35"), clock("1:02:33"), clock("--")), (Some(47_000), Some(1_595_000), Some(3_753_000), None));
    }

    #[test]
    fn tv_counts_on_between_looks_at_the_controls() {
        let (mut tv, t, s) = (Tv::default(), Instant::now(), Duration::from_secs);
        let on = |episode: &str, played: i64, left: i64| Some(Controls { subtitle: episode.into(), played: played * 1000, left: Some(left * 1000) });
        // Unknown episode at first, then the controls show up.
        assert_eq!(tv.step(Some("Still Up"), None, t, 0).unwrap().subtitle, "");
        let e4 = tv.step(Some("Still Up"), on("S1, E4", 60, 100), t + s(1), 1_000).unwrap();
        assert_eq!((e4.subtitle.as_str(), e4.start, e4.end), ("S1, E4", -59_000, Some(101_000)));
        // The clock's second is nearly over, and then there's a short silence: neither changes anything.
        assert_eq!(tv.step(Some("Still Up"), on("S1, E4", 60, 100), t + s(2), 1_900).unwrap(), e4);
        assert_eq!(tv.step(None, None, t + s(4), 4_000).unwrap(), e4);
        // A pause clears it, and afterwards the time paused doesn't count.
        assert_eq!(tv.step(None, None, t + s(30), 30_000), None);
        let resumed = tv.step(Some("Still Up"), None, t + s(42), 42_000).unwrap();
        assert_eq!((resumed.start, resumed.end), (-19_000, Some(141_000)));
        // A seek moves it.
        assert_eq!(tv.step(Some("Still Up"), on("S1, E4", 10, 150), t + s(43), 43_000).unwrap().start, 33_000);
        // Past the end without controls, the old episode isn't claimed any more.
        tv.seen = Some(t + s(199));
        let next = tv.step(Some("Still Up"), None, t + s(200), 200_000).unwrap();
        assert_eq!((next.subtitle.as_str(), next.start, next.end), ("", 193_000, None));
    }

    #[test]
    fn times_settle_on_the_truest_reading() {
        let mut t = Track::default();
        let mut start = |start: i64, paused: Option<i64>| t.steady(Now { start, end: Some(start + 9000), paused, ..song() }).start;
        assert_eq!([start(1900, None), start(1000, None), start(1950, None)], [1900, 1000, 1000]);
        // A two second jump back, then a stall.
        assert_eq!([start(3000, None), start(4600, None)], [3000, 4600]);
        // A second's pause counts, although it's no more than a wobble.
        assert_eq!([start(4700, Some(20)), start(5600, None)], [4700, 5600]);
    }

    #[test]
    fn paused_is_said_without_a_running_clock() {
        let a = Now { paused: Some(60_000), ..song() }.activity("Apple Music", 2, 0);
        assert_eq!((&a["details"], &a["state"], &a["timestamps"]), (&json!("3005"), &json!("Paused · Childish Gambino"), &Value::Null));
        assert_eq!(Now { subtitle: String::new(), paused: Some(0), ..song() }.activity("SoundCloud", 2, 0)["state"], json!("Paused"));
    }

    #[test]
    fn the_headline_is_the_chosen_line() {
        let line = |n: &Now, kind, headline| {
            let a = n.activity("Apple Music", kind, headline);
            [&a["status_display_type"], &a["details"], &a["state"]].map(|v| v.to_string())
        };
        let (song, no_artist) = (song(), Now { subtitle: String::new(), ..song() });
        assert_eq!(line(&song, 2, 0), ["null", "\"3005\"", "\"Childish Gambino\""]);
        assert_eq!(line(&song, 2, 1), ["1", "\"3005\"", "\"Childish Gambino\""]);
        assert_eq!(line(&song, 2, 2), ["2", "\"3005\"", "\"Childish Gambino\""]);
        assert_eq!(line(&song, 2, 3), ["2", "\"3005 - Childish Gambino\"", "null"]);
        // Without an artist it's the app or the song.
        assert_eq!((&line(&no_artist, 2, 1)[0], &line(&no_artist, 2, 3)[1]), (&"null".to_string(), &"\"3005\"".to_string()));
        // An app that's only open has nothing but its name.
        assert_eq!(line(&Now::default(), 3, 3), ["null"; 3]);
    }

    #[test]
    fn a_failed_lookup_is_tried_again() {
        let mut l = Lookup::default();
        let mut art = |find: fn(&Now) -> Option<Found>| {
            l.get(&song(), find);
            std::thread::sleep(Duration::from_millis(50));
            l.asked = Instant::now().checked_sub(Duration::from_secs(31));
            l.found.lock().unwrap().clone()
        };
        assert_eq!(art(|_| None), None);
        assert_eq!(art(|_| Some(Found::default())), Some(Found::default()));
        // "Nothing found" is an answer, so it isn't asked again.
        assert_eq!(art(|_| panic!()), Some(Found::default()));
    }

    #[test]
    fn media_is_matched_to_its_program() {
        assert!(belongs("Brave", r"C:\Program Files\Brave\brave.exe"));
        assert!(belongs("Spotify.exe", r"C:\x\Spotify.exe"));
        assert!(belongs("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify", r"C:\Program Files\WindowsApps\SpotifyAB.SpotifyMusic_1.2_x64__zpdnekdrzrea0\Spotify.exe"));
        assert!(!belongs("Brave", r"C:\x\bravery.exe") && !belongs("Codeium", r"C:\x\code.exe"));
    }

    /// Prints what's playing on this PC: cargo test -- --ignored --nocapture
    #[test]
    #[ignore]
    fn live() {
        let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED) };
        let open = super::windows();
        println!("playing {:?}\ntv sound {:?} player {:?} controls {:?}", playing(), tv_has_sound(), tv_player(&open).map(|w| &w.title), tv_player(&open).map(|w| tv_controls(w.hwnd)));
        println!("apps {:?}\ncover {:?}\nposter {:?}", open_apps(), find_cover(&song()), find_poster(&Now { title: "Still Up".into(), ..Default::default() }));
        println!("icon {:?}", find_icon(&Now { title: "Brave Browser".into(), subtitle: "brave".into(), ..Default::default() }));
    }
}
