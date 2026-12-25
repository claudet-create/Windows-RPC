#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod discord;
mod media;
mod sites;
#[cfg_attr(windows, path = "system_windows.rs")]
#[cfg_attr(target_os = "linux", path = "system_linux.rs")]
#[cfg_attr(target_os = "macos", path = "system_macos.rs")]
mod system;
#[cfg(unix)]
mod system_unix;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent, Wry};

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Config {
    music: AppConfig,
    tv: AppConfig,
    art: bool,
    /// The Application ID other apps share; they send their own names. Empty uses one of the two above.
    other_id: String,
    apps: Vec<OtherApp>,
    /// Names of the streaming services that are switched off.
    sites_off: Vec<String>,
    /// Start with Windows, and whether that shows the window.
    startup: bool,
    minimized: bool,
    /// Buttons on Discord that open what's playing.
    links: bool,
    /// What stands under your name while listening: 0 the app, 1 the artist, 2 the song, 3 both.
    headline: u8,
    /// The same while watching, with the episode or channel for 1.
    watch_headline: u8,
    /// The app's own setting, whatever Windows' "animation effects" says, as in WGL.
    animations: bool,
    /// The first-run guide has been finished or left.
    guided: bool,
    /// Nothing shows on Discord until then, in Unix milliseconds. 0 is not paused, -1 is until resumed.
    paused_until: i64,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            music: Default::default(),
            tv: Default::default(),
            art: true,
            other_id: String::new(),
            apps: Vec::new(),
            sites_off: Vec::new(),
            startup: false,
            minimized: false,
            links: true,
            headline: 0,
            watch_headline: 0,
            animations: true,
            guided: false,
            paused_until: 0,
        }
    }
}

/// Used where there's no Application ID in the settings. Names and pictures are sent along, so one fits everything.
const DISCORD_ID: &str = "1584821602598518836";

/// An app added in the RPC manager.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct OtherApp {
    /// File name in lower case.
    exe: String,
    name: String,
    /// Discord's activity type: 0 Playing, 2 Listening, 3 Watching.
    kind: u8,
    /// Show the title of what it's playing, if it shares that with Windows.
    media: bool,
    on: bool,
}

impl Config {
    fn id_for_others(&self) -> &str {
        [&self.other_id, &self.tv.id, &self.music.id].into_iter().find(|id| !id.is_empty()).map_or(DISCORD_ID, |id| id)
    }

