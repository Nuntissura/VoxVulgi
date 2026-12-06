import assert from "node:assert/strict";
import test, { afterEach, beforeEach } from "node:test";
import { createElement } from "react";
import { UUID, createFake, installTauri, setupDom, undeclaredControls } from "./wp0360FakeSourcebook.ts";

// WP-0360 MT-04: the viewer's Tags and Albums rows (VV-0360-POLICY-004, 011), Move with its exact Undo only
// while an album filter is on and the slideshow in album order (POLICY-005, A09), tile chips and the
// accessible name (POLICY-006), and the note-only Find marker (POLICY-013, 027 e).
const dom = setupDom();
const fake = createFake();
installTauri(dom, fake);

const { cleanup, fireEvent, render, waitFor, within } = await import("@testing-library/react");
const { hydrateUiPreferences } = await import("../src/lib/persist.ts");
await hydrateUiPreferences();
const { SourcebookPage } = await import("../src/features/sourcebook/SourcebookPage.tsx");

let red = "";
let stage = "";
let best = "";
beforeEach(() => {
  fake.reset();
  red = fake.seed("tag", "red gown", ["item-001"]);
  stage = fake.seed("tag", "stage", ["item-001"]);
  fake.seed("tag", "fan sign", ["item-001"]);
  best = fake.seed("album", "best", ["item-005", "item-001", "item-003"]);
});
afterEach(cleanup);

type Ui = Awaited<ReturnType<typeof renderPage>>;
async function renderPage(t: { mock: { getter: (object: object, name: string, get: () => number) => unknown } }) {
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 600);
  t.mock.getter(dom.window.Element.prototype, "clientWidth", () => 900);
  const ui = render(createElement(SourcebookPage, { visible: true }));
  fireEvent.click(ui.getByRole("tab", { name: "Gallery" })); // WP-0362: the page opens on Calendar
  await ui.findByRole("button", { name: /^Open picture 1: Stage photo 1\b/ });
  return ui;
}
async function openViewer(ui: Ui, name: RegExp) {
  fireEvent.click(ui.getByRole("button", { name }));
  const viewer = within(ui.getByRole("dialog", { name: "Viewer" }));
  await waitFor(() => assert.equal((viewer.getByRole("combobox", { name: "Add tag" }) as HTMLInputElement).disabled, false));
  return viewer;
}
const chips = (ui: Ui, kind: "tag" | "album") => [...ui.getByTestId(`sb-viewer-${kind}-row`).querySelectorAll(".sb-chip")].map((chip) => chip.firstChild?.textContent);
const tagState = (ui: Ui) => ui.getByTestId("sb-viewer-tag-state");
const albumOrder = () => [...fake.links.entries()].filter(([key, link]) => key.startsWith(`${best}.`) && link.linked).sort((a, b) => (a[1].pos! < b[1].pos! ? -1 : 1)).map(([key]) => key.split(".")[1]);

test("tiles show up to two tag names and +N with captions on, and list every tag in their accessible name", async (t) => {
  const ui = await renderPage(t);
  const tile = await ui.findByRole("button", { name: "Open picture 2: Stage photo 2. Tags: fan sign, stage, red gown" });
  const figure = tile.closest("figure")!;
  await waitFor(() => assert.equal(within(figure).getByTestId("sb-tile-tags").textContent, "fan signstage+1"));
  assert.equal(ui.getByRole("button", { name: /^Open picture 1: Stage photo 1$/ }).closest("figure")!.querySelector("[data-testid=sb-tile-tags]"), null, "no chips without tags");
  fireEvent.click(ui.getByRole("checkbox", { name: "Captions" }));
  assert.equal(ui.container.querySelectorAll("[data-testid=sb-tile-tags]").length, 0, "no chips with captions off");
  assert.ok(ui.getByRole("button", { name: "Open picture 2: Stage photo 2. Tags: fan sign, stage, red gown" }), "the accessible name keeps the tags");
  fireEvent.click(ui.getByRole("checkbox", { name: "Captions" }));
});

