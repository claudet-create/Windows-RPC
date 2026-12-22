export function h<K extends keyof HTMLElementTagNameMap>(tag: K, attrs: Record<string, string> = {}, ...children: (Node | string)[]): HTMLElementTagNameMap[K] {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) el.setAttribute(k, v);
  el.append(...children);
  return el;
}

export const icon = (glyph: string, cls = "icon") => h("i", { class: cls, "aria-hidden": "true" }, glyph);

/** A picture, or the glyph while there is none. */
export function picture(src: string | null | undefined, glyph: string, cls: string): HTMLElement {
  const blank = () => h("div", { class: cls }, icon(glyph));
  if (!src) return blank();
  const img = h("img", { class: cls, alt: "", src, draggable: "false" });
  img.addEventListener("error", () => img.replaceWith(blank()));
  return img;
}

/** Slides `el` from its height now to the one it has after `change`. */
export function slide(el: HTMLElement, change: () => void): void {
  const from = el.offsetHeight;
  change();
  if (document.documentElement.classList.contains("still")) return;
  el.animate([{ height: `${from}px`, overflow: "hidden" }, { height: `${el.offsetHeight}px`, overflow: "hidden" }], { duration: 260, easing: "cubic-bezier(0.2, 0.9, 0.3, 1)" });
}

export function button(label: string, onClick: () => void, cls = "btn"): HTMLButtonElement {
  const b = h("button", { class: cls }, label);
  b.addEventListener("click", onClick);
  return b;
}

export function toggle(on: boolean, label: string, onChange: (on: boolean) => void): HTMLElement {
  const sw = h("button", { class: "toggle", role: "switch", "aria-label": label }, h("span", { class: "knob" }));
  const set = (v: boolean) => {
    sw.classList.toggle("on", v);
    sw.setAttribute("aria-checked", String(v));
  };
  set(on);
  sw.addEventListener("click", () => {
    const next = !sw.classList.contains("on");
    set(next);
    onChange(next);
  });
  return sw;
}

export function card(glyph: string, primary: string, secondary: Node, ...right: Node[]): HTMLElement {
  return h("div", { class: "card" }, icon(glyph, "icon card-icon"), h("div", { class: "text" }, h("div", { class: "primary", title: primary }, primary), secondary), ...right);
}

/** 1:02:33 or 0:47. */
export function clock(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  const [hours, mins, secs] = [Math.floor(s / 3600), Math.floor(s / 60) % 60, String(s % 60).padStart(2, "0")];
  return hours ? `${hours}:${String(mins).padStart(2, "0")}:${secs}` : `${mins}:${secs}`;
}