    fn problem(&self) -> Option<&'static str> {
        if ![&self.music.id, &self.tv.id, &self.other_id].iter().all(|id| valid_id(id)) {
            return Some("An Application ID is 17 to 20 digits");
        }
        if self.apps.iter().any(|a| a.name.trim().is_empty() || a.exe.is_empty() || ![0, 2, 3].contains(&a.kind)) {
            return Some("An app needs a name");
        }
        None
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct AppConfig {
    on: bool,
    /// The person's own Discord Application ID, if they want one. Not a secret.
    id: String,
}

impl AppConfig {
    fn discord_id(&self) -> &str {
        if self.id.is_empty() { DISCORD_ID } else { &self.id }
    }
}

impl Default for AppConfig {
    fn default() -> Self {
        AppConfig { on: true, id: String::new() }
    }
}

#[derive(Clone, Default, PartialEq, Serialize)]
struct AppView {
    now: Option<media::Now>,
    shown: bool,
    error: Option<String>,
}

#[derive(Clone, Default, PartialEq, Serialize)]
struct View {
    discord: bool,
    music: AppView,
    tv: AppView,
    /// By file name.
    apps: BTreeMap<String, AppView>,
    /// The streaming service that's playing, by name.
    site: Option<(&'static str, AppView)>,
    paused_until: i64,
}

struct Shared {
    file: PathBuf,
    config: Mutex<Config>,
    view: Mutex<View>,
    changed: Sender<()>,
    mica: bool,
}

#[derive(Serialize)]
struct Boot {
    accent: String,
    mica: bool,
    config: Config,
    view: View,
    /// Whether Apple Music and Apple TV exist here.
    apple: bool,
    /// Every streaming service's name and icon, where they can be recognised.
    sites: Vec<(&'static str, String)>,
}

#[tauri::command]
fn boot(s: State<Shared>) -> Boot {
    Boot { accent: system::accent().unwrap_or_else(|| "#0067C0".into()), mica: s.mica, config: s.config.lock().unwrap().clone(), view: s.view.lock().unwrap().clone(), apple: cfg!(not(target_os = "linux")), sites: sites::SITES.iter().filter(|_| cfg!(not(target_os = "macos"))).map(|s| (s.name, s.icon_url())).collect() }
}

#[tauri::command]
fn save(mut config: Config, app: AppHandle, s: State<Shared>) -> Result<(), String> {
    if let Some(problem) = config.problem() {
        return Err(problem.into());
    }
    if config.startup != s.config.lock().unwrap().startup {
        system::start_at_sign_in(&app.config().identifier, config.startup).map_err(|e| format!("Couldn't change startup: {e}"))?;
    }
    let mut current = s.config.lock().unwrap();
    // Pausing also happens in the tray, which the window's copy doesn't know about.
    config.paused_until = current.paused_until;
    write(&s.file, &config)?;
    *current = config;
    let _ = s.changed.send(());
    Ok(())
}

fn write(file: &Path, config: &Config) -> Result<(), String> {
    let text = serde_json::to_string_pretty(config).map_err(|e| e.to_string())?;
    std::fs::write(file, text).map_err(|e| format!("Couldn't save: {e}"))
}

/// Hides everything from Discord for some minutes; 0 shows it again and -1 hides it until then.
#[tauri::command]
fn pause(minutes: i64, s: State<Shared>) -> Result<(), String> {
    let mut config = s.config.lock().unwrap();
    // Paused even if it can't be saved: hiding matters more than remembering it.
    config.paused_until = if minutes > 0 { media::now_ms() + minutes * 60_000 } else { minutes };
    let _ = s.changed.send(());
    write(&s.file, &config)
}

/// `until`, or 0 once it has passed.
fn still_paused(until: i64, now: i64) -> i64 {
    if until > 0 && until <= now { 0 } else { until }
}

/// Off the window's thread: it asks about every open program.
#[tauri::command(async)]
fn open_apps() -> Vec<media::OpenApp> {
    system::init();
    system::open_apps()
}

fn valid_id(id: &str) -> bool {
    id.is_empty() || ((17..=20).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit()))
}

/// Checks the apps four times a second, and at once after a change to the settings.
fn watch(app: AppHandle, resume: MenuItem<Wry>, changed: Receiver<()>) {
    system::init();
    let shared = app.state::<Shared>();
    let (mut music, mut tv) = (media::Track::default(), system::Tv::default());
    let (mut music_rpc, mut tv_rpc) = (discord::Presence::default(), discord::Presence::default());
    let (mut streaming, mut site_rpc) = (sites::Streaming::default(), discord::Presence::default());
    let mut others: HashMap<String, (media::Track, discord::Presence)> = HashMap::new();
    loop {
        let c = shared.config.lock().unwrap().clone();
        let (mut playing, windows) = (media::playing(), system::windows());
        let site = streaming.read(&mut playing, &windows, c.art).filter(|(s, _)| !c.sites_off.iter().any(|off| off == s.name));
        let paused_until = still_paused(c.paused_until, media::now_ms());
        // Off, or paused, is the same as having no ID: the connection closes, and the status with it.
        let show = |on: bool, id: &str, now: Option<media::Now>, rpc: &mut discord::Presence, name: &str, kind| {
            let shown = rpc.sync(if on && paused_until == 0 { id } else { "" }, now.as_ref().map(|n| {
                let link = n.link.clone().filter(|_| c.links);
                media::Now { link, ..n.clone() }.activity(name, kind, match kind {
                    2 => c.headline,
                    3 => c.watch_headline,
                    _ => 0,
                })
            }));
            AppView { now, shown, error: rpc.error.clone() }
        };
        others.retain(|exe, _| c.apps.iter().any(|a| a.exe == *exe));
        let apps = c.apps.iter().map(|a| {
            let (track, rpc) = others.entry(a.exe.clone()).or_default();
            let now = if a.on { track.app(&a.exe, &a.name, a.media, a.kind == 2, c.art, &playing, &windows) } else { None };
            // Connected only while the app is open.
            (a.exe.clone(), show(a.on && now.is_some(), c.id_for_others(), now, rpc, &a.name, a.kind))
        });
        let view = View {
            paused_until,
            discord: system::discord_is_running(),
            apps: apps.collect(),
            site: match site {
                Some((s, now)) => Some((s.name, show(true, c.id_for_others(), Some(now), &mut site_rpc, s.name, s.kind))),
                None => {
                    site_rpc.sync("", None);
                    None
                }
            },
            music: show(c.music.on, c.music.discord_id(), if c.music.on { music.music(&playing, c.art) } else { None }, &mut music_rpc, "Apple Music", 2),
            tv: show(c.tv.on, c.tv.discord_id(), if c.tv.on { tv.read(&windows, c.art) } else { None }, &mut tv_rpc, "Apple TV", 3),
        };
        let was = shared.view.lock().unwrap().paused_until;
        if (was != 0) != (paused_until != 0) {
            let _ = resume.set_enabled(paused_until != 0);
            if let Some(tray) = app.tray_by_id("tray") {
                let _ = tray.set_tooltip(Some(if paused_until != 0 { "Windows RPC (paused)" } else { "Windows RPC" }));
            }
        }
        if *shared.view.lock().unwrap() != view {
            *shared.view.lock().unwrap() = view.clone();
            let _ = app.emit("view", view);
        }
        if changed.recv_timeout(Duration::from_millis(250)) == Err(RecvTimeoutError::Disconnected) {
            return;
        }
    }
}

fn open_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| open_window(app)))
        .setup(|app| {
            let dir = app.path().app_config_dir()?;
            std::fs::create_dir_all(&dir)?;
            let file = dir.join("config.json");
            let config: Config = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
            let window = app.get_webview_window("main").expect("main window");
            #[cfg(windows)]
            let mica = window_vibrancy::apply_mica(&window, None).is_ok();
            #[cfg(not(windows))]
            let mica = false;
            // Lives in the menu bar, without a place in the Dock.
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            if config.startup {
                // Again on every start, so it still works after the app has been moved.
                let _ = system::start_at_sign_in(&app.config().identifier, true);
            }
            if !(config.minimized && std::env::args().any(|a| a == system::STARTUP_ARG)) {
                window.show()?;
            }
            let (tx, rx) = channel();
            app.manage(Shared { file, config: Mutex::new(config), view: Mutex::default(), changed: tx, mica });

            let open = MenuItem::with_id(app, "open", "Open Windows RPC", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let hour = MenuItem::with_id(app, "60", "Pause for an hour", true, None::<&str>)?;
            let pause_all = MenuItem::with_id(app, "-1", "Pause until I resume", true, None::<&str>)?;
            let resume = MenuItem::with_id(app, "0", "Resume", false, None::<&str>)?;
            let lines = [PredefinedMenuItem::separator(app)?, PredefinedMenuItem::separator(app)?];
            TrayIconBuilder::with_id("tray")
                .icon(app.default_window_icon().expect("icon").clone())
                .tooltip("Windows RPC")
                .menu(&Menu::with_items(app, &[&open, &lines[0], &hour, &pause_all, &resume, &lines[1], &quit])?)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, e| match e.id().as_ref() {
                    "quit" => app.exit(0),
                    "open" => open_window(app),
                    minutes => {
                        let _ = minutes.parse().map(|m| pause(m, app.state()));
                    }
                })
                .on_tray_icon_event(|tray, e| {
                    if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                        open_window(tray.app_handle());
                    }
                })
                .build(app)?;

            let handle = app.handle().clone();
            std::thread::spawn(move || watch(handle, resume, rx));
            Ok(())
        })
        // Closing keeps it running in the tray; Quit is in the tray's menu.
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![boot, save, pause, open_apps])
        .build(tauri::generate_context!())
        .expect("error while running Windows RPC")
        .run(|_app, _event| {
            // Opening an app that's already running doesn't start it again on a Mac.
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = _event {
                open_window(_app);
            }
        });
}

