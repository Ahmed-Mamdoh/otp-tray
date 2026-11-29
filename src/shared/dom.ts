import type { ThemePref } from "./ipc";

// All text goes in through textContent; no user data is ever parsed as HTML.
export function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  cls?: string,
  text?: string,
): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text !== undefined) e.textContent = text;
  return e;
}

// Inline SVG paths (16x16 viewBox, stroked). Constants only, never user data.
const ICONS = {
  copy: '<rect x="5.5" y="5.5" width="8" height="8" rx="1.5"/><path d="M10.5 5.5v-1a1.5 1.5 0 0 0-1.5-1.5h-4A1.5 1.5 0 0 0 3.5 4.5v4A1.5 1.5 0 0 0 5 10h.5"/>',
  check: '<path d="m3.5 8.5 3 3 6-7"/>',
  open: '<path d="M9 3h4v4M13 3 7.5 8.5M11.5 9.5v2.5a1 1 0 0 1-1 1h-6a1 1 0 0 1-1-1v-6a1 1 0 0 1 1-1H7"/>',
  pause: '<path d="M5.5 3.5v9M10.5 3.5v9"/>',
  play: '<path d="M5 3.5v9l7-4.5z"/>',
  // Lucide "settings" (24px grid) scaled to 16; 2.25 keeps the 1.5px line.
  gear: '<g transform="scale(.6667)" stroke-width="2.25"><path d="M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0l-.15-.08a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.1a2 2 0 0 1 1 1.72v.51a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.39a2 2 0 0 0-.73-2.73l-.15-.08a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2z"/><circle cx="12" cy="12" r="3"/></g>',
  mail: '<rect x="2" y="3.5" width="12" height="9" rx="1.5"/><path d="m2.5 4.5 5.5 4 5.5-4"/>',
  more: '<circle cx="3.5" cy="8" r=".6"/><circle cx="8" cy="8" r=".6"/><circle cx="12.5" cy="8" r=".6"/>',
  plus: '<path d="M8 3v10M3 8h10"/>',
  chevron: '<path d="m6 3.5 4.5 4.5L6 12.5"/>',
  back: '<path d="M13 8H3M7.5 3.5 3 8l4.5 4.5"/>',
  power: '<path d="M8 2v5.5"/><path d="M4.8 4a5 5 0 1 0 6.4 0"/>',
  palette: '<path d="M8 2a6 6 0 1 0 0 12c.8 0 1.2-.6 1.2-1.2 0-.7-.5-1-.5-1.6 0-.6.5-1.2 1.2-1.2H11a3 3 0 0 0 3-3C14 4.4 11.3 2 8 2z"/><circle cx="5" cy="7" r=".5"/><circle cx="7" cy="4.8" r=".5"/><circle cx="10" cy="5" r=".5"/>',
  clock: '<circle cx="8" cy="8" r="6"/><path d="M8 4.5V8l2.5 1.5"/>',
  history: '<path d="M2.5 8a5.5 5.5 0 1 0 1.6-3.9"/><path d="M2.5 2.5v2.5H5"/><path d="M8 5.5V8l2 1.2"/>',
  key: '<circle cx="5.5" cy="10.5" r="3"/><path d="m7.6 8.4 6-6M11.5 4.5l1.5 1.5"/>',
  trash: '<path d="M3 4.5h10M6.5 4.5V3h3v1.5M4.5 4.5l.6 8.5a1 1 0 0 0 1 1h3.8a1 1 0 0 0 1-1l.6-8.5"/>',
  refresh: '<path d="M13 8a5 5 0 1 1-1.5-3.6"/><path d="M13 2.5V5h-2.5"/>',
  warn: '<path d="M8 2.5 1.8 13h12.4z"/><path d="M8 6.5v3M8 11.3v.2"/>',
} as const;

export type IconName = keyof typeof ICONS;

export function icon(name: IconName): SVGElement {
  const wrap = document.createElement("span");
  wrap.innerHTML = `<svg viewBox="0 0 16 16" aria-hidden="true">${ICONS[name]}</svg>`;
  return wrap.firstElementChild as SVGElement;
}

/** A button with an optional leading icon and optional visible text. */
export function button(
  cls: string,
  text: string,
  opts: { icon?: IconName; label?: string; onClick?: () => void } = {},
): HTMLButtonElement {
  const b = el("button", cls);
  b.type = "button";
  if (opts.icon) b.append(icon(opts.icon));
  if (text) b.append(el("span", "btn-text", text));
  if (opts.label) b.setAttribute("aria-label", opts.label);
  if (opts.onClick) b.addEventListener("click", opts.onClick);
  return b;
}

/** Applies the colour mode. The backend also sets the native window theme,
 *  which drives Mica; this keeps the page colours in step with it. */
export function applyTheme(theme: ThemePref) {
  document.documentElement.style.colorScheme = theme === "system" ? "light dark" : theme;
}

export function announcer(liveEl: HTMLElement) {
  return (msg: string) => {
    liveEl.textContent = "";
    // Re-set on the next tick so repeated messages are read again.
    setTimeout(() => (liveEl.textContent = msg), 30);
  };
}
