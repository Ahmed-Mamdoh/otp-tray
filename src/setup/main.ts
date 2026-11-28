import * as ipc from "../shared/ipc";
import { announcer, applyTheme, button, el, icon, type IconName } from "../shared/dom";
import { T, type ProviderId } from "../shared/strings";

const app = document.getElementById("app") as HTMLElement;
const announce = announcer(document.getElementById("live") as HTMLElement);

/** A message line that screen readers read when it changes. */
function message(): { node: HTMLParagraphElement; set: (kind: "error" | "ok" | "", text: string) => void } {
  const node = el("p", "msg");
  node.setAttribute("aria-live", "polite");
  return {
    node,
    set(kind, text) {
      node.dataset.kind = kind;
      node.textContent = text;
    },
  };
}

function field(id: string, label: string, type: string, extra: Partial<HTMLInputElement> = {}) {
  const wrap = el("div", "field");
  const l = el("label", undefined, label);
  l.htmlFor = id;
  const input = el("input");
  input.id = id;
  input.type = type;
  input.autocomplete = "off";
  input.spellcheck = false;
  Object.assign(input, extra);
  wrap.append(l, input);
  return { wrap, input };
}

/** A Windows 11 style settings card: icon, title, description, control. */
function card(ic: IconName | HTMLElement, title: string, desc: string | null, control?: HTMLElement) {
  const c = el("div", "card");
  const lead = el("div", "card-icon");
  lead.append(typeof ic === "string" ? icon(ic) : ic);
  const text = el("div", "card-text");
  const t = el("div", "card-title", title);
  text.append(t);
  if (desc) text.append(el("div", "card-desc", desc));
  c.append(lead, text);
  if (control) {
    const end = el("div", "card-end");
    end.append(control);
    c.append(end);
  }
  return { card: c, title: t, text };
}

function section(title: string, ...children: HTMLElement[]) {
  const s = el("section", "group");
  const id = `h-${title.toLowerCase().replace(/\W+/g, "-")}`;
  const h = el("h2", "group-title", title);
  h.id = id;
  s.setAttribute("aria-labelledby", id);
  s.append(h, ...children);
  return s;
}

let settings: ipc.Settings;
let version = "";
let status: ipc.StatusView | null = null;
let view: "providers" | "credentials" | "settings" = "providers";
let provider: ProviderId = "Gmail";
// Set after a successful add, for the "you're all set" screen.
let justAdded: ipc.AccountConfig | null = null;
// Accounts whose "update password" form is open.
const editing = new Set<string>();

function render(focusFirst = false) {
  app.replaceChildren();
  if (view === "providers") renderProviders();
  else if (view === "credentials") renderCredentials();
  else renderSettings();
  if (focusFirst) app.querySelector<HTMLElement>("input, button, select")?.focus();
}

function show(v: typeof view) {
  view = v;
  render(true);
}

function pageHeader(title: string, back?: () => void) {
  const h = el("header", "page-head");
  if (back) h.append(button("icon-btn", "", { icon: "back", label: T.back, onClick: back }));
  h.append(el("h1", undefined, title));
  return h;
}

// Step 1: provider grid.
function renderProviders() {
  const back = settings.accounts.length > 0 ? () => show("settings") : undefined;
  app.append(pageHeader(T.title, back), el("p", "lede", T.providerHint));
  const grid = el("ul", "grid");
  grid.setAttribute("aria-label", T.providerHeading);
  for (const id of Object.keys(T.providers) as ProviderId[]) {
    const li = el("li");
    const b = button("provider", "", {
      onClick: () => {
        provider = id;
        justAdded = null;
        show("credentials");
      },
    });
    const badge = el("span", "provider-badge", T.providers[id].slice(0, 1));
    badge.dataset.p = id;
    badge.setAttribute("aria-hidden", "true");
    b.append(badge, el("span", "provider-name", T.providers[id]));
    li.append(b);
    grid.append(li);
  }
  app.append(section(T.providerHeading, grid));
}

