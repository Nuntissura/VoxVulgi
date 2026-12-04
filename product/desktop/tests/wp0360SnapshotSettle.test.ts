import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { JSDOM } from "jsdom";

// WP-0360 MT-04 (decision native-snapshot, VV-0360-POLICY-024, VV-0360-TD-029, A25): before a native capture
// of Sourcebook the bridge emits agent-snapshot-settle {request_id}; the WebView answers agent_snapshot_settled
// {request_id, settled, waited_ms} after the tiles-settled wait while the gallery is current or pending, and
// at once with settled true elsewhere.
const dom = new JSDOM("<!doctype html><html><body></body></html>", { url: "http://localhost", pretendToBeVisual: true });
for (const [name, value] of Object.entries({ window: dom.window, document: dom.window.document, navigator: dom.window.navigator, HTMLElement: dom.window.HTMLElement })) Object.defineProperty(globalThis, name, { configurable: true, value });

const { SNAPSHOT_SETTLE_EVENT, answerSnapshotSettle } = await import("../src/features/sourcebook/galleryModel.ts");
const { createGalleryTilesRegistry, isGalleryPageCurrentOrPending, waitForGalleryTilesSettled, GALLERY_SNAPSHOT_SETTLE_MS } = await import("../src/shared/tiles/tilesSettled.ts");
const desktop = fileURLToPath(new URL("..", import.meta.url));

type Answer = { requestId: string; settled: boolean; waitedMs: number };

function galleryWithOnePendingTile() {
  const registry = createGalleryTilesRegistry(() => true);
  const grid = dom.window.document.createElement("div");
  const tile = dom.window.document.createElement("button");
  registry.setPage({ mounted: true, visible: true });
  registry.setGrid(grid);
  registry.setRowsReady(true);
  const handle = registry.register(tile);
  return { registry, handle };
}

const deps = (registry: ReturnType<typeof createGalleryTilesRegistry>, answers: Answer[], timeoutMs: number) => ({
  current: () => isGalleryPageCurrentOrPending(registry, dom.window.document),
  wait: (ms: number) => waitForGalleryTilesSettled(ms, registry),
  timeoutMs,
  answer: async (answer: Answer) => { answers.push(answer); },
});

test("on the gallery the answer waits until every visible tile is loaded, failed or No preview", async () => {
  assert.equal(SNAPSHOT_SETTLE_EVENT, "agent-snapshot-settle");
  const { registry, handle } = galleryWithOnePendingTile();
  assert.equal(registry.summary().settled, false);
  const answers: Answer[] = [];
  const done = answerSnapshotSettle("req-1", deps(registry, answers, 2_000));
  await new Promise((resolve) => setTimeout(resolve, 60));
  assert.deepEqual(answers, [], "no answer while a tile is pending");
  handle.setState("loaded");
  const result = await done;
  assert.equal(answers.length, 1);
  assert.equal(answers[0].requestId, "req-1");
  assert.equal(answers[0].settled, true);
  assert.ok(answers[0].waitedMs >= 50 && answers[0].waitedMs < 2_000, `waited ${answers[0].waitedMs} ms`);
  assert.deepEqual(result, answers[0]);
});

test("tiles that never settle answer settled false after the timeout; the capture then runs anyway", async () => {
  const { registry } = galleryWithOnePendingTile();
  const answers: Answer[] = [];
  await answerSnapshotSettle("req-2", deps(registry, answers, 80));
  assert.equal(answers.length, 1);
  assert.equal(answers[0].settled, false);
  assert.ok(answers[0].waitedMs >= 70, `waited ${answers[0].waitedMs} ms`);
});

test("another page answers at once with settled true; the selected but still loading Sourcebook page waits", async () => {
  const registry = createGalleryTilesRegistry(() => true);
  const answers: Answer[] = [];
  let waited = false;
  await answerSnapshotSettle("req-3", { ...deps(registry, answers, 2_000), wait: async () => { waited = true; return false; } });
  assert.equal(waited, false);
  assert.deepEqual(answers.map((answer) => [answer.requestId, answer.settled]), [["req-3", true]]);
  assert.ok(answers[0].waitedMs < 50);

  const button = dom.window.document.createElement("button");
  button.setAttribute("data-agent-action-id", "navigation.sourcebook");
  button.className = "active";
  dom.window.document.body.append(button);
  const pending: Answer[] = [];
  await answerSnapshotSettle("req-4", deps(registry, pending, 60));
  assert.equal(pending[0].settled, false, "the lazily loading page is waited for, up to the timeout");
  button.remove();
});

test("a failed answer is logged and does not throw", async (t) => {
  const errors = t.mock.method(console, "error", () => undefined);
  const registry = createGalleryTilesRegistry(() => true);
  const result = await answerSnapshotSettle("req-5", { ...deps(registry, [], 10), answer: async () => { throw new Error("window gone"); } });
  assert.equal(result.settled, true);
  assert.equal(errors.mock.callCount(), 1);
});

test("App.tsx registers the settle listener next to agent-snapshot-request and answers through agent_snapshot_settled", () => {
  const app = readFileSync(join(desktop, "src", "App.tsx"), "utf8");
  assert.match(app, /import \{ SNAPSHOT_SETTLE_EVENT, answerSnapshotSettle \} from "\.\/features\/sourcebook\/galleryModel";/);
  const start = app.indexOf("await register<{ request_id?: string }>(SNAPSHOT_SETTLE_EVENT");
  const request = app.indexOf('"agent-snapshot-request"');
  assert.ok(start > 0 && start < request && request - start < 900, "the listener sits right before the snapshot request listener");
  const listener = app.slice(start, request);
  assert.match(listener, /answerSnapshotSettle\(event\.payload\?\.request_id \?\? ""/);
  assert.match(listener, /current: \(\) => isGalleryPageCurrentOrPending\(\)/);
  assert.match(listener, /wait: \(timeoutMs\) => waitForGalleryTilesSettled\(timeoutMs\)/);
  assert.match(listener, /timeoutMs: GALLERY_SNAPSHOT_SETTLE_MS/);
  assert.match(listener, /invoke\("agent_snapshot_settled", \{ requestId, settled, waitedMs \}\)/);
  assert.ok(GALLERY_SNAPSHOT_SETTLE_MS < 3_500, "the WebView answers before the bridge's 3,500 ms limit");
  assert.equal(app.match(/agent_snapshot_settled/g)?.length, 1, "one answer path");
});
