//! Streaming services playing in a browser or in their own Store app.
//! Windows only says "Brave is playing X"; which site that is comes from window and tab names.
use serde::Serialize;

use crate::media::{Found, Lookup, Now, Track, find_poster, icon_url, site_icon};
use crate::system::{Pages, Window};

#[derive(Debug, PartialEq, Serialize)]
pub struct Site {
    /// Also how the site signs its page titles.
    pub name: &'static str,
    #[serde(skip)]
    host: &'static str,
    /// Its name among the icons, if there's a good one.
    #[serde(skip)]
    icon: &'static str,
    /// The start of its Store app's ID, if it has one.
    #[serde(skip)]
    pub package: &'static str,
    /// Discord's activity type: 2 Listening, 3 Watching.
    #[serde(skip)]
    pub kind: u8,
}

const fn site(name: &'static str, host: &'static str, icon: &'static str, package: &'static str, kind: u8) -> Site {
    Site { name, host, icon, package, kind }
}

pub static SITES: [Site; 16] = [
    site("YouTube", "youtube.com", "youtube", "", 3),
    site("YouTube Music", "music.youtube.com", "youtube-music", "", 2),
    site("Disney+", "disneyplus.com", "disney-plus", "Disney.37853FC22B2CE_", 3),
    site("Netflix", "netflix.com", "netflix", "4DF9E0F8.Netflix_", 3),
    site("Prime Video", "primevideo.com", "", "AmazonVideo.PrimeVideo_", 3),
    site("Hulu", "hulu.com", "hulu", "", 3),
    site("HBO Max", "hbomax.com", "", "", 3),
    site("Paramount+", "paramountplus.com", "paramount-plus", "", 3),
    site("Peacock", "peacocktv.com", "", "", 3),
    site("Crunchyroll", "crunchyroll.com", "crunchyroll", "", 3),
    site("Twitch", "twitch.tv", "twitch", "", 3),
    site("Tubi", "tubitv.com", "", "", 3),
    site("Pluto TV", "pluto.tv", "pluto-tv", "", 3),
    site("Plex", "plex.tv", "plex", "", 3),
    site("Vimeo", "vimeo.com", "", "", 3),
    site("SoundCloud", "soundcloud.com", "soundcloud", "", 2),
];

impl Site {
    pub fn icon_url(&self) -> String {
        if self.icon.is_empty() { site_icon(self.host) } else { icon_url(self.icon) }
    }
}

/// Parts of a page title: "Prime Video: The Boys", "A video - YouTube - Brave", "Loki | Disney+".
fn parts(title: &str) -> Vec<&str> {
    let mut parts = vec![title];
    for sep in [" - ", " | ", " – ", " — ", ": "] {
        parts = parts.into_iter().flat_map(|p| p.split(sep)).collect();
    }
    parts.into_iter().map(str::trim).collect()
}

/// The site a title is signed by. The last one counts, so a video about "Netflix" stays on YouTube.
pub fn signed_by(title: &str) -> Option<&'static Site> {
    parts(title).into_iter().rev().find_map(|p| SITES.iter().find(|s| s.name.eq_ignore_ascii_case(p)))
}

/// Pages that say nothing about their media get their address as the artist.
pub fn by_host(artist: &str) -> Option<&'static Site> {
    let host = artist.trim_start_matches("https://").trim_end_matches('/');
    // The longest match, so music.youtube.com isn't YouTube.
    SITES.iter().filter(|s| host == s.host || host.ends_with(&format!(".{}", s.host))).max_by_key(|s| s.host.len())
}

/// What to show: without the site's name or address, which Discord shows already.
fn tidy(mut now: Now, site: &Site) -> Now {
    if by_host(&now.subtitle).is_some() {
        now.subtitle.clear();
    }
    if signed_by(&now.title).is_some_and(|s| s.name == site.name) {
        now.title = parts(&now.title).into_iter().find(|p| !p.eq_ignore_ascii_case(site.name)).unwrap_or_default().to_string();
    }
    // Live streams report no length, or an absurd one.
    now.end = now.end.filter(|e| e - now.start < 24 * 3600 * 1000);
    now
}

