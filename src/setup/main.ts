import * as ipc from "../shared/ipc";
import { T, type ProviderId } from "../shared/strings";

// All text goes in through textContent; no user data is ever parsed as HTML.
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

function btn(text: string, cls = "btn", onClick?: () => void): HTMLButtonElement {
  const b = el("button", cls, text);
  b.type = "button";
  if (onClick) b.addEventListener("click", onClick);
  return b;
}

const app = document.getElementById("app") as HTMLElement;
const liveEl = document.getElementById("live") as HTMLElement;

function announce(msg: string) {
  liveEl.textContent = "";
  setTimeout(() => (liveEl.textContent = msg), 30);
}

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

let settings: ipc.Settings;
let version = "";
let status: ipc.StatusView | null = null;
let view: "providers" | "credentials" | "settings" = "providers";
let provider: ProviderId = "Gmail";
// True while the user is in the first-run flow (no account was watching yet).
let justAdded: ipc.AccountConfig | null = null;

function render(focusFirst = false) {
  app.replaceChildren();
  if (view === "providers") renderProviders();
  else if (view === "credentials") renderCredentials();
  else renderSettings();
  if (focusFirst) app.querySelector<HTMLElement>("input, button")?.focus();
}

function show(v: typeof view) {
  view = v;
  render(true);
}

// Step 1: provider grid.
function renderProviders() {
  app.append(el("h1", undefined, T.title), el("p", "hint", T.providerHint), el("h2", undefined, T.providerHeading));
  const grid = el("ul", "grid");
  for (const id of Object.keys(T.providers) as ProviderId[]) {
    const li = el("li");
    li.append(
      btn(T.providers[id], "provider", () => {
        provider = id;
        justAdded = null;
        show("credentials");
      }),
    );
    grid.append(li);
  }
  app.append(grid);
  if (settings.accounts.length > 0) {
    const row = el("div", "row-actions");
    row.append(btn(T.back, "btn", () => show("settings")));
    app.append(row);
  }
}

// Step 2 and 3: credentials, test, result.
function renderCredentials() {
  const name = T.providers[provider];
  app.append(el("h1", undefined, name));
  const guide = el("ol", "guide");
  for (const line of T.guides[provider]) guide.append(el("li", undefined, line));
  app.append(guide);

  const form = el("form");
  form.noValidate = true;
  form.style.display = "contents";
  const email = field("email", T.email, "email", { inputMode: "email" });
  const pw = field("password", T.password, "password");
  const host = field("host", T.host, "text");
  const port = field("port", T.port, "text", { inputMode: "numeric" });
  port.input.value = "993";
  const msg = message();

  const open = btn(T.openPage(name), "btn", () => void ipc.openAppPasswordPage(provider));
  const hostRow = el("div", "field-row");
  hostRow.append(host.wrap, port.wrap);
  form.append(email.wrap);
  if (provider === "Custom") form.append(hostRow);
  form.append(pw.wrap, msg.node);
  if (provider !== "Custom") app.append(open);

  const test = btn(T.test, "btn primary");
  test.type = "submit";
  const back = btn(T.back, "btn", () => show("providers"));
  const row = el("div", "row-actions");
  row.append(back, el("span", "spacer"), test);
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
      msg.set("error", `${T.errorMarker} ${T.badPort}`);
      announce(T.badPort);
      port.input.focus();
      return;
    }
    test.disabled = true;
    test.textContent = T.testing;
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
        msg.set("error", `${T.errorMarker} ${text}`);
        announce(text);
        pw.input.focus();
      } finally {
        test.disabled = false;
        test.textContent = T.test;
      }
    })();
  });
}

function renderDone() {
  app.replaceChildren();
  const acct = justAdded;
  app.append(el("h1", undefined, T.title));
  const ok = message();
  ok.set("ok", `${T.watchingMark} ${T.watching}`);
  app.append(ok.node);
  announce(T.watching);
  if (acct) app.append(el("p", "hint", acct.email));
  app.append(toggles());
  const row = el("div", "row-actions");
  row.append(el("span", "spacer"), btn(T.done, "btn primary", () => show("settings")));
  app.append(row);
  row.querySelector("button")?.focus();
}

function toggle(label: string, checked: boolean, onChange: (v: boolean) => void) {
  const l = el("label", "toggle");
  const input = el("input");
  input.type = "checkbox";
  input.checked = checked;
  input.addEventListener("change", () => onChange(input.checked));
  l.append(input, el("span", undefined, label));
  return l;
}

async function save(next: ipc.Settings, undo: () => void) {
  try {
    await ipc.updateSettings(next);
    settings = next;
  } catch {
    undo();
    announce(T.saveFailed);
  }
}

function toggles(): HTMLElement {
  const set = el("fieldset");
  set.append(el("legend", undefined, T.toggles));
  const make = (label: string, get: () => boolean, apply: (s: ipc.Settings, v: boolean) => void) => {
    const l = toggle(label, get(), (v) => {
      const next = structuredClone(settings);
      apply(next, v);
      void save(next, () => {
        l.querySelector("input")!.checked = get();
      });
    });
    return l;
  };
  set.append(
    make(T.startWithWindows, () => settings.start_with_windows, (s, v) => (s.start_with_windows = v)),
    make(
      T.clearClipboard,
      () => settings.clear_clipboard_after_secs !== null,
      (s, v) => (s.clear_clipboard_after_secs = v ? 120 : null),
    ),
    make(T.clipboardHistory, () => settings.allow_clipboard_history, (s, v) => (s.allow_clipboard_history = v)),
  );
  return set;
}

