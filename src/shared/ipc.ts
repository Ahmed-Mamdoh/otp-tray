import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { ProviderId } from "./strings";

export interface HistoryItem {
  id: number;
  kind: "code" | "link";
  value: string;
  sender: string;
  at_unix: number;
  from_spam: boolean;
  auto_copied: boolean;
}

export interface StatusError {
  email: string;
  host: string;
  kind: "auth_failed" | "retrying";
}

export interface StatusView {
  watching: number;
  total: number;
  paused: boolean;
  paused_until_unix: number | null;
  errors: StatusError[];
  connecting: string[];
}

export const getHistory = () => invoke<HistoryItem[]>("get_history");
export const getStatus = () => invoke<StatusView>("get_status");
export const copyItem = (id: number) => invoke<boolean>("copy_item", { id });
export const openLink = (id: number) => invoke<boolean>("open_link", { id });
export const setPaused = (minutes: number | null) => invoke<void>("set_paused", { minutes });
export const openSettings = () => invoke<void>("open_settings");
export const hideFlyout = () => invoke<void>("hide_flyout");
export const fitFlyout = (height: number) => invoke<void>("fit_flyout", { height });
/** True when the window has Mica behind it. */
export const flyoutEnv = () => invoke<boolean>("flyout_env");


export interface AccountConfig {
  id: string;
  email: string;
  provider: ProviderId;
  host: string;
  port: number;
}

export type ThemePref = "system" | "light" | "dark";

export interface Settings {
  accounts: AccountConfig[];
  start_with_windows: boolean;
  clear_clipboard_after_secs: number | null;
  allow_clipboard_history: boolean;
  theme: ThemePref;
}

export interface NewAccount {
  provider: ProviderId;
  email: string;
  password: string;
  host: string | null;
  port: number | null;
}

// Passwords cross this boundary once, UI to backend; nothing sends one back.
export const testConnection = (a: NewAccount) => invoke<void>("test_connection", { ...a });
export const addAccount = (a: NewAccount) => invoke<AccountConfig>("add_account", { ...a });
export const removeAccount = (id: string) => invoke<void>("remove_account", { id });
export const updatePassword = (id: string, password: string) =>
  invoke<void>("update_password", { id, password });
export const getSettings = () => invoke<Settings>("get_settings");
export const updateSettings = (s: Settings) => invoke<void>("update_settings", { s });
export const openAppPasswordPage = (provider: ProviderId) =>
  invoke<void>("open_app_password_page", { provider });
export const appVersion = () => invoke<string>("app_version");
export const checkForUpdates = () => invoke<string | null>("check_for_updates");
export const installUpdate = () => invoke<boolean>("install_update");

export const onHistoryUpdated = (cb: () => void): Promise<UnlistenFn> =>
  listen("history-updated", () => cb());
export const onSettingsUpdated = (cb: () => void): Promise<UnlistenFn> =>
  listen("settings-updated", () => cb());
export const onStatusUpdated = (cb: () => void): Promise<UnlistenFn> =>
  listen("status-updated", () => cb());
