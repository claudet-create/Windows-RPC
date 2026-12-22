import { clock, h, picture } from "./dom";

export type Now = { title: string; subtitle: string; album: string; start: number; end: number | null; paused: number | null; art: string | null; icon: string | null };
export type Playing = { app: string; glyph: string; now: Now };

const keyOf = (app: string, n: Now) => `${app}|${n.title}|${n.subtitle}|${n.art ?? ""}`;

/** What's playing: the first card in front, the rest peeking out below it. Click or drag down to fan them out. */
export function stack(): { el: HTMLElement; show: (items: Playing[]) => void } {
  const cards = h("div", { class: "stack" });
  const more = h("button", { class: "more" });
  const el = h("div", {}, cards, more);
  let count = 0;
  let open = false;
  let ticks: (() => void)[] = [];
  let shown = new Set<string>();

  function setOpen(v: boolean): void {
    open = v && count > 1;
    cards.style.setProperty("--open", open ? "1" : "0");
    more.hidden = count < 2;
    more.textContent = open ? "Show less" : `${count - 1} more`;
    more.setAttribute("aria-expanded", String(open));
    cards.querySelectorAll(".behind").forEach((c) => c.setAttribute("aria-hidden", String(!open)));
  }
  more.addEventListener("click", () => setOpen(!open));

  let drag: { y: number; moved: boolean; at: number } | null = null;
  cards.addEventListener("pointerdown", (e) => {
    if (count < 2 || e.button !== 0) return;
    drag = { y: e.clientY, moved: false, at: open ? 1 : 0 };
    cards.setPointerCapture(e.pointerId);
  });
  cards.addEventListener("pointermove", (e) => {
    if (!drag) return;
    const dy = e.clientY - drag.y;
    if (!drag.moved && Math.abs(dy) < 5) return;
    drag.moved = true;
    cards.classList.add("dragging");
    // One card's height of dragging is the whole way.
    drag.at = Math.min(1, Math.max(0, (open ? 1 : 0) + dy / 98));
    cards.style.setProperty("--open", String(drag.at));
  });
  const drop = (cancelled: boolean) => {
    if (!drag) return;
    const { moved, at } = drag;
    drag = null;
    cards.classList.remove("dragging");
    // A drag finishes in the direction it was going; a click switches.
    if (moved) setOpen(open ? at > 0.7 : at > 0.3);
    else if (!cancelled) setOpen(!open);
  };
  cards.addEventListener("pointerup", () => drop(false));
  cards.addEventListener("pointercancel", () => drop(true));

  function nowCard({ app, glyph, now: n }: Playing, i: number): HTMLElement {
    const art = h("div", { class: "art-wrap" }, picture(n.art ?? n.icon, glyph, n.art ? "art" : "art plain"));
    if (n.art && n.icon) art.append(h("img", { class: "corner", alt: "", src: n.icon, draggable: "false" }));
    const at = h("span");
    const bar = h("div");
    ticks.push(() => {
      const gone = n.paused ?? Date.now() - n.start;
      at.textContent = (n.paused != null ? "Paused · " : "") + (n.end ? clock(Math.min(gone, n.end - n.start)) : `${clock(gone)} ${n.title ? "elapsed" : "open"}`);
      if (n.end) bar.style.width = `${Math.min(100, (100 * gone) / (n.end - n.start))}%`;
    });
    const text = h("div", { class: "text" }, h("div", { class: "primary", title: n.title || app }, n.title || app));
    // An app that's just open has its name as the title already.
    if (n.title) text.append(h("div", { class: "secondary", title: n.subtitle || app }, n.subtitle || app));
    if (n.end) text.append(h("div", { class: `progress${n.paused != null ? " paused" : ""}` }, bar));
    text.append(h("div", { class: "secondary times" }, at, n.end ? h("span", {}, clock(n.end - n.start)) : ""));
    // Only what's new fades in, not every update to what was there.
    const c = h("div", { class: `card now${i ? " behind" : ""}${shown.has(keyOf(app, n)) ? "" : " fresh"}` }, art, text);
    c.style.setProperty("--i", String(i));
    return c;
  }

  // More than once a second, so each second changes on time.
  setInterval(() => ticks.forEach((t) => t()), 250);

  return {
    el,
    show(items) {
      ticks = [];
      count = items.length;
      cards.style.setProperty("--n", String(Math.max(1, count)));
      cards.style.setProperty("--behind", String(Math.min(2, Math.max(0, count - 1))));
      cards.classList.toggle("many", count > 1);
      cards.replaceChildren(...(count ? items.map(nowCard) : [h("div", { class: "card idle" }, "Nothing playing")]));
      shown = new Set(items.map((p) => keyOf(p.app, p.now)));
      ticks.forEach((t) => t());
      if (!drag) setOpen(open);
    },
  };
}
