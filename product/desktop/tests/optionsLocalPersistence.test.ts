import assert from "node:assert/strict";
import test from "node:test";
import { createUiPreferenceRollbackChain } from "../src/lib/uiPreferences";
import { createOptionsLocalPersistence } from "../src/lib/optionsLocalPersistence";
const key = "voxvulgi.v1.library.cleanup_run_id";
function fixture(initial: Record<string, string> = {}) {
  const values = new Map(Object.entries(initial)); let revision = 0, denied = false;
  let beforeWrite: (() => void) | null = null;
  const calls: Array<{ key: string; value: string | null; expected?: { value: string | null; revision?: number } }> = [];
  const api = createOptionsLocalPersistence({
    baseline: (key) => ({ key, value: values.get(key) ?? null, available: !denied, error: denied ? "unavailable" : null }),
    refresh: async () => {},
    write: async (key, value, expected) => {
      beforeWrite?.(); beforeWrite = null; calls.push({ key, value, expected });
      if (denied) throw new Error("native atomic write unavailable");
      if (expected && ((values.get(key) ?? null) !== expected.value || (expected.revision !== undefined && expected.revision !== revision))) throw new Error("CAS conflict");
      if (value === null) values.delete(key); else values.set(key, value);
      return { key, value, persisted: true as const, revision: ++revision };
    },
  });
  return { api, values, calls, external: (key: string, value: string) => { values.set(key, value); revision++; }, deny: () => { denied = true; }, race: (action: () => void) => { beforeWrite = action; } };
}
test("Options baseline distinguishes unavailable, empty and missing default", () => {
  const f = fixture({ [key]: "" }); assert.equal(f.api.loadOptionsLocalPreferenceBaselines()[key].value, "");
  assert.equal(f.api.loadOptionsLocalPreferenceBaselines()["voxvulgi.v1.library.legacy_archive_max_depth"].value, "4"); f.deny(); assert.equal(f.api.loadOptionsLocalPreferenceBaselines()[key].available, false);
});
test("cleanup restart identity reports success only after async durable write completes", async () => {
  let finish!: () => void; const done = new Promise<void>((resolve) => { finish = resolve; }); let durable = false;
  const api = createOptionsLocalPersistence({ baseline: (key) => ({ key, value: null, available: true, error: null }), refresh: async () => {}, write: async (key, value) => { await done; durable = true; return { key, value, persisted: true, revision: 1 }; } });
  let published = false; const flight = api.persistOptionsLocalPreference(key, "run-42").then((receipt) => { assert.equal(durable, true); published = true; return receipt; });
  await Promise.resolve(); assert.equal(published, false); finish(); assert.equal((await flight).value, "run-42");
});
test("failed native preference write retains confirmed value and returns no success receipt", async () => {
  const f = fixture({ [key]: "old" }); f.deny(); await assert.rejects(f.api.persistOptionsLocalPreference(key, "new")); assert.equal(f.values.get(key), "old");
});
test("reset CAS cannot overwrite a concurrent third value and makes no restoring write", async () => {
  const f = fixture({ [key]: "old" }); f.race(() => f.values.set(key, "another-window")); await assert.rejects(f.api.resetOptionsLocalPreference(key, ""), /retained/); assert.equal(f.values.get(key), "another-window"); assert.equal(f.calls.length, 1); assert.deepEqual(f.calls[0].expected, { value: "old" });
});
test("reset and rollback preserve exact absent versus empty values", async () => {
  const f = fixture(); const receipt = await f.api.resetOptionsLocalPreference(key, ""); assert.equal(receipt.previousValue, null); assert.equal(f.values.has(key), true);
  await f.api.restoreOptionsLocalPreference(key, null, "", receipt.revision); assert.equal(f.values.has(key), false);
  const g = fixture({ [key]: "" }); const reset = await g.api.resetOptionsLocalPreference(key, "reset"); await g.api.restoreOptionsLocalPreference(key, "", "reset", reset.revision); assert.equal(g.values.has(key), true); assert.equal(g.values.get(key), "");
});
test("rollback CAS and probe cleanup preserve a newer concurrent winner", async () => {
  const f = fixture({ [key]: "reset" }); f.race(() => f.values.set(key, "newer")); await assert.rejects(f.api.restoreOptionsLocalPreference(key, "old", "reset", 0), /CAS/); assert.equal(f.values.get(key), "newer");
  const g = fixture(); await g.api.verifyOptionsLocalPreferencePersistence(); assert.equal(g.calls.length, 2); assert.deepEqual(g.calls[0].expected, { value: null }); assert.deepEqual(g.calls[1].expected, { value: g.calls[0].value, revision: 1 }); assert.equal(g.values.size, 0);
});

