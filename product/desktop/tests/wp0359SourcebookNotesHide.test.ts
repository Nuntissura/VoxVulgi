import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import test, { afterEach, beforeEach } from "node:test";
import { createElement } from "react";
import { JSDOM } from "jsdom";

// WP-0359 MT-03: notes under the item, the caption mark, Hide everywhere, the Hidden view and Show again,
// against a fake sourcebook_invoke that keeps note revisions and hidden flags like the store does.
registerHooks({ load(url, context, next) { return url.endsWith(".css") ? { format: "module", source: "", shortCircuit: true } : next(url, context); } });
const dom = new JSDOM("<!doctype html><html><body></body></html>", { url: "http://localhost", pretendToBeVisual: true });
for (const [name, value] of Object.entries({ window: dom.window, document: dom.window.document, navigator: dom.window.navigator, HTMLElement: dom.window.HTMLElement })) Object.defineProperty(globalThis, name, { configurable: true, value });
dom.window.HTMLElement.prototype.scrollTo = () => {};
dom.window.confirm = () => { throw new Error("Hide everywhere must not ask for confirmation"); };

const noon = new Date(2026, 10, 29, 12).getTime();
const items = [
  { id: "item-a", title: "Fan sign", media_path: "D:\\m\\a.jpg", width: 1080, height: 1350, created_at_ms: noon },
  { id: "item-b", title: "Stage clip", media_path: "D:\\m\\b.mkv", width: 1920, height: 1080, created_at_ms: noon - 1000 },
  { id: "item-c", title: "Airport", media_path: "D:\\m\\c.jpg", width: 800, height: 1000, created_at_ms: noon - 2000 },
].map((item) => ({ ...item, duration_ms: null, canonical_service: null, source_uri: item.media_path, source_type: "local", container: null, video_codec: null, audio_codec: null, thumbnail_path: null, file_status: "available" }));

type Failure = { code: string; message: string; retry_after_ms?: number };
const notes = new Map<string, { text: string; rev: number }>();
const hidden = new Set<string>();
const failures: Record<string, Failure[]> = {};
let holdNote: Promise<void> | null = null;
let holdRows: Promise<void> | null = null;
const gone = new Set<string>();
const gonePage = new Set<string>();
const calls: Array<{ command: string; input: Record<string, unknown>; operationId: string | null; requestId: string }> = [];
const writes = (command: string) => calls.filter((call) => call.command === command);

function sourcebook(command: string, input: Record<string, unknown>) {
  const queued = failures[command]?.shift();
  if (queued) throw queued;
  const view = input.view;
  const inView = () => items.filter((item) => !gonePage.has(item.id)).filter((item) => view === "hidden" ? hidden.has(item.id) : !hidden.has(item.id))
    .filter((item) => view === "pictures" ? item.media_path.endsWith(".jpg") : view === "videos" ? item.media_path.endsWith(".mkv") : view === "favourites" ? (input.favourite_ids as string[]).includes(item.id) : true);
  switch (command) {
    case "sourcebook.gallery.page": {
      const rows = inView();
      const cursor = input.cursor as { item_id: string } | null;
      const start = cursor ? rows.findIndex((item) => item.id === cursor.item_id) + 1 : 0;
      const page = rows.slice(start, start + (input.limit as number));
      const lean = (item: Record<string, unknown>) => ({ id: item.id, created_at_ms: item.created_at_ms, media_path: item.media_path, width: item.width, height: item.height, video_codec: item.video_codec, audio_codec: item.audio_codec, title: item.title, duration_ms: item.duration_ms, source_type: item.source_type, source_uri: item.source_uri, container: item.container, thumbnail_path: item.thumbnail_path, file_status: item.file_status, kind: String(item.media_path).endsWith(".mkv") ? "video" : "image", sb_full: false });
      return {
        rows: page.map((item) => ({ ...lean(item), sb_hidden: hidden.has(item.id), sb_has_note: (notes.get(item.id)?.text ?? "") !== "" })),
        next_cursor: start + page.length < rows.length ? { created_at_ms: page.at(-1)!.created_at_ms, item_id: page.at(-1)!.id } : null,
        plan: view === "hidden" ? "hidden_index" : "index_walk", chunks: 1, scanned: page.length, elapsed_ms: 1,
      };
    }
    case "sourcebook.gallery.count": return { total: inView().length, exact: true, elapsed_ms: 1 };
    case "sourcebook.gallery.rows": {
      const ids = input.item_ids as string[];
      const found = ids.filter((id) => !gone.has(id) && items.some((item) => item.id === id));
      return {
        rows: found.map((id) => ({ ...items.find((item) => item.id === id)!, canonical_service: "instagram", sb_hidden: hidden.has(id), sb_has_note: (notes.get(id)?.text ?? "") !== "", sb_full: true })),
        missing: ids.filter((id) => !found.includes(id)).map((id) => { gonePage.add(id); return id; }),
        elapsed_ms: 1,
      };
    }
    case "sourcebook.item.get": {
      const note = notes.get(input.item_id as string);
      return { item_id: input.item_id, note: note ? { ...note, updated_at_ms: noon } : null, hidden_everywhere: hidden.has(input.item_id as string), item_rev: 1 };
    }
    case "sourcebook.note.set": {
      const itemId = input.item_id as string;
      const current = notes.get(itemId)?.rev ?? 0;
      if (input.expected_rev !== current) throw { code: "REV_CONFLICT", message: `The note changed elsewhere (now revision ${current}); reload it.` };
      notes.set(itemId, { text: input.text as string, rev: current + 1 });
      return { item_id: itemId, rev: current + 1, saved_at_ms: Date.now(), journal_seq: calls.length };
    }
    case "sourcebook.item.hidden.set": {
      const changed: string[] = [];
      const unchanged: string[] = [];
      for (const id of input.item_ids as string[]) {
        if (hidden.has(id) === input.hidden) { unchanged.push(id); continue; }
        if (input.hidden) hidden.add(id); else hidden.delete(id);
        changed.push(id);
      }
      return { changed, unchanged, journal_seqs: changed.length ? [1, changed.length] : null, retries: 0 };
    }
    default: throw new Error(`unexpected sourcebook command ${command}`);
  }
}