test("the viewer's Tags and Albums rows show the item's links; Enter adds an existing tag by name (any case) or makes a new one; the tile follows", async (t) => {
  const ui = await renderPage(t);
  const viewer = await openViewer(ui, /^Open picture 2: Stage photo 2\b/);
  await waitFor(() => assert.deepEqual(chips(ui, "tag"), ["red gown", "stage", "fan sign"]));
  assert.deepEqual(chips(ui, "album"), ["best"]);
  assert.deepEqual([...ui.getByTestId("sb-viewer-facts").querySelectorAll("dt")].map((dt) => dt.textContent), ["Title", "Source", "Downloaded", "Size", "Kind"], "the facts list is unchanged");
  assert.deepEqual(undeclaredControls(ui.getByTestId("sb-viewer")).map((element) => element.textContent), []);
  const remove = viewer.getByRole("button", { name: "Remove tag red gown" });
  assert.equal(remove.getAttribute("data-agent-action-id"), `sb-viewer-tag-remove.${red}`);
  assert.equal(viewer.getByRole("button", { name: "Remove from album best" }).getAttribute("data-agent-action-id"), `sb-viewer-album-remove.${best}`);
  const field = viewer.getByRole("combobox", { name: "Add tag" });
  assert.equal(field.getAttribute("data-agent-action-id"), "sb-viewer-tag-input");
  assert.equal(field.getAttribute("data-agent-effect-class"), "read_only");
  assert.equal(field.getAttribute("data-agent-input-kind"), "text");
  assert.equal(field.getAttribute("placeholder"), "+ Add tag");
  fireEvent.keyDown(dom.window, { key: "Escape" });

  const first = await openViewer(ui, /^Open picture 1: Stage photo 1\b/);
  const list = ui.getByTestId("sb-viewer-tag-row").querySelector("datalist")!;
  assert.deepEqual([...list.querySelectorAll("option")].map((option) => option.value), ["fan sign", "red gown", "stage"], "the field lists the existing tags");
  fireEvent.change(first.getByRole("combobox", { name: "Add tag" }), { target: { value: "  RED   GOWN " } });
  fireEvent.keyDown(first.getByRole("combobox", { name: "Add tag" }), { key: "Enter" });
  await waitFor(() => assert.equal(tagState(ui).textContent, "Added red gown. Undo"));
  assert.equal(fake.of("sourcebook.tag.define").length, 0, "an existing tag is not made again");
  const [set] = fake.of("sourcebook.tags.set");
  assert.deepEqual(set.input, { tag_id: red, item_ids: ["item-000"], linked: true });
  assert.match(set.operationId ?? "", UUID);
  await waitFor(() => assert.deepEqual(chips(ui, "tag"), ["red gown"]));

  fireEvent.change(first.getByRole("combobox", { name: "Add tag" }), { target: { value: "backstage" } });
  fireEvent.keyDown(first.getByRole("combobox", { name: "Add tag" }), { key: "Enter" });
  await waitFor(() => assert.equal(tagState(ui).textContent, "Added backstage. Undo"));
  assert.deepEqual(fake.of("sourcebook.tag.define")[0].input, { tag_id: null, kind: "tag", name: "backstage", expected_rev: 0 });
  await waitFor(() => assert.deepEqual(chips(ui, "tag"), ["red gown", "backstage"]));
  fireEvent.keyDown(dom.window, { key: "Escape" });
  await waitFor(() => assert.ok(ui.getByRole("button", { name: "Open picture 1: Stage photo 1. Tags: red gown, backstage" })), { timeout: 2000 });
  assert.match(ui.getByRole("button", { name: /^Open picture 1:/ }).closest("figure")!.textContent ?? "", /red gownbackstage$/);
});

