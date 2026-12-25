import { button, h, icon } from "./dom";

const STEPS: [glyph: string, title: string, text: string][] = [
  ["\uE768", "Welcome to Windows RPC", "It shows what you're listening to and watching on your Discord status, for apps that can't do it themselves. There's nothing to set up: open Discord and play something."],
  ["\uE8BD", "Let Discord share it", "In Discord's settings, open Activity Privacy and turn on sharing your activity. Discord has to be running on this PC."],
  ["\uE71D", "Choose what shows", "RPC manager is where you add other apps, and has the switches for streaming services. Settings has what stands under your name. To find pictures, titles are looked up online; Artwork turns that off."],
  ["\uE7E8", "It stays in the tray", "Closing the window keeps it running. Right-click its icon near the clock to pause or quit. Settings can start it when you sign in."],
];

/** A few pages about how the app works. `done` runs after the last one. */
export function guide(done: () => void): HTMLElement {
  let at = 0;
  const page = h("div", { class: "guide-page", "aria-live": "polite" });
  const dots = h("div", { class: "dots", "aria-hidden": "true" }, ...STEPS.map(() => h("i")));
  const show = (to: number) => {
    at = to;
    const [glyph, title, text] = STEPS[at];
    page.replaceChildren(h("div", { class: "guide-step" }, icon(glyph), h("h1", {}, title), h("p", {}, text)));
    [...dots.children].forEach((d, i) => d.classList.toggle("on", i === at));
    back.style.visibility = at ? "visible" : "hidden";
    next.textContent = at === STEPS.length - 1 ? "Get started" : "Next";
  };
  const back = button("Back", () => show(at - 1));
  const next = button("Next", () => {
    if (at < STEPS.length - 1) return show(at + 1);
    show(0);
    done();
  }, "btn accent");
  show(0);
  return h("div", { class: "guide" }, page, h("div", { class: "field" }, back, dots, next));
}
