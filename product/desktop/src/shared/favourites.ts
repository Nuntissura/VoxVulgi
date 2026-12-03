import {
  readLocalStorageBaseline,
  refreshUiPreferences,
  safeLocalStorageGet,
  verifiedLocalStorageSet,
  type LocalStorageBaseline,
} from "../lib/persist";

/** Today's favourites storage, shared with the Media Library (WP-0357 decision 5). */
export const FAVOURITES_KEY = "voxvulgi.v1.library.favorites";
export const PREFERENCE_VALUE_LIMIT_BYTES = 1024 * 1024;

export type FavouritesStore = {
  baseline: (key: string) => LocalStorageBaseline;
  set: (key: string, value: string, expected: { value: string | null }) => Promise<unknown>;
  refresh: () => Promise<unknown>;
};

const preferenceStore: FavouritesStore = {
  baseline: readLocalStorageBaseline,
  set: verifiedLocalStorageSet,
  refresh: refreshUiPreferences,
};

export function parseFavourites(raw: string | null): string[] {
  if (!raw) return [];
  try {
    const parsed: unknown = JSON.parse(raw);
    return Array.isArray(parsed) ? parsed.filter((id): id is string => typeof id === "string") : [];
  } catch {
    return [];
  }
}

export function readFavourites(): Set<string> {
  try {
    return new Set(parseFavourites(safeLocalStorageGet(FAVOURITES_KEY)));
  } catch {
    return new Set();
  }
}

/**
 * Toggles one item with compare-and-set against the value read just before. A mismatch re-reads
 * the store and retries once; anything else is thrown so the caller leaves the star unchanged.
 */
export async function toggleFavourite(itemId: string, store: FavouritesStore = preferenceStore): Promise<Set<string>> {
  for (let attempt = 0; ; attempt += 1) {
    const baseline = store.baseline(FAVOURITES_KEY);
    if (!baseline.available) throw new Error(baseline.error ?? "Preferences are not loaded yet.");
    const ids = parseFavourites(baseline.value);
    const next = ids.includes(itemId) ? ids.filter((id) => id !== itemId) : [...ids, itemId];
    const value = JSON.stringify(next);
    if (new TextEncoder().encode(value).length > PREFERENCE_VALUE_LIMIT_BYTES) {
      throw new Error("The favourites list is over the 1 MiB preference limit, so this favourite was not saved.");
    }
    try {
      await store.set(FAVOURITES_KEY, value, { value: baseline.value });
      return new Set(next);
    } catch (error) {
      if (attempt > 0 || !/compare-and-set mismatch/i.test(String(error))) throw error;
      await store.refresh();
    }
  }
}
