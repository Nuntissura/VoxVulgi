import { readLocalStorageBaseline, verifiedLocalStorageSet, refreshUiPreferences } from "./persist";

export const OPTIONS_LOCAL_PREFERENCE_DEFAULTS = {
  "voxvulgi.v1.library.legacy_archive_root": "",
  "voxvulgi.v1.library.legacy_archive_install_path": "C:\\Program Files\\4KDownload\\4kvideodownloaderplus",
  "voxvulgi.v1.library.legacy_archive_max_depth": "4",
  "voxvulgi.v1.library.legacy_archive_max_files": "15000",
  "voxvulgi.v1.library.cleanup_root": "",
  "voxvulgi.v1.library.cleanup_quarantine_root": "",
  "voxvulgi.v1.library.cleanup_run_id": "",
} as const;

export type OptionsLocalPreferenceKey = keyof typeof OPTIONS_LOCAL_PREFERENCE_DEFAULTS;

export function isOptionsLocalPreferenceKey(value: string): value is OptionsLocalPreferenceKey {
  return Object.prototype.hasOwnProperty.call(OPTIONS_LOCAL_PREFERENCE_DEFAULTS, value);
}

export type OptionsLocalPreferenceBaseline = {
  value: string;
  available: boolean;
  error: string | null;
};

export type OptionsLocalPreferenceResetReceipt = {
  key: OptionsLocalPreferenceKey;
  previousValue: string | null;
  value: string;
  outcome: "applied";
  revision: number;
};

export type OptionsLocalPreferenceBaselines = Record<
  OptionsLocalPreferenceKey,
  OptionsLocalPreferenceBaseline
>;

type OptionsPreferenceStorage = {
  baseline: typeof readLocalStorageBaseline;
  write: typeof verifiedLocalStorageSet;
  refresh: typeof refreshUiPreferences;
};
export function createOptionsLocalPersistence(storage: OptionsPreferenceStorage) {
  function loadOptionsLocalPreferenceBaselines(): OptionsLocalPreferenceBaselines {
    return Object.fromEntries(
      Object.entries(OPTIONS_LOCAL_PREFERENCE_DEFAULTS).map(([key, defaultValue]) => {
        const baseline = storage.baseline(key);
        return [key, {
          value: baseline.value ?? defaultValue,
          available: baseline.available,
          error: baseline.error,
        }];
      }),
    ) as OptionsLocalPreferenceBaselines;
  }

  async function persistOptionsLocalPreference(
    key: OptionsLocalPreferenceKey,
    value: string,
  ): Promise<OptionsLocalPreferenceBaseline> {
    await storage.write(key, value);
    return { value, available: true, error: null };
  }

  const OPTIONS_LOCAL_STORAGE_PROBE_KEY = "voxvulgi.v1.options.persistence_probe";

  /** Every probe mutation and restore uses per-key CAS; a concurrent winner is retained. */
  async function verifyOptionsLocalPreferencePersistence(): Promise<void> {
    await storage.refresh();
    const previous = storage.baseline(OPTIONS_LOCAL_STORAGE_PROBE_KEY);
    if (!previous.available) throw new Error("Native preference storage is unavailable.");
    const probeValue = `probe-${Date.now()}-${Math.random().toString(16).slice(2)}`;
    const written = await storage.write(OPTIONS_LOCAL_STORAGE_PROBE_KEY, probeValue, { value: previous.value });
    await storage.write(OPTIONS_LOCAL_STORAGE_PROBE_KEY, previous.value, { value: probeValue, revision: written.revision });
  }

  /** Native atomic reset; a failed/stale request must never roll back over another writer. */
  async function resetOptionsLocalPreference(
    key: OptionsLocalPreferenceKey,
    value: string,
  ): Promise<OptionsLocalPreferenceResetReceipt> {
    await storage.refresh();
    const previous = storage.baseline(key);
    if (!previous.available) throw new Error(`Local preference ${key} was not reset because its saved value is unavailable.`);
    let revision: number;
    try {
      revision = (await storage.write(key, value, { value: previous.value })).revision;
    } catch (writeError) {
      await storage.refresh();
      throw new Error(`Local preference ${key} reset has no owned durable acknowledgment; the current canonical value was retained: ${String(writeError)}`);
    }
    return { key, previousValue: previous.value, value, outcome: "applied", revision };
  }

  async function restoreOptionsLocalPreference(key: OptionsLocalPreferenceKey, previous: string | null, written: string, revision: number): Promise<OptionsLocalPreferenceBaseline & { revision: number }> {
    const receipt = await storage.write(key, previous, { value: written, revision });
    return { value: previous ?? OPTIONS_LOCAL_PREFERENCE_DEFAULTS[key], available: true, error: null, revision: receipt.revision };
  }

  return { loadOptionsLocalPreferenceBaselines, persistOptionsLocalPreference, verifyOptionsLocalPreferencePersistence, resetOptionsLocalPreference, restoreOptionsLocalPreference };
}
export const { loadOptionsLocalPreferenceBaselines, persistOptionsLocalPreference, verifyOptionsLocalPreferencePersistence, resetOptionsLocalPreference, restoreOptionsLocalPreference } = createOptionsLocalPersistence({ baseline: readLocalStorageBaseline, write: verifiedLocalStorageSet, refresh: refreshUiPreferences });
