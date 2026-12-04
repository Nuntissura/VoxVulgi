import assert from "node:assert/strict";
import test from "node:test";
import {
  FULL_ROWS_BATCH,
  GALLERY_LATER_LIMIT,
  GALLERY_PAGE_SIZE,
  createGalleryCollection,
  galleryCountText,
  galleryRequest,
  galleryTotalText,
  isFullRow,
  type GalleryCall,
  type GalleryCountAnswer,
} from "../src/features/sourcebook/galleryCollection.ts";
import type { GalleryItem } from "../src/features/sourcebook/galleryModel.ts";
import { sourcebookRequestId, toSourcebookError } from "../src/features/sourcebook/sourcebookApi.ts";

// WP-0359 interface.frontend.collection with lead decision d1-cold-first-screen: a small lean first page, later
// pages of four grid pages, every row once in order, a growing total, the count after the first page, and full
// rows fetched in batches.

const P = GALLERY_PAGE_SIZE;
const base = Date.UTC(2026, 10, 30);
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

/** A fake server: lean gallery.page newest first after the cursor (at most `scan` records read per call) and gallery.rows. */
function fakeServer(size = 1050, hiddenIndex = 500, scan = 300) {
  const rows = Array.from({ length: size }, (_, index) => ({
    id: `item-${String(index).padStart(5, "0")}`,
    created_at_ms: base - index * 1000,
    media_path: `D:\\m\\${index}.jpg`,
    title: `stored ${index}`,
    kind: "image",
    sb_full: false,
  }) as unknown as GalleryItem);
  const hidden = new Set([rows[hiddenIndex].id]);
  const gone = new Set<string>();
  const pageCalls: Array<Record<string, unknown>> = [];
  const rowsCalls: Array<Record<string, unknown>> = [];
  const returned: string[] = [];
  const countCalls: Array<Record<string, unknown>> = [];
  let failRows = 0;
  let countAnswer: (answer: GalleryCountAnswer) => void = () => {};
  const call: GalleryCall = async <T,>(command: string, input: Record<string, unknown>) => {
    if (command === "sourcebook.gallery.count") {
      countCalls.push(input);
      return new Promise<T>((resolve) => { countAnswer = (answer) => resolve(answer as T); });
    }
    if (command === "sourcebook.gallery.rows") {
      rowsCalls.push(input);
      if (failRows > 0) { failRows -= 1; throw { code: "STORE_SLOW", message: "The store is slow; try again." }; }
      const ids = input.item_ids as string[];
      assert.ok(ids.length >= 1 && ids.length <= 50);
      return { rows: ids.filter((id) => !gone.has(id)).map((id) => ({ ...rows.find((row) => row.id === id)!, title: `Display ${id}`, canonical_service: "youtube", sb_full: true })), missing: ids.filter((id) => gone.has(id)), elapsed_ms: 1 } as T;
    }
    assert.equal(command, "sourcebook.gallery.page");
    pageCalls.push(input);
    const cursor = input.cursor as { created_at_ms: number; item_id: string } | null;
    let start = cursor ? rows.findIndex((row) => row.id === cursor.item_id) + 1 : 0;
    const out: GalleryItem[] = [];
    let scanned = 0;
    let last: GalleryItem | null = null;
    while (start < rows.length && scanned < scan && out.length < (input.limit as number)) {
      const row = rows[start];
      start += 1;
      scanned += 1;
      last = row;
      if (!hidden.has(row.id)) out.push(row);
    }
    returned.push(...out.map((row) => row.id));
    const next = start < rows.length && last ? { created_at_ms: last.created_at_ms, item_id: last.id } : null;
    return { rows: out, next_cursor: next, plan: "index_walk", chunks: 1, scanned, elapsed_ms: 1 } as T;
  };
  return {
    rows, hidden, gone, call, pageCalls, rowsCalls, returned, countCalls,
    visible: () => rows.filter((row) => !hidden.has(row.id)).map((row) => row.id),
    failRowsOnce: () => { failRows = 1; },
    answerCount: (answer: GalleryCountAnswer) => countAnswer(answer),
  };
}

