import assert from "node:assert/strict";
import test from "node:test";

Object.defineProperty(globalThis, "window", {
  configurable: true,
  value: { __TAURI_INTERNALS__: { convertFileSrc: (path: string, protocol: string) => `http://${protocol}.localhost/${encodeURIComponent(path)}` } },
});

const { fnv1a32, tileUrl, TILE_SCHEME } = await import("../src/shared/tiles/tileUrl.ts");
const { createTileLoader, TILE_LOADER_LIMITS } = await import("../src/shared/tiles/tileLoader.ts");
const { createGalleryTilesRegistry, waitForGalleryTilesSettled, isGalleryPageCurrentOrPending, SOURCEBOOK_NAVIGATION_ACTIVE, GALLERY_SNAPSHOT_SETTLE_MS } = await import("../src/shared/tiles/tilesSettled.ts");
type Outcome = { state: string; url?: string };

const flush = () => new Promise<void>((resolve) => setImmediate(resolve));

function harness(isSettled: () => boolean = () => true) {
  let now = 0;
  let sequence = 0;
  let blobs = 0;
  const timers: Array<{ at: number; id: number; run: () => void }> = [];
  const calls: Array<{ url: string; signal: AbortSignal; respond: (status: number, tile?: string) => void }> = [];
  const revoked: string[] = [];
  const loader = createTileLoader({
    fetch: (url, { signal }) => new Promise((resolve, reject) => {
      const headers = (tile?: string) => ({ get: (name: string) => (name.toLowerCase() === "x-vv-tile" ? tile ?? null : null) });
      calls.push({ url, signal, respond: (status, tile) => resolve({ status, blob: async () => new Blob(["jpeg"]), headers: headers(tile) }) });
      signal.addEventListener("abort", () => reject(new DOMException("aborted", "AbortError")));
    }),
    createObjectURL: () => `blob:tile-${++blobs}`,
    revokeObjectURL: (url) => { revoked.push(url); },
    now: () => now,
    setTimer: (run, ms) => { const timer = { at: now + ms, id: ++sequence, run }; timers.push(timer); return timer; },
    clearTimer: (timer) => { const index = timers.indexOf(timer as (typeof timers)[number]); if (index >= 0) timers.splice(index, 1); },
    isSettled,
    base: () => "http://vvtile.localhost/",
  });
  const advance = async (ms: number) => {
    const target = now + ms;
    for (;;) {
      timers.sort((a, b) => a.at - b.at || a.id - b.id);
      const next = timers[0];
      if (!next || next.at > target) break;
      timers.shift();
      now = next.at;
      next.run();
      await flush();
    }
    now = target;
    await flush();
  };
  const ask = (id: string, priority: "view" | "ahead" = "view", display = true) => {
    const outcomes: Outcome[] = [];
    const handle = loader.request({ itemId: id, mediaPath: `D:\\Media\\${id}.jpg`, priority, display }, (outcome) => { outcomes.push(outcome); });
    return { outcomes, handle };
  };
  return { loader, calls, revoked, advance, ask };
}

test("fnv1a32 matches the interface test vectors and the URL carries no path", () => {
  const vectors: Array<[string, string]> = [["", "811c9dc5"], ["a", "e40c292c"], ["foobar", "bf9cf968"], ["D:\\Media\\clip.mkv", "8c719b3b"], ["\\\\nas\\영상\\도리 01.mkv", "07e29dee"]];
  for (const [input, expected] of vectors) assert.equal(fnv1a32(input), expected, JSON.stringify(input));
  assert.equal(TILE_SCHEME, "vvtile");
  assert.equal(tileUrl("abc-1", "D:\\Media\\clip.mkv", "view"), "http://vvtile.localhost/t480/abc-1?v=8c719b3b&p=view");
  assert.equal(tileUrl("abc_2", "a", "ahead", "http://x/"), "http://x/t480/abc_2?v=e40c292c&p=ahead");
});

test("at most 8 tile requests are in flight and a view request waits 120 ms of mount", async () => {
  const h = harness();
  for (let index = 0; index < 12; index += 1) h.ask(`v${index}`);
  await h.advance(TILE_LOADER_LIMITS.mountDelayMs - 1);
  assert.equal(h.calls.length, 0);
  await h.advance(1);
  assert.equal(h.calls.length, 8);
  h.calls[0].respond(200);
  await h.advance(0);
  assert.equal(h.calls.length, 9);
  assert.equal(h.loader.stats().inFlight, 8);
});

