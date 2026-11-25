import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import test, { afterEach } from "node:test";
import { createElement } from "react";
import { JSDOM } from "jsdom";

registerHooks({ load(url, context, next) { return url.endsWith(".css") ? { format: "module", source: "", shortCircuit: true } : next(url, context); } });
const dom = new JSDOM("<!doctype html><html><body></body></html>", { url: "http://localhost", pretendToBeVisual: true });
for (const [name, value] of Object.entries({ window: dom.window, document: dom.window.document, navigator: dom.window.navigator, HTMLElement: dom.window.HTMLElement })) Object.defineProperty(globalThis, name, { configurable: true, value });
dom.window.HTMLElement.prototype.scrollTo = () => {};
const { render, fireEvent, waitFor, cleanup } = await import("@testing-library/react");
const { SubscriptionMedia } = await import("../src/components/archiver/SubscriptionMedia");
afterEach(cleanup);

test("subscription selection and deletion target all253 matches while only200 metadata rows are read", async () => {
  const ids = Array.from({ length: 253 }, (_, index) => `video-${index}`);
  const requests: Array<{ command: string; args: Record<string, unknown> }> = [];
  Object.assign(dom.window, { __TAURI_INTERNALS__: { invoke: async (command: string, args: Record<string, unknown>) => {
    requests.push({ command, args });
    if (command === "library_collection_snapshot") return { item_ids: ids, filtered_total: ids.length, grouping_items: [] };
    if (command === "library_query_rows") return (args.itemIds as string[]).map((id) => ({ id, title: id, media_path: `${id}.mkv`, file_status: "available" }));
    throw new Error(command);
  } } });
  let deleted: string[] = [];
  const ui = render(createElement(SubscriptionMedia, { subscriptionId: "source-all", revision: 0, deleteMode: "trash", onDeleteModeChange: () => {}, onOpen: async () => {}, onReveal: async () => {}, onDelete: async (selected) => { deleted = selected; return true; }, onRestore: async () => true }));
  const select = await ui.findByRole("button", { name: "Select all 253 matches" });
  await waitFor(() => assert.equal(select.hasAttribute("disabled"), false));
  fireEvent.click(select);
  await waitFor(() => assert.ok(ui.getByText("253 selected")));
  assert.equal(ui.getByRole("list", { name: "Complete subscription media" }).getAttribute("data-total-count"), "253");
  const reads = requests.filter((request) => request.command === "library_query_rows");
  assert.equal((reads[0].args.itemIds as string[]).length, 200);
  assert.equal(requests.filter((request) => request.command === "library_collection_snapshot").length, 1);
  assert.equal((requests[0].args.options as Record<string, unknown>).source_subscription_id, "source-all");
  fireEvent.click(ui.getByRole("button", { name: "Delete selected files (253)" }));
  await waitFor(() => assert.deepEqual(deleted, ids));
  assert.equal(ui.queryByRole("button", { name: "Next" }), null);
});

