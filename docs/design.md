# Windows RPC: design (2026-12-22)

**Why:** Apple Music and Apple TV on Windows have no Discord Rich Presence. This small app gives them one, in WGL's look.

**Agreed scope (the "smaller version"):** Apple Music and Apple TV, a switch each, tray icon, WGL's styling, cover art that can be turned off. Follows Windows' light/dark mode and accent colour.

**Added later the same day:** tabs (Main, RPC manager, Settings), other apps, Apple TV's season, episode and time, the stack of playing cards, streaming services, and starting with Windows (minimized).

**Not included:** a theme picker.

**Approaches:** Tauri (picked: WGL's CSS carries over as it is), Electron (heavier), WinUI (the look would have to be made again).

**How it works**
- Apple Music: Windows' media session gives song, artist, album and position. Paused, it says so for 15 minutes.
- Apple TV: has no media session. The window title gives the title; an active audio stream from the Apple TV package means it is playing. Season, episode and time come from the player's controls through UI Automation (`SubtitleTextBlock`, `PlaybackTimeTextBlock`, `TimeRemainingTextBlock`), which only exist while the controls are on screen; `Tv::step` counts on in between.
- Other apps: found by file name among open windows. Their media session if they have one, else the time since they started. The activity's `name` field gives them their own name under a shared Application ID.
- Discord: its local named pipe, one connection per app.
- Streaming services (`sites.rs`): the browser's media session gives the title and position. The site comes from the window title, else the artist field when that is an address, else the tab names through UI Automation, tried a few times per title because it makes browsers do extra work.
- Icons and buttons: web addresses in the activity (`large_image`, `small_image`, `buttons`), so one built-in application (`DISCORD_ID`) serves everything; people can set their own.
- First start: `guided` in the settings is false until the guide is finished or left.
- Releases: GitHub Actions builds and publishes when the version in `package.json` has no tag yet.
- Checks run four times a second. Discord only hears about changes, at most once a second per app.
- Times: players report whole seconds, so the earliest start seen is kept until a seek, stall or pause (`same_start`).
- One media session manager is kept open. Opening one per check leaked, here and in Windows' own media service (NPSMSvc).
- The line under your name is Discord's `status_display_type`. It can only point at one line, so "Song and artist" and "Title and episode" put both on the first.
- Pausing: `paused_until` in the settings, so it outlasts a restart. The window never writes it, only the `pause` command.
- Animations: WGL's, with the app's own switch. Like WGL, it doesn't follow Windows' "animation effects".
- Starting with Windows: the user's Run key, with `--startup` so that only those starts can be minimized.
- Cover art: Apple's public iTunes search, by song and artist.
- Show posters: TVmaze's public API, by exact title. Not Apple TV's website: its robots.txt disallows automated searches.
