import * as ipc from "../shared/ipc";
import { S } from "../shared/strings";

// Inline SVG paths (16x16 viewBox). Constants only, never user data.
const ICONS = {
  copy: '<rect x="5.5" y="5.5" width="8" height="8" rx="1.5"/><path d="M10.5 5.5v-1a1.5 1.5 0 0 0-1.5-1.5h-4A1.5 1.5 0 0 0 3.5 4.5v4A1.5 1.5 0 0 0 5 10h.5"/>',
  open: '<path d="M9 3h4v4M13 3 7.5 8.5M11.5 9.5v2.5a1 1 0 0 1-1 1h-6a1 1 0 0 1-1-1v-6a1 1 0 0 1 1-1H7"/>',
  pause: '<path d="M5.5 3.5v9M10.5 3.5v9"/>',
  play: '<path d="M5 3.5v9l7-4.5z"/>',
  gear: '<circle cx="8" cy="8" r="2"/><path d="M8 1.5v1.8M8 12.7v1.8M1.5 8h1.8M12.7 8h1.8M3.4 3.4l1.3 1.3M11.3 11.3l1.3 1.3M12.6 3.4l-1.3 1.3M4.7 11.3l-1.3 1.3"/>',
} as const;

function icon(name: keyof typeof ICONS): SVGElement {
  const wrap = document.createElement("span");
  wrap.innerHTML = `<svg viewBox="0 0 16 16" aria-hidden="true">${ICONS[name]}</svg>`;
  return wrap.firstElementChild as SVGElement;
}

function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  cls?: string,
  text?: string,
): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text !== undefined) e.textContent = text;
  return e;
}

function button(cls: string, label: string, ic: keyof typeof ICONS | null, text: string): HTMLButtonElement {
  const b = el("button", cls);
  b.type = "button";
  b.setAttribute("aria-label", label);
  if (ic) b.append(icon(ic));
  if (text) b.append(el("span", undefined, text));
  return b;
}

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;
const statusEl = $("status");
const listEl = $("list");
const footerEl = $("footer");
const liveEl = $("live");

let items: ipc.HistoryItem[] = [];
let status: ipc.StatusView | null = null;
const rtf = new Intl.RelativeTimeFormat(undefined, { numeric: "auto", style: "short" });
const timeFmt = new Intl.DateTimeFormat(undefined, { hour: "numeric", minute: "2-digit" });

function relativeTime(unix: number): string {
  const secs = Math.round(unix - Date.now() / 1000);
  const abs = Math.abs(secs);
  if (abs < 45) return rtf.format(0, "second");
  if (abs < 3600) return rtf.format(Math.round(secs / 60), "minute");
  if (abs < 86400) return rtf.format(Math.round(secs / 3600), "hour");
  return rtf.format(Math.round(secs / 86400), "day");
}

function announce(msg: string) {
  liveEl.textContent = "";
  // Re-set on the next tick so repeated messages are read again.
  setTimeout(() => (liveEl.textContent = msg), 30);
}

function renderStatus() {
  statusEl.replaceChildren();
  const s = status;
  if (!s) return;
  const first = s.errors[0];
  let state = "ok";
  let text: string;
  if (first) {
    state = "error";
    text = first.kind === "auth_failed" ? S.authFailed : S.unreachable(first.host);
  } else if (s.paused) {
    state = "paused";
    text = s.paused_until_unix ? S.pausedUntil(timeFmt.format(s.paused_until_unix * 1000)) : S.paused;
  } else {
    text = s.total === 0 ? S.noAccounts : S.watching(s.total);
  }
  statusEl.dataset.state = state;
  const t = el("span", "text", text);
  if (first) t.title = first.email;
  const marker = first ? el("span", "marker", S.errorMarker) : el("span", "dot");
  if (first) marker.setAttribute("aria-hidden", "true");
  statusEl.append(marker, t);
  if (first) {
    const fix = button("fix", S.fixLabel, null, S.fix);
    fix.addEventListener("click", () => void ipc.openSettings());
    statusEl.append(fix);
  }
}

