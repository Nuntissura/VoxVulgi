export type UiPreferenceSnapshot = {
  schema_version: 1;
  revision: number;
  values: Record<string, string>;
  migration: { status: "complete" | "isolated_new"; origin: string; legacy_key_count: number };
};
export type UiPreferenceWriteReceipt = {
  persisted: true; notification_delivered: boolean; key: string; value: string | null;
  revision: number; snapshot: UiPreferenceSnapshot;
};
type Dependencies = {
  snapshot: () => Promise<unknown>;
  set: (key: string, value: string | null, expected?: { value: string | null; revision?: number }) => Promise<unknown>;
  listen: (receive: (value: unknown) => void) => Promise<() => void>;
  changed?: () => void;
};
export function validUiPreferenceText(value: string) {
  for (let index = 0; index < value.length; index++) {
    const unit = value.charCodeAt(index);
    if (unit >= 0xd800 && unit <= 0xdbff) { const next = value.charCodeAt(++index); if (!(next >= 0xdc00 && next <= 0xdfff)) return false; }
    else if (unit >= 0xdc00 && unit <= 0xdfff) return false;
  }
  return true;
}
const bytes = (value: string) => new TextEncoder().encode(value).length;
const own = (value: object, key: string) => Object.prototype.hasOwnProperty.call(value, key);
const record = (value: unknown): value is Record<string, unknown> => typeof value === "object" && value !== null && !Array.isArray(value);
export function validateUiPreferenceKey(key: string) {
  if (!validUiPreferenceText(key) || !key.startsWith("voxvulgi.") || key.length <= 9 || bytes(key) > 512 || /[\u0000-\u001f\u007f-\u009f]/.test(key)) throw new Error("Unsupported UI preference key.");
}
export function validateUiPreferenceSnapshot(value: unknown): UiPreferenceSnapshot {
  if (!record(value) || value.schema_version !== 1 || !Number.isSafeInteger(value.revision) || (value.revision as number) < 0 || !record(value.values) || !record(value.migration)) throw new Error("Invalid native UI preference snapshot.");
  const migration = value.migration;
  if (!Number.isSafeInteger(migration.legacy_key_count) || (migration.legacy_key_count as number) < 0 || (migration.legacy_key_count as number) > 2048 || !((migration.status === "complete" && migration.origin === "http://tauri.localhost") || (migration.status === "isolated_new" && migration.origin === "isolated" && migration.legacy_key_count === 0))) throw new Error("Incomplete native UI preference migration.");
  const entries = Object.entries(value.values);
  if (entries.length > 2048) throw new Error("UI preference key limit exceeded.");
  for (const [key, item] of entries) { validateUiPreferenceKey(key); if (typeof item !== "string" || !validUiPreferenceText(item) || bytes(item) > 1024 * 1024) throw new Error("Invalid UI preference value."); }
  if (bytes(JSON.stringify(value)) > 8 * 1024 * 1024) throw new Error("UI preference document limit exceeded.");
  return { schema_version: 1, revision: value.revision as number, values: Object.fromEntries(entries) as Record<string, string>, migration: { ...migration } as UiPreferenceSnapshot["migration"] };
}
export function createUiPreferences(deps: Dependencies) {
  let canonical: UiPreferenceSnapshot | null = null;
  let hydration: Promise<void> | null = null;
  let failure: string | null = null;
  let sequence = 0;
  let queue: Promise<unknown> = Promise.resolve();
  const pending = new Map<string, { sequence: number; value: string | null }>();
  const notify = () => { try { deps.changed?.(); } catch { /* UI diagnostics cannot change durable outcomes. */ } };
  const merge = (value: unknown) => {
    const next = validateUiPreferenceSnapshot(value);
    if (canonical && next.revision < canonical.revision) return;
    if (canonical && next.revision === canonical.revision && (Object.keys(next.values).length !== Object.keys(canonical.values).length || Object.entries(next.values).some(([key, item]) => canonical!.values[key] !== item))) throw new Error("Conflicting native preference revision.");
    canonical = next; notify();
  };
  const confirmed = (key: string) => {
    if (!canonical) throw new Error("UI preferences are not hydrated.");
    return own(canonical.values, key) ? canonical.values[key] : null;
  };
  return {
    hydrate() {
      if (!hydration) hydration = (async () => {
        await deps.listen((value) => { try { merge(value); } catch { failure = "Invalid native preference notification."; notify(); } });
        merge(await deps.snapshot());
      })().catch((error: unknown) => { failure = "Native UI preferences could not be loaded; saved values were retained."; throw error; });
      return hydration;
    },
    async refresh() { merge(await deps.snapshot()); },
    get(key: string): string | null { validateUiPreferenceKey(key); if (!canonical) throw new Error("UI preferences are not hydrated."); return pending.has(key) ? pending.get(key)!.value : confirmed(key); },
    baseline(key: string) {
      try { validateUiPreferenceKey(key); return { key, value: confirmed(key), available: true, error: null }; }
      catch { return { key, value: null, available: false, error: failure ?? "UI preferences are not hydrated." }; }
    },
    write(key: string, value: string | null, expected?: { value: string | null; revision?: number }): Promise<UiPreferenceWriteReceipt> {
      validateUiPreferenceKey(key);
      if (!canonical) return Promise.reject(new Error("UI preferences are not hydrated; no defaults were written."));
      if (value !== null && (!validUiPreferenceText(value) || bytes(value) > 1024 * 1024)) return Promise.reject(new Error("UI preference value exceeds limit."));
      const expectation = expected === undefined ? undefined : { ...expected };
      const requestSequence = ++sequence; pending.set(key, { sequence: requestSequence, value }); notify();
      const result = queue.then(async () => {
        const raw = await deps.set(key, value, expectation);
        if (!record(raw) || raw.persisted !== true || typeof raw.notification_delivered !== "boolean" || raw.key !== key || raw.value !== value) throw new Error("Invalid durable preference write receipt.");
        const snapshot = validateUiPreferenceSnapshot(raw.snapshot);
        if (raw.revision !== snapshot.revision || (own(snapshot.values, key) ? snapshot.values[key] : null) !== value) throw new Error("Native preference readback did not match the requested value.");
        merge(snapshot);
        if (pending.get(key)?.sequence === requestSequence) pending.delete(key);
        notify();
        return { ...raw, snapshot } as UiPreferenceWriteReceipt;
      }).catch((error: unknown) => {
        if (pending.get(key)?.sequence === requestSequence) pending.delete(key);
        failure = "A UI preference could not be saved."; notify(); throw error;
      });
      queue = result.catch(() => undefined);
      return result;
    },
    diagnostics() {
      const values = { ...(canonical?.values ?? {}) };
      for (const [key, item] of pending) { if (item.value === null) delete values[key]; else values[key] = item.value; }
      return { hydrated: canonical !== null, revision: canonical?.revision ?? null, values, pending_count: pending.size, last_write_error: failure };
    },
  };
}

