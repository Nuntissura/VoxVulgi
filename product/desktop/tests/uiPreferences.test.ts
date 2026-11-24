import assert from "node:assert/strict";
import test from "node:test";
import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";
import ts from "typescript";
import { createUiPreferences, createUiPreferenceIntents, validateUiPreferenceSnapshot, type UiPreferenceSnapshot } from "../src/lib/uiPreferences";
import { collectLegacyUiPreferences, collectStableLegacyUiPreferences } from "../src/lib/uiPreferenceMigration";
const key = "voxvulgi.v1.ui.font_scale_pct", other = "voxvulgi.unknown.future";
function snapshot(values: Record<string, string> = {}, revision = 0): UiPreferenceSnapshot {
  return { schema_version: 1, revision, values, migration: { status: "complete", origin: "http://tauri.localhost", legacy_key_count: Object.keys(values).length } };
}
function deferred<T>() { let resolve!: (value: T) => void, reject!: (error: Error) => void; const promise = new Promise<T>((a, b) => { resolve = a; reject = b; }); return { promise, resolve, reject }; }
function fixture(initial = snapshot({ [key]: "110", [other]: "" })) {
  let canonical = initial, receive!: (value: unknown) => void;
  const calls: Array<{ key: string; value: string | null; expected?: { value: string | null; revision?: number } }> = [];
  const store = createUiPreferences({ snapshot: async () => canonical, listen: async (listener) => { receive = listener; return () => {}; }, set: async (key, value, expected) => {
    calls.push({ key, value, expected });
    if (expected && ((Object.hasOwn(canonical.values, key) ? canonical.values[key] : null) !== expected.value || (expected.revision !== undefined && expected.revision !== canonical.revision))) throw new Error("CAS conflict");
    const values = { ...canonical.values }; if (value === null) delete values[key]; else values[key] = value;
    canonical = snapshot(values, canonical.revision + 1);
    return { persisted: true, notification_delivered: false, key, value, revision: canonical.revision, snapshot: canonical };
  } });
  return { store, calls, publish: (next: UiPreferenceSnapshot) => { canonical = next; receive(next); } };
}
test("hydration preserves unknown and empty keys; absence stays distinct and no writes precede hydration", async () => {
  const f = fixture(); assert.throws(() => f.store.get(key), /not hydrated/); await assert.rejects(f.store.write(key, "100"), /not hydrated/); assert.equal(f.calls.length, 0);
  const first = f.store.hydrate(); assert.equal(first, f.store.hydrate()); await first;
  assert.equal(f.store.get(other), ""); assert.equal(f.store.get("voxvulgi.missing"), null); assert.equal(f.store.baseline(key).value, "110");
});
test("unavailable or corrupt snapshot refuses hydration instead of publishing defaults", async () => {
  const f = createUiPreferences({ snapshot: async () => { throw new Error("read unavailable"); }, listen: async () => () => {}, set: async () => { throw new Error("must not write"); } });
  await assert.rejects(f.hydrate()); assert.equal(f.baseline(key).available, false); await assert.rejects(f.write(key, "100"));
  for (const bad of [snapshot({ [key]: "\ud800" }), { ...snapshot(), revision: -1 }, { ...snapshot(), migration: { status: "pending", origin: "http://tauri.localhost", legacy_key_count: 0 } }]) assert.throws(() => validateUiPreferenceSnapshot(bad));
});
test("notification listener precedes initial snapshot; a late older snapshot cannot overwrite a newer revision", async () => {
  const initial = deferred<unknown>(); let receive!: (value: unknown) => void;
  const f = createUiPreferences({ snapshot: () => initial.promise, listen: async (listener) => { receive = listener; return () => {}; }, set: async () => null });
  const ready = f.hydrate(); await Promise.resolve(); receive(snapshot({ [key]: "125" }, 4)); initial.resolve(snapshot({ [key]: "110" }, 1)); await ready; assert.equal(f.get(key), "125");
});
test("writes are serialized and pending newer intent stays visible while old receipt arrives", async () => {
  const gate = deferred<unknown>(); const calls: string[] = [];
  const f = createUiPreferences({ snapshot: async () => snapshot(), listen: async () => () => {}, set: async (k, value) => { calls.push(value!); if (value === "110") return gate.promise; return { persisted: true, notification_delivered: true, key: k, value, revision: 2, snapshot: snapshot({ [k]: value! }, 2) }; } });
  await f.hydrate(); const first = f.write(key, "110"), second = f.write(key, "120"); await Promise.resolve(); assert.deepEqual(calls, ["110"]); assert.equal(f.get(key), "120");
  gate.resolve({ persisted: true, notification_delivered: false, key, value: "110", revision: 1, snapshot: snapshot({ [key]: "110" }, 1) }); await first; assert.equal(f.get(key), "120"); await second; assert.deepEqual(calls, ["110", "120"]);
});
test("failed older write does not discard newer pending intent or poison queue", async () => {
  const gate = deferred<unknown>(); let count = 0;
  const f = createUiPreferences({ snapshot: async () => snapshot(), listen: async () => () => {}, set: async (k, value) => { if (++count === 1) return gate.promise; return { persisted: true, notification_delivered: false, key: k, value, revision: 1, snapshot: snapshot({ [k]: value! }, 1) }; } });
  await f.hydrate(); const first = f.write(key, "110"), second = f.write(key, "125"); const rejection = assert.rejects(first); gate.reject(new Error("atomic replace failed")); await rejection; assert.equal(f.get(key), "125"); await second; assert.equal(f.baseline(key).value, "125");
});
test("durable receipt succeeds despite failed event delivery and merges unknown keys", async () => {
  const f = fixture(); await f.store.hydrate(); const receipt = await f.store.write(key, "120"); assert.equal(receipt.persisted, true); assert.equal(receipt.notification_delivered, false); assert.equal(f.store.get(other), ""); assert.equal(f.store.baseline(key).value, "120");
});
test("per-key CAS distinguishes absent and empty and preserves a concurrent rollback winner", async () => {
  const f = fixture(); await f.store.hydrate(); await assert.rejects(f.store.write(other, "new", { value: null }), /CAS/); assert.equal(f.store.get(other), "");
  await f.store.write(key, "100", { value: "110" }); f.publish(snapshot({ [key]: "130", [other]: "" }, 3));
  await assert.rejects(f.store.write(key, "110", { value: "100" }), /CAS/); assert.equal(f.store.baseline(key).value, "130");
  await f.store.write(other, null, { value: "" }); assert.equal(f.store.get(other), null); await f.store.write(other, "", { value: null }); assert.equal(f.store.get(other), "");
});
test("malformed or mismatched native receipt cannot report verified persistence", async () => {
  for (const raw of [{ persisted: true }, { persisted: true, notification_delivered: false, key, value: "120", revision: 1, snapshot: snapshot({ [key]: "wrong" }, 1) }]) {
    const f = createUiPreferences({ snapshot: async () => snapshot({ [key]: "110" }), listen: async () => () => {}, set: async () => raw }); await f.hydrate(); await assert.rejects(f.write(key, "120")); assert.equal(f.baseline(key).value, "110");
  }
});
test("older event cannot repaint committed newer revision, equal revision conflict is exposed", async () => {
  const f = fixture(); await f.store.hydrate(); f.publish(snapshot({ [key]: "130" }, 4)); f.publish(snapshot({ [key]: "100" }, 3)); assert.equal(f.store.get(key), "130"); f.publish(snapshot({ [key]: "120" }, 4)); assert.equal(f.store.get(key), "130"); assert.match(f.store.diagnostics().last_write_error!, /Invalid/);
});
test("draft guards isolate setting ownership, later typing, and unmount", () => {
  const guard = createUiPreferenceIntents(), old = guard.begin(key), unrelated = guard.begin(other); assert.equal(old(), true); const newer = guard.begin(key); assert.equal(old(), false); assert.equal(unrelated(), true); assert.equal(newer(), true); guard.invalidate(); assert.equal(newer(), false); assert.equal(unrelated(), false);
});
function storage(entries: Array<[string, string]>) { return { length: entries.length, key: (index: number) => entries[index]?.[0] ?? null, getItem: (key: string) => entries.find(([name]) => name === key)?.[1] ?? null }; }
test("legacy migration retains complete raw values above old dump cap and unknown/empty namespace keys", () => {
  const raw = "x".repeat(5000), result = collectStableLegacyUiPreferences(storage([[other, ""], [key, "110"], ["voxvulgi.unknown.large", raw], ["unrelated", "excluded"]])); assert.equal(result[other], ""); assert.equal(result["voxvulgi.unknown.large"], raw); assert.equal(Object.hasOwn(result, "unrelated"), false);
});
test("legacy storage exceptions, duplicate keys and disappearing values refuse export", () => {
  assert.throws(() => collectLegacyUiPreferences({ get length(): number { throw new Error("SecurityError"); }, key: () => null, getItem: () => null }), /SecurityError/);
  assert.throws(() => collectLegacyUiPreferences(storage([[key, "100"], [key, "110"]])), /unstable/);
  assert.throws(() => collectLegacyUiPreferences({ length: 1, key: () => key, getItem: () => null }), /unstable/);
});
test("legacy changing second map, oversized values and invalid unicode never publish a partial map", () => {
  let calls = 0; assert.throws(() => collectStableLegacyUiPreferences({ length: 1, key: () => key, getItem: () => ++calls === 1 ? "110" : "120" }), /unstable/);
  assert.throws(() => collectLegacyUiPreferences(storage([[key, "x".repeat(1048577)]])), /bounds/);
  assert.throws(() => collectLegacyUiPreferences(storage([[key, "\ud800"]])), /bounds/);
});

