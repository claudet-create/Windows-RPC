# Windows RPC

Discord Rich Presence for apps that don't have it: Apple Music, Apple TV, streaming services in your browser (YouTube, Disney+, Netflix and more), and any other app you add. Made for Windows 11 and styled like its Settings; also runs on Linux and macOS, with [less to detect there](#what-works-where).

![The main page with three things playing, with sample data](docs/main.png)

- **Main:** what's playing. With more than one thing, click the stack or drag it down to see the rest.
- **RPC manager:** add other apps while they're open, and choose their name and Playing, Listening to or Watching. Streaming services each have a switch here.
- **Pause:** at the bottom of the window, or in the tray's menu (for an hour, or until you resume). Nothing shows on Discord until then.
- **Settings:** starting when you sign in (and minimized to the tray), what stands under your name while you listen (the app, song, artist or both) and while you watch (the app, title, episode or both), artwork, buttons on your status, animations and the guide from the first start.

## Install

1. Download the file for your system from [Releases](https://github.com/claudet-create/Windows-RPC/releases/latest). Linux and macOS files come with version 1.0.1 and later.

   | System | File | To install |
   |---|---|---|
   | Windows 11 | `Windows-RPC-setup.exe` | Run it. If Windows says the publisher is unknown, choose **More info**, then **Run anyway**. |
   | Debian, Ubuntu and relatives | `Windows-RPC-linux.deb` | `sudo apt install ./Windows-RPC-linux.deb` |
   | Other Linux | `Windows-RPC-linux.AppImage` | Make it executable and run it. It needs `curl`. |
   | macOS | `Windows-RPC-macos.dmg` | Open it and drag the app to Applications. When macOS refuses to start it, go to System Settings, Privacy & Security, and choose **Open Anyway**. Allow it to control Music and TV when asked: that's how it sees what they're playing. |

   The files aren't signed, which is why your system may warn you. The Linux ones are for 64-bit Intel and AMD computers.
2. In Discord's settings, open Activity Privacy and turn on sharing your activity.
3. Play something.

Closing the window keeps it running in the tray, or the menu bar on a Mac. To quit, use the icon's menu. GNOME only shows tray icons with the [AppIndicator extension](https://extensions.gnome.org/extension/615/appindicator-support/); without it, start the app again to get the window back.

## What's new in 1.0.1

- Runs on Linux and macOS.
- Has its own icons there, so it looks the same everywhere.
- Can start when you sign in on all three systems.

The Linux and macOS versions are new and haven't been tried on many real computers yet. If something doesn't work, please [open an issue](https://github.com/claudet-create/Windows-RPC/issues). Windows 10 is untested.

## What works where

| | Windows | Linux | macOS |
|---|---|---|---|
| Apple Music, Apple TV | Yes | No such apps | Yes |
| Streaming services in a browser | Yes | Only if the browser shares the page's address | No: macOS doesn't let other apps see it |
| Apps you add | Any app, with what it's playing | Media players and browsers (MPRIS), with what they're playing | Any app, with how long it's been open |

On Linux, Chrome and its relatives don't share the address by themselves. KDE's [Plasma Integration](https://community.kde.org/Plasma/Browser_Integration) adds it. Otherwise, add the browser as an app: that shows the video's title.

## Good to know

- Pausing something you listen to (Apple Music, YouTube Music, SoundCloud, or an app set to "Listening to") shows "Paused" for up to 15 minutes. Pausing something you watch clears the status. Several apps can show at once.
- On Windows, Apple TV's season, episode and time are read from its player controls while they're on screen, and counted on from there. If the episode is missing, move the mouse over the player once.
- Other apps show what they're playing if they share it with the system, otherwise how long they've been open. For a browser that's the video's title; each app has a switch for it.
- On Windows, Apple TV is only noticed on the default sound output.
- On Windows, streaming services are recognised from the browser's window, tab names and, for YouTube thumbnails, its address bar. Private windows are left out. What shows depends on what the site tells the browser: some only give the service's name.
- Your status has a button that opens what's playing ("Watch on YouTube") when the app knows its address. Discord doesn't let you press your own buttons.
- Everything is shown through one Discord application that's built in. To use your own, make one at [discord.com/developers/applications](https://discord.com/developers/applications) and paste its Application ID in Settings. It is not a secret; never paste a token or client secret.
- Icons come from [Dashboard Icons](https://github.com/homarr-labs/dashboard-icons), or from Google's site icon service. For an app you add, its name is looked up there if Artwork is on. Without a match it gets your system's icon.
- Artwork sends the song and artist to Apple's public search, and the show's title to TVmaze. You can turn it off. Films have no picture, because TVmaze only covers TV shows.
- Show pictures come from [TVmaze](https://www.tvmaze.com), licensed [CC BY-SA](https://creativecommons.org/licenses/by-sa/4.0/).

## Building

Needs [Rust](https://rustup.rs), [Node.js](https://nodejs.org) and [Tauri's packages for your system](https://tauri.app/start/prerequisites/). The program and its installer (in `bundle`) end up in `src-tauri/target/release`.

```powershell
npm install
npx tauri build
```

Adding `--debug` builds much faster, into `target/debug`. Tests: `cargo test` in `src-tauri`; add `-- --include-ignored` for the ones that need Discord running.

To release, raise the version in `package.json`, describe it in `docs/release-notes.md` and push to `main`. GitHub builds and tests it on all three systems, then publishes it.

## Licence

Copyright (C) 2026 RealDawginc. [GPL-3.0-or-later](LICENSE).

## Credits

Built with [Tauri](https://tauri.app). Icons outside Windows are from Microsoft's [Fluent System Icons](https://github.com/microsoft/fluentui-system-icons) ([MIT](https://github.com/microsoft/fluentui-system-icons/blob/main/LICENSE)). Unofficial: not affiliated with or endorsed by Discord, Apple, Google, Microsoft or any of the services it recognises.