/** Per-setting draft ownership; old durable acknowledgments cannot repaint newer edits. */
export function createUiPreferenceIntents() {
  const revisions = new Map<string, number>();
  let epoch = 0;
  return {
    begin(key: string) {
      const revision = (revisions.get(key) ?? 0) + 1, owner = epoch;
      revisions.set(key, revision);
      return () => owner === epoch && revisions.get(key) === revision;
    },
    invalidate() { epoch++; revisions.clear(); },
  };
}

/** Only a contiguous sequence of this module's acknowledged writes may be rolled back. */
export function createUiPreferenceRollbackChain() {
  let cursor: number | null = null;
  let valid = true;
  let rollingBack = false;
  return {
    record(revision: number) {
      if (rollingBack || !Number.isSafeInteger(revision) || revision < 1 || (cursor !== null && revision !== cursor + 1)) valid = false;
      cursor = revision;
    },
    expectedRevision() {
      rollingBack = true;
      if (!valid || cursor === null) throw new Error("Preference rollback has no contiguous owned revision chain.");
      return cursor;
    },
    advanced(revision: number) {
      if (!valid || !rollingBack || cursor === null || revision !== cursor + 1) { valid = false; throw new Error("Preference rollback revision chain was interrupted."); }
      cursor = revision;
    },
  };
}
