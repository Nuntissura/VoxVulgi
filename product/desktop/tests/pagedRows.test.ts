import test, { afterEach } from "node:test";
import assert from "node:assert/strict";
import { JSDOM } from "jsdom";
import { usePagedRows, type RowsPage } from "../src/lib/usePagedRows";

const dom = new JSDOM("<!doctype html><html><body></body></html>", { url: "http://localhost" });
Object.defineProperty(globalThis, "window", { configurable: true, value: dom.window });
Object.defineProperty(globalThis, "document", { configurable: true, value: dom.window.document });
Object.defineProperty(globalThis, "navigator", { configurable: true, value: dom.window.navigator });
const { renderHook, act, waitFor, cleanup } = await import("@testing-library/react");
afterEach(cleanup);

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}

test("complete logical count reaches distant ranges while metadata cache stays bounded", async () => {
  const requests: number[] = [];
  const { result, rerender } = renderHook(() => usePagedRows({ queryKey: "all", pageSize: 10, loadPage: async (offset, limit) => {
    requests.push(offset);
    return { total: 100_000, items: Array.from({ length: limit }, (_, index) => offset + index) };
  } }));
  await waitFor(() => assert.equal(result.current.total, 100_000));
  const loaded = result.current.loadedItems;
  rerender();
  assert.equal(result.current.loadedItems, loaded);
  act(() => result.current.ensureRange(99_990, 99_999));
  await waitFor(() => assert.equal(result.current.getItem(99_999), 99_999));
  assert.deepEqual(requests, [0, 99_990]);
  for (let page = 1; page <= 12; page += 1) {
    act(() => result.current.ensureRange(page * 100, page * 100 + 9));
    await waitFor(() => assert.equal(result.current.getItem(page * 100), page * 100));
    assert.ok(result.current.loadedItems.length <= 80);
  }
  assert.equal(result.current.total, 100_000);
  assert.equal(result.current.getItem(0), undefined);
});

test("filter changes reject stale results and retain one physical request slot", async () => {
  const first = deferred<RowsPage<string>>();
  const latest = deferred<RowsPage<string>>();
  const requests: string[] = [];
  const { result, rerender } = renderHook(({ query }) => usePagedRows({ queryKey: query, loadPage: async () => {
    requests.push(query);
    return query === "old" ? first.promise : latest.promise;
  } }), { initialProps: { query: "old" } });
  await waitFor(() => assert.deepEqual(requests, ["old"]));
  rerender({ query: "superseded" });
  rerender({ query: "latest" });
  assert.deepEqual(requests, ["old"]);
  await act(async () => first.resolve({ total: 100, items: ["stale"] }));
  await waitFor(() => assert.deepEqual(requests, ["old", "latest"]));
  assert.equal(result.current.getItem(0), undefined);
  assert.equal(result.current.displayTotal, 0);
  assert.equal(result.current.showingPrevious, false);
  await act(async () => latest.resolve({ total: 1, items: ["current"] }));
  assert.equal(result.current.total, 1);
  assert.equal(result.current.getItem(0), "current");
});

test("opted-in queries retain the previous viewport for display only, then replace it with confirmed zero", async () => {
  const superseded = deferred<RowsPage<string>>();
  const latest = deferred<RowsPage<string>>();
  const requests: Array<[string, number]> = [];
  const { result, rerender } = renderHook(({ query }) => usePagedRows({
    queryKey: query,
    pageSize: 2,
    retainPreviousOnQueryChange: true,
    loadPage: async (offset) => {
      requests.push([query, offset]);
      if (query === "superseded") return superseded.promise;
      if (query === "latest") return latest.promise;
      return { total: 100, items: [`old-${offset}`, `old-${offset + 1}`] };
    },
  }), { initialProps: { query: "old" } });
  await waitFor(() => assert.equal(result.current.getItem(0), "old-0"));
  act(() => result.current.ensureRange(98, 99));
  await waitFor(() => assert.equal(result.current.getDisplayItem(99), "old-99"));
  const originalDisplayKey = result.current.displayKey;

  rerender({ query: "superseded" });
  await waitFor(() => assert.deepEqual(requests, [["old", 0], ["old", 98], ["superseded", 0]]));
  rerender({ query: "latest" });
  assert.equal(result.current.showingPrevious, true);
  assert.equal(result.current.displayKey, originalDisplayKey);
  assert.equal(result.current.displayTotal, 100);
  assert.equal(result.current.getDisplayItem(99), "old-99");
  assert.equal(result.current.total, 0);
  assert.equal(result.current.getItem(99), undefined);
  assert.deepEqual(result.current.loadedItems, []);

  act(() => result.current.ensureRange(50, 99));
  await act(async () => superseded.resolve({ total: 1, items: ["stale"] }));
  await waitFor(() => assert.deepEqual(requests, [["old", 0], ["old", 98], ["superseded", 0], ["latest", 0]]));
  assert.equal(result.current.getDisplayItem(0), "old-0");
  assert.equal(result.current.showingPrevious, true);
  await act(async () => latest.resolve({ total: 0, items: [] }));
  assert.equal(result.current.showingPrevious, false);
  assert.notEqual(result.current.displayKey, originalDisplayKey);
  assert.equal(result.current.displayTotal, 0);
  assert.equal(result.current.getDisplayItem(99), undefined);
  assert.equal(result.current.loading, false);
});

