import assert from "node:assert/strict";
import test, { afterEach, type TestContext } from "node:test";
import { JSDOM } from "jsdom";
import { usePollingLoop } from "../src/lib/activity";

const dom = new JSDOM("<!doctype html><html><body></body></html>", { url: "http://localhost" });
Object.defineProperty(globalThis, "window", { configurable: true, value: dom.window });
Object.defineProperty(globalThis, "document", { configurable: true, value: dom.window.document });
Object.defineProperty(globalThis, "navigator", { configurable: true, value: dom.window.navigator });
const { act, cleanup, renderHook } = await import("@testing-library/react");
afterEach(cleanup);

function pollTimers(t: TestContext) {
  let nextId = 0;
  const pending = new Map<number, { delay: number; run: () => unknown }>();
  t.mock.method(window, "setTimeout", (run: TimerHandler, delay = 0) => {
    assert.ok(typeof run === "function");
    const id = ++nextId;
    pending.set(id, { delay, run: () => run() });
    return id;
  });
  t.mock.method(window, "clearTimeout", (id: number) => { pending.delete(id); });
  return {
    delays: () => Array.from(pending.values(), ({ delay }) => delay),
    fire() {
      const next = pending.entries().next();
      assert.ok(!next.done, "poll should still have a pending timer");
      const [id, timer] = next.value;
      pending.delete(id);
      return timer.run();
    },
  };
}

test("polling resumes after rejected and thrown reads without a tab switch", async (t) => {
  const timers = pollTimers(t);
  let calls = 0;
  const refresh = () => {
    calls += 1;
    if (calls === 1) return Promise.reject(new Error("read_admission_timeout"));
    if (calls === 2) throw new Error("refresh failed before issuing a request");
  };
  const { unmount } = renderHook(() => usePollingLoop(refresh, {
    enabled: true, intervalMs: 50, initialDelayMs: 40,
  }));

  assert.deepEqual(timers.delays(), [40]);
  for (let expected = 1; expected <= 3; expected += 1) {
    await act(async () => { await timers.fire(); });
    assert.equal(calls, expected);
    assert.deepEqual(timers.delays(), [50]);
  }
  unmount();
  assert.deepEqual(timers.delays(), []);
});

test("reopening a tab waits for the previous poll and invalidates its result", async (t) => {
  const timers = pollTimers(t);
  const prior = Promise.withResolvers<void>();
  const started: AbortSignal[] = [];
  const published: number[] = [];
  const refresh = async (signal: AbortSignal) => {
    const request = started.push(signal);
    if (request === 1) await prior.promise;
    if (!signal.aborted) published.push(request);
  };
  const { rerender, unmount } = renderHook(({ enabled }) => usePollingLoop(refresh, {
    enabled, intervalMs: 50,
  }), { initialProps: { enabled: true } });

  assert.deepEqual(timers.delays(), [0]);
  const first = timers.fire();
  assert.equal(started.length, 1);
  assert.deepEqual(timers.delays(), []);

  rerender({ enabled: false });
  assert.equal(started[0].aborted, true);
  assert.deepEqual(timers.delays(), []);
  rerender({ enabled: true });
  assert.deepEqual(timers.delays(), [0]);
  const next = timers.fire();
  assert.equal(started.length, 1);

  prior.resolve();
  await act(async () => { await Promise.all([first, next]); });
  assert.equal(started.length, 2);
  assert.deepEqual(published, [2]);
  assert.deepEqual(timers.delays(), [50]);
  unmount();
  assert.equal(started[1].aborted, true);
  assert.deepEqual(timers.delays(), []);
});