test("removing a chip shows Removed … Undo; Undo puts a tag back and an album member at its exact place", async (t) => {
  const ui = await renderPage(t);
  const viewer = await openViewer(ui, /^Open picture 2: Stage photo 2\b/);
  await waitFor(() => assert.deepEqual(chips(ui, "tag"), ["red gown", "stage", "fan sign"]));
  fireEvent.click(viewer.getByRole("button", { name: "Remove tag stage" }));
  await waitFor(() => assert.equal(tagState(ui).textContent, "Removed stage. Undo"));
  assert.deepEqual(fake.of("sourcebook.tags.set")[0].input, { tag_id: stage, item_ids: ["item-001"], linked: false });
  assert.equal(fake.links.get(`${stage}.item-001`)!.linked, false, "the link is detached, not deleted");
  const undo = within(tagState(ui)).getByRole("button", { name: "Undo" });
  assert.equal(undo.getAttribute("data-agent-action-id"), "sb-viewer-tag-undo");
  fireEvent.click(undo);
  await waitFor(() => assert.equal(tagState(ui).textContent, "Undone."));
  assert.deepEqual(fake.of("sourcebook.tags.set")[1].input, { tag_id: stage, item_ids: ["item-001"], linked: true });

  const pos = fake.links.get(`${best}.item-001`)!.pos;
  fireEvent.click(viewer.getByRole("button", { name: "Remove from album best" }));
  await waitFor(() => assert.equal(tagState(ui).textContent, "Removed best. Undo"));
  assert.deepEqual(albumOrder(), ["item-005", "item-003"]);
  fireEvent.click(within(tagState(ui)).getByRole("button", { name: "Undo" }));
  await waitFor(() => assert.deepEqual(albumOrder(), ["item-005", "item-001", "item-003"]));
  assert.deepEqual(fake.of("sourcebook.tags.set").at(-1)!.input, { tag_id: best, item_ids: ["item-001"], linked: true, place: { pos } });

  fireEvent.change(viewer.getByRole("combobox", { name: "Add to album" }), { target: { value: "trip" } });
  const add = viewer.getAllByRole("button", { name: "Add" }).find((button) => button.getAttribute("data-agent-action-id") === "sb-viewer-album-add")!;
  fireEvent.click(add);
  await waitFor(() => assert.equal(tagState(ui).textContent, "Added trip. Undo"));
  assert.deepEqual(fake.of("sourcebook.tag.define").at(-1)!.input, { tag_id: null, kind: "album", name: "trip", expected_rev: 0 });
  assert.equal(viewer.queryByTestId("sb-viewer-moves"), null, "no Move without an album filter");
  fireEvent.keyDown(dom.window, { key: "Escape" });
});