test("a failed query hides previous rows and a retry publishes only the successful replacement", async () => {
  const failed = deferred<RowsPage<string>>();
  const retried = deferred<RowsPage<string>>();
  let newReads = 0;
  const { result, rerender } = renderHook(({ query }) => usePagedRows({
    queryKey: query,
    retainPreviousOnQueryChange: true,
    loadPage: async () => query === "old"
      ? { total: 1, items: ["previous"] }
      : (++newReads === 1 ? failed.promise : retried.promise),
  }), { initialProps: { query: "old" } });
  await waitFor(() => assert.equal(result.current.getDisplayItem(0), "previous"));
  rerender({ query: "new" });
  await waitFor(() => assert.equal(newReads, 1));
  assert.equal(result.current.getDisplayItem(0), "previous");

  await act(async () => failed.reject(new Error("read failed")));
  assert.equal(result.current.showingPrevious, false);
  assert.equal(result.current.displayTotal, 0);
  assert.equal(result.current.getDisplayItem(0), undefined);
  assert.match(result.current.error ?? "", /read failed/);

  act(() => result.current.retry());
  await waitFor(() => assert.equal(newReads, 2));
  assert.equal(result.current.showingPrevious, true);
  assert.equal(result.current.getDisplayItem(0), "previous");
  await act(async () => retried.resolve({ total: 1, items: ["replacement"] }));
  assert.equal(result.current.showingPrevious, false);
  assert.equal(result.current.getDisplayItem(0), "replacement");
  assert.deepEqual(result.current.loadedItems, ["replacement"]);
  assert.equal(result.current.error, null);
});

test("failed ranges wait for explicit retry and polling refresh keeps the current range", async () => {
  const requests: number[] = [];
  let fail = false;
  const { result } = renderHook(() => usePagedRows({ queryKey: "stable", pageSize: 10, loadPage: async (offset, limit) => {
    requests.push(offset);
    if (fail) throw new Error("temporary read failure");
    return { total: 1000, items: Array.from({ length: limit }, (_, index) => offset + index) };
  } }));
  await waitFor(() => assert.equal(result.current.total, 1000));
  fail = true;
  act(() => result.current.ensureRange(500, 509));
  await waitFor(() => assert.match(result.current.error ?? "", /temporary read failure/));
  act(() => result.current.ensureRange(500, 509));
  assert.deepEqual(requests, [0, 500]);
  fail = false;
  act(() => result.current.retry());
  await waitFor(() => assert.equal(result.current.getItem(500), 500));
  act(() => result.current.refresh({ preserveRange: true }));
  assert.equal(result.current.total, 1000);
  assert.equal(result.current.getItem(500), 500);
  await waitFor(() => assert.equal(result.current.loading, false));
  assert.deepEqual(requests, [0, 500, 500, 500]);
});

test("polling keeps mounted row data until replacement and cannot starve a slow refresh", async () => {
  const replacement = deferred<RowsPage<string>>();
  let requests = 0;
  const { result } = renderHook(() => usePagedRows({ queryKey: "poll", loadPage: async () => {
    requests += 1;
    return requests === 1 ? { total: 1, items: ["before"] } : replacement.promise;
  } }));
  await waitFor(() => assert.equal(result.current.getItem(0), "before"));
  act(() => result.current.refresh({ preserveRange: true }));
  await waitFor(() => assert.equal(requests, 2));
  act(() => { result.current.refresh({ preserveRange: true }); result.current.refresh({ preserveRange: true }); });
  assert.equal(result.current.getItem(0), "before");
  assert.equal(requests, 2);
  await act(async () => replacement.resolve({ total: 1, items: ["after"] }));
  assert.equal(result.current.getItem(0), "after");
  assert.equal(result.current.loading, false);
});

test("inactive collections do not load, and accidental whole-range requests stay bounded", async () => {
  let requests = 0;
  const { result, rerender } = renderHook(({ enabled }) => usePagedRows({ queryKey: "all", enabled, pageSize: 10, loadPage: async (offset, limit) => {
    requests += 1;
    return { total: 100_000, items: Array.from({ length: limit }, (_, index) => offset + index) };
  } }), { initialProps: { enabled: false } });
  await act(async () => {});
  assert.equal(requests, 0);
  rerender({ enabled: true });
  await waitFor(() => assert.equal(result.current.total, 100_000));
  act(() => result.current.ensureRange(0, 99_999));
  await waitFor(() => assert.equal(result.current.getItem(39), 39));
  assert.equal(requests, 4);
  assert.equal(result.current.loadedItems.length, 40);
});
