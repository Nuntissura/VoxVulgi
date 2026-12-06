import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import test, { afterEach } from "node:test";
import { createElement } from "react";
import { JSDOM } from "jsdom";

registerHooks({ load(url, context, next) { return url.endsWith(".css") ? { format: "module", source: "", shortCircuit: true } : next(url, context); } });
const dom = new JSDOM("<!doctype html><html><body></body></html>", { url: "http://localhost", pretendToBeVisual: true });
for (const [name, value] of Object.entries({ window: dom.window, document: dom.window.document, navigator: dom.window.navigator, HTMLElement: dom.window.HTMLElement })) Object.defineProperty(globalThis, name, { configurable: true, value });
dom.window.HTMLElement.prototype.scrollTo = () => {};

const FAVOURITES = "voxvulgi.v1.library.favorites";
const noon = new Date(2026, 10, 29, 12).getTime();
const items = [
  { id: "item-a", title: "Fan sign", media_path: "D:\\m\\a.jpg", width: 1080, height: 1350, duration_ms: null, canonical_service: "instagram", source_uri: "https://www.instagram.com/p/a/" },
  { id: "item-b", title: "Stage clip", media_path: "D:\\m\\b.mkv", width: 1920, height: 1080, duration_ms: 192_000, canonical_service: "youtube", source_uri: "https://www.youtube.com/watch?v=b" },
  { id: "item-c", title: "Airport", media_path: "D:\\m\\c.jpg", width: 800, height: 1000, duration_ms: null, canonical_service: null, source_uri: "D:\\m\\c.jpg" },
].map((item) => ({ ...item, created_at_ms: noon, source_type: "url", container: null, video_codec: null, audio_codec: null, thumbnail_path: null, file_status: "available" }));

