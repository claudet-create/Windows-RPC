//! What's particular to Windows: media sessions, windows, Apple TV's player, browser tabs and Discord's pipe.
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::Value;
use windows::Foundation::Uri;
use windows::Media::Control::{GlobalSystemMediaTransportControlsSession as Session, GlobalSystemMediaTransportControlsSessionManager as Sessions, GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status};
use windows::Web::Http::HttpClient;
use windows::Win32::Foundation::{CloseHandle, ERROR_FILE_NOT_FOUND, FILETIME, HANDLE, HWND, LPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Media::Audio::{AudioSessionStateActive, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender};
use windows::Win32::Storage::EnhancedStorage::PKEY_FileDescription;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::Pipes::PeekNamedPipe;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW};
use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation, TreeScope_Descendants, UIA_AutomationIdPropertyId, UIA_CONTROLTYPE_ID, UIA_ControlTypePropertyId, UIA_EditControlTypeId, UIA_TabItemControlTypeId, UIA_ValueValuePropertyId};
use windows::Win32::UI::Shell::{IShellItem2, SHCreateItemFromParsingName};
use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible};
use windows::core::{BOOL, BSTR, HSTRING, Interface, PWSTR, Result, w};

use crate::media::{Lookup, Now, OpenApp, belongs, now_ms, same_start, with_poster};
use crate::sites::{SITES, Site, by_host, signed_by, video_id};

/// The start of Apple Music's app ID.
pub const MUSIC: &str = "AppleInc.AppleMusicWin_";
/// For an app without an icon of its own.
pub const ICON: &str = "windows-11";

/// Windows counts 100 ns steps from 1601; this is Unix milliseconds.
fn unix_ms(windows: i64) -> i64 {
    windows / 10_000 - 11_644_473_600_000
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

/// What's playing or paused, by app ID.
pub fn sessions() -> Vec<(String, Now)> {
    all_sessions().unwrap_or_default().iter().filter_map(|s| read_session(s).ok().flatten()).collect()
}

fn read_session(s: &Session) -> Result<Option<(String, Now)>> {
    let status = s.GetPlaybackInfo()?.PlaybackStatus()?;
    if status != Status::Playing && status != Status::Paused {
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
        let now = self.step(player.map(|w| w.title.as_str()), player.and_then(|w| tv_controls(w.hwnd).ok()), Instant::now(), now_ms())?;
        Some(with_poster(now, &mut self.lookup, with_art))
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
    hwnd: HWND,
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
pub fn started(window: &Window) -> Option<i64> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, window.pid).ok()?;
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

const BROWSERS: [&str; 7] = ["brave.exe", "chrome.exe", "msedge.exe", "firefox.exe", "opera.exe", "vivaldi.exe", "arc.exe"];

fn is_private(window: &str) -> bool {
    ["(Private)", "(Incognito)", "InPrivate", "Private Browsing"].iter().any(|p| window.contains(p))
}

/// Reading tabs makes a browser do extra work, so it's tried a few times for each new title and then left alone.
#[derive(Default)]
struct Tries {
    count: u8,
    last: Option<Instant>,
}

impl Tries {
    fn again(&mut self) -> bool {
        let due = self.count < 5 && self.last.is_none_or(|t| t.elapsed() > Duration::from_secs(3));
        if due {
            self.count += 1;
            self.last = Some(Instant::now());
        }
        due
    }
}

/// What's known about the page playing in one browser.
#[derive(Default)]
struct Seen {
    title: String,
    site: Option<&'static Site>,
    video: Option<String>,
    tab_tries: Tries,
    video_tries: Tries,
}

/// Works out which site a browser is playing.
#[derive(Default)]
pub struct Pages {
    seen: HashMap<String, Seen>,
}

impl Pages {
    /// The site, and the video's ID on YouTube.
    pub fn recognise(&mut self, id: &str, now: &Now, windows: &[Window]) -> Option<(&'static Site, Option<String>)> {
        if let Some(site) = SITES.iter().find(|s| !s.package.is_empty() && id.starts_with(s.package)) {
            return Some((site, None));
        }
        // Firefox's ID is a hash of where it's installed; this is the usual place.
        let own = |w: &&Window| BROWSERS.contains(&w.exe().as_str()) && (belongs(id, &w.path) || (w.exe() == "firefox.exe" && id.starts_with("308046B0AF4A39CB")));
        let windows: Vec<&Window> = windows.iter().filter(own).filter(|w| !is_private(&w.title)).collect();
        // Browsers hide what a private window plays, leaving no artist.
        if windows.is_empty() || now.subtitle.is_empty() {
            return None;
        }
        let seen = self.seen.entry(id.into()).or_default();
        if seen.title != now.title {
            *seen = Seen { title: now.title.clone(), ..Default::default() };
        }
        // The window is named after the tab in front.
        let front = windows.iter().find(|w| w.title.contains(&now.title));
        if seen.site.is_none() {
            seen.site = front.and_then(|w| signed_by(&w.title)).or_else(|| by_host(&now.subtitle));
        }
        if seen.site.is_none() && seen.tab_tries.again() {
            let tabs: Vec<String> = windows.iter().flat_map(|w| texts(w, UIA_TabItemControlTypeId, false).unwrap_or_default()).collect();
            seen.site = from_tabs(&tabs, &now.title);
        }
        if let (Some(w), Some("YouTube"), None) = (front, seen.site.map(|s| s.name), &seen.video) {
            if seen.video_tries.again() {
                seen.video = texts(w, UIA_EditControlTypeId, true).unwrap_or_default().iter().find_map(|url| video_id(url).map(String::from));
            }
        }
        Some((seen.site?, seen.video.clone()))
    }
}

/// The tab named after what's playing, else the one the browser marks as making sound.
/// shortcut: the mark is only known in English, add other languages if background tabs aren't recognised there
fn from_tabs(tabs: &[String], title: &str) -> Option<&'static Site> {
    let named = tabs.iter().filter(|t| t.contains(title));
    named.chain(tabs.iter().filter(|t| t.contains("Audio playing"))).find_map(|t| signed_by(t))
}

/// The names, or typed values, of every control of one kind in a window.
fn texts(window: &Window, kind: UIA_CONTROLTYPE_ID, values: bool) -> Result<Vec<String>> {
    unsafe {
        let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_ALL)?;
        let root = uia.ElementFromHandle(window.hwnd)?;
        if is_private(&root.CurrentName()?.to_string()) {
            return Ok(Vec::new());
        }
        let found = root.FindAll(TreeScope_Descendants, &uia.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(kind.0))?)?;
        let read = |i| -> Result<String> {
            let e = found.GetElement(i)?;
            Ok(if values { BSTR::try_from(&e.GetCurrentPropertyValue(UIA_ValueValuePropertyId)?)? } else { e.CurrentName()? }.to_string())
        };
        Ok((0..found.Length()?).filter_map(|i| read(i).ok()).collect())
    }
}

