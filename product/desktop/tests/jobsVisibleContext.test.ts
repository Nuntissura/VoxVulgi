import test, { afterEach } from "node:test";
import assert from "node:assert/strict";
import { JSDOM } from "jsdom";
import { rowsInRange, usePublishVisibleJobs, visibleJobContextRequests, canonicalJobSourceCounts } from "../src/lib/jobsVisibleContext";
import { useVisibleJobContext } from "../src/lib/useVisibleJobContext";

const dom = new JSDOM("<!doctype html><html><body></body></html>", { url: "http://localhost" });
Object.defineProperty(globalThis, "window", { configurable: true, value: dom.window });
Object.defineProperty(globalThis, "document", { configurable: true, value: dom.window.document });
Object.defineProperty(globalThis, "navigator", { configurable: true, value: dom.window.navigator });
const { renderHook, act, waitFor, cleanup } = await import("@testing-library/react");
afterEach(cleanup);

function job(index: number) {
  return { id: `job-${index}`, item_id: `item-${index}`, status: "running", error: null as string | null, progress: 0.3, started_at_ms: 1, finished_at_ms: null as number | null };
}
function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>(yes => { resolve = yes; });
  return { promise, resolve };
}

test("distant rendered groups and attempts hydrate completely in bounded batches, never the cache prefix", async () => {
  const cache = new Map(Array.from({ length: 40 }, (_, index) => [index, job(index)]));
  for (let index = 600; index < 640; index += 1) cache.set(index, job(index));
  const displayed = rowsInRange(index => cache.get(index), 1000, 600, 639);
  displayed.push(job(900));
  const requests = visibleJobContextRequests(displayed);
  const batches: string[][] = [];
  const outputBatches: string[][] = [];
  const { result, rerender } = renderHook(({ rows }) => useVisibleJobContext({ queryKey: "visible", enabled: true,
    requests: visibleJobContextRequests(rows), batchSize: 25,
    loadItems: async ids => { batches.push(ids); return ids.map(id => ({ id })); },
    loadOutputs: async ids => { outputBatches.push(ids); return ids.map(item_id => ({ item_id, deliverable_path: `${item_id}.mkv` })); },
  }), { initialProps: { rows: displayed } });
  await waitFor(() => assert.equal(Object.keys(result.current.outputs).length, 41));
  assert.deepEqual(batches.map(batch => batch.length), [25, 16]);
  assert.deepEqual(outputBatches, batches);
  assert.deepEqual(new Set(batches.flat()), new Set(requests.map(request => request.id)));
  assert.equal(result.current.items["item-0"], undefined);
  assert.equal(result.current.outputs["item-900"].deliverable_path, "item-900.mkv");
  rerender({ rows: displayed.map(row => ({ ...row, progress: 0.8 })) });
  assert.equal(batches.length, 2, "byte-progress ticks must not restart metadata hydration");
});

test("same-ID polling publishes terminal state, output identity and failure detail", async () => {
  let loaded = [job(600)];
  const published: typeof loaded[] = [];
  const getItem = (index: number) => loaded[index];
  const publish = (_key: string, rows: typeof loaded) => { if (rows.length) published.push(rows); };
  const range: [number, number] = [0, 0];
  const { rerender, unmount } = renderHook(({ rows }) => usePublishVisibleJobs({ queryKey: "same", loadedRows: rows, getItem, total: 1, range, visible: true, publish }), { initialProps: { rows: loaded } });
  await waitFor(() => assert.equal(published.length, 1));
  loaded = [{ ...loaded[0], status: "succeeded", item_id: "completed-item", progress: 1, finished_at_ms: 2 }];
  rerender({ rows: loaded });
  await waitFor(() => assert.equal(published.length, 2));
  assert.equal(published[1][0].status, "succeeded");
  assert.equal(published[1][0].item_id, "completed-item");
  loaded = [{ ...loaded[0], status: "failed", error: "Verification failed" }];
  rerender({ rows: loaded });
  await waitFor(() => assert.equal(published.length, 3));
  assert.equal(published[2][0].error, "Verification failed");
  unmount();
});