#[cfg(test)]
mod tests {
    #[test]
    fn settings_from_the_first_version_still_load() {
        let c: super::Config = serde_json::from_str(r#"{ "music": { "on": false, "id": "123456789012345678" }, "tv": { "on": true, "id": "" }, "art": true }"#).unwrap();
        assert!(!c.music.on && c.art && c.apps.is_empty() && c.problem().is_none());
        assert_eq!(c.id_for_others(), "123456789012345678");
        assert!(c.links && c.animations && c.paused_until == 0);
    }

    #[test]
    fn without_ids_the_built_in_one_is_used() {
        let c = super::Config::default();
        assert!(super::valid_id(super::DISCORD_ID));
        assert_eq!([c.music.discord_id(), c.tv.discord_id(), c.id_for_others()], [super::DISCORD_ID; 3]);
        assert_eq!(super::AppConfig { id: "1".into(), on: true }.discord_id(), "1");
    }

    #[test]
    fn pauses_end_by_themselves_unless_open_ended() {
        assert_eq!([(500, 400), (500, 500), (-1, 500), (0, 500)].map(|(until, now)| super::still_paused(until, now)), [500, 0, -1, 0]);
    }

    #[test]
    fn ids_are_digits_or_empty() {
        assert!(super::valid_id("") && super::valid_id("123456789012345678"));
        assert!(!super::valid_id("123") && !super::valid_id("12345678901234567a"));
    }
}
