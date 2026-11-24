import { invoke } from "@tauri-apps/api/core";
import { validUiPreferenceText, validateUiPreferenceKey } from "./uiPreferences";

type Failure = "storage_unavailable" | "unstable_snapshot" | "bounds_exceeded" | "unexpected_origin" | "export_failed";
export function collectLegacyUiPreferences(storage: Pick<Storage, "length" | "key" | "getItem">): Record<string, string> {
  const length = storage.length;
  if (!Number.isSafeInteger(length) || length < 0 || length > 10000) throw new Error("bounds_exceeded");
  const values: Array<[string, string]> = [];
  const seen = new Set<string>();
  const encoder = new TextEncoder();
  for (let index = 0; index < length; index++) {
    const key = storage.key(index);
    if (typeof key !== "string" || seen.has(key)) throw new Error("unstable_snapshot");
    seen.add(key);
    if (!key.startsWith("voxvulgi.")) continue;
    try { validateUiPreferenceKey(key); } catch { throw new Error("bounds_exceeded"); }
    const value = storage.getItem(key);
    if (typeof value !== "string") throw new Error("unstable_snapshot");
    if (!validUiPreferenceText(value)) throw new Error("bounds_exceeded");
    if (encoder.encode(value).length > 1024 * 1024 || values.length >= 2048) throw new Error("bounds_exceeded");
    values.push([key, value]);
  }
  if (storage.length !== length) throw new Error("unstable_snapshot");
  values.sort(([left], [right]) => left < right ? -1 : left > right ? 1 : 0);
  const result = Object.fromEntries(values);
  if (encoder.encode(JSON.stringify(result)).length > 8 * 1024 * 1024) throw new Error("bounds_exceeded");
  return result;
}
export function collectStableLegacyUiPreferences(storage: Pick<Storage, "length" | "key" | "getItem">) {
  const first = collectLegacyUiPreferences(storage), second = collectLegacyUiPreferences(storage);
  if (JSON.stringify(first) !== JSON.stringify(second)) throw new Error("unstable_snapshot");
  return first;
}
export async function runUiPreferenceMigration(config: { nonce: string; origin: string }) {
  let reason: Failure = "export_failed";
  try {
    if (config.origin !== "http://tauri.localhost" || window.location.origin !== config.origin) { reason = "unexpected_origin"; throw new Error(reason); }
    let first: Record<string, string>;
    try {
      const storage = window.localStorage;
      first = collectStableLegacyUiPreferences(storage);
    } catch (error) {
      const message = error instanceof Error ? error.message : "";
      reason = message === "unstable_snapshot" || message === "bounds_exceeded" ? message : "storage_unavailable";
      throw error;
    }
    // A rejected commit is categorized and closed by the native command itself.
    await invoke("desktop_ui_preferences_migration_commit", { nonce: config.nonce, origin: config.origin, values: first });
  } catch {
    try { await invoke("desktop_ui_preferences_migration_failed", { nonce: config.nonce, reason }); } catch { /* Native parent retains the explicit failure/deadline; never publish defaults. */ }
  }
}