/// Tells a start with Windows from one by hand.
pub const STARTUP_ARG: &str = "--startup";

/// Through the current user's Run key.
pub fn start_at_sign_in(name: &str, on: bool) -> Result<()> {
    let (key, name) = (w!(r"Software\Microsoft\Windows\CurrentVersion\Run"), HSTRING::from(name));
    unsafe {
        if on {
            let command = HSTRING::from(format!("\"{}\" {STARTUP_ARG}", std::env::current_exe()?.display()));
            RegSetKeyValueW(HKEY_CURRENT_USER, key, &name, REG_SZ.0, Some(command.as_ptr() as _), (command.len() as u32 + 1) * 2).ok()
        } else {
            let gone = RegDeleteKeyValueW(HKEY_CURRENT_USER, key, &name);
            if gone == ERROR_FILE_NOT_FOUND { Ok(()) } else { gone.ok() }
        }
    }
}

/// Discord's local connection.
pub type Pipe = File;

pub fn open_pipe(n: u32) -> Option<Pipe> {
    OpenOptions::new().read(true).write(true).open(format!(r"\\.\pipe\discord-ipc-{n}")).ok()
}

pub fn discord_is_running() -> bool {
    std::fs::read_dir(r"\\.\pipe\").is_ok_and(|d| d.flatten().any(|e| e.file_name().to_string_lossy().starts_with("discord-ipc-")))
}

/// How many bytes can be read without waiting.
pub fn waiting(pipe: &Pipe) -> io::Result<u32> {
    let mut n = 0;
    unsafe { PeekNamedPipe(HANDLE(pipe.as_raw_handle()), None, 0, None, Some(&mut n), None) }
        .map_err(|_| io::Error::from(io::ErrorKind::NotFound))?;
    Ok(n)
}

/// Windows' accent colour.
pub fn accent() -> Option<String> {
    use windows::UI::ViewManagement::{UIColorType, UISettings};
    let c = UISettings::new().ok()?.GetColorValue(UIColorType::Accent).ok()?;
    Some(format!("#{:02X}{:02X}{:02X}", c.R, c.G, c.B))
}

/// For every thread that asks the system something.
pub fn init() {
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
}


/// Reads JSON from `url` with `term` added to its end.
pub fn get_json(url: &str, term: &str) -> Option<Value> {
    let term = Uri::EscapeComponent(&HSTRING::from(term)).ok()?;
    let url = Uri::CreateUri(&HSTRING::from(format!("{url}{term}"))).ok()?;
    let body = HttpClient::new().ok()?.GetStringAsync(&url).ok()?.get().ok()?;
    serde_json::from_str(&body.to_string_lossy()).ok()
}

/// Whether there's a file at `url`, or None when it couldn't ask.
pub fn exists(url: &str) -> Option<bool> {
    let read = || -> Result<bool> { HttpClient::new()?.GetAsync(&Uri::CreateUri(&HSTRING::from(url))?)?.get()?.IsSuccessStatusCode() };
    read().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media;
    use crate::sites::Streaming;

    fn name(s: Option<&Site>) -> &str {
        s.map_or("", |s| s.name)
    }

    #[test]
    fn the_playing_tab_beats_other_tabs() {
        let tabs = ["Loki | Disney+", "Song - SoundCloud - Audio playing", "Clip - YouTube"].map(String::from);
        assert_eq!(name(from_tabs(&tabs, "Clip")), "YouTube");
        assert_eq!(name(from_tabs(&tabs, "Something else")), "SoundCloud");
        assert_eq!(name(from_tabs(&tabs[..1], "Something else")), "");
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

    /// Prints what's playing on this PC: cargo test -- --ignored --nocapture
    #[test]
    #[ignore]
    fn live() {
        init();
        let open = super::windows();
        println!("playing {:?}\ntv sound {:?} player {:?} controls {:?}", media::playing(), tv_has_sound(), tv_player(&open).map(|w| &w.title), tv_player(&open).map(|w| tv_controls(w.hwnd)));
        println!("apps {:?}", open_apps());
    }
    /// Prints the streaming site that's playing or paused: cargo test -- --ignored --nocapture
    #[test]
    #[ignore]
    fn live_site() {
        init();
        let (mut playing, mut s) = (sessions(), Streaming::default());
        println!("site {:?}", s.read(&mut playing, &super::windows(), true));
        println!("left over: {:?}", playing.iter().map(|(id, _)| id).collect::<Vec<_>>());
    }
}