let revision = 1;
const values: Record<string, string> = { [FAVOURITES]: "[]" };
const snapshot = () => ({ schema_version: 1, revision, values: { ...values }, migration: { status: "isolated_new", origin: "isolated", legacy_key_count: 0 } });
let holdFavouriteWrite: Promise<void> | null = null;
let failFavouriteWrite: string | null = null;
const requests: Array<{ command: string; args: Record<string, unknown> }> = [];
Object.assign(dom.window, {
  fetch: async () => ({ status: 404, blob: async () => new Blob([]) }),
  __TAURI_INTERNALS__: {
    convertFileSrc: (path: string, protocol: string) => `http://${protocol}.localhost/${encodeURIComponent(path)}`,
    transformCallback: () => 1,
    invoke: async (command: string, args: Record<string, unknown>) => {
      requests.push({ command, args });
      switch (command) {
        case "plugin:event|listen": return 1;
        case "desktop_ui_preferences_snapshot": return snapshot();
        case "desktop_ui_preferences_set": {
          const key = args.key as string;
          if (key === FAVOURITES) {
            if (holdFavouriteWrite) await holdFavouriteWrite;
            if (failFavouriteWrite) throw failFavouriteWrite;
          }
          const expected = args.expected as { value: string | null } | undefined;
          if (expected && (values[key] ?? null) !== expected.value) throw "UI preference compare-and-set mismatch";
          if (args.value === null) delete values[key]; else values[key] = args.value as string;
          revision += 1;
          return { persisted: true, notification_delivered: false, key, value: args.value, revision, snapshot: snapshot() };
        }
        // WP-0359: the gallery reads lean rows through sourcebook_invoke (gallery.page, gallery.count), full rows through
        // gallery.rows (lead decision d1-cold-first-screen); the viewer reads the note.
        case "sourcebook_invoke": {
          const input = args.input as Record<string, unknown>;
          const view = input.view;
          const matching = () => items.filter((item) => view === "pictures" ? item.media_path.endsWith(".jpg") : view === "videos" ? item.media_path.endsWith(".mkv") : view === "favourites" ? (input.favourite_ids as string[]).includes(item.id) : view === "hidden" ? false : true);
          if (args.command === "sourcebook.gallery.page") {
            const rows = matching();
            const cursor = input.cursor as { item_id: string } | null;
            const start = cursor ? rows.findIndex((item) => item.id === cursor.item_id) + 1 : 0;
            const page = rows.slice(start, start + (input.limit as number));
            const next = start + page.length < rows.length ? { created_at_ms: page.at(-1)!.created_at_ms, item_id: page.at(-1)!.id } : null;
            const lean = (item: Record<string, unknown>) => ({ id: item.id, created_at_ms: item.created_at_ms, media_path: item.media_path, width: item.width, height: item.height, video_codec: item.video_codec, audio_codec: item.audio_codec, title: item.title, duration_ms: item.duration_ms, source_type: item.source_type, source_uri: item.source_uri, container: item.container, thumbnail_path: item.thumbnail_path, file_status: item.file_status, kind: String(item.media_path).endsWith(".mkv") ? "video" : "image", sb_full: false });
            return { rows: page.map((item) => ({ ...lean(item), sb_hidden: false, sb_has_note: false })), next_cursor: next, plan: "index_walk", chunks: 1, scanned: page.length, elapsed_ms: 1 };
          }
          if (args.command === "sourcebook.gallery.rows") {
            const ids = input.item_ids as string[];
            return { rows: ids.map((id) => ({ ...items.find((item) => item.id === id)!, sb_hidden: false, sb_has_note: false, sb_full: true })), missing: [], elapsed_ms: 1 };
          }
          if (args.command === "sourcebook.gallery.count") return { total: matching().length, exact: true, elapsed_ms: 1 };
          if (args.command === "sourcebook.item.get") return { item_id: input.item_id, note: null, hidden_everywhere: false, item_rev: 0 };
          throw new Error(`unexpected sourcebook command ${String(args.command)}`);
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
afterEach(cleanup);

async function renderPage(t: { mock: { getter: (object: object, name: string, get: () => number) => unknown } }) {
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 600);
  t.mock.getter(dom.window.Element.prototype, "clientWidth", () => 900);
  const ui = render(createElement(SourcebookPage, { visible: true }));
  fireEvent.click(ui.getByRole("tab", { name: "Gallery" })); // WP-0362: the page opens on Calendar
  await ui.findByRole("button", { name: "Open picture 1: Fan sign" });
  return ui;
}

function undeclaredControls(root: ParentNode) {
  return [...root.querySelectorAll("button, input, select")].filter((element) =>
    !element.getAttribute("data-agent-action-id") || !element.getAttribute("data-agent-effect-class") ||
    (element.tagName === "INPUT" && (element as HTMLInputElement).type !== "checkbox" && !element.getAttribute("data-agent-input-kind")));
}

test("the page shows one Gallery tab, packet-1 controls only, all declared for agents", async (t) => {
  const ui = await renderPage(t);
  assert.ok(ui.getByTestId("sb-page-gallery"));
  assert.deepEqual(ui.getAllByRole("tab").map((tab) => tab.textContent), ["Calendar", "Gallery", "Subjects", "Brought in"]);
  const names = ui.getAllByRole("button").map((button) => button.textContent ?? "").filter((name) => !["Tag ▾", "Album ▾"].includes(name));
  for (const forbidden of [/^New$/, /Calendar/, /Subjects/, /Undo/, /Hide/, /Tag/, /Note/, /Album/, /Clear selection/]) {
    assert.ok(!names.some((name) => forbidden.test(name)), `no ${forbidden} control`);
  }
  assert.equal(ui.container.querySelectorAll("select").length, 0, "no person, event, when, where, tag or album filter");
  assert.deepEqual(undeclaredControls(ui.container), []);
  assert.equal(ui.getByTestId("sb-gallery-count").textContent, "3 items");
  const grid = ui.getByTestId("sb-gallery-grid");
  assert.equal(grid.getAttribute("aria-label"), "Pictures and videos");
  assert.equal(grid.getAttribute("data-agent-scroll-region"), "true");
  assert.ok(grid.hasAttribute("data-tiles-settled"));
  assert.equal(within(ui.getByRole("button", { name: "Open video 2: Stage clip" })).getByText("3:12").className, "sb-len");
  await waitFor(() => assert.equal(ui.container.querySelectorAll(".sb-no-preview").length, 3), { timeout: 2000 });
  assert.equal(ui.container.querySelectorAll(".sb-video").length, 0, "no play mark over a No preview box");
  assert.equal(within(ui.getByRole("button", { name: "Open video 2: Stage clip" })).getByText("3:12").className, "sb-len", "the length stays");
});

test("kind buttons are exclusive and send the media type; captions switch hides captions", async (t) => {
  const ui = await renderPage(t);
  const kinds = within(ui.getByRole("group", { name: "Kind" }));
  assert.equal(kinds.getByRole("button", { name: "All" }).getAttribute("aria-pressed"), "true");
  fireEvent.click(kinds.getByRole("button", { name: "Pictures" }));
  assert.equal(kinds.getByRole("button", { name: "Pictures" }).getAttribute("aria-pressed"), "true");
  assert.equal(kinds.getByRole("button", { name: "All" }).getAttribute("aria-pressed"), "false");
  await waitFor(() => assert.equal(ui.getByTestId("sb-gallery-count").textContent, "2 items"));
  const last = requests.filter((request) => request.command === "sourcebook_invoke" && request.args.command === "sourcebook.gallery.page").at(-1)!;
  assert.deepEqual({ ...(last.args.input as object) }, { view: "pictures", cursor: null, limit: 48, favourite_ids: [], query: null, tag_ids: [], album_id: null, subject_id: null, source_key: null });
  assert.match(String(last.args.requestId), /^sb-sourcebook\.gallery\.page-pictures-\d+-\d+$/);
  assert.ok(ui.container.querySelectorAll("figcaption").length > 0);
  await waitFor(() => assert.match(ui.container.querySelector("figcaption")!.textContent ?? "", /Instagram · 29 Nov 2026/));
  fireEvent.click(ui.getByRole("checkbox", { name: "Captions" }));
  assert.equal(ui.container.querySelectorAll("figcaption").length, 0);
  await waitFor(() => assert.equal(values["voxvulgi.v1.sourcebook.gallery.captions"], "0"));
  fireEvent.click(ui.getByRole("checkbox", { name: "Captions" }));
});

test("a tile opens the viewer; previous, next, keys and Esc move and close it", async (t) => {
  const ui = await renderPage(t);
  fireEvent.click(ui.getByRole("button", { name: "Open picture 1: Fan sign" }));
  const viewer = within(ui.getByRole("dialog", { name: "Viewer" }));
  assert.equal(ui.getByTestId("sb-viewer-position").textContent, "1 / 3");
  assert.equal(ui.getByTestId("sb-viewer").getAttribute("data-slideshow"), "off");
  assert.deepEqual([...ui.getByTestId("sb-viewer-facts").querySelectorAll("dt")].map((dt) => dt.textContent), ["Title", "Source", "Downloaded", "Size", "Kind"]);
  assert.ok(viewer.getByText("open the page it came from"));
  fireEvent.click(viewer.getByRole("button", { name: "Next" }));
  assert.equal(ui.getByTestId("sb-viewer-position").textContent, "2 / 3");
  const player = viewer.getByRole("button", { name: "Open in your player" });
  assert.equal(player.getAttribute("data-agent-action-id"), null);
  assert.equal(viewer.getByText("open the page it came from").getAttribute("data-agent-action-id"), null);
  assert.deepEqual(undeclaredControls(ui.getByTestId("sb-viewer")).map((element) => element.textContent), ["Open in your player"]);
  fireEvent.keyDown(dom.window, { key: "ArrowRight" });
  assert.equal(ui.getByTestId("sb-viewer-position").textContent, "3 / 3");
  fireEvent.keyDown(dom.window, { key: "ArrowLeft" });
  fireEvent.click(viewer.getByRole("button", { name: "Previous" }));
  assert.equal(ui.getByTestId("sb-viewer-position").textContent, "1 / 3");
  fireEvent.keyDown(dom.window, { key: "Escape" });
  assert.equal(ui.queryByRole("dialog"), null);
});

test("favourite shows Saving until the receipt, then Saved; a failed save keeps the star", async (t) => {
  const ui = await renderPage(t);
  fireEvent.click(ui.getByRole("button", { name: "Open picture 1: Fan sign" }));
  const viewer = within(ui.getByRole("dialog", { name: "Viewer" }));
  let release!: () => void;
  holdFavouriteWrite = new Promise((resolve) => { release = resolve; });
  fireEvent.click(viewer.getByRole("button", { name: "☆ Favourite" }));
  await waitFor(() => assert.ok(viewer.getByText("Saving…")));
  assert.equal(viewer.queryByText("Saved"), null);
  release();
  await waitFor(() => assert.ok(viewer.getByText("Saved")));
  holdFavouriteWrite = null;
  assert.equal(values[FAVOURITES], JSON.stringify(["item-a"]));
  assert.equal(viewer.getByRole("button", { name: "★ Favourite" }).getAttribute("aria-pressed"), "true");

  failFavouriteWrite = "disk full";
  fireEvent.click(viewer.getByRole("button", { name: "★ Favourite" }));
  await waitFor(() => assert.match(viewer.getByRole("alert").textContent ?? "", /disk full/));
  assert.equal(viewer.getByRole("button", { name: "★ Favourite" }).getAttribute("aria-pressed"), "true");
  assert.equal(values[FAVOURITES], JSON.stringify(["item-a"]));
  failFavouriteWrite = null;
  fireEvent.keyDown(dom.window, { key: "Escape" });
  await waitFor(() => assert.ok(within(ui.getByRole("button", { name: "Open picture 1: Fan sign" })).getByLabelText("Favourite")));
});

test("un-favouriting the only favourite in the Favourites kind shows an empty viewer and keeps the Saved line", async (t) => {
  const ui = await renderPage(t);
  fireEvent.click(ui.getByRole("button", { name: "Open picture 1: Fan sign" }));
  let viewer = within(ui.getByRole("dialog", { name: "Viewer" }));
  if (viewer.queryByRole("button", { name: "☆ Favourite" })) {
    fireEvent.click(viewer.getByRole("button", { name: "☆ Favourite" }));
    await waitFor(() => assert.ok(viewer.getByText("Saved")));
  }
  assert.equal(values[FAVOURITES], JSON.stringify(["item-a"]));
  fireEvent.keyDown(dom.window, { key: "Escape" });
  fireEvent.click(within(ui.getByRole("group", { name: "Kind" })).getByRole("button", { name: "Favourites" }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-gallery-count").textContent, "1 item"));
  fireEvent.click(await ui.findByRole("button", { name: "Open picture 1: Fan sign" }));
  viewer = within(ui.getByRole("dialog", { name: "Viewer" }));
  assert.equal(ui.getByTestId("sb-viewer-position").textContent, "1 / 1");
  fireEvent.click(viewer.getByRole("button", { name: "★ Favourite" }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-viewer-position").textContent, "0 / 0"));
  assert.equal(values[FAVOURITES], "[]");
  assert.equal(viewer.getByText("Saved. It is no longer in this view.").getAttribute("role"), "status");
  assert.ok(viewer.getByText("Nothing left to show in this view."));
  assert.equal(viewer.queryByText("Loading…"), null);
  assert.equal(ui.getByTestId("sb-viewer-position").getAttribute("aria-label"), "No items in this view");
  for (const name of ["Previous", "Next", "▶ Slideshow", "☆ Favourite"]) assert.equal((viewer.getByRole("button", { name }) as HTMLButtonElement).disabled, true, name);
  fireEvent.click(viewer.getByRole("button", { name: "Close viewer" }));
  assert.equal(ui.queryByRole("dialog"), null);
  fireEvent.click(within(ui.getByRole("group", { name: "Kind" })).getByRole("button", { name: "All" }));
});

test("the viewer renders into the app shell, outside the scrolling content, and its playback state is in the UI audit", async (t) => {
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 600);
  t.mock.getter(dom.window.Element.prototype, "clientWidth", () => 900);
  t.mock.method(dom.window.Element.prototype, "getClientRects", () => [{ x: 0, y: 0, width: 10, height: 10 }]);
  // VirtualCollection observes `.content`; jsdom has no ResizeObserver.
  Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: class { observe() {} unobserve() {} disconnect() {} } });
  // agentUiAudit.ts and the viewer's playback listener check element classes through these globals.
  const auditGlobals = ["Element", "HTMLInputElement", "HTMLSelectElement", "HTMLTextAreaElement", "HTMLButtonElement", "HTMLDetailsElement"] as const;
  for (const name of auditGlobals) Object.defineProperty(globalThis, name, { configurable: true, value: dom.window[name] });
  t.after(() => { for (const name of ["ResizeObserver", ...auditGlobals]) delete (globalThis as Record<string, unknown>)[name]; });
  const ui = render(createElement("div", { className: "app-shell" }, createElement("main", { className: "content" }, createElement(SourcebookPage, { visible: true }))));
  fireEvent.click(ui.getByRole("tab", { name: "Gallery" })); // WP-0362: the page opens on Calendar
  fireEvent.click(await ui.findByRole("button", { name: "Open picture 1: Fan sign" }));
  const dialog = ui.getByRole("dialog", { name: "Viewer" });
  assert.equal(dialog.parentElement?.className, "app-shell");
  assert.equal(dialog.closest(".content"), null);
  assert.equal(dialog.getAttribute("data-no-drag"), "true");
  const stage = ui.getByTestId("sb-viewer-stage");
  const { buildAgentUiAudit } = await import("../src/lib/agentUiAudit.ts");
  const audited = () => buildAgentUiAudit().elements.find((element) => element.test_id === "sb-viewer-stage");
  assert.match(audited()?.class_name ?? "", /\bsb-playback-loading\b/);
  const picture = await within(stage).findByAltText("File preview");
  fireEvent.load(picture);
  assert.equal(stage.getAttribute("data-playback-state"), "ready");
  assert.match(audited()?.class_name ?? "", /\bsb-viewer-stage sb-playback-ready\b/);
  fireEvent.keyDown(dom.window, { key: "Escape" });
});

test("the help button shows the manual topic in place", async (t) => {
  const ui = await renderPage(t);
  fireEvent.click(ui.getByRole("button", { name: "Help for this tab" }));
  const help = ui.getByRole("region", { name: "Help: Sourcebook gallery" });
  assert.match(help.textContent ?? "", /Sourcebook: gallery/);
  assert.match(help.textContent ?? "", /Sourcebook is the page between Media Library and Jobs\/Queue/);
  fireEvent.click(within(help).getByRole("button", { name: "Close help" }));
  assert.equal(ui.queryByRole("region", { name: "Help: Sourcebook gallery" }), null);
});