test("hidden Jobs stops queued hydration and discards an outstanding response", async () => {
  const first = deferred<{ id: string }[]>();
  let calls = 0;
  const requests = Array.from({ length: 26 }, (_, index) => ({ id: `item-${index}`, revision: "1" }));
  const { result, rerender } = renderHook(({ enabled }) => useVisibleJobContext({ queryKey: "visible", enabled, requests, batchSize: 25,
    loadItems: async ids => { calls += 1; return calls === 1 ? first.promise : ids.map(id => ({ id })); },
    loadOutputs: async ids => ids.map(item_id => ({ item_id })),
  }), { initialProps: { enabled: true } });
  await waitFor(() => assert.equal(calls, 1));
  rerender({ enabled: false });
  await act(async () => first.resolve(requests.slice(0, 25).map(({ id }) => ({ id }))));
  assert.equal(calls, 1);
  assert.equal(Object.keys(result.current.items).length, 0);
  rerender({ enabled: true });
  await waitFor(() => assert.equal(Object.keys(result.current.items).length, 26));
  assert.equal(calls, 3);
});

test("query changes fence old context and keep one physical batch in flight", async () => {
  const old = deferred<{ id: string }[]>();
  const calls: string[][] = [];
  const { result, rerender } = renderHook(({ queryKey }) => useVisibleJobContext({ queryKey, enabled: true, batchSize: 25,
    requests: [{ id: queryKey, revision: "1" }],
    loadItems: async ids => { calls.push(ids); return ids[0] === "old" ? old.promise : ids.map(id => ({ id })); },
    loadOutputs: async ids => ids.map(item_id => ({ item_id })),
  }), { initialProps: { queryKey: "old" } });
  await waitFor(() => assert.equal(calls.length, 1));
  rerender({ queryKey: "new" });
  assert.equal(calls.length, 1);
  await act(async () => old.resolve([{ id: "old" }]));
  await waitFor(() => assert.ok(result.current.items.new));
  assert.deepEqual(calls, [["old"], ["new"]]);
  assert.equal(result.current.items.old, undefined);
  assert.equal(result.current.outputs.old, undefined);
});

test("same-ID result changes cannot starve later visible IDs or commit stale outputs", async () => {
  const oldItems = deferred<{ id: string }[]>();
  const oldOutputs = deferred<{ item_id: string; path: string }[]>();
  const calls: string[][] = [];
  const ids = Array.from({ length: 26 }, (_, index) => `item-${index}`);
  const { result, rerender } = renderHook(({ revision }) => useVisibleJobContext({ queryKey: "same", enabled: true, batchSize: 25,
    requests: ids.map(id => ({ id, revision: id === "item-0" ? revision : "1" })),
    loadItems: async batch => { calls.push(batch); return calls.length === 1 ? oldItems.promise : batch.map(id => ({ id })); },
    loadOutputs: async batch => revision === "1" ? oldOutputs.promise : batch.map(item_id => ({ item_id, path: "new.mkv" })),
  }), { initialProps: { revision: "1" } });
  await waitFor(() => assert.equal(calls.length, 1));
  rerender({ revision: "2" });
  await act(async () => { oldItems.resolve(ids.slice(0, 25).map(id => ({ id }))); oldOutputs.resolve(ids.slice(0, 25).map(item_id => ({ item_id, path: "old.part" }))); });
  await waitFor(() => assert.equal(Object.keys(result.current.outputs).length, 26));
  assert.deepEqual(calls[1], ["item-25", "item-0"]);
  assert.equal(result.current.outputs["item-0"].path, "new.mkv");
});

test("source counts use complete canonical activity and track totals", () => {
  const canonical = { source: { running: 2, queued: 606, succeeded: 100, failed: 3 } };
  assert.deepEqual(canonicalJobSourceCounts("source", "singles", canonical), canonical.source);
  assert.equal(canonicalJobSourceCounts("missing", "singles", canonical), null);
  assert.deepEqual(canonicalJobSourceCounts("singles", "singles", canonical, { running: 4, queued: 500, succeeded: 200, failed: 8, canceled: 2 }), { running: 4, queued: 500, succeeded: 200, failed: 10 });
});