test("the first page is one small lean call; the total grows by 200 and the count is asked only afterwards", async () => {
  assert.equal(P, 48);
  const server = fakeServer();
  const collection = createGalleryCollection(galleryRequest("all", "", []), server.call);
  assert.equal(server.countCalls.length, 0);
  const first = await collection.loadPage(0, P);
  assert.deepEqual(first.items.map((row) => row.id), server.rows.slice(0, 48).map((row) => row.id));
  assert.ok(first.items.every((row) => !isFullRow(row)), "page rows are lean");
  assert.equal(first.total, 48 + 200);
  assert.deepEqual(server.pageCalls, [{ view: "all", cursor: null, limit: 48, favourite_ids: [], query: null, tag_ids: [], album_id: null, subject_id: null, source_key: null }]);
  assert.equal(server.countCalls.length, 1, "the count starts after the first page and the page did not wait for it");
  assert.deepEqual(server.countCalls[0], { view: "all", favourite_ids: [], query: null, tag_ids: [], album_id: null, subject_id: null, source_key: null });
  assert.equal(galleryCountText(collection.status()), "48+ items");
  assert.equal(galleryTotalText(collection.status()), "48+");
});

test("scrolling to the end loads every row once, in order, without the hidden row; later calls ask for four grid pages", async () => {
  const server = fakeServer();
  const collection = createGalleryCollection(galleryRequest("all", "", []), server.call);
  const seen: string[] = [];
  let total = Infinity;
  for (let offset = 0; offset < total; offset += P) {
    const page = await collection.loadPage(offset, P);
    seen.push(...page.items.map((row) => row.id));
    total = page.total;
  }
  const expected = server.visible();
  assert.equal(total, 1049);
  assert.deepEqual(seen, expected);
  assert.deepEqual(server.returned, expected, "the server returned every row exactly once");
  assert.equal(server.pageCalls[0].limit, 48);
  assert.ok(server.pageCalls.slice(1).every((input) => (input.limit as number) >= GALLERY_LATER_LIMIT && (input.limit as number) <= 200 && input.cursor), "later calls continue from a cursor with a bigger limit");
  assert.ok(server.pageCalls.length <= 8, `${server.pageCalls.length} calls for 1,050 rows`);
  assert.equal(galleryCountText(collection.status()), "1,049 items");
  const again = await collection.loadPage(480, P);
  assert.equal(again.items[0].id, expected[480]);
  assert.equal(server.returned.length, expected.length, "a cached page is not read again");
});

test("a far page walks the chain from the start and returns the right rows", async () => {
  const server = fakeServer();
  const collection = createGalleryCollection(galleryRequest("videos", "", []), server.call);
  const page = await collection.loadPage(576, P);
  const expected = server.visible();
  assert.deepEqual(page.items.map((row) => row.id), expected.slice(576, 624));
  assert.equal(new Set(server.returned).size, server.returned.length, "no row read twice");
  assert.deepEqual(server.returned, expected.slice(0, server.returned.length));
  assert.ok(server.pageCalls.every((input) => input.view === "videos"));
  const next = await collection.loadPage(624, P);
  assert.deepEqual(next.items.map((row) => row.id), expected.slice(624, 672));
  assert.equal(new Set(server.returned).size, server.returned.length, "rows read past a page are kept for the next one");
});

test("the exact count replaces the growing total; an inexact count keeps N+ items", async () => {
  const server = fakeServer();
  const collection = createGalleryCollection(galleryRequest("all", "", []), server.call);
  await collection.loadPage(0, P);
  server.answerCount({ total: 1049, exact: true, elapsed_ms: 3 });
  await settle();
  assert.equal(galleryCountText(collection.status()), "1,049 items");
  assert.equal(galleryTotalText(collection.status()), "1049");
  assert.equal((await collection.loadPage(0, P)).total, 1049);

  const other = fakeServer();
  const inexact = createGalleryCollection(galleryRequest("pictures", "", []), other.call);
  await inexact.loadPage(0, P);
  other.answerCount({ total: 640, exact: false, elapsed_ms: 500 });
  await settle();
  assert.equal(galleryCountText(inexact.status()), "640+ items");
  assert.equal((await inexact.loadPage(0, P)).total, 248);
});

