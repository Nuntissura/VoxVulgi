import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { createUiPreferences } from "./uiPreferences";

export const UI_PREFERENCES_CHANGED = "voxvulgi:ui-preferences-changed";
const preferences = createUiPreferences({
  snapshot: () => invoke("desktop_ui_preferences_snapshot"),
  set: (key, value, expected) => invoke("desktop_ui_preferences_set", { key, value, ...(expected === undefined ? {} : { expected }) }),
  listen: async (receive) => listen("desktop-ui-preferences-changed", (event) => receive(event.payload)),
  changed: () => { window.dispatchEvent(new Event(UI_PREFERENCES_CHANGED)); },
});
let hydrationStarted: number | null = null;
let hydrationFinished: number | null = null;
let hydrationFlight: Promise<void> | null = null;
export function hydrateUiPreferences() {
  if (!hydrationFlight) {
    hydrationStarted = performance.now();
    try { performance.mark("voxvulgi.startup.ui-preferences.hydrate.start"); } catch { /* Best effort metrics. */ }
    hydrationFlight = preferences.hydrate().finally(() => {
      hydrationFinished = performance.now();
      try { performance.mark("voxvulgi.startup.ui-preferences.hydrate.end"); performance.measure("voxvulgi.startup.ui-preferences.hydrate", "voxvulgi.startup.ui-preferences.hydrate.start", "voxvulgi.startup.ui-preferences.hydrate.end"); } catch { /* Async wait is measured separately from main-thread work. */ }
    });
  }
  return hydrationFlight;
}
export const refreshUiPreferences = () => preferences.refresh();
export function uiPreferencesMemorySnapshot() { return { ...preferences.diagnostics(), hydration_started_ms: hydrationStarted, hydration_finished_ms: hydrationFinished }; }
// Read-only diagnostics never touch legacy browser storage.
if (typeof window !== "undefined") Object.defineProperty(window, "__voxVulgiUiPreferencesSnapshot", { value: uiPreferencesMemorySnapshot, writable: false, configurable: false });
export function safeLocalStorageGet(key: string): string | null { return preferences.get(key); }
export function safeLocalStorageSet(key: string, value: string): void {
  try {
    const state = preferences.diagnostics();
    if (state.hydrated === true && state.pending_count === 0 && state.last_write_error === null && Object.prototype.hasOwnProperty.call(state.values, key) && state.values[key] === value) return;
    void preferences.write(key, value).catch(() => undefined);
  } catch { /* Best effort preferences never report durable success. */ }
}

export function safeSessionStorageGet(key: string): string | null {
  try {
    return window.sessionStorage.getItem(key);
  } catch {
    return null;
  }
}

export function safeSessionStorageSet(key: string, value: string): void {
  try {
    window.sessionStorage.setItem(key, value);
  } catch {
    // Ignore storage errors (private mode / disabled / quota).
  }
}

export function safeSessionStorageRemove(key: string): void {
  try {
    window.sessionStorage.removeItem(key);
  } catch {
    // Ignore storage errors (private mode / disabled / quota).
  }
}

export type LocalStorageBaseline = { key: string; value: string | null; available: boolean; error: string | null };
export type LocalStorageWriteReceipt = { key: string; value: string | null; persisted: true; revision: number };
export function readLocalStorageBaseline(key: string): LocalStorageBaseline { return preferences.baseline(key); }
/** Resolves only after the native atomic write and independent readback succeeded. */
export async function verifiedLocalStorageSet(key: string, value: string | null, expected?: { value: string | null; revision?: number }): Promise<LocalStorageWriteReceipt> {
  const receipt = await preferences.write(key, value, expected);
  const current = preferences.baseline(key);
  if (!current.available || current.value !== value || preferences.get(key) !== value) throw new Error("Preference save was superseded by a newer value.");
  return { key, value, persisted: true, revision: receipt.revision };
}