// Step 2 and 3: credentials, test, result.
function renderCredentials() {
  const name = T.providers[provider];
  app.append(pageHeader(name, () => show("providers")));

  const steps = el("ol", "steps");
  for (const line of T.guides[provider]) steps.append(el("li", undefined, line));
  const guide = el("div", "card stack");
  guide.append(steps);
  if (provider !== "Custom") {
    guide.append(button("btn", T.openPage(name), { icon: "open", onClick: () => void ipc.openAppPasswordPage(provider) }));
  }
  app.append(guide);

  const form = el("form", "card stack");
  form.noValidate = true;
  const email = field("email", T.email, "email", { inputMode: "email" });
  const pw = field("password", T.password, "password");
  const host = field("host", T.host, "text");
  const port = field("port", T.port, "text", { inputMode: "numeric" });
  port.input.value = "993";
  const msg = message();

  const hostRow = el("div", "field-row");
  hostRow.append(host.wrap, port.wrap);
  form.append(email.wrap);
  if (provider === "Custom") form.append(hostRow);
  form.append(pw.wrap, msg.node);

  const test = button("btn primary", T.test);
  test.type = "submit";
  const row = el("div", "row-actions");
  row.append(el("span", "spacer"), test);
  form.append(row);
  app.append(form);

  form.addEventListener("submit", (e) => {
    e.preventDefault();
    if (test.disabled) return;
    const password = pw.input.value;
    pw.input.value = "";
    const custom = provider === "Custom";
    const portNum = Number(port.input.value.trim());
    if (custom && !(Number.isInteger(portNum) && portNum >= 1 && portNum <= 65535)) {
      msg.set("error", T.badPort);
      announce(T.badPort);
      port.input.focus();
      return;
    }
    const label = test.querySelector(".btn-text")!;
    test.disabled = true;
    label.textContent = T.testing;
    msg.set("", "");
    void (async () => {
      let added = false;
      try {
        justAdded = await ipc.addAccount({
          provider,
          email: email.input.value,
          password,
          host: custom ? host.input.value : null,
          port: custom ? portNum : null,
        });
        added = true;
        await refresh();
        renderDone();
      } catch (err: unknown) {
        // Once the account exists, a failed refresh is not a login error.
        const text = !added && typeof err === "string" ? err : T.genericError;
        msg.set("error", text);
        announce(text);
        pw.input.focus();
      } finally {
        test.disabled = false;
        label.textContent = T.test;
      }
    })();
  });
}

function renderDone() {
  app.replaceChildren();
  const acct = justAdded;
  app.append(pageHeader(T.title));
  const ok = el("div", "card success");
  const mark = el("div", "success-mark");
  mark.append(icon("check"));
  const text = el("div", "card-text");
  text.append(el("div", "card-title", T.watching));
  if (acct) text.append(el("div", "card-desc", acct.email));
  ok.append(mark, text);
  app.append(ok);
  announce(T.watching);
  app.append(optionGroups());
  const row = el("div", "row-actions");
  row.append(el("span", "spacer"), button("btn primary", T.done, { onClick: () => show("settings") }));
  app.append(row);
  row.querySelector("button")?.focus();
}

async function save(next: ipc.Settings, undo: () => void) {
  try {
    await ipc.updateSettings(next);
    settings = next;
    applyTheme(next.theme);
  } catch {
    undo();
    announce(T.saveFailed);
  }
}

function switchCard(
  ic: IconName,
  title: string,
  desc: string,
  get: () => boolean,
  apply: (s: ipc.Settings, v: boolean) => void,
) {
  const input = el("input", "switch");
  input.type = "checkbox";
  input.setAttribute("role", "switch");
  input.checked = get();
  const c = card(ic, title, desc, input);
  const id = `sw-${title.toLowerCase().replace(/\W+/g, "-")}`;
  input.id = id;
  input.setAttribute("aria-describedby", `${id}-d`);
  c.text.querySelector(".card-desc")!.id = `${id}-d`;
  // The whole card toggles, like Windows Settings.
  const label = el("label", "card-title", title);
  label.htmlFor = id;
  c.title.replaceWith(label);
  c.card.classList.add("clickable");
  c.card.addEventListener("click", (e) => {
    if (e.target === input || e.target === label) return;
    input.click();
  });
  input.addEventListener("change", () => {
    const next = structuredClone(settings);
    apply(next, input.checked);
    void save(next, () => (input.checked = get()));
  });
  return c.card;
}

function themeCard() {
  const select = el("select", "select");
  select.id = "theme";
  for (const v of ["system", "light", "dark"] as const) {
    const o = el("option", undefined, T.themes[v]);
    o.value = v;
    o.selected = settings.theme === v;
    select.append(o);
  }
  const c = card("palette", T.theme, T.themeDesc, select);
  const label = el("label", "card-title", T.theme);
  label.htmlFor = "theme";
  c.title.replaceWith(label);
  select.addEventListener("change", () => {
    const next = structuredClone(settings);
    next.theme = select.value as ipc.ThemePref;
    void save(next, () => (select.value = settings.theme));
  });
  return c.card;
}