test("a short view is exact at once and asks for no count; one item reads 1 item", async () => {
  const server = fakeServer(2, 1);
  const collection = createGalleryCollection(galleryRequest("pictures", "", []), server.call);
  const page = await collection.loadPage(0, P);
  assert.equal(page.total, 1);
  assert.equal(galleryCountText(collection.status()), "1 item");
  assert.equal(server.countCalls.length, 0);
});

test("invalidate drops the chain and the count; a load in flight starts again from the new chain", async () => {
  const server = fakeServer();
  const collection = createGalleryCollection(galleryRequest("all", "", []), server.call);
  await collection.loadPage(0, P);
  const loading = collection.loadPage(96, P);
  collection.invalidate();
  server.hidden.add(server.rows[0].id);
  const page = await loading;
  assert.deepEqual(page.items.map((row) => row.id), server.visible().slice(96, 144));
  assert.equal(collection.status().count, null);
  const first = await collection.loadPage(0, P);
  assert.equal(first.items[0].id, server.rows[1].id, "the newly hidden row is gone after invalidate");
});

test("full rows arrive in batches of 24 with the view's Find text; the viewer's id goes first; gone ids are counted; a failed batch is asked again", async () => {
  assert.equal(FULL_ROWS_BATCH, 24);
  const server = fakeServer();
  const collection = createGalleryCollection(galleryRequest("all", "stage", []), server.call);
  const ids = server.rows.slice(0, 60).map((row) => row.id);
  server.gone.add(ids[5]);
  collection.requestFull(ids);
  collection.requestFull([ids[59]], true);
  collection.requestFull(ids.slice(0, 10), false);
  for (let tries = 0; tries < 20 && server.rowsCalls.length < 3; tries += 1) await settle();
  await settle();
  assert.deepEqual(server.rowsCalls.map((input) => (input.item_ids as string[]).length), [24, 24, 12]);
  assert.ok(server.rowsCalls.every((input) => input.query === "stage"));
  assert.equal((server.rowsCalls[1].item_ids as string[])[0], ids[59], "the viewer's id moved ahead of the waiting tiles");
  assert.equal(collection.full(ids[0])?.title, `Display ${ids[0]}`);
  assert.equal(collection.full(ids[0])?.canonical_service, "youtube");
  assert.ok(isFullRow(collection.full(ids[0])));
  assert.equal(collection.full(ids[5]), undefined);
  assert.equal(collection.status().missing, 1);
  assert.ok(collection.status().fullVersion >= 3);

  const other = fakeServer();
  const retry = createGalleryCollection(galleryRequest("all", "", []), other.call);
  other.failRowsOnce();
  retry.requestFull([other.rows[0].id]);
  await settle(); await settle();
  assert.equal(retry.status().fullError, "The store is slow; try again.");
  retry.requestFull([other.rows[0].id]);
  await settle(); await settle();
  assert.equal(retry.full(other.rows[0].id)?.sb_full, true);
  assert.equal(other.rowsCalls.length, 2);
  assert.equal(other.rowsCalls[0].query, null);
});

test("requests carry the view, favourites only in Favourites and Find text only when not blank", () => {
  assert.deepEqual(galleryRequest("favourites", "", ["a", "b"]), { view: "favourites", query: null, favourite_ids: ["a", "b"], tag_ids: [], album_id: null, subject_id: null, source_key: null });
  assert.deepEqual(galleryRequest("all", "  ", ["a"]), { view: "all", query: null, favourite_ids: [], tag_ids: [], album_id: null, subject_id: null, source_key: null });
  assert.deepEqual(galleryRequest("hidden", "stage", []), { view: "hidden", query: "stage", favourite_ids: [], tag_ids: [], album_id: null, subject_id: null, source_key: null });
  assert.match(sourcebookRequestId("sourcebook.gallery.page", "pictures"), /^sb-sourcebook\.gallery\.page-pictures-\d+-\d+$/);
});

test("errors keep their code, message and wait; other failures keep their text", () => {
  const busy = toSourcebookError({ code: "BUSY", message: "Another save is running; try again.", retry_after_ms: 250 });
  assert.deepEqual([busy.code, busy.message, busy.retryAfterMs], ["BUSY", "Another save is running; try again.", 250]);
  const plain = toSourcebookError("Command sourcebook_invoke not found");
  assert.deepEqual([plain.code, plain.message], ["UNKNOWN", "Command sourcebook_invoke not found"]);
});
