import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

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

export const onHistoryUpdated = (cb: () => void): Promise<UnlistenFn> =>
  listen("history-updated", () => cb());
export const onStatusUpdated = (cb: () => void): Promise<UnlistenFn> =>
  listen("status-updated", () => cb());
