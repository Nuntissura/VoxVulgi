import assert from "node:assert/strict";
import test from "node:test";
import {
  AGENT_ACTION_ID_PATTERN,
  GALLERY_KINDS,
  SB_IDS,
  captionLines,
  durationText,
  formatDay,
  galleryPredicates,
  mediaKind,
  nextSlideshowIndex,
  sourceLabel,
  tileActionId,
  tileColumns,
  viewerFacts,
  type GalleryItem,
  type MediaKind,
} from "../src/features/sourcebook/galleryModel.ts";

const noon = new Date(2026, 10, 29, 12, 0, 0).getTime();
const item = (patch: Partial<GalleryItem> = {}): GalleryItem => ({
  id: "0f1c2d3e-4b5a-6978-8a9b-0c1d2e3f4a5b",
  title: "Fan sign day",
  created_at_ms: noon,
  source_type: "url",
  source_uri: "https://www.instagram.com/p/abc/",
  media_path: "D:\\Media\\fan.jpg",
  duration_ms: null,
  width: 1080,
  height: 1350,
  container: null,
  video_codec: null,
  audio_codec: null,
  thumbnail_path: null,
  file_status: "available",
  file_status_changed_at_ms: null,
  file_status_change_source: null,
  file_delete_method: null,
  file_redownload_authorized_job_id: null,
  canonical_service: "instagram",
  ...patch,
});

test("kinds map to the existing collection predicates, newest available first", () => {
  assert.deepEqual(GALLERY_KINDS.map((entry) => [entry.label, entry.mediaType]), [["All", "all"], ["Pictures", "image"], ["Videos", "video"], ["Favourites", "favorites"], ["Hidden", "hidden"]]);
  assert.deepEqual(galleryPredicates("all", "", ["a"]), { fileStatus: "available", mediaType: "all", query: null, sortBy: "date", direction: "desc", favoriteItemIds: null });
  assert.equal(galleryPredicates("pictures", "", []).mediaType, "image");
  assert.equal(galleryPredicates("videos", "도리 01", []).query, "도리 01");
  assert.equal(galleryPredicates("videos", "   ", []).query, null);
  const favourites = galleryPredicates("favourites", "", ["a", "b"]);
  assert.equal(favourites.mediaType, "favorites");
  assert.deepEqual(favourites.favoriteItemIds, ["a", "b"]);
  assert.deepEqual(galleryPredicates("favourites", "", []).favoriteItemIds, []);
});

test("captions carry title, source label and local download date only", () => {
  assert.equal(formatDay(noon), "29 Nov 2026");
  assert.deepEqual(captionLines(item()), { title: "Fan sign day", line: "Instagram · 29 Nov 2026" });
  assert.equal(captionLines(item({ title: "", media_path: "D:\\Media\\clip 01.mkv" })).title, "clip 01.mkv");
  assert.deepEqual(["youtube", "instagram", "tiktok", "pinterest", null].map((service) => sourceLabel({ canonical_service: service })), ["YouTube", "Instagram", "TikTok", "Local file", "Local file"]);
});

test("duration text is m:ss or h:mm:ss and empty when unknown", () => {
  assert.equal(durationText(45_000), "0:45");
  assert.equal(durationText(192_000), "3:12");
  assert.equal(durationText(3_725_000), "1:02:05");
  assert.equal(durationText(null), "");
  assert.equal(durationText(0), "");
});

test("media kind mirrors the engine's extension and codec rules", () => {
  assert.equal(mediaKind(item()), "image");
  assert.equal(mediaKind(item({ media_path: "a.MKV", width: null, height: null })), "video");
  assert.equal(mediaKind(item({ media_path: "a.bin", width: null, height: null, video_codec: "h264" })), "video");
  assert.equal(mediaKind(item({ media_path: "a.m4a", width: null, height: null })), "audio");
  assert.equal(mediaKind(item({ media_path: "a.srt", width: null, height: null })), "other");
});

test("viewer facts list what the library knows and a Scrape id row only when there is one", () => {
  const facts = viewerFacts(item());
  assert.deepEqual(facts.map((fact) => fact.label), ["Title", "Source", "Downloaded", "Size", "Kind"]);
  assert.equal(facts[1].link, "https://www.instagram.com/p/abc/");
  assert.equal(facts[3].value, "1080 × 1350");
  assert.equal(facts[4].value, "Picture");
  const video = viewerFacts(item({ media_path: "a.mkv", duration_ms: 192_000, source_uri: "C:\\local\\a.mkv", canonical_service: null }));
  assert.equal(video[1].link, undefined);
  assert.equal(video[1].value, "Local file");
  assert.equal(video[3].value, "1080 × 1350 · 3:12");
  assert.equal(video[4].value, "Video");
  const scraped = viewerFacts(item({ scrape_id: "a3f9c2e17b0d44e8" }));
  assert.deepEqual(scraped.at(-1), { label: "Scrape id", value: "a3f9c2e17b0d44e8" });
});