test("a tile that leaves before 120 ms is never requested and a leaving tile aborts its fetch", async () => {
  const h = harness();
  h.ask("early").handle.release();
  await h.advance(500);
  assert.equal(h.calls.length, 0);
  const late = h.ask("late");
  await h.advance(120);
  assert.equal(h.calls.length, 1);
  late.handle.release();
  assert.equal(h.calls[0].signal.aborted, true);
  await h.advance(0);
  assert.equal(h.loader.stats().inFlight, 0);
  assert.deepEqual(late.outcomes, []);
});

test("view tiles go before ahead tiles, ahead only while settled and at most 5 a second", async () => {
  let settled = false;
  const h = harness(() => settled);
  for (let index = 0; index < 7; index += 1) h.ask(`a${index}`, "ahead", false);
  for (let index = 0; index < 9; index += 1) h.ask(`v${index}`);
  await h.advance(120);
  assert.equal(h.calls.length, 8);
  assert.ok(h.calls.every((call) => call.url.endsWith("&p=view")));
  for (const call of h.calls.slice()) call.respond(200);
  await h.advance(0);
  assert.equal(h.calls.length, 9);
  assert.ok(h.calls[8].url.endsWith("&p=view"), "the ninth view tile starts before any ahead tile");
  h.calls[8].respond(200);
  await h.advance(0);
  assert.equal(h.calls.length, 9, "ahead tiles wait for the settled view");
  settled = true;
  h.loader.pump();
  await h.advance(0);
  assert.equal(h.calls.length, 14, "five ahead starts in the first second");
  assert.ok(h.calls.slice(9).every((call) => call.url.endsWith("&p=ahead")));
  for (const call of h.calls.slice(9)) call.respond(200);
  await h.advance(999);
  assert.equal(h.calls.length, 14);
  await h.advance(1);
  assert.equal(h.calls.length, 16);
});

test("503 retries after 250 ms doubling to 2 s five times, then the tile fails; 404 is No preview", async () => {
  const h = harness();
  const busy = h.ask("busy");
  await h.advance(120);
  const delays = [250, 500, 1000, 2000, 2000];
  for (const delay of delays) {
    const before = h.calls.length;
    h.calls.at(-1)!.respond(503);
    await h.advance(0);
    await h.advance(delay - 1);
    assert.equal(h.calls.length, before);
    await h.advance(1);
    assert.equal(h.calls.length, before + 1, `retry after ${delay} ms`);
  }
  h.calls.at(-1)!.respond(503);
  await h.advance(5000);
  assert.equal(h.calls.length, 6);
  assert.deepEqual(busy.outcomes, [{ state: "failed" }]);

  const missing = h.ask("missing");
  await h.advance(120);
  h.calls.at(-1)!.respond(404);
  await h.advance(0);
  assert.deepEqual(missing.outcomes, [{ state: "no_preview" }]);
});

test("a tile whose generation failed is not asked for again until its media path, and so its URL, changes", async () => {
  const h = harness();
  const first = h.ask("broken");
  await h.advance(120);
  assert.equal(h.calls.length, 1);
  h.calls[0].respond(404, "failed");
  await h.advance(0);
  assert.deepEqual(first.outcomes, [{ state: "no_preview" }]);
  first.handle.release();

  const remount = h.ask("broken");
  assert.deepEqual(remount.outcomes, [{ state: "no_preview" }], "a re-mount gets No preview at once");
  await h.advance(1000);
  assert.equal(h.calls.length, 1, "no second request for the same item and v");
  assert.equal(h.loader.stats().failed, 1);

  const moved = h.loader.request({ itemId: "broken", mediaPath: "D:\\Media\\broken-moved.jpg", priority: "view", display: true }, () => undefined);
  await h.advance(120);
  assert.equal(h.calls.length, 2, "a new media path is a new URL and is tried again");
  assert.match(h.calls[1].url, /\/t480\/broken\?v=[0-9a-f]{8}&p=view$/);
  assert.notEqual(h.calls[1].url, h.calls[0].url);
  h.calls[1].respond(200);
  await h.advance(0);
  moved.release();

  h.ask("no-media");
  await h.advance(120);
  h.calls.at(-1)!.respond(404, "no_media");
  await h.advance(0);
  h.ask("no-media");
  await h.advance(120);
  assert.equal(h.calls.length, 4, "only a failed generation is remembered; a missing file is asked for again");
});