test("with an album filter the viewer moves the item in the album's order with an exact Undo, and the slideshow plays the album in its order", async (t) => {
  const ui = await renderPage(t);
  fireEvent.click(ui.getByRole("button", { name: "Album ▾" }));
  fireEvent.click(await within(ui.getByRole("group", { name: "Albums" })).findByRole("button", { name: /best/ }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-gallery-count").textContent, "3 items"));
  const viewer = await openViewer(ui, /^Open picture 2: Stage photo 2\b/);
  assert.equal(ui.getByTestId("sb-viewer-album").textContent, "Album: best");
  const moves = within(await ui.findByTestId("sb-viewer-moves"));
  assert.equal(ui.getByTestId("sb-viewer-moves").textContent, "Move:Start·Earlier·Later·Endin album “best”, 2 of 3");
  for (const [name, id] of [["Start", "sb-viewer-move-start"], ["Earlier", "sb-viewer-move-earlier"], ["Later", "sb-viewer-move-later"], ["End", "sb-viewer-move-end"]]) {
    assert.equal(moves.getByRole("button", { name }).getAttribute("data-agent-action-id"), id);
    assert.equal(moves.getByRole("button", { name }).getAttribute("data-agent-effect-class"), "reversible_state_change");
  }
  const before = fake.links.get(`${best}.item-001`)!;
  fireEvent.click(moves.getByRole("button", { name: "Start" }));
  await waitFor(() => assert.equal(tagState(ui).textContent, "Moved to the start of best. Undo"));
  const [move] = fake.of("sourcebook.tag.move");
  assert.deepEqual(move.input, { tag_id: best, item_id: "item-001", to: "start", expected_rev: before.rev });
  assert.match(move.operationId ?? "", UUID);
  assert.deepEqual(albumOrder(), ["item-001", "item-005", "item-003"]);
  await waitFor(() => assert.equal(ui.getByTestId("sb-viewer-position").textContent, "1 / 3"));
  await waitFor(() => assert.equal(ui.container.ownerDocument.querySelector(".sb-viewer-title")?.textContent, "Stage photo 2"), { timeout: 2000 });
  assert.ok(fake.of("sourcebook.gallery.page").some((call) => call.input.album_id === best));

  fireEvent.click(within(tagState(ui)).getByRole("button", { name: "Undo" }));
  await waitFor(() => assert.deepEqual(albumOrder(), ["item-005", "item-001", "item-003"]));
  assert.deepEqual(fake.of("sourcebook.tags.set").at(-1)!.input, { tag_id: best, item_ids: ["item-001"], linked: true, place: { pos: before.pos } });
  await waitFor(() => assert.equal(ui.getByTestId("sb-viewer-position").textContent, "2 / 3"));
  await waitFor(() => assert.equal(ui.container.ownerDocument.querySelector(".sb-viewer-title")?.textContent, "Stage photo 2"), { timeout: 2000 });

  await waitFor(() => assert.equal((viewer.getByRole("button", { name: "Later" }) as HTMLButtonElement).disabled, false));
  fireEvent.click(viewer.getByRole("button", { name: "Later" }));
  await waitFor(() => assert.equal(tagState(ui).textContent, "Moved later in best. Undo"));
  assert.deepEqual(fake.of("sourcebook.tag.move").at(-1)!.input.to, { after: "item-003" });
  assert.deepEqual(albumOrder(), ["item-005", "item-003", "item-001"]);
  await waitFor(() => assert.equal(ui.getByTestId("sb-viewer-position").textContent, "3 / 3"));
  await waitFor(() => assert.equal((viewer.getByRole("button", { name: "Earlier" }) as HTMLButtonElement).disabled, false));
  assert.equal((viewer.getByRole("button", { name: "Later" }) as HTMLButtonElement).disabled, true, "the last item cannot move later");
  fireEvent.click(viewer.getByRole("button", { name: "Earlier" }));
  await waitFor(() => assert.equal(tagState(ui).textContent, "Moved earlier in best. Undo"));
  assert.deepEqual(fake.of("sourcebook.tag.move").at(-1)!.input.to, { before: "item-003" });
  assert.deepEqual(albumOrder(), ["item-005", "item-001", "item-003"]);
  fireEvent.keyDown(dom.window, { key: "Escape" });

  // Slideshow follows the view order, so it plays the album in its own order.
  fireEvent.click(ui.getByRole("button", { name: "▶ Slideshow" }));
  await waitFor(() => assert.equal(ui.container.ownerDocument.querySelector(".sb-viewer-title")?.textContent, "Stage photo 6"));
  await waitFor(() => assert.equal(ui.container.ownerDocument.querySelector(".sb-viewer-title")?.textContent, "Stage photo 2"), { timeout: 6000 });
  fireEvent.keyDown(dom.window, { key: "Escape" });
});

test("Find marks a tile found only through its note with in note, after the other matches; Find pages continue from the server cursor", async (t) => {
  fake.notes.set("item-040", "Front row at the stage door");
  const ui = await renderPage(t);
  fireEvent.change(ui.getByRole("searchbox", { name: "Find" }), { target: { value: "stage door" } });
  await waitFor(() => assert.equal(ui.getByTestId("sb-gallery-count").textContent, "1 item"));
  assert.equal(ui.getByRole("searchbox", { name: "Find" }).getAttribute("placeholder"), "title, tag, note, source…");
  const tile = ui.getByRole("button", { name: /^Open picture 1: Stage photo 41\b/ }).closest("figure")!;
  assert.equal(within(tile).getByTestId("sb-tile-note-match").textContent, "in note");
  assert.equal(within(tile).getByTestId("sb-tile-note-match").previousElementSibling?.getAttribute("aria-label"), "Has a note", "after the pencil mark");

  fireEvent.change(ui.getByRole("searchbox", { name: "Find" }), { target: { value: "stage" } });
  await waitFor(() => assert.equal(ui.getByTestId("sb-gallery-count").textContent, "120 items"));
  await waitFor(() => assert.ok(fake.of("sourcebook.gallery.page").some((call) => call.input.query === "stage" && typeof (call.input.cursor as { find_pos?: unknown } | null)?.find_pos === "number")));
  assert.equal(ui.queryByText(/Could not load the gallery/), null, "every Find page continued from the server's find_pos cursor");
  assert.equal(ui.container.querySelectorAll("[data-testid=sb-tile-note-match]").length, 0, "a title match is no note-only hit");
});

// D9 (decision D-2026-12-04-wp0360-d9-followup): on an album, sourcebook.tags.set may answer {run_id} of an
// album_respace run that saves when it ends; the viewer waits for it, shows its progress, then reads the links again.
const runReads = (runId: string) => fake.of("sourcebook.run.status").filter((call) => call.input.run_id === runId).length;

test("D9: a move Undo and an album add answered with {run_id} wait for the album_respace run, show its progress, then the result", async (t) => {
  const ui = await renderPage(t);
  fireEvent.click(ui.getByRole("button", { name: "Album ▾" }));
  fireEvent.click(await within(ui.getByRole("group", { name: "Albums" })).findByRole("button", { name: /best/ }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-gallery-count").textContent, "3 items"));
  const viewer = await openViewer(ui, /^Open picture 2: Stage photo 2\b/);
  const before = fake.links.get(`${best}.item-001`)!.pos;
  fireEvent.click(within(await ui.findByTestId("sb-viewer-moves")).getByRole("button", { name: "Start" }));
  await waitFor(() => assert.equal(tagState(ui).textContent, "Moved to the start of best. Undo"));

  fake.respace.next = 1;
  fireEvent.click(within(tagState(ui)).getByRole("button", { name: "Undo" }));
  await waitFor(() => assert.equal(tagState(ui).textContent, "Reordering the album first: 1 of 3…"));
  const undoSet = fake.of("sourcebook.tags.set").at(-1)!;
  assert.deepEqual(undoSet.input, { tag_id: best, item_ids: ["item-001"], linked: true, place: { pos: before } });
  assert.deepEqual(albumOrder(), ["item-001", "item-005", "item-003"], "nothing saved while the respace runs");
  await waitFor(() => assert.equal(tagState(ui).textContent, "Undone."), { timeout: 3000 });
  assert.equal(runReads(undoSet.operationId!), 2, "the run was polled to its end");
  assert.deepEqual(albumOrder(), ["item-005", "item-001", "item-003"]);
  await waitFor(() => assert.equal(ui.getByTestId("sb-viewer-position").textContent, "2 / 3"));
  fireEvent.keyDown(dom.window, { key: "Escape" });
  fireEvent.click(within(ui.getByTestId("sb-gallery-filter-line")).getByRole("button", { name: "Clear filters" }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-gallery-count").textContent, "120 items"));

  const first = await openViewer(ui, /^Open picture 1: Stage photo 1\b/);
  assert.deepEqual(chips(ui, "album"), []);
  fake.respace.next = 1;
  fireEvent.change(first.getByRole("combobox", { name: "Add to album" }), { target: { value: "best" } });
  fireEvent.keyDown(first.getByRole("combobox", { name: "Add to album" }), { key: "Enter" });
  await waitFor(() => assert.match(tagState(ui).textContent ?? "", /^Reordering the album first/));
  const addSet = fake.of("sourcebook.tags.set").at(-1)!;
  assert.deepEqual(addSet.input, { tag_id: best, item_ids: ["item-000"], linked: true });
  const reads = fake.of("sourcebook.item.get").length;
  await waitFor(() => assert.equal(tagState(ui).textContent, "Added best. Undo"), { timeout: 3000 });
  assert.equal(runReads(addSet.operationId!), 2);
  assert.deepEqual(albumOrder(), ["item-005", "item-001", "item-003", "item-000"]);
  await waitFor(() => assert.deepEqual(chips(ui, "album"), ["best"]), { timeout: 2000 });
  assert.ok(fake.of("sourcebook.item.get").length > reads, "the item's links were read again after the run");
  assert.equal(viewer.queryByRole("alert"), null);
  fireEvent.keyDown(dom.window, { key: "Escape" });
});

test("D9: a failed album_respace run shows its own message and saves nothing", async (t) => {
  const ui = await renderPage(t);
  const viewer = await openViewer(ui, /^Open picture 1: Stage photo 1\b/);
  fake.respace.next = 1;
  fake.respace.failWith = { code: "STORE_SLOW", message: "The album could not be reordered: the store answered too slowly; try again." };
  fireEvent.change(viewer.getByRole("combobox", { name: "Add to album" }), { target: { value: "best" } });
  fireEvent.click(viewer.getAllByRole("button", { name: "Add" }).find((button) => button.getAttribute("data-agent-action-id") === "sb-viewer-album-add")!);
  await waitFor(() => assert.equal(viewer.getByRole("alert").textContent, "The album could not be reordered: the store answered too slowly; try again."), { timeout: 3000 });
  assert.equal(fake.links.get(`${best}.item-000`), undefined, "nothing was saved");
  assert.deepEqual(chips(ui, "album"), []);
  fireEvent.keyDown(dom.window, { key: "Escape" });
});