test("playlist cleanup confirms global exclusion and restores only the chosen active removal record", async (t) => {
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 500);
  t.mock.getter(dom.window.Element.prototype, "clientWidth", () => 900);
  t.mock.getter(dom.window.HTMLElement.prototype, "offsetHeight", () => 82);
  const ids = Array.from({ length: 502 }, (_, index) => `video-${index}`);
  const requests: Array<{ command: string; args: Record<string, unknown> }> = [];
  const blocked = new Set<string>();
  let accept = false;
  let restored = false;
  const discovered = (id: string) => ({
    event_id: null,
    media_id: id,
    source_url: `https://www.youtube.com/watch?v=${id}`,
    title: id,
    library_item_id: null,
    removed_at_ms: null,
    restored_at_ms: null,
    removed_from_subscription_id: null,
    removed_from_title: null,
  });
  const exclusion = (id: string, eventId: number, restoredAt: number | null) => ({
    ...discovered(id),
    event_id: eventId,
    removed_at_ms: 100,
    restored_at_ms: restoredAt,
    removed_from_subscription_id: "playlist-a",
    removed_from_title: "Playlist A",
  });
  Object.assign(dom.window, { __TAURI_INTERNALS__: { invoke: async (command: string, args: Record<string, unknown>) => {
    requests.push({ command, args });
    switch (command) {
      case "library_collection_snapshot": return { item_ids: [], filtered_total: 0, grouping_items: [] };
      case "library_query_rows": return [];
      case "plugin:dialog|confirm": return accept;
      case "playlist_exclusion_matching_ids": return ids.filter((id) => !blocked.has(id));
      case "playlist_exclusion_page": {
        const start = Number(args.offset);
        const count = Number(args.limit);
        const rows = args.excluded
          ? [exclusion("video-0", 41, restored ? 300 : null), exclusion("earlier-video", 19, 200)]
          : ids.filter((id) => !blocked.has(id)).map(discovered);
        return { items: rows.slice(start, start + count), total: rows.length };
      }
      case "playlist_exclude_selected": {
        const mediaIds = Array.isArray(args.mediaIds) ? args.mediaIds : [];
        return { results: mediaIds.map((id) => {
          assert.equal(typeof id, "string");
          blocked.add(id);
          return { media_id: id, outcome: "removed", queued_jobs_canceled: 0 };
        }) };
      }
      case "playlist_restore_selected": return { results: [{ media_id: "video-0", outcome: "queued", message: "Replacement queued" }] };
      default: throw new Error(command);
    }
  } } });

  const ui = render(createElement(SubscriptionMedia, { subscriptionId: "playlist-a", revision: 0, deleteMode: "trash", onDeleteModeChange: () => {}, onOpen: async () => {}, onReveal: async () => {}, onDelete: async () => false, onRestore: async () => false }));
  const view = ui.getByRole("combobox", { name: "Subscription media lifecycle" });
  fireEvent.change(view, { target: { value: "playlist_discovered" } });
  const selectAll = await ui.findByRole("button", { name: "Select all 502 matches" });
  await waitFor(() => assert.equal(selectAll.hasAttribute("disabled"), false));
  fireEvent.click(selectAll);
  const exclude = await ui.findByRole("button", { name: "Exclude from downloads (502)" });
  fireEvent.click(exclude);
  await waitFor(() => {
    assert.equal(requests.filter(({ command }) => command === "plugin:dialog|confirm").length, 1);
    assert.equal(exclude.hasAttribute("disabled"), false);
  });
  assert.match(String(requests.find(({ command }) => command === "plugin:dialog|confirm")?.args.message), /502 selected videos.*across all subscriptions/);
  assert.equal(blocked.size, 0);

  accept = true;
  fireEvent.click(exclude);
  await ui.findByText("Exclusion: 502 excluded or already blocked, 0 unsuccessful.");
  assert.equal(blocked.size, 502);
  assert.deepEqual(requests.filter(({ command }) => command === "playlist_exclude_selected").map(({ args }) => args), [
    { service: "youtube", subscriptionId: "playlist-a", mediaIds: ids.slice(0, 500) },
    { service: "youtube", subscriptionId: "playlist-a", mediaIds: ids.slice(500) },
  ]);

  fireEvent.change(view, { target: { value: "playlist_excluded" } });
  const active = await ui.findByRole("checkbox", { name: "Select video-0 for restore" });
  assert.equal(ui.queryByRole("checkbox", { name: "Select earlier-video for restore" }), null);
  fireEvent.click(active);
  fireEvent.click(ui.getByRole("button", { name: "Restore and redownload (1)" }));
  await ui.findByText("Restore: 1 queued, 0 unsuccessful.");
  assert.deepEqual(requests.find(({ command }) => command === "playlist_restore_selected")?.args, {
    service: "youtube", subscriptionId: "playlist-a",
    selections: [{ media_id: "video-0", event_id: 41 }],
  });
  await ui.findByText("Automatic download blocked");

  restored = true;
  fireEvent.click(ui.getByRole("button", { name: "Reload" }));
  await waitFor(() => assert.equal(ui.queryByRole("checkbox", { name: "Select video-0 for restore" }), null));
  const history = await ui.findByRole("list", { name: "Playlist exclusion history" });
  await waitFor(() => {
    assert.match(history.textContent ?? "", /video-0.*Restored.*earlier-video.*Restored/);
    assert.equal(ui.queryByText("Automatic download blocked"), null);
  });
});