/// The video's ID from an address such as "youtube.com/watch?v=hzD97L_BATM&t=5s".
pub fn video_id(url: &str) -> Option<&str> {
    let (_, rest) = url.split_once("youtube.com/")?;
    let id = rest.strip_prefix("shorts/").or_else(|| rest.strip_prefix("live/")).or_else(|| rest.split(['?', '&']).find_map(|q| q.strip_prefix("v=")))?.get(..11)?;
    id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_').then_some(id)
}

/// What's playing on a streaming site, from second to second.
#[derive(Default)]
pub struct Streaming {
    track: Track,
    lookup: Lookup,
    pages: Pages,
}

impl Streaming {
    /// Also takes what it recognises out of `playing`, so an added browser doesn't show it a second time.
    pub fn read(&mut self, playing: &mut Vec<(String, Now)>, windows: &[Window], with_art: bool) -> Option<(&'static Site, Now)> {
        for i in 0..playing.len() {
            let (id, now) = &playing[i];
            let Some((site, video)) = self.pages.recognise(id, now, windows) else { continue };
            if now.paused.is_some() && site.kind != 2 {
                continue;
            }
            let mut now = self.track.steady(tidy(playing.remove(i).1, site));
            let found = match (site.name, &video) {
                ("YouTube", Some(v)) => Found { art: with_art.then(|| format!("https://i.ytimg.com/vi/{v}/mqdefault.jpg")), link: Some(format!("https://www.youtube.com/watch?v={v}")) },
                ("YouTube" | "YouTube Music" | "SoundCloud" | "Twitch" | "Vimeo", _) => Found::default(),
                _ if with_art && !now.title.is_empty() => self.lookup.get(&Now { title: now.title.clone(), ..Default::default() }, find_poster),
                _ => Found::default(),
            };
            now.art = found.art;
            // A show's official page can be on another service than the one it's playing on.
            now.link = found.link.filter(|l| l.split('/').nth(2).and_then(by_host).is_some_and(|s| s.name == site.name));
            now.icon = Some(site.icon_url());
            return Some((site, now));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(s: Option<&Site>) -> &str {
        s.map_or("", |s| s.name)
    }

    #[test]
    fn titles_tell_the_site() {
        assert_eq!(name(signed_by("The Sandwich Is Watching Me… [Serve Or Die] - YouTube - Audio playing - Memory usage - 125 MB")), "YouTube");
        assert_eq!(name(signed_by("Netflix - why it changed - YouTube - Brave")), "YouTube");
        assert_eq!(name(signed_by("Redemption - YouTube Music")), "YouTube Music");
        assert_eq!(name(signed_by("Prime Video: The Boys")), "Prime Video");
        assert_eq!(name(signed_by("Loki | Disney+ - Google Chrome")), "Disney+");
        assert_eq!(name(signed_by("Why Netflix is great - Some blog")), "");
    }

    #[test]
    fn addresses_tell_the_site() {
        assert_eq!(name(by_host("www.disneyplus.com")), "Disney+");
        assert_eq!(name(by_host("music.youtube.com")), "YouTube Music");
        assert_eq!(name(by_host("notnetflix.com")), "");
    }

    #[test]
    fn the_sites_own_name_is_left_out() {
        let now = Now { title: "Loki | Disney+".into(), subtitle: "www.disneyplus.com".into(), end: Some(i64::MAX / 2), ..Default::default() };
        assert_eq!(tidy(now, &SITES[2]), Now { title: "Loki".into(), ..Default::default() });
        let bare = Now { title: "Netflix".into(), subtitle: "www.netflix.com".into(), ..Default::default() };
        assert_eq!(tidy(bare, &SITES[3]), Now::default());
    }

    #[test]
    fn video_ids_come_from_addresses() {
        assert_eq!(video_id("youtube.com/watch?v=hzD97L_BATM"), Some("hzD97L_BATM"));
        assert_eq!(video_id("https://www.youtube.com/watch?list=x&v=hzD97L_BATM&t=5s"), Some("hzD97L_BATM"));
        assert_eq!(video_id("youtube.com/shorts/hzD97L_BATM"), Some("hzD97L_BATM"));
        assert_eq!(video_id("youtube.com/feed/subscriptions"), None);
        assert_eq!(video_id("example.com/watch?v=hzD97L_BATM"), None);
    }
}