let revision = 1;
const values: Record<string, string> = { "voxvulgi.v1.library.favorites": "[]" };
const snapshot = () => ({ schema_version: 1, revision, values: { ...values }, migration: { status: "isolated_new", origin: "isolated", legacy_key_count: 0 } });
Object.assign(dom.window, {
  fetch: async () => ({ status: 404, blob: async () => new Blob([]) }),
  __TAURI_INTERNALS__: {
    convertFileSrc: (path: string, protocol: string) => `http://${protocol}.localhost/${encodeURIComponent(path)}`,
    transformCallback: () => 1,
    invoke: async (command: string, args: Record<string, unknown>) => {
      switch (command) {
        case "plugin:event|listen": return 1;
        case "desktop_ui_preferences_snapshot": return snapshot();
        case "desktop_ui_preferences_set": {
          const key = args.key as string;
          if (args.value === null) delete values[key]; else values[key] = args.value as string;
          revision += 1;
          return { persisted: true, notification_delivered: false, key, value: args.value, revision, snapshot: snapshot() };
        }
        case "sourcebook_invoke": {
          const call = { command: args.command as string, input: args.input as Record<string, unknown>, operationId: (args.operationId as string | null) ?? null, requestId: args.requestId as string };
          calls.push(call);
          if (call.command === "sourcebook.note.set" && holdNote) await holdNote;
          if (call.command === "sourcebook.gallery.rows" && holdRows) await holdRows;
          return sourcebook(call.command, call.input);
        }
        case "media_asset_allow": return args.path;
        default: throw new Error(`unexpected command ${command}`);
      }
    },
  },
});

const { cleanup, fireEvent, render, waitFor, within } = await import("@testing-library/react");
const { hydrateUiPreferences } = await import("../src/lib/persist.ts");
await hydrateUiPreferences();
const { SourcebookPage } = await import("../src/features/sourcebook/SourcebookPage.tsx");
const { AGENT_ACTION_ID_PATTERN } = await import("../src/features/sourcebook/galleryModel.ts");
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;

beforeEach(() => {
  notes.clear();
  hidden.clear();
  calls.length = 0;
  holdNote = null;
  holdRows = null;
  gone.clear();
  gonePage.clear();
  for (const key of Object.keys(failures)) delete failures[key];
});
afterEach(cleanup);

async function renderPage(t: { mock: { getter: (object: object, name: string, get: () => number) => unknown } }) {
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 600);
  t.mock.getter(dom.window.Element.prototype, "clientWidth", () => 900);
  const ui = render(createElement(SourcebookPage, { visible: true }));
  fireEvent.click(ui.getByRole("tab", { name: "Gallery" })); // WP-0362: the page opens on Calendar
  await ui.findByRole("button", { name: "Open picture 1: Fan sign" });
  return ui;
}