// Execute the shipped facade declarations against the real model, without loading Tauri.
function actualPersist(store: ReturnType<typeof createUiPreferences>) {
  const source = readFileSync(new URL("../src/lib/persist.ts", import.meta.url), "utf8");
  const tree = ts.createSourceFile("persist.ts", source, ts.ScriptTarget.Latest, true);
  const names = ["safeLocalStorageSet", "verifiedLocalStorageSet"];
  const declarations = tree.statements.filter((node): node is ts.FunctionDeclaration => ts.isFunctionDeclaration(node) && !!node.name && names.includes(node.name.text));
  assert.equal(declarations.length, names.length);
  let writes = 0;
  const preferences = { ...store, write: (...args: Parameters<typeof store.write>) => { writes++; return store.write(...args); } };
  const exports: Record<string, (...args: never[]) => unknown> = {};
  const code = ts.transpileModule(declarations.map((node) => node.getText(tree)).join("\n"), { compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 } }).outputText;
  runInNewContext(code, { exports, preferences });
  return { set: exports.safeLocalStorageSet as (key: string, value: string) => void,
    verified: exports.verifiedLocalStorageSet as (key: string, value: string | null) => Promise<{ revision: number; persisted: true }>, writes: () => writes };
}
const settlePreferenceQueue = () => new Promise<void>((resolve) => setImmediate(resolve));
test("best effort settled mount preferences skip 43 identical writes without native revision changes", async () => {
  const values = Object.fromEntries(Array.from({ length: 43 }, (_, i) => [`voxvulgi.mount.${i}`, i === 0 ? "" : String(i)]));
  const f = fixture(snapshot(values, 55)); await f.store.hydrate(); const facade = actualPersist(f.store);
  for (const [name, value] of Object.entries(values)) facade.set(name, value);
  await settlePreferenceQueue(); assert.equal(facade.writes(), 0); assert.equal(f.calls.length, 0); assert.equal(f.store.diagnostics().revision, 55); assert.deepEqual(f.store.diagnostics().values, values);
});
test("best effort pending same-key overlay still follows original queued write path", async () => {
  const f = fixture(); await f.store.hydrate(); const facade = actualPersist(f.store);
  const first = f.store.write(key, "125"); facade.set(key, "125");
  assert.equal(facade.writes(), 1); await first; await settlePreferenceQueue(); assert.equal(f.calls.length, 2); assert.equal(f.store.diagnostics().revision, 2);
});
test("best effort pending unrelated preference prevents settled-key no-op", async () => {
  const f = fixture(); await f.store.hydrate(); const facade = actualPersist(f.store);
  const first = f.store.write(other, "pending"); facade.set(key, "110");
  assert.equal(facade.writes(), 1); await first; await settlePreferenceQueue(); assert.deepEqual(f.calls.map((x) => x.key), [other, key]);
});
test("best effort unhydrated and previous-error states retain original write attempts", async () => {
  const cold = fixture(), coldFacade = actualPersist(cold.store); coldFacade.set(key, "110"); await settlePreferenceQueue(); assert.equal(coldFacade.writes(), 1); assert.equal(cold.calls.length, 0);
  const f = fixture(); await f.store.hydrate(); await assert.rejects(f.store.write(key, "120", { value: "wrong" }));
  assert.notEqual(f.store.diagnostics().last_write_error, null); const facade = actualPersist(f.store); facade.set(key, "110"); await settlePreferenceQueue(); assert.equal(facade.writes(), 1); assert.equal(f.calls.length, 2);
});
test("best effort empty is distinct from absent and changed or newly notified values still persist", async () => {
  const f = fixture(); await f.store.hydrate(); const facade = actualPersist(f.store);
  facade.set(other, ""); assert.equal(facade.writes(), 0);
  facade.set("voxvulgi.new.empty", ""); await settlePreferenceQueue(); assert.equal(facade.writes(), 1); assert.equal(f.store.baseline("voxvulgi.new.empty").value, "");
  f.publish(snapshot({ ...f.store.diagnostics().values, [key]: "130" }, 10));
  facade.set(key, "110"); await settlePreferenceQueue(); assert.equal(facade.writes(), 2); assert.equal(f.store.baseline(key).value, "110"); assert.equal(f.store.diagnostics().revision, 11);
});
test("explicit verified same-value persistence retains native acknowledgement and revision advance", async () => {
  const f = fixture(); await f.store.hydrate(); const facade = actualPersist(f.store);
  const receipt = await facade.verified(key, "110"); assert.equal(receipt.persisted, true); assert.equal(receipt.revision, 1); assert.equal(f.calls.length, 1); assert.equal(facade.writes(), 1);
});