async function act(b: HTMLButtonElement, run: () => Promise<boolean>, doneText: string, idleText: string) {
  const label = b.querySelector("span");
  const ok = await run().catch(() => false);
  const msg = ok ? doneText : S.failed;
  if (label) label.textContent = msg;
  b.dataset.done = String(ok);
  announce(msg);
  setTimeout(() => {
    if (label) label.textContent = idleText;
    delete b.dataset.done;
  }, 1500);
}

function renderRow(it: ipc.HistoryItem): HTMLLIElement {
  const li = el("li", "row");
  const main = el("div", "main");
  const isLink = it.kind === "link";
  // Codes are text content only: never in a title attribute or a log.
  main.append(el("div", isLink ? "value link" : "value", isLink ? S.linkTitle : it.value));
  const meta = el("div", "meta");
  meta.append(el("span", "sender", it.sender));
  const time = el("span", "time", relativeTime(it.at_unix));
  time.dataset.at = String(it.at_unix);
  meta.append(time);
  if (it.from_spam) {
    const tag = el("span", "tag", S.spam);
    tag.title = S.spamLabel;
    meta.append(tag);
  }
  main.append(meta);
  li.append(main);

  const b = isLink
    ? button("act", S.openLabel(it.sender), "open", S.open)
    : button("act", S.copyLabel(it.sender), "copy", S.copy);
  b.dataset.row = "1";
  b.addEventListener("click", () => {
    if (isLink) void act(b, () => ipc.openLink(it.id), S.open, S.open);
    else void act(b, () => ipc.copyItem(it.id), S.copied, S.copy);
  });
  li.append(b);
  return li;
}

function renderList() {
  listEl.setAttribute("aria-label", S.listLabel);
  if (items.length === 0) {
    listEl.replaceChildren(el("li", "empty", S.empty));
    return;
  }
  listEl.replaceChildren(...items.slice(0, 10).map(renderRow));
}

function renderFooter() {
  footerEl.replaceChildren();
  const paused = status?.paused ?? false;
  const pause = paused
    ? button("pause", S.resumeLabel, "play", S.resume)
    : button("pause", S.pauseLabel, "pause", S.pause1h);
  pause.addEventListener("click", () => void ipc.setPaused(paused ? null : 60));
  const settings = button("settings", S.settingsLabel, "gear", S.settings);
  settings.addEventListener("click", () => void ipc.openSettings());
  footerEl.append(pause, settings);
}

function fit() {
  // After layout settles, tell the window how tall the content is.
  requestAnimationFrame(() => {
    const app = document.getElementById("app");
    if (app) void ipc.fitFlyout(Math.ceil(app.getBoundingClientRect().height));
  });
}

async function refreshHistory() {
  items = await ipc.getHistory();
  renderList();
  fit();
}

async function refreshStatus() {
  status = await ipc.getStatus();
  renderStatus();
  renderFooter();
  fit();
}

function refreshTimes() {
  for (const t of listEl.querySelectorAll<HTMLElement>(".time")) {
    t.textContent = relativeTime(Number(t.dataset.at));
  }
}

// Keyboard: Esc hides, Up/Down move between the row buttons.
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") {
    e.preventDefault();
    void ipc.hideFlyout();
    return;
  }
  if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
  const all = Array.from(document.querySelectorAll<HTMLButtonElement>("button"));
  const i = all.indexOf(document.activeElement as HTMLButtonElement);
  const next = all[i + (e.key === "ArrowDown" ? 1 : -1)] ?? all[e.key === "ArrowDown" ? 0 : all.length - 1];
  if (next) {
    e.preventDefault();
    next.focus();
  }
});

async function init() {
  try {
    if (await ipc.flyoutEnv()) document.documentElement.dataset.mica = "true";
  } catch {
    // Solid background stays.
  }
  await Promise.all([ipc.onHistoryUpdated(() => void refreshHistory()), ipc.onStatusUpdated(() => void refreshStatus())]);
  await Promise.all([refreshHistory(), refreshStatus()]);
  setInterval(refreshTimes, 30_000);
  // A window re-shown from hidden: refresh the clock-dependent text.
  window.addEventListener("focus", () => {
    refreshTimes();
    void refreshStatus();
    const first = document.querySelector<HTMLButtonElement>("button[data-row]") ?? document.querySelector("button");
    first?.focus();
  });
}

void init();