async function openViewer(ui: Awaited<ReturnType<typeof renderPage>>, name: string) {
  fireEvent.click(ui.getByRole("button", { name }));
  const viewer = within(ui.getByRole("dialog", { name: "Viewer" }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-viewer-note-box").getAttribute("data-note-state"), "ready"));
  return viewer;
}

const noteState = (ui: Awaited<ReturnType<typeof renderPage>>) => ui.getByTestId("sb-viewer-note-state").textContent;
const tileOf = (ui: Awaited<ReturnType<typeof renderPage>>, name: string) => ui.getByRole("button", { name }).closest("figure")!;

test("a note saves once after a 1 s pause, shows Saving… until the receipt and Saved after; the tile gains the pencil mark without a reload", async (t) => {
  const ui = await renderPage(t);
  const viewer = await openViewer(ui, "Open picture 1: Fan sign");
  const field = viewer.getByRole("textbox", { name: "Note" });
  assert.equal(field.getAttribute("data-agent-action-id"), "sb-viewer-note");
  assert.equal(field.getAttribute("data-agent-effect-class"), "reversible_state_change");
  assert.equal(field.getAttribute("data-agent-input-kind"), "text");
  let release!: () => void;
  holdNote = new Promise((resolve) => { release = resolve; });
  fireEvent.change(field, { target: { value: "Front row, signed the album." } });
  assert.equal(writes("sourcebook.note.set").length, 0, "nothing saves before the pause");
  await waitFor(() => assert.equal(noteState(ui), "Saving…"), { timeout: 2500 });
  assert.equal(viewer.queryByText("Saved"), null);
  const [save] = writes("sourcebook.note.set");
  assert.deepEqual(save.input, { item_id: "item-a", text: "Front row, signed the album.", expected_rev: 0 });
  assert.match(save.operationId ?? "", UUID);
  const pagesBefore = writes("sourcebook.gallery.page").length;
  release();
  await waitFor(() => assert.equal(noteState(ui), "Saved"));
  assert.equal(writes("sourcebook.note.set").length, 1);
  fireEvent.keyDown(dom.window, { key: "Escape" });
  const tile = tileOf(ui, "Open picture 1: Fan sign");
  await waitFor(() => assert.equal(tile.getAttribute("data-has-note"), "true"));
  assert.equal(within(tile).getByLabelText("Has a note").className, "sb-tile-note");
  assert.equal(writes("sourcebook.gallery.page").length, pagesBefore, "the mark appears without reloading the page");
  assert.equal(writes("sourcebook.note.set").length, 1, "closing with nothing new to save saves nothing");
});

test("Save (after blur), moving to the next item and closing the viewer each save once", async (t) => {
  const ui = await renderPage(t);
  const viewer = await openViewer(ui, "Open picture 1: Fan sign");
  const field = viewer.getByRole("textbox", { name: "Note" });
  fireEvent.change(field, { target: { value: "A" } });
  fireEvent.blur(field);
  fireEvent.click(viewer.getByRole("button", { name: "Save" }));
  await waitFor(() => assert.equal(noteState(ui), "Saved"));
  assert.deepEqual(writes("sourcebook.note.set").map((call) => call.input.text), ["A"]);

  fireEvent.change(viewer.getByRole("textbox", { name: "Note" }), { target: { value: "B" } });
  fireEvent.click(viewer.getByRole("button", { name: "Next" }));
  await waitFor(() => assert.equal(notes.get("item-a")?.text, "B"));
  await waitFor(() => assert.equal(ui.getByTestId("sb-viewer-note-box").getAttribute("data-note-state"), "ready"));
  assert.deepEqual(writes("sourcebook.note.set").map((call) => [call.input.item_id, call.input.text, call.input.expected_rev]), [["item-a", "A", 0], ["item-a", "B", 1]]);

  fireEvent.change(viewer.getByRole("textbox", { name: "Note" }), { target: { value: "C" } });
  fireEvent.keyDown(dom.window, { key: "Escape" });
  assert.equal(ui.queryByRole("dialog"), null);
  await waitFor(() => assert.equal(notes.get("item-b")?.text, "C"));
  assert.equal(writes("sourcebook.note.set").length, 3, "each trigger saved once");
  await waitFor(() => assert.equal(tileOf(ui, "Open video 2: Stage clip").getAttribute("data-has-note"), "true"));
});

test("Undo saves the previous text; a stale revision shows Changed elsewhere with Reload and keeps the typed text", async (t) => {
  notes.set("item-a", { text: "old", rev: 1 });
  const ui = await renderPage(t);
  const viewer = await openViewer(ui, "Open picture 1: Fan sign");
  assert.equal((viewer.getByRole("textbox", { name: "Note" }) as HTMLTextAreaElement).value, "old");
  assert.equal(viewer.queryByRole("button", { name: "Undo" }), null, "Undo appears only after a save");
  fireEvent.change(viewer.getByRole("textbox", { name: "Note" }), { target: { value: "mine" } });
  fireEvent.click(viewer.getByRole("button", { name: "Save" }));
  await waitFor(() => assert.equal(noteState(ui), "Saved"));
  const undo = viewer.getByRole("button", { name: "Undo" });
  assert.equal(undo.getAttribute("data-agent-action-id"), "sb-viewer-note-undo");
  fireEvent.click(undo);
  await waitFor(() => assert.equal(notes.get("item-a")?.text, "old"));
  await waitFor(() => assert.equal(noteState(ui), "Saved"));
  assert.equal((viewer.getByRole("textbox", { name: "Note" }) as HTMLTextAreaElement).value, "old");
  assert.deepEqual(writes("sourcebook.note.set").map((call) => [call.input.text, call.input.expected_rev]), [["mine", 1], ["old", 2]]);

  notes.set("item-a", { text: "written by an agent", rev: 9 });
  fireEvent.change(viewer.getByRole("textbox", { name: "Note" }), { target: { value: "my newer text" } });
  fireEvent.click(viewer.getByRole("button", { name: "Save" }));
  await waitFor(() => assert.equal(noteState(ui), "Changed elsewhere"));
  assert.equal((viewer.getByRole("textbox", { name: "Note" }) as HTMLTextAreaElement).value, "my newer text");
  assert.equal(notes.get("item-a")?.text, "written by an agent", "nothing overwritten");
  const reload = viewer.getByRole("button", { name: "Reload" });
  assert.equal(reload.getAttribute("data-agent-action-id"), "sb-viewer-note-reload");
  fireEvent.click(reload);
  await waitFor(() => assert.equal((viewer.getByRole("textbox", { name: "Note" }) as HTMLTextAreaElement).value, "written by an agent"));
  assert.equal(viewer.queryByRole("button", { name: "Reload" }), null);
  fireEvent.keyDown(dom.window, { key: "Escape" });
  assert.equal(writes("sourcebook.note.set").length, 3, "the conflicted save was not retried by closing");
});

test("BUSY is sent again with the same operation id; other errors show their plain message and keep the text", async (t) => {
  const ui = await renderPage(t);
  const viewer = await openViewer(ui, "Open picture 1: Fan sign");
  failures["sourcebook.note.set"] = [{ code: "BUSY", message: "Other saves are waiting; try again in a moment.", retry_after_ms: 5 }];
  fireEvent.change(viewer.getByRole("textbox", { name: "Note" }), { target: { value: "busy once" } });
  fireEvent.click(viewer.getByRole("button", { name: "Save" }));
  await waitFor(() => assert.equal(noteState(ui), "Saved"));
  const tries = writes("sourcebook.note.set");
  assert.equal(tries.length, 2);
  assert.equal(tries[0].operationId, tries[1].operationId, "the retry reuses the operation id");

  failures["sourcebook.note.set"] = [{ code: "JOURNAL_FAILED", message: "The safety copy could not be written, so nothing was saved." }];
  fireEvent.change(viewer.getByRole("textbox", { name: "Note" }), { target: { value: "not stored" } });
  fireEvent.click(viewer.getByRole("button", { name: "Save" }));
  await waitFor(() => assert.equal(viewer.getByRole("alert").textContent, "The safety copy could not be written, so nothing was saved."));
  assert.equal((viewer.getByRole("textbox", { name: "Note" }) as HTMLTextAreaElement).value, "not stored");
  assert.equal(notes.get("item-a")?.text, "busy once");
  fireEvent.click(viewer.getByRole("button", { name: "Save" }));
  await waitFor(() => assert.equal(noteState(ui), "Saved"));
  assert.equal(notes.get("item-a")?.text, "not stored", "Save tries again after a failure");
  fireEvent.keyDown(dom.window, { key: "Escape" });
});

test("Hide everywhere hides at once with Undo; the item leaves All, shows in Hidden, and Show again brings it back", async (t) => {
  const ui = await renderPage(t);
  const viewer = await openViewer(ui, "Open picture 1: Fan sign");
  const hide = viewer.getByRole("button", { name: "Hide everywhere" });
  assert.equal(hide.getAttribute("data-agent-action-id"), "sb-viewer-hide");
  fireEvent.click(hide);
  await waitFor(() => assert.equal(ui.getByTestId("sb-viewer-hide-state").textContent, "Hidden everywhere. Undo"));
  const [first] = writes("sourcebook.item.hidden.set");
  assert.deepEqual(first.input, { item_ids: ["item-a"], hidden: true });
  assert.match(first.operationId ?? "", UUID);
  await waitFor(() => assert.equal(ui.getByTestId("sb-viewer-position").textContent, "1 / 2"));
  await waitFor(() => assert.equal(ui.container.ownerDocument.querySelector(".sb-viewer-title")?.textContent, "Stage clip"));
  assert.equal(ui.getByTestId("sb-viewer-hide-state").textContent, "Hidden everywhere. Undo", "the Undo stays after the item left the view");

  fireEvent.click(within(ui.getByTestId("sb-viewer-hide-state")).getByRole("button", { name: "Undo" }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-viewer-position").textContent, "1 / 3"));
  assert.deepEqual(writes("sourcebook.item.hidden.set").at(-1)!.input, { item_ids: ["item-a"], hidden: false });
  assert.equal(writes("sourcebook.item.hidden.set").at(-1)!.input.hidden, false);
  await waitFor(() => assert.equal(ui.container.ownerDocument.querySelector(".sb-viewer-title")?.textContent, "Fan sign"));

  fireEvent.click(viewer.getByRole("button", { name: "Hide everywhere" }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-viewer-position").textContent, "1 / 2"));
  fireEvent.keyDown(dom.window, { key: "Escape" });
  await waitFor(() => assert.equal(ui.getByTestId("sb-gallery-count").textContent, "2 items"));
  assert.equal(ui.queryByRole("button", { name: "Open picture 1: Fan sign" }), null);

  const kinds = within(ui.getByRole("group", { name: "Kind" }));
  const hiddenKind = kinds.getByRole("button", { name: "Hidden" });
  assert.equal(hiddenKind.getAttribute("data-agent-action-id"), "sb-gallery-kind-hidden");
  fireEvent.click(hiddenKind);
  await waitFor(() => assert.equal(ui.getByTestId("sb-gallery-count").textContent, "1 item"));
  const hiddenView = await openViewer(ui, "Open picture 1: Fan sign");
  assert.equal(hiddenView.queryByRole("button", { name: "Hide everywhere" }), null);
  const showAgain = hiddenView.getByRole("button", { name: "Show again" });
  assert.equal(showAgain.getAttribute("data-agent-action-id"), "sb-viewer-unhide");
  fireEvent.click(showAgain);
  await waitFor(() => assert.equal(ui.getByTestId("sb-viewer-position").textContent, "0 / 0"));
  assert.equal(ui.getByTestId("sb-viewer-hide-state").textContent, "Shown again");
  assert.equal(hidden.size, 0);
  fireEvent.keyDown(dom.window, { key: "Escape" });
  fireEvent.click(kinds.getByRole("button", { name: "All" }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-gallery-count").textContent, "3 items"));
  assert.ok(writes("sourcebook.gallery.page").every((call) => /^sb-sourcebook\.gallery\.page-(all|hidden)-\d+-\d+$/.test(call.requestId)));
});

test("a stored note marks its tile also with captions off; every new control is declared for agents", async (t) => {
  notes.set("item-c", { text: "kept", rev: 1 });
  const ui = await renderPage(t);
  const tile = tileOf(ui, "Open picture 3: Airport");
  await waitFor(() => assert.equal(tile.getAttribute("data-has-note"), "true"));
  assert.ok(within(tile).getByLabelText("Has a note"));
  assert.equal(tileOf(ui, "Open picture 1: Fan sign").hasAttribute("data-has-note"), false);
  fireEvent.click(ui.getByRole("checkbox", { name: "Captions" }));
  assert.equal(tileOf(ui, "Open picture 3: Airport").getAttribute("data-has-note"), "true");
  assert.equal(ui.container.querySelectorAll(".sb-tile-note").length, 0);
  fireEvent.click(ui.getByRole("checkbox", { name: "Captions" }));

  const viewer = await openViewer(ui, "Open picture 3: Airport");
  assert.equal((viewer.getByRole("textbox", { name: "Note" }) as HTMLTextAreaElement).value, "kept");
  const root = ui.getByTestId("sb-viewer");
  const undeclared = [...root.querySelectorAll("button, input, select, textarea")].filter((element) =>
    !element.getAttribute("data-agent-action-id") || !element.getAttribute("data-agent-effect-class") ||
    (["INPUT", "TEXTAREA"].includes(element.tagName) && (element as HTMLInputElement).type !== "checkbox" && !element.getAttribute("data-agent-input-kind")));
  assert.deepEqual(undeclared.map((element) => element.textContent), []);
  for (const element of root.querySelectorAll("[data-agent-action-id]")) assert.match(element.getAttribute("data-agent-action-id")!, AGENT_ACTION_ID_PATTERN);
  for (const id of ["sb-viewer-note", "sb-viewer-note-save", "sb-viewer-hide"]) assert.ok(root.querySelector(`[data-agent-action-id="${id}"]`), id);
  assert.ok(ui.getByTestId("sb-viewer-note-box").classList.contains("sb-note-ready"));
  fireEvent.click(viewer.getByRole("button", { name: "Help for the viewer" }));
  const help = ui.getAllByRole("region", { name: "Help: Sourcebook gallery" }).at(-1)!;
  assert.match(help.textContent ?? "", /Hide everywhere/);
  assert.match(help.textContent ?? "", /Media Library page still shows hidden items/);
  fireEvent.keyDown(dom.window, { key: "Escape" });
});

test("tiles show lean rows at once and take the full row when it arrives; the viewer waits for the full row; a gone item leaves the view", async (t) => {
  let release!: () => void;
  holdRows = new Promise((resolve) => { release = resolve; });
  const ui = await renderPage(t);
  const [firstPage] = writes("sourcebook.gallery.page");
  assert.equal(firstPage.input.limit, 48, "a small first page");
  const caption = () => tileOf(ui, "Open picture 1: Fan sign").querySelector(".sb-caption-line")!.textContent;
  assert.equal(caption(), "29 Nov 2026", "a lean row shows the date alone, no guessed source");
  await waitFor(() => assert.ok(writes("sourcebook.gallery.rows").length >= 1));
  assert.ok((writes("sourcebook.gallery.rows")[0].input.item_ids as string[]).includes("item-a"), "tiles in view ask for their full rows");
  assert.ok(writes("sourcebook.gallery.rows").every((call) => (call.input.item_ids as string[]).length <= 24 && call.input.query === null));

  fireEvent.click(ui.getByRole("button", { name: "Open picture 1: Fan sign" }));
  assert.equal(ui.getByTestId("sb-viewer-facts").getAttribute("data-full-row"), "false");
  assert.equal(ui.getByTestId("sb-viewer-facts").querySelectorAll("dt").length, 0, "no facts from a lean row");
  assert.equal(ui.getByTestId("sb-viewer-details-wait").textContent, "Loading details…");
  release();
  await waitFor(() => assert.equal(ui.getByTestId("sb-viewer-facts").getAttribute("data-full-row"), "true"));
  assert.match(ui.getByTestId("sb-viewer-facts").textContent ?? "", /Instagram/);
  assert.equal(ui.queryByTestId("sb-viewer-details-wait"), null);
  fireEvent.keyDown(dom.window, { key: "Escape" });
  await waitFor(() => assert.equal(caption(), "Instagram · 29 Nov 2026"));
  const asked = writes("sourcebook.gallery.rows").flatMap((call) => call.input.item_ids as string[]);
  assert.deepEqual([...new Set(asked)].sort(), ["item-a", "item-b", "item-c"]);
  assert.equal(new Set(asked).size, asked.length, "each full row is asked once");
  assert.ok(tileOf(ui, "Open picture 1: Fan sign").classList.contains("sb-tile"));

  gone.add("item-c");
  fireEvent.click(within(ui.getByRole("group", { name: "Kind" })).getByRole("button", { name: "Pictures" }));
  const pagesBefore = writes("sourcebook.gallery.page").length;
  // The count and the grid change in separate renders, so wait for both. Compare presence, not the node:
  // a failing assert.equal on a DOM node makes Node 24 inspect the whole React tree (depth 1000) and run out of memory.
  await waitFor(() => {
    assert.equal(ui.getByTestId("sb-gallery-count").textContent, "1 item");
    assert.equal(ui.queryByRole("button", { name: /Airport/ }) === null, true, "the gone item left the view");
  });
  assert.ok(writes("sourcebook.gallery.page").length >= pagesBefore + 2, "the view was read again after the gone report");
});
