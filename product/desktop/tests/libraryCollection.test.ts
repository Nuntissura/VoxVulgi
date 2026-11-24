import assert from "node:assert/strict";
import test from "node:test";
import { createLibraryCollection } from "../src/lib/libraryCollection";
import { ThumbnailRequests } from "../src/lib/thumbnailRequests";
import type { LibraryItem } from "../src/components/archiver/libraryTypes";

const item = (id: string) => ({ id, title: `Canonical ${id}`, file_status: "available" }) as LibraryItem;
const tick = () => new Promise<void>((resolve) => setImmediate(resolve));

test("complete library reaches first, middle and last beyond200 without repeating full search", async () => {
  const ids = Array.from({ length: 3001 }, (_, index) => `video-${index}`);
  let snapshots = 0;
  const requested: string[][] = [];
  const collection = createLibraryCollection({ snapshot: async () => { snapshots += 1; return { item_ids: ids, filtered_total: ids.length, grouping_items: [] }; }, hydrate: async (page) => { requested.push(page); return page.map(item); } });
  for (const offset of [0, 1400, 3000]) {
    const page = await collection.loadPage(offset, 200);
    assert.equal(page.total, 3001);
    assert.equal(page.items[0].id, ids[offset]);
  }
  assert.equal(snapshots, 1);
  assert.deepEqual(await collection.selectAll(), ids);
  assert.equal(requested.flat().length, 401);
  collection.invalidate();
  await collection.loadPage(3000, 200);
  assert.equal(snapshots, 2);
});

test("snapshot arrangement preserves full IDs and hydration cannot silently shift indices", async () => {
  const collection = createLibraryCollection({ snapshot: async () => ({ item_ids: ["first", "last"], filtered_total: 2, grouping_items: [] }), hydrate: async (ids) => ids.map(item) }, (snapshot) => [...snapshot.item_ids].reverse());
  assert.equal((await collection.loadPage(0, 1)).items[0].id, "last");
  assert.equal((await collection.loadPage(1, 1)).items[0].id, "first");
  const corrupt = createLibraryCollection({ snapshot: async () => ({ item_ids: ["first", "last"], filtered_total: 2, grouping_items: [] }), hydrate: async () => [item("last"), item("first")] });
  await assert.rejects(corrupt.loadPage(0, 2), /Library changed/);
});

test("failed full search retries and overlapping refresh reuses the admitted snapshot", async () => {
  let resolve!: (value: { item_ids: string[]; filtered_total: number; grouping_items: [] }) => void;
  let reads = 0;
  const collection = createLibraryCollection({ snapshot: () => { reads += 1; return new Promise((done) => { resolve = done; }); }, hydrate: async (ids) => ids.map(item) });
  const first = collection.loadPage(0, 200);
  collection.invalidate();
  const second = collection.selectAll();
  resolve({ item_ids: ["only"], filtered_total: 1, grouping_items: [] });
  assert.equal((await first).items[0].id, "only");
  assert.deepEqual(await second, ["only"]);
  assert.equal(reads, 1);
  let fail = true;
  const retry = createLibraryCollection({ snapshot: async () => { if (fail) { fail = false; throw new Error("busy"); } return { item_ids: [], filtered_total: 0, grouping_items: [] }; }, hydrate: async () => [] });
  await assert.rejects(retry.loadPage(0, 200), /busy/);
  assert.equal((await retry.loadPage(0, 200)).total, 0);
});

test("thumbnail admission stays bounded and discarded viewport requests never reach storage", async () => {
  const started: string[] = [];
  const completions = new Map<string, (value: string) => void>();
  const queue = new ThumbnailRequests((id) => { started.push(id); return new Promise((resolve) => completions.set(id, resolve)); }, 2, 2);
  const values: string[] = [];
  queue.subscribe("a", "a", (value) => values.push(value));
  queue.subscribe("b", "b", (value) => values.push(value));
  const cancel = queue.subscribe("offscreen", "offscreen", () => assert.fail("discarded listener"));
  queue.subscribe("c", "c", (value) => values.push(value));
  cancel();
  await tick();
  assert.deepEqual(started, ["a", "b"]);
  completions.get("a")!("a-image");
  await tick();
  assert.deepEqual(started, ["a", "b", "c"]);
  completions.get("b")!("b-image"); completions.get("c")!("c-image");
  await tick();
  queue.subscribe("a", "a", () => {});
  await tick();
  assert.deepEqual(started, ["a", "b", "c", "a"], "oldest image evicted by the cache limit");
  assert.deepEqual(values, ["a-image", "b-image", "c-image"]);
  completions.get("a")!("a-refreshed");
  await tick();
});
