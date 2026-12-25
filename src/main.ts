import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { button, card, clock, h, icon, picture, slide, toggle } from "./dom";
import { dropdown } from "./dropdown";
import { guide } from "./guide";
import { setSmoothScroll, stopScroll, wireSmoothScroll } from "./smoothScroll";
import { stack, type Now } from "./stack";

type AppKey = "music" | "tv";
type AppConfig = { on: boolean; id: string };
type OtherApp = { exe: string; name: string; kind: number; media: boolean; on: boolean };
type Config = Record<AppKey, AppConfig> & { art: boolean; other_id: string; apps: OtherApp[]; sites_off: string[]; startup: boolean; minimized: boolean; links: boolean; headline: number; watch_headline: number; animations: boolean; guided: boolean };
type AppView = { now: Now | null; shown: boolean; error: string | null };
type View = Record<AppKey, AppView> & { discord: boolean; apps: Record<string, AppView>; site: [name: string, view: AppView] | null; paused_until: number };
type Boot = { accent: string; mica: boolean; config: Config; view: View; apple: boolean; sites: [name: string, icon: string][] };

const APPLE: [key: AppKey, name: string, glyph: string][] = [
  ["music", "Apple Music", "\uEC4F"],
  ["tv", "Apple TV", "\uE7F4"],
];
const APP_GLYPH = "\uECAA";
const SITE_GLYPH = "\uE714";
const KINDS: [string, string][] = [["0", "Playing"], ["2", "Listening to"], ["3", "Watching"]];
const LISTENING: [string, string][] = [["0", "App name"], ["2", "Song"], ["1", "Artist"], ["3", "Song and artist"]];
const WATCHING: [string, string][] = [["0", "App name"], ["2", "Title"], ["1", "Episode"], ["3", "Title and episode"]];
const ART_HELP = "Looks up songs at Apple and shows at TVmaze";

function status(on: boolean, v: AppView | undefined, idle: string, paused: boolean): string {
  if (!on) return "Off";
  if (paused) return "Paused";
  if (v?.error) return v.error;
  if (!v?.now) return idle;
  if (!v.shown) return "Waiting for Discord";
  return v.now.paused != null ? "Paused, showing on Discord" : "Showing on Discord";
}

function applyAnimations(on: boolean): void {
  document.documentElement.classList.toggle("still", !on);
  setSmoothScroll(on);
}

function showPage(page: string): void {
  stopScroll();
  document.querySelector(".content")!.scrollTop = 0;
  document.querySelectorAll("section").forEach((s) => s.classList.toggle("shown", s.id === page));
  document.querySelectorAll<HTMLElement>(".nav-item").forEach((b) => {
    b.classList.toggle("selected", b.dataset.page === page);
    b.setAttribute("aria-current", b.dataset.page === page ? "page" : "false");
  });
}