test("slideshow steps to the next picture, skips videos, waits for unloaded rows and stops at the end", () => {
  const kinds: Array<MediaKind | undefined> = ["image", "video", "audio", "image", undefined, "image", "video"];
  const kindAt = (index: number) => kinds[index];
  assert.deepEqual(nextSlideshowIndex(-1, kinds.length, kindAt), { kind: "show", index: 0 });
  assert.deepEqual(nextSlideshowIndex(0, kinds.length, kindAt), { kind: "show", index: 3 });
  assert.deepEqual(nextSlideshowIndex(3, kinds.length, kindAt), { kind: "wait", index: 4 });
  assert.equal(nextSlideshowIndex(5, kinds.length, kindAt), null);
});

test("columns follow the grid width and every action id is agent-operable", () => {
  assert.equal(tileColumns(1200, 168, 12), 6);
  assert.equal(tileColumns(50, 168, 12), 1);
  const ids = [...Object.values(SB_IDS), ...GALLERY_KINDS.map((entry) => entry.actionId), tileActionId("0f1c2d3e-4b5a-6978-8a9b-0c1d2e3f4a5b")];
  for (const id of ids) assert.match(id, AGENT_ACTION_ID_PATTERN, id);
});

const { FAVOURITES_KEY, PREFERENCE_VALUE_LIMIT_BYTES, toggleFavourite } = await import("../src/shared/favourites.ts");

/** An in-memory store with the persist.ts compare-and-set contract; `beforeWrite` hooks run as a write arrives. */
function favouriteStore(initial: string | null) {
  const state = { value: initial, refreshes: 0, writes: [] as Array<{ value: string; expected: string | null }>, beforeWrite: [] as Array<() => void> };
  const store = {
    baseline: (key: string) => ({ key, value: state.value, available: true, error: null }),
    set: async (key: string, value: string, expected: { value: string | null }) => {
      assert.equal(key, FAVOURITES_KEY);
      state.writes.push({ value, expected: expected.value });
      state.beforeWrite.shift()?.();
      if (state.value !== expected.value) throw "UI preference compare-and-set mismatch";
      state.value = value;
      return { persisted: true };
    },
    refresh: async () => { state.refreshes += 1; },
  };
  return { state, store };
}

test("a favourite compare-and-set mismatch re-reads the store and retries once, keeping the other writer's change", async () => {
  const { state, store } = favouriteStore(JSON.stringify(["item-x"]));
  const raced = JSON.stringify(["item-x", "item-other"]);
  state.beforeWrite.push(() => { state.value = raced; });
  const result = await toggleFavourite("item-a", store);
  assert.deepEqual([...result], ["item-x", "item-other", "item-a"]);
  assert.equal(state.refreshes, 1);
  assert.deepEqual(state.writes, [
    { value: JSON.stringify(["item-x", "item-a"]), expected: JSON.stringify(["item-x"]) },
    { value: JSON.stringify(["item-x", "item-other", "item-a"]), expected: raced },
  ]);
  assert.equal(state.value, JSON.stringify(["item-x", "item-other", "item-a"]));
});

test("a second compare-and-set mismatch and any other failure are thrown and leave the list unchanged", async () => {
  const twice = favouriteStore(JSON.stringify(["item-a"]));
  twice.state.beforeWrite.push(() => { twice.state.value = JSON.stringify(["item-a", "b"]); }, () => { twice.state.value = JSON.stringify(["item-a", "b", "c"]); });
  await assert.rejects(toggleFavourite("item-a", twice.store), /compare-and-set mismatch/);
  assert.equal(twice.state.writes.length, 2, "one retry only");
  assert.equal(twice.state.value, JSON.stringify(["item-a", "b", "c"]));

  const broken = favouriteStore(JSON.stringify(["item-a"]));
  broken.store.set = async () => { throw new Error("disk full"); };
  await assert.rejects(toggleFavourite("item-a", broken.store), /disk full/);
  assert.equal(broken.state.refreshes, 0, "only a mismatch is retried");
  assert.equal(broken.state.value, JSON.stringify(["item-a"]));
});

test("a favourites list over the 1 MiB preference limit is refused with a message and nothing is written", async () => {
  // 41-character ids: n of them take 44n + 1 bytes, so n = floor((limit - 1) / 44) is within 44 bytes of the limit.
  const ids = Array.from({ length: Math.floor((PREFERENCE_VALUE_LIMIT_BYTES - 1) / 44) }, (_, index) => `item-${String(index).padStart(36, "0")}`);
  assert.ok(JSON.stringify(ids).length <= PREFERENCE_VALUE_LIMIT_BYTES);
  const { state, store } = favouriteStore(JSON.stringify(ids));
  await assert.rejects(toggleFavourite("item-new-one-that-tips-the-list-over-1-mib", store), /over the 1 MiB preference limit/);
  assert.deepEqual(state.writes, []);
  assert.equal(state.value, JSON.stringify(ids));
  const removed = await toggleFavourite(ids[0], store);
  assert.equal(removed.size, ids.length - 1, "removing a favourite from a full list still works");
});