test("loaded tiles become blob URLs kept in an LRU of 600 that revokes only undisplayed entries", async () => {
  const h = harness();
  const shown = h.ask("shown");
  await h.advance(120);
  h.calls[0].respond(200);
  await h.advance(0);
  assert.deepEqual(shown.outcomes, [{ state: "loaded", url: "blob:tile-1" }]);
  for (let index = 0; index < 600; index += 1) h.ask(`p${index}`, "ahead", false);
  const respondAll = async () => {
    for (let round = 0; round < 200 && h.loader.stats().jobs > 0; round += 1) {
      for (const call of h.calls) call.respond(200);
      await h.advance(1000);
    }
  };
  await respondAll();
  assert.equal(h.loader.stats().cached, 600);
  assert.deepEqual(h.revoked, ["blob:tile-2"], "the displayed tile survives; the oldest undisplayed one is revoked at 601");
  const requests = h.calls.length;
  const again = h.ask("p599");
  assert.equal(again.outcomes[0].state, "loaded", "a cached tile is delivered without a request");
  assert.equal(h.calls.length, requests);
  shown.handle.release();
  assert.deepEqual(h.revoked, ["blob:tile-2"], "releasing alone revokes nothing while the LRU is within 600");
  h.ask("p600", "ahead", false);
  await respondAll();
  assert.deepEqual(h.revoked, ["blob:tile-2", "blob:tile-1"], "a released tile is evictable again");
});

function fakeGrid() {
  const attributes = new Map<string, string>();
  const classes = new Set<string>();
  return {
    attributes,
    classes,
    setAttribute: (name: string, value: string) => { attributes.set(name, value); },
    classList: { toggle: (name: string, on: boolean) => { if (on) classes.add(name); else classes.delete(name); } },
  };
}

test("the settled signal counts visible tiles, bumps generation on view changes and drives the grid attributes", async () => {
  const visible = new Set<object>();
  const registry = createGalleryTilesRegistry((tile) => visible.has(tile));
  assert.equal(registry.snapshot(), null, "null before the page was opened");
  const grid = fakeGrid();
  registry.setGrid(grid as unknown as HTMLElement);
  registry.setPage({ mounted: true, visible: true });
  registry.setRowsReady(true);
  const a = {}, b = {}, c = {};
  visible.add(a).add(b);
  const tileA = registry.register(a as HTMLElement);
  const tileB = registry.register(b as HTMLElement);
  registry.register(c as HTMLElement);
  assert.deepEqual(registry.snapshot(), { mounted: true, visible_page: true, settled: false, visible: 2, loaded: 0, no_preview: 0, failed: 0, pending: 2, generation: 0 });
  const waiting = waitForGalleryTilesSettled(1000, registry);
  tileA.setState("loaded");
  tileB.setState("no_preview");
  assert.equal(await waiting, true);
  assert.equal(registry.summary().settled, true);
  assert.equal(grid.attributes.get("data-tiles-settled"), "true");
  assert.equal(grid.attributes.get("data-tiles-no-preview"), "1");
  assert.ok(grid.classes.has("sb-tiles-settled"));
  const d = {};
  visible.add(d);
  registry.register(d as HTMLElement);
  registry.viewChanged();
  assert.equal(registry.summary().generation, 1);
  assert.equal(registry.summary().settled, false);
  assert.equal(grid.attributes.get("data-tiles-pending"), "1");
  assert.ok(!grid.classes.has("sb-tiles-settled"));
  assert.equal(await waitForGalleryTilesSettled(20, registry), false);
  registry.setPage({ mounted: true, visible: false });
  assert.equal(registry.summary().settled, false, "a hidden page is never settled");
});

test("a snapshot taken while Sourcebook is selected but not yet mounted waits for the page to mount and settle", async () => {
  const registry = createGalleryTilesRegistry(() => true);
  let selected = false;
  const root = { querySelector: (selector: string) => (selector === SOURCEBOOK_NAVIGATION_ACTIVE && selected ? {} as Element : null) };
  assert.equal(isGalleryPageCurrentOrPending(registry, root), false, "another page is current");
  selected = true;
  assert.equal(isGalleryPageCurrentOrPending(registry, root), true, "selected, code still loading");
  assert.equal(registry.summary().visible_page, false);

  let resolved: boolean | null = null;
  const waiting = waitForGalleryTilesSettled(GALLERY_SNAPSHOT_SETTLE_MS, registry).then((settled) => { resolved = settled; return settled; });
  registry.setPage({ mounted: true, visible: true });
  registry.setGrid(fakeGrid() as unknown as HTMLElement);
  const tile = registry.register({} as HTMLElement);
  registry.setRowsReady(true);
  await flush();
  assert.equal(resolved, null, "a mounted page with a pending tile is not settled yet");
  tile.setState("loaded");
  assert.equal(await waiting, true);
  assert.equal(isGalleryPageCurrentOrPending(registry, null), true, "visible page");
});

test("the snapshot wait stays below the bridge's 5 s re-emit", () => {
  assert.equal(GALLERY_SNAPSHOT_SETTLE_MS, 3000);
  assert.ok(GALLERY_SNAPSHOT_SETTLE_MS < 5000);
});