function optionGroups(): HTMLElement {
  const wrap = el("div", "groups");
  wrap.append(
    section(
      T.general,
      switchCard(
        "power",
        T.startWithWindows,
        T.startWithWindowsDesc,
        () => settings.start_with_windows,
        (s, v) => (s.start_with_windows = v),
      ),
      themeCard(),
    ),
    section(
      T.privacy,
      switchCard(
        "clock",
        T.clearClipboard,
        T.clearClipboardDesc,
        () => settings.clear_clipboard_after_secs !== null,
        (s, v) => (s.clear_clipboard_after_secs = v ? 120 : null),
      ),
      switchCard(
        "history",
        T.clipboardHistory,
        T.clipboardHistoryDesc,
        () => settings.allow_clipboard_history,
        (s, v) => (s.allow_clipboard_history = v),
      ),
    ),
  );
  return wrap;
}

// Settings view.
function accountState(a: ipc.AccountConfig): "ok" | "auth" | "retry" | "connecting" {
  if (status?.connecting.includes(a.email)) return "connecting";
  const err = status?.errors.find((e) => e.email === a.email);
  if (!err) return "ok";
  return err.kind === "auth_failed" ? "auth" : "retry";
}

function removeAccount(a: ipc.AccountConfig, trigger: HTMLButtonElement) {
  trigger.disabled = true;
  announce(T.removing);
  ipc.removeAccount(a.id).then(
    async () => {
      editing.delete(a.id);
      await refresh();
      if (settings.accounts.length === 0) show("providers");
      else render(true);
    },
    () => {
      trigger.disabled = false;
      announce(T.genericError);
    },
  );
}

/** The "…" menu on an account card (a native popover). */
function accountMenu(a: ipc.AccountConfig, idx: number): HTMLElement {
  const wrap = el("div", "menu-wrap");
  const trigger = button("icon-btn", "", { icon: "more", label: T.moreLabel(a.email) });
  const menu = el("div", "menu");
  const id = `menu-${idx}`;
  menu.id = id;
  menu.popover = "auto";
  menu.setAttribute("role", "menu");
  trigger.setAttribute("popovertarget", id);
  trigger.setAttribute("aria-haspopup", "menu");
  trigger.style.setProperty("anchor-name", `--${id}`);
  menu.style.setProperty("position-anchor", `--${id}`);

  const item = (ic: IconName, text: string, cls: string, run: () => void) => {
    const b = button(`menu-item ${cls}`, text, { icon: ic });
    b.setAttribute("role", "menuitem");
    b.addEventListener("click", () => {
      menu.hidePopover();
      run();
    });
    return b;
  };
  menu.append(
    item("key", T.changePassword, "", () => {
      editing.add(a.id);
      render();
      document.getElementById(`pw-${a.id}`)?.focus();
    }),
    item("trash", T.remove, "danger", () => removeAccount(a, trigger)),
  );
  menu.addEventListener("keydown", (e) => {
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    const all = Array.from(menu.querySelectorAll<HTMLButtonElement>("button"));
    const i = all.indexOf(document.activeElement as HTMLButtonElement);
    const next = all[(i + (e.key === "ArrowDown" ? 1 : -1) + all.length) % all.length];
    e.preventDefault();
    next?.focus();
  });
  menu.addEventListener("toggle", (e) => {
    if ((e as ToggleEvent).newState === "open") menu.querySelector("button")?.focus();
  });
  wrap.append(trigger, menu);
  return wrap;
}

function renderAccount(a: ipc.AccountConfig, idx: number): HTMLLIElement {
  const st = accountState(a);
  const li = el("li", "account");
  const avatar = el("span", "avatar", a.email.slice(0, 1).toUpperCase());
  avatar.setAttribute("aria-hidden", "true");
  const c = card(avatar, a.email, null, accountMenu(a, idx));
  c.title.title = a.email;
  const stateText =
    st === "ok"
      ? T.statusWatching
      : st === "connecting"
        ? T.statusConnecting
        : st === "auth"
          ? T.authFailed
          : T.statusRetrying;
  const line = el("div", "card-desc state");
  const dot = el("span", "dot");
  dot.dataset.state = st === "ok" ? "ok" : st === "connecting" ? "wait" : "error";
  line.dataset.state = dot.dataset.state;
  line.append(dot, el("span", undefined, `${T.providers[a.provider]} · ${stateText}`));
  c.text.append(line);
  li.append(c.card);

  if (st === "auth" || editing.has(a.id)) {
    const form = el("form", "fix-row");
    form.noValidate = true;
    const input = el("input");
    input.id = `pw-${a.id}`;
    input.type = "password";
    input.autocomplete = "off";
    input.setAttribute("aria-label", T.newPasswordLabel(a.email));
    input.placeholder = T.newPassword;
    const go = button("btn primary", T.update);
    go.type = "submit";
    const msg = message();
    form.append(input, go);
    if (st !== "auth") {
      form.append(
        button("btn", T.cancel, {
          onClick: () => {
            editing.delete(a.id);
            render();
          },
        }),
      );
    }
    form.addEventListener("submit", (e) => {
      e.preventDefault();
      const password = input.value;
      input.value = "";
      if (!password || go.disabled) return;
      const label = go.querySelector(".btn-text")!;
      go.disabled = true;
      label.textContent = T.updating;
      ipc.updatePassword(a.id, password).then(
        () => {
          editing.delete(a.id);
          go.disabled = false;
          label.textContent = T.update;
          msg.set("", "");
          void refresh().then(() => render());
        },
        (err: unknown) => {
          go.disabled = false;
          label.textContent = T.update;
          const text = typeof err === "string" ? err : T.genericError;
          msg.set("error", text);
          announce(text);
        },
      );
    });
    const sub = el("div", "card-sub");
    sub.append(form, msg.node);
    li.append(sub);
    li.classList.add("expanded");
  }
  return li;
}

