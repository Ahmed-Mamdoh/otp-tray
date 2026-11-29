import * as ipc from "../shared/ipc";
import { announcer, applyTheme, button, el, icon } from "../shared/dom";
import { S } from "../shared/strings";

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;
const headEl = $("head");
const bannerEl = $("banner");
const latestEl = $("latest");
const earlierEl = $("earlier");
const announce = announcer($("live"));

/** How many older items the "Earlier" list shows under the latest one. */
const EARLIER_MAX = 4;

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

function timeEl(unix: number): HTMLSpanElement {
  const t = el("span", "time", relativeTime(unix));
  t.dataset.at = String(unix);
  return t;
}

/** A code element. Numeric codes of six or more digits show as two groups
 *  ("482 913"); the groups are separate spans, so the text stays the raw code. */
function codeEl(cls: string, value: string): HTMLDivElement {
  const node = el("div", cls);
  if (/^\d{6,}$/.test(value)) {
    const half = Math.floor(value.length / 2);
    node.append(el("span", "group", value.slice(0, half)), el("span", "group", value.slice(half)));
  } else {
    node.textContent = value;
  }
  return node;
}

// Header: app name, live status, pause and settings.
function renderHead() {
  headEl.replaceChildren();
  const s = status;
  const brand = el("div", "brand");
  const logo = el("img", "logo");
  logo.src = "/app-icon.png";
  logo.alt = "";
  brand.append(logo, el("span", "name", S.appName));

  const state = el("div", "state");
  if (s) {
    let dot = "ok";
    let text = s.total === 0 ? S.noAccounts : S.watching(s.total);
    if (s.errors.length > 0) dot = "error";
    else if (s.paused) {
      dot = "paused";
      text = S.paused;
    } else if (s.total === 0) dot = "paused";
    const d = el("span", "dot");
    d.dataset.state = dot;
    state.append(d, el("span", "state-text", text));
  }

  const paused = s?.paused ?? false;
  const pause = button("icon-btn", "", {
    icon: paused ? "play" : "pause",
    label: paused ? S.resumeLabel : S.pauseLabel,
    onClick: () => void ipc.setPaused(paused ? null : 60),
  });
  pause.title = paused ? S.resume : S.pause1h;
  const settings = button("icon-btn", "", {
    icon: "gear",
    label: S.settingsLabel,
    onClick: () => void ipc.openSettings(),
  });
  settings.title = S.settings;
  const tools = el("div", "tools");
  tools.append(pause, settings);
  headEl.append(brand, state, tools);
}

// Banner: connection problems first, then the paused state.
function renderBanner() {
  bannerEl.replaceChildren();
  const s = status;
  if (!s) return;
  const first = s.errors[0];
  if (first) {
    const b = el("div", "banner");
    b.dataset.kind = "error";
    const text = el("div", "banner-text");
    text.append(
      el("strong", undefined, first.kind === "auth_failed" ? S.authFailed : S.unreachable(first.host)),
      el("span", undefined, first.email),
    );
    b.append(icon("warn"), text);
    if (first.kind === "auth_failed") {
      b.append(button("btn", S.fix, { label: S.fixLabel, onClick: () => void ipc.openSettings() }));
    }
    bannerEl.append(b);
    return;
  }
  if (s.paused) {
    const b = el("div", "banner");
    b.dataset.kind = "paused";
    const text = el("div", "banner-text");
    const title = s.paused_until_unix ? S.pausedUntil(timeFmt.format(s.paused_until_unix * 1000)) : S.paused;
    text.append(el("strong", undefined, title), el("span", undefined, s.paused_until_unix ? S.pausedBody : S.pausedBodyOpen));
    b.append(
      icon("clock"),
      text,
      button("btn primary", S.resume, { label: S.resumeLabel, onClick: () => void ipc.setPaused(null) }),
    );
    bannerEl.append(b);
  }
}

async function act(
  b: HTMLButtonElement,
  run: () => Promise<boolean>,
  doneText: string,
  idleText: string,
) {
  const label = b.querySelector(".btn-text");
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

function actionButton(it: ipc.HistoryItem, cls: string): HTMLButtonElement {
  const isLink = it.kind === "link";
  const b = isLink
    ? button(cls, S.open, { icon: "open", label: S.openLabel(it.sender) })
    : button(cls, S.copy, { icon: "copy", label: S.copyLabel(it.sender) });
  b.dataset.row = "1";
  b.addEventListener("click", () => {
    if (isLink) void act(b, () => ipc.openLink(it.id), S.open, S.open);
    else void act(b, () => ipc.copyItem(it.id), S.copied, S.copy);
  });
  return b;
}

function meta(it: ipc.HistoryItem): HTMLDivElement {
  const m = el("div", "meta");
  m.append(el("span", "sender", it.sender), el("span", "sep", "·"), timeEl(it.at_unix));
  if (it.from_spam) {
    const tag = el("span", "tag", S.spam);
    tag.title = S.spamLabel;
    m.append(tag);
  }
  return m;
}

// The newest item, large, with the primary action.
function renderLatest() {
  latestEl.replaceChildren();
  const it = items[0];
  if (!it) {
    const empty = el("div", "empty");
    empty.append(icon("mail"), el("strong", undefined, S.emptyTitle), el("p", undefined, S.empty));
    latestEl.append(empty);
    return;
  }
  const card = el("div", "hero");
  card.append(el("div", "eyebrow", S.latest));
  const isLink = it.kind === "link";
  // Codes are text content only: never in a title attribute or a log.
  card.append(isLink ? el("div", "code link", S.linkTitle) : codeEl("code", it.value));
  const row = el("div", "hero-row");
  row.append(meta(it), actionButton(it, "btn primary"));
  card.append(row);
  latestEl.append(card);
}

// Older items, compact.
function renderEarlier() {
  earlierEl.replaceChildren();
  const rest = items.slice(1, 1 + EARLIER_MAX);
  if (rest.length === 0) return;
  earlierEl.append(el("h2", "section-title", S.earlier));
  const list = el("ul", "list");
  list.setAttribute("aria-label", S.listLabel);
  for (const it of rest) {
    const li = el("li", "row");
    const main = el("div", "main");
    const isLink = it.kind === "link";
    main.append(isLink ? el("div", "value link", S.linkTitle) : codeEl("value", it.value), meta(it));
    li.append(main, actionButton(it, "btn small"));
    list.append(li);
  }
  earlierEl.append(list);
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
  renderLatest();
  renderEarlier();
  fit();
}

async function refreshStatus() {
  status = await ipc.getStatus();
  renderHead();
  renderBanner();
  fit();
}

async function refreshTheme() {
  try {
    applyTheme((await ipc.getSettings()).theme);
  } catch {
    // Keep following the system.
  }
}

function refreshTimes() {
  for (const t of document.querySelectorAll<HTMLElement>(".time")) {
    t.textContent = relativeTime(Number(t.dataset.at));
  }
}

// Keyboard: Esc hides, Up/Down move between buttons.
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
  await refreshTheme();
  await Promise.all([
    ipc.onHistoryUpdated(() => void refreshHistory()),
    ipc.onStatusUpdated(() => void refreshStatus()),
    ipc.onSettingsUpdated(() => void refreshTheme()),
  ]);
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