async function start(): Promise<void> {
  const win = getCurrentWindow();
  document.getElementById("win-min")!.addEventListener("click", () => win.minimize());
  document.getElementById("win-close")!.addEventListener("click", () => win.close());
  document.querySelectorAll<HTMLElement>(".nav-item").forEach((b) => b.addEventListener("click", () => showPage(b.dataset.page!)));
  wireSmoothScroll(document.querySelector<HTMLElement>(".content")!);
  showPage("main");

  const { accent, mica, config, apple, sites, view: first } = await invoke<Boot>("boot");
  document.documentElement.style.setProperty("--accent", accent);
  document.body.classList.toggle("solid", !mica);

  applyAnimations(config.animations);

  let view = first;
  const playing = stack();
  const footer = document.getElementById("discord")!;
  const footerText = h("span");
  const pauseButton = button("Pause", () => void invoke("pause", { minutes: view.paused_until ? 0 : -1 }).catch((e) => (footerText.textContent = String(e))), "link");
  footer.append(footerText, h("div", { class: "nav-spacer" }), pauseButton);
  const drawFooter = () => {
    const until = view.paused_until;
    footerText.textContent = until > 0 ? `Paused, ${clock(until - Date.now())} left` : until ? "Paused" : view.discord ? "Discord is running" : "Discord isn't running";
    pauseButton.textContent = until ? "Resume" : "Pause";
    footer.classList.toggle("ok", view.discord && !until);
    const live = [view.music, view.tv, view.site?.[1], ...Object.values(view.apps)].some((v) => v?.shown);
    footer.classList.toggle("live", live);
  };
  setInterval(drawFooter, 1000);
  /** Writes each app's current status into its line. */
  const lines = new Map<string, () => void>();

  // Resolves to what went wrong, or "".
  const save = () => invoke("save", { config }).then(() => "", String);
  /** Saves, and says so under the control if it fails. */
  const saveOr = async (line: HTMLElement) => {
    const problem = await save();
    if (problem) line.textContent = problem;
  };

  function statusLine(key: string, text: () => string, error: () => boolean): HTMLElement {
    const line = h("div", { class: "secondary" });
    lines.set(key, () => {
      line.textContent = text();
      line.classList.toggle("error", error());
    });
    return line;
  }

  function draw(): void {
    const apple = APPLE.map(([key, app, glyph]) => ({ app, glyph, now: view[key].now }));
    const others = config.apps.map((a) => ({ app: a.name, glyph: APP_GLYPH, now: view.apps[a.exe]?.now ?? null }));
    const site = view.site ? [{ app: view.site[0], glyph: SITE_GLYPH, now: view.site[1].now }] : [];
    const on = [...apple, ...site, ...others].filter((p) => p.now) as { app: string; glyph: string; now: Now }[];
    // What's playing first, then what's paused, then apps that are just open.
    const rank = (n: Now) => (!n.title ? 2 : n.paused != null ? 1 : 0);
    playing.show(on.sort((a, b) => rank(a.now) - rank(b.now)));
    lines.forEach((write) => write());
    drawFooter();
  }

  // ---------- Main ----------
  const appleCards = h("div", { class: "cards" });
  for (const [key, name, glyph] of APPLE) {
    const c = config[key];
    const line = statusLine(key, () => status(c.on, view[key], "Nothing playing", !!view.paused_until), () => c.on && !!view[key].error);
    const sw = toggle(c.on, name, (on) => {
      c.on = on;
      draw();
      void saveOr(line);
    });
    appleCards.append(card(glyph, name, line, sw));
  }
  document.getElementById("main")!.append(playing.el, ...(apple ? [h("div", { class: "section-title" }, "Apps"), appleCards] : []));

  // ---------- RPC manager ----------
  const others = h("div", { class: "cards" });
  const picker = h("div", { class: "picker" });
  picker.hidden = true;

  function otherCard(a: OtherApp): Node[] {
    const key = `app:${a.exe}`;
    const line = statusLine(key, () => status(a.on, view.apps[a.exe], "Not open", !!view.paused_until), () => a.on && !!view.apps[a.exe]?.error);
    const sw = toggle(a.on, a.name, (on) => {
      a.on = on;
      draw();
      void saveOr(line);
    });
    const more = h("button", { class: "icon-btn", title: "Options", "aria-label": `${a.name} options`, "aria-expanded": "false" }, icon("\uE70D"));

    const name = h("input", { value: a.name, maxlength: "128", spellcheck: "false" });
    const kind = dropdown(KINDS, String(a.kind), (v) => {
      a.kind = Number(v);
      void saveOr(line);
    }, "Shown as");
    const head = card(APP_GLYPH, a.name, line, more, sw);
    // Its own icon, once it has been open and looked up.
    let src = "";
    const write = lines.get(key)!;
    lines.set(key, () => {
      write();
      const found = view.apps[a.exe]?.now?.icon;
      if (!found || found === src) return;
      src = found;
      head.firstElementChild!.replaceWith(picture(src, APP_GLYPH, "app-icon"));
    });
    name.addEventListener("change", () => {
      a.name = name.value.trim() || a.name;
      name.value = a.name;
      head.querySelector(".primary")!.textContent = a.name;
      draw();
      void saveOr(line);
    });
    const media = toggle(a.media, "Show what it's playing", (on) => {
      a.media = on;
      void saveOr(line);
    });
    const remove = button("Remove", () => {
      config.apps = config.apps.filter((x) => x !== a);
      lines.delete(key);
      slide(others, drawOthers);
      void saveOr(line);
    });
    const form = h(
      "div",
      { class: "card form" },
      h("label", {}, "Name on Discord", name),
      h("div", { class: "field" }, "Shown as", kind),
      h("div", { class: "field" }, h("div", {}, h("div", {}, "Show what it's playing"), h("div", { class: "secondary" }, "In a browser, that's the video's title")), media),
      remove,
    );
    const fold = h("div", { class: "fold" }, h("div", {}, form));
    more.addEventListener("click", () => more.setAttribute("aria-expanded", String(fold.classList.toggle("open"))));
    return [head, fold];
  }

  function drawOthers(): void {
    others.replaceChildren(...config.apps.flatMap(otherCard));
    draw();
  }

  const add = button("Add an app", async () => {
    if (!picker.hidden) {
      picker.hidden = true;
      return;
    }
    const open = await invoke<{ exe: string; name: string }[]>("open_apps").catch(() => []);
    const fresh = open.filter((o) => !config.apps.some((a) => a.exe === o.exe));
    const pick = (o: { exe: string; name: string }) => {
      picker.hidden = true;
      config.apps.push({ exe: o.exe, name: o.name, kind: 0, media: true, on: true });
      slide(others, drawOthers);
      void save();
    };
    picker.replaceChildren(...(fresh.length ? fresh.map((o) => button(o.name, () => pick(o), "")) : [h("p", {}, "No other apps are open. Open the one you want, then try again.")]));
    picker.hidden = false;
  }, "btn wide");
  const siteRows = sites.map(([name, src]) => {
    const line = statusLine(`site:${name}`, () => {
      const v = view.site?.[0] === name ? view.site[1] : undefined;
      return v && !config.sites_off.includes(name) ? status(true, v, "", !!view.paused_until) : "";
    }, () => view.site?.[0] === name && !!view.site[1].error);
    const sw = toggle(!config.sites_off.includes(name), name, (on) => {
      config.sites_off = config.sites_off.filter((s) => s !== name);
      if (!on) config.sites_off.push(name);
      void saveOr(line);
    });
    return h("div", { class: "field" }, picture(src, SITE_GLYPH, "site-icon"), h("div", { class: "text" }, h("div", {}, name), line), sw);
  });

  document.getElementById("manager")!.append(
    h("h1", {}, "RPC manager"),
    h("div", { class: "section-title" }, "Your apps"),
    h("p", { class: "hint" }, "Shown while they're open, with what they're playing if they share it."),
    others,
    h("div", { style: "margin-top: 8px" }, add),
    picker,
    ...(sites.length
      ? [
          h("div", { class: "section-title" }, "Streaming services"),
          h("p", { class: "hint" }, "Recognised in your browser while they play. Private windows are left out."),
          h("div", { class: "card form sites" }, ...siteRows),
        ]
      : []),
  );

  // ---------- Settings ----------
  function idCard(name: string, glyph: string, help: string, get: () => string, set: (id: string) => void): HTMLElement {
    const hint = h("div", { class: "secondary", role: "status" }, help);
    const input = h("input", { inputmode: "numeric", placeholder: "Built in", "aria-label": `${name} Application ID`, value: get(), spellcheck: "false" });
    input.addEventListener("change", async () => {
      const before = get();
      set(input.value.trim());
      const problem = await save();
      if (problem) set(before);
      hint.textContent = problem || (get() ? "Saved" : help);
      hint.classList.toggle("error", !!problem);
      draw();
    });
    return h("div", { class: "card form" }, h("div", { class: "field" }, h("div", { class: "primary" }, name), icon(glyph)), input, hint);
  }
  const ids = h(
    "div",
    { class: "cards" },
    ...APPLE.map(([key, name, glyph]) => idCard(name, glyph, `From an application called "${name}"`, () => config[key].id, (id) => (config[key].id = id))),
    idCard("Other apps", APP_GLYPH, "Without one, other apps use the ones above", () => config.other_id, (id) => (config.other_id = id)),
  );
  const artLine = h("div", { class: "secondary" }, ART_HELP);
  const artSwitch = toggle(config.art, "Artwork", async (on) => {
    config.art = on;
    artLine.textContent = (await save()) || ART_HELP;
  });
  const startupHelp = "Opens when you sign in";
  const startupLine = h("div", { class: "secondary" }, startupHelp);
  const startup = toggle(config.startup, "Start at sign-in", async (on) => {
    config.startup = on;
    startupLine.textContent = (await save()) || startupHelp;
  });
  const minimizedHelp = "When it starts at sign-in, stay in the tray";
  const minimizedLine = h("div", { class: "secondary" }, minimizedHelp);
  const minimized = toggle(config.minimized, "Start minimized", async (on) => {
    config.minimized = on;
    minimizedLine.textContent = (await save()) || minimizedHelp;
  });
  const linksHelp = "Friends can open what you're playing";
  const linksLine = h("div", { class: "secondary" }, linksHelp);
  const links = toggle(config.links, "Buttons", async (on) => {
    config.links = on;
    linksLine.textContent = (await save()) || linksHelp;
  });
  function headlineCard(key: "headline" | "watch_headline", glyph: string, name: string, help: string, options: [string, string][]): HTMLElement {
    const line = h("div", { class: "secondary" }, help);
    const choice = dropdown(options, String(config[key]), async (v) => {
      config[key] = Number(v);
      line.textContent = (await save()) || help;
    }, name);
    return card(glyph, name, line, choice);
  }
  const animationsHelp = "Things slide, fade and unfold, and scrolling glides";
  const animationsLine = h("div", { class: "secondary" }, animationsHelp);
  const animations = toggle(config.animations, "Animations", async (on) => {
    config.animations = on;
    applyAnimations(on);
    animationsLine.textContent = (await save()) || animationsHelp;
  });
  document.getElementById("settings")!.append(
    h("h1", {}, "Settings"),
    h("div", { class: "section-title" }, "Startup"),
    h("div", { class: "cards" }, card("\uE7E8", "Start at sign-in", startupLine, startup), card("\uE921", "Start minimized", minimizedLine, minimized)),
    h("div", { class: "section-title" }, "On Discord"),
    h("div", { class: "cards" }, headlineCard("headline", "\uE8D6", "While listening", "Shown under your name", LISTENING), headlineCard("watch_headline", "\uE8B2", "While watching", "On YouTube, the episode is the channel", WATCHING), card("\uE91B", "Artwork", artLine, artSwitch), card("\uE71B", "Buttons", linksLine, links)),
    h("div", { class: "section-title" }, "Appearance"),
    card("\uE895", "Animations", animationsLine, animations),
    h("div", { class: "section-title" }, "Help"),
    card("\uE897", "Guide", h("div", { class: "secondary" }, "How the app works"), button("Show", () => showPage("guide"))),
    h("div", { class: "section-title" }, "Your own Discord applications"),
    h("p", { class: "hint" }, "Optional: Application IDs from discord.com/developers, instead of the one built in."),
    ids,
  );
  const guided = () => {
    if (config.guided) return;
    config.guided = true;
    void save();
  };
  document.getElementById("guide")!.append(guide(() => {
    showPage("main");
    guided();
  }));
  // Going to another page is leaving it too.
  document.querySelectorAll(".nav-item").forEach((b) => b.addEventListener("click", guided));
  if (!config.guided) showPage("guide");

  drawOthers();
  await listen<View>("view", (e) => {
    view = e.payload;
    draw();
  });
  // Anything that changed before the line above was listening.
  view = (await invoke<Boot>("boot")).view;
  draw();
}

start().catch((e) => {
  showPage("main");
  document.getElementById("main")!.textContent = `Couldn't start: ${e}`;
});