test("same-target concurrent rewrite invalidates rollback by revision even when bytes match", async () => {
  const f = fixture({ [key]: "old" }); const own = await f.api.resetOptionsLocalPreference(key, "reset");
  f.external(key, "reset"); await assert.rejects(f.api.restoreOptionsLocalPreference(key, own.previousValue, own.value, own.revision), /CAS/); assert.equal(f.values.get(key), "reset");
});
test("rollback restores actual successful reset previous value instead of an earlier preflight snapshot", async () => {
  const f = fixture({ [key]: "preflight-old" }); const preflight = f.values.get(key); f.external(key, "actual-before-reset");
  const own = await f.api.resetOptionsLocalPreference(key, "reset"); assert.equal(own.previousValue, "actual-before-reset");
  await f.api.restoreOptionsLocalPreference(key, own.previousValue, own.value, own.revision); assert.equal(f.values.get(key), "actual-before-reset"); assert.notEqual(f.values.get(key), preflight);
});
test("rejected request observing desired target never invents an owned reset acknowledgment", async () => {
  let value = "old", writes = 0;
  const api = createOptionsLocalPersistence({ baseline: (key) => ({ key, value, available: true, error: null }), refresh: async () => {}, write: async () => { writes++; value = "target"; throw new Error("transport rejected without receipt"); } });
  await assert.rejects(api.resetOptionsLocalPreference(key, "target"), /no owned durable acknowledgment/); assert.equal(value, "target"); assert.equal(writes, 1);
});

test("two owned native resets reverse rollback both keys after a third adapter fails", async () => {
  const other = "voxvulgi.v1.library.legacy_archive_root", f = fixture({ [key]: "old-a", [other]: "old-b" }), chain = createUiPreferenceRollbackChain();
  const a = await f.api.resetOptionsLocalPreference(key, "reset-a"); chain.record(a.revision);
  const b = await f.api.resetOptionsLocalPreference(other, "reset-b"); chain.record(b.revision);
  await assert.rejects(Promise.reject(new Error("third adapter failed")));
  const rb = await f.api.restoreOptionsLocalPreference(other, b.previousValue, b.value, chain.expectedRevision()); chain.advanced(rb.revision);
  const ra = await f.api.restoreOptionsLocalPreference(key, a.previousValue, a.value, chain.expectedRevision()); chain.advanced(ra.revision);
  assert.equal(f.values.get(key), "old-a"); assert.equal(f.values.get(other), "old-b");
});
test("foreign same-value revision between own resets invalidates the entire rollback chain", async () => {
  const other = "voxvulgi.v1.library.legacy_archive_root", f = fixture({ [key]: "old-a", [other]: "old-b" }), chain = createUiPreferenceRollbackChain();
  const a = await f.api.resetOptionsLocalPreference(key, "reset-a"); chain.record(a.revision); f.external(key, "reset-a");
  const b = await f.api.resetOptionsLocalPreference(other, "reset-b"); chain.record(b.revision);
  assert.throws(() => chain.expectedRevision(), /contiguous owned/); assert.equal(f.calls.length, 2); assert.equal(f.values.get(key), "reset-a");
});
test("foreign revision between reverse rollbacks refuses remaining restore without rebasing", async () => {
  const other = "voxvulgi.v1.library.legacy_archive_root", f = fixture({ [key]: "old-a", [other]: "old-b" }), chain = createUiPreferenceRollbackChain();
  const a = await f.api.resetOptionsLocalPreference(key, "reset-a"); chain.record(a.revision);
  const b = await f.api.resetOptionsLocalPreference(other, "reset-b"); chain.record(b.revision);
  const rb = await f.api.restoreOptionsLocalPreference(other, b.previousValue, b.value, chain.expectedRevision()); chain.advanced(rb.revision);
  f.external(key, "reset-a"); await assert.rejects(f.api.restoreOptionsLocalPreference(key, a.previousValue, a.value, chain.expectedRevision()), /CAS/);
  assert.equal(f.values.get(key), "reset-a"); assert.equal(f.values.get(other), "old-b");
});