function aboutCard(): HTMLElement {
  const logo = el("img", "about-logo");
  logo.src = "/app-icon.png";
  logo.alt = "";
  const status = el("span", "update-status");
  status.setAttribute("aria-live", "polite");
  const controls = el("div", "about-controls");
  const c = card(logo, T.appNameVersion(version), T.aboutDesc, controls);

  let install: HTMLButtonElement | null = null;
  const check = button("btn", T.checkUpdates, { icon: "refresh" });
  const checkLabel = check.querySelector(".btn-text")!;
  // Back to the idle "Check for updates" state; drops any install button.
  const resetCheck = () => {
    install?.remove();
    install = null;
    status.textContent = "";
    checkLabel.textContent = T.checkUpdates;
    check.disabled = false;
  };
  const resetSoon = () => setTimeout(resetCheck, 4000);
  check.addEventListener("click", () => {
    check.disabled = true;
    checkLabel.textContent = T.checking;
    ipc
      .checkForUpdates()
      .then((v) => {
        if (v === null) {
          checkLabel.textContent = T.checkUpdates;
          status.textContent = T.upToDate;
          resetSoon();
          return;
        }
        status.textContent = T.updateAvailable(v);
        check.hidden = true;
        const b = button("btn primary", T.installRestart, {
          onClick: () => {
            b.disabled = true;
            b.querySelector(".btn-text")!.textContent = T.updating;
            ipc.installUpdate().then(
              (installed) => {
                // The app restarts on success; `false` means nothing was left
                // to install (already up to date).
                if (installed) return;
                check.hidden = false;
                status.textContent = T.upToDate;
                resetSoon();
              },
              () => {
                check.hidden = false;
                status.textContent = T.installFailed;
                resetSoon();
              },
            );
          },
        });
        install = b;
        controls.append(b);
      })
      .catch(() => {
        checkLabel.textContent = T.checkUpdates;
        status.textContent = T.updateFailed;
        resetSoon();
      });
  });
  controls.append(status, check);
  return c.card;
}

function renderSettings() {
  app.append(pageHeader(T.settingsTitle));

  const list = el("ul", "accounts");
  list.setAttribute("aria-label", T.accounts);
  settings.accounts.forEach((a, i) => list.append(renderAccount(a, i)));
  const add = button("card clickable add", "", {
    label: T.addLabel,
    onClick: () => {
      justAdded = null;
      show("providers");
    },
  });
  const addIcon = el("span", "card-icon");
  addIcon.append(icon("plus"));
  const addText = el("span", "card-text");
  addText.append(el("span", "card-title", T.addAnother), el("span", "card-desc", T.addAccountDesc));
  const chev = el("span", "card-end");
  chev.append(icon("chevron"));
  add.append(addIcon, addText, chev);
  const accounts = settings.accounts.length === 0 ? [el("p", "lede", T.noAccounts), add] : [list, add];
  app.append(section(T.accounts, ...accounts), optionGroups(), section(T.about, aboutCard()));
}

async function refresh() {
  [settings, status] = await Promise.all([ipc.getSettings(), ipc.getStatus()]);
  applyTheme(settings.theme);
}

async function init() {
  try {
    if (await ipc.flyoutEnv()) document.documentElement.dataset.mica = "true";
  } catch {
    // Solid background stays.
  }
  await refresh();
  version = await ipc.appVersion().catch(() => "");
  // Keep the account states live.
  await ipc.onStatusUpdated(() => {
    void ipc.getStatus().then((s) => {
      status = s;
      // Never rebuild a view the user is typing in or has a menu open in.
      const busy =
        document.activeElement?.tagName === "INPUT" ||
        document.activeElement?.tagName === "SELECT" ||
        document.querySelector(".menu:popover-open");
      if (view === "settings" && !busy) render();
    });
  });
  view = settings.accounts.length === 0 ? "providers" : "settings";
  render();
}

void init();