// Settings view.
function accountState(a: ipc.AccountConfig): "ok" | "auth" | "retry" | "connecting" {
  if (status?.connecting.includes(a.email)) return "connecting";
  const err = status?.errors.find((e) => e.email === a.email);
  if (!err) return "ok";
  return err.kind === "auth_failed" ? "auth" : "retry";
}

function renderAccount(a: ipc.AccountConfig): HTMLLIElement {
  const st = accountState(a);
  const li = el("li", "account");
  li.dataset.state = st === "ok" ? "ok" : st === "connecting" ? "wait" : "error";
  const top = el("div", "top");
  const who = el("div", "who");
  const email = el("div", "email", a.email);
  email.title = a.email;
  const stateText =
    st === "ok" ? T.statusWatching : st === "connecting" ? T.statusConnecting : st === "auth" ? `${T.errorMarker} ${T.authFailed}` : `${T.errorMarker} ${T.statusRetrying}`;
  who.append(email, el("div", "state", stateText));
  const remove = btn(T.remove, "btn danger", () => {
    remove.disabled = true;
    remove.textContent = T.removing;
    ipc.removeAccount(a.id).then(
      async () => {
        await refresh();
        if (settings.accounts.length === 0) show("providers");
        else render(true);
      },
      () => {
        remove.disabled = false;
        remove.textContent = T.remove;
        announce(T.genericError);
      },
    );
  });
  remove.setAttribute("aria-label", T.removeLabel(a.email));
  top.append(who, remove);
  li.append(top);

  if (st === "auth") {
    const form = el("form", "fix-row");
    form.noValidate = true;
    const input = el("input");
    input.type = "password";
    input.autocomplete = "off";
    input.setAttribute("aria-label", T.newPasswordLabel(a.email));
    input.placeholder = T.newPassword;
    const go = btn(T.update, "btn primary");
    go.type = "submit";
    const msg = message();
    form.append(input, go);
    form.addEventListener("submit", (e) => {
      e.preventDefault();
      const password = input.value;
      input.value = "";
      if (!password || go.disabled) return;
      go.disabled = true;
      go.textContent = T.updating;
      ipc.updatePassword(a.id, password).then(
        () => {
          go.disabled = false;
          go.textContent = T.update;
          msg.set("", "");
          void refresh().then(() => render());
        },
        (err: unknown) => {
          go.disabled = false;
          go.textContent = T.update;
          const text = typeof err === "string" ? err : T.genericError;
          msg.set("error", `${T.errorMarker} ${text}`);
          announce(text);
        },
      );
    });
    li.append(form, msg.node);
  }
  return li;
}

function renderSettings() {
  app.append(el("h1", undefined, T.settingsTitle));
  const accountsHeading = el("h2", undefined, T.accounts);
  app.append(accountsHeading);
  if (settings.accounts.length === 0) {
    app.append(el("p", "muted", T.noAccounts));
  } else {
    const list = el("ul", "accounts");
    list.setAttribute("aria-label", T.accounts);
    for (const a of settings.accounts) list.append(renderAccount(a));
    app.append(list);
  }
  const add = btn(T.addAnother, "btn", () => {
    justAdded = null;
    show("providers");
  });
  add.setAttribute("aria-label", T.addLabel);
  const row = el("div", "row-actions");
  row.append(add);
  app.append(row, toggles());

  const footer = el("div", "footer");
  const versionEl = el("span", undefined, T.version(version));
  let install: HTMLButtonElement | null = null;
  // Back to the idle "Check for updates" state; drops any install button.
  const resetCheck = () => {
    install?.remove();
    install = null;
    check.textContent = T.checkUpdates;
    check.disabled = false;
  };
  const resetSoon = () => setTimeout(resetCheck, 4000);
  const check = btn(T.checkUpdates, "link", () => {
    check.disabled = true;
    check.textContent = T.checking;
    ipc
      .checkForUpdates()
      .then((v) => {
        if (v === null) {
          check.textContent = T.upToDate;
          resetSoon();
          return;
        }
        check.textContent = T.updateAvailable(v);
        const button = btn(T.installRestart, "link", () => {
          button.disabled = true;
          button.textContent = T.updating;
          ipc.installUpdate().then(
            (installed) => {
              // The app restarts on success; `false` means nothing was left
              // to install (already up to date).
              if (installed) return;
              install?.remove();
              install = null;
              check.textContent = T.upToDate;
              resetSoon();
            },
            () => {
              button.textContent = T.installFailed;
              resetSoon();
            },
          );
        });
        install = button;
        footer.append(button);
      })
      .catch(() => {
        check.textContent = T.updateFailed;
        resetSoon();
      });
  });
  footer.append(versionEl, check);
  app.append(footer);
}

async function refresh() {
  [settings, status] = await Promise.all([ipc.getSettings(), ipc.getStatus()]);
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
      // Never rebuild a view the user is typing in.
      if (view === "settings" && document.activeElement?.tagName !== "INPUT") render();
    });
  });
  view = settings.accounts.length === 0 ? "providers" : "settings";
  render();
}

void init();
