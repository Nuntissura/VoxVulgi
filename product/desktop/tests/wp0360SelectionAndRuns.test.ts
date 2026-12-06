import assert from "node:assert/strict";
import test, { afterEach, beforeEach } from "node:test";
import { createElement } from "react";
import { UUID, createFake, installTauri, setupDom, undeclaredControls } from "./wp0360FakeSourcebook.ts";

// WP-0360 MT-04: Select mode and the selection bar (VV-0360-POLICY-008), the run line's states with Cancel and
// Undo (POLICY-009 to 011, 027), Hide everywhere for picked items in chunks of 200 with its session Undo
// (POLICY-027 a), BUSY and the 20,000-item refusal before anything starts.
const dom = setupDom();
const fake = createFake();
installTauri(dom, fake);

const { act, cleanup, fireEvent, render, waitFor, within } = await import("@testing-library/react");
const { hydrateUiPreferences } = await import("../src/lib/persist.ts");
await hydrateUiPreferences();
const { SourcebookPage } = await import("../src/features/sourcebook/SourcebookPage.tsx");
const { BulkRunLine, useTagRuns } = await import("../src/features/sourcebook/BulkRunLine.tsx");
const { galleryRequest } = await import("../src/features/sourcebook/galleryCollection.ts");
const { VIEW_OVER_TEXT } = await import("../src/features/sourcebook/sourcebookApi.ts");

let red = "";
let best = "";
beforeEach(() => {
  fake.reset();
  red = fake.seed("tag", "red gown", []);
  best = fake.seed("album", "best", ["item-007"]);
});
afterEach(cleanup);

type Ui = Awaited<ReturnType<typeof renderPage>>;
async function renderPage(t: { mock: { getter: (object: object, name: string, get: () => number) => unknown } }) {
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 600);
  t.mock.getter(dom.window.Element.prototype, "clientWidth", () => 900);
  const ui = render(createElement(SourcebookPage, { visible: true }));
  fireEvent.click(ui.getByRole("tab", { name: "Gallery" })); // WP-0362: the page opens on Calendar
  await ui.findByRole("button", { name: /^Open picture 1: Stage photo 1\b/ });
  await waitFor(() => assert.equal(ui.getByTestId("sb-gallery-count").textContent, "120 items"));
  return ui;
}
const runLine = (ui: Ui) => ui.getByTestId("sb-gallery-run-line");
const bar = (ui: Ui) => within(ui.getByTestId("sb-selection-bar"));
const pick = (ui: Ui, n: number) => ui.getByRole("button", { name: new RegExp(`^Pick picture ${n}: Stage photo ${n}\\b`) });

test("Select turns tiles into picks (click or Space, a check mark); the selection bar replaces the filter line; Clear and Select end it", async (t) => {
  const ui = await renderPage(t);
  const select = ui.getByRole("button", { name: "Select" });
  assert.equal(select.getAttribute("data-agent-action-id"), "sb-gallery-select");
  fireEvent.click(within(ui.getByRole("button", { name: "Album ▾" }).parentElement!).getByRole("button", { name: "Album ▾" }));
  fireEvent.click(await within(ui.getByRole("group", { name: "Albums" })).findByRole("button", { name: /best/ }));
  await waitFor(() => assert.ok(ui.getByTestId("sb-gallery-filter-line")));
  fireEvent.click(select);
  fireEvent.click(await ui.findByRole("button", { name: /^Pick picture 1: Stage photo 8\b/ }));
  assert.equal(ui.queryByTestId("sb-gallery-filter-line"), null, "the selection bar replaces the filter line");
  assert.ok(ui.getByTestId("sb-selection-bar"));
  fireEvent.click(bar(ui).getByRole("button", { name: "Clear" }));
  assert.ok(ui.getByTestId("sb-gallery-filter-line"), "the filter line comes back when nothing is picked");
  fireEvent.click(select);
  fireEvent.click(within(ui.getByTestId("sb-gallery-filter-line")).getByRole("button", { name: "Clear filters" }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-gallery-count").textContent, "120 items"));

  fireEvent.click(select);
  assert.equal(select.getAttribute("aria-pressed"), "true");
  const first = pick(ui, 1);
  assert.equal(first.getAttribute("data-agent-action-id"), "sb-gallery-tile-pick.item-000");
  assert.equal(first.getAttribute("data-agent-effect-class"), "read_only");
  assert.equal(first.getAttribute("aria-pressed"), "false");
  assert.equal(ui.queryByTestId("sb-viewer"), null);
  fireEvent.click(first);
  assert.equal(ui.queryByRole("dialog"), null, "a click in Select mode picks, it does not open the viewer");
  assert.equal(pick(ui, 1).getAttribute("aria-pressed"), "true");
  assert.equal(pick(ui, 1).closest("figure")!.getAttribute("data-picked"), "true");
  assert.ok(pick(ui, 1).querySelector(".sb-pick"), "a check mark on the tile");
  fireEvent.keyDown(pick(ui, 3), { key: " " });
  assert.equal(pick(ui, 3).getAttribute("aria-pressed"), "true", "Space picks too");
  assert.equal(ui.getByTestId("sb-selection-count").textContent, "2 selected");
  assert.equal(ui.getByTestId("sb-selection-bar").textContent, "2 selected|Tag…Remove tag…Add to album…Remove from album…Add to book…Hide everywhereClearClick a picture or press Space to pick it; up to 2,000.");
  for (const [name, id, effect] of [["Tag…", "sb-selection-tag", "reversible_state_change"], ["Remove tag…", "sb-selection-untag", "reversible_state_change"], ["Add to album…", "sb-selection-album-add", "reversible_state_change"], ["Remove from album…", "sb-selection-album-remove", "reversible_state_change"], ["Hide everywhere", "sb-selection-hide", "reversible_state_change"], ["Clear", "sb-selection-clear", "read_only"]]) {
    const button = bar(ui).getByRole("button", { name });
    assert.equal(button.getAttribute("data-agent-action-id"), id, name);
    assert.equal(button.getAttribute("data-agent-effect-class"), effect, name);
  }
  assert.deepEqual(undeclaredControls(ui.container), []);
  fireEvent.click(pick(ui, 1));
  assert.equal(ui.getByTestId("sb-selection-count").textContent, "1 selected");
  fireEvent.click(bar(ui).getByRole("button", { name: "Clear" }));
  assert.equal(ui.queryByTestId("sb-selection-bar"), null);
  fireEvent.click(pick(ui, 2));
  fireEvent.click(select);
  assert.equal(ui.queryByTestId("sb-selection-bar"), null, "leaving Select drops the picks");
  assert.ok(ui.getByRole("button", { name: /^Open picture 1: Stage photo 1\b/ }));
});

test("Tag… and Add to album… on picked items run bulk.apply with the picked ids; album members keep the pick order; Undo puts them back", async (t) => {
  const ui = await renderPage(t);
  fireEvent.click(ui.getByRole("button", { name: "Select" }));
  for (const n of [3, 1, 2]) fireEvent.click(pick(ui, n));
  fireEvent.click(bar(ui).getByRole("button", { name: "Tag…" }));
  assert.equal(runLine(ui).getAttribute("data-run-state"), "confirm");
  assert.match(runLine(ui).textContent ?? "", /^Tag the 3 selected items with/);
  assert.equal((within(runLine(ui)).getByRole("combobox", { name: "Tag" }) as HTMLSelectElement).value, red, "the only tag is chosen already");
  fireEvent.click(within(runLine(ui)).getByRole("button", { name: "Confirm" }));
  await waitFor(() => assert.equal(runLine(ui).getAttribute("data-run-state"), "done"), { timeout: 3000 });
  const [apply] = fake.of("sourcebook.bulk.apply");
  assert.deepEqual(apply.input, { action: "link", tag_id: red, target: { item_ids: ["item-002", "item-000", "item-001"] } });
  assert.match(apply.operationId ?? "", UUID);
  assert.equal(ui.getByTestId("sb-gallery-run-text").textContent, "Added the tag red gown to 3 items.");
  assert.equal(ui.getByTestId("sb-selection-count").textContent, "3 selected", "the picks stay for the next change");

  fireEvent.click(bar(ui).getByRole("button", { name: "Add to album…" }));
  assert.match(runLine(ui).textContent ?? "", /^Add the 3 selected items to the album/);
  const picker = within(runLine(ui)).getByRole("combobox", { name: "Album" });
  assert.equal(picker.getAttribute("data-agent-action-id"), "sb-album-picker");
  fireEvent.click(within(runLine(ui)).getByRole("button", { name: "Confirm" }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-gallery-run-text").textContent, "Added 3 items to the album best."), { timeout: 3000 });
  const order = [...fake.links.entries()].filter(([key, link]) => key.startsWith(`${best}.`) && link.linked).sort((a, b) => (a[1].pos! < b[1].pos! ? -1 : 1)).map(([key]) => key.split(".")[1]);
  assert.deepEqual(order, ["item-007", "item-002", "item-000", "item-001"], "new members go to the end in the order they were picked");

  fireEvent.click(within(runLine(ui)).getByRole("button", { name: "Undo" }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-gallery-run-text").textContent, "Undone: 3 items put back."), { timeout: 3000 });
  assert.equal([...fake.links.entries()].filter(([key, link]) => key.startsWith(`${best}.`) && link.linked).length, 1);

  fireEvent.click(bar(ui).getByRole("button", { name: "Remove tag…" }));
  assert.match(runLine(ui).textContent ?? "", /^Remove the tag/);
  assert.match(runLine(ui).textContent ?? "", /from the 3 selected items\?/);
  fireEvent.click(within(runLine(ui)).getByRole("button", { name: "Confirm" }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-gallery-run-text").textContent, "Removed the tag red gown from 3 items."), { timeout: 3000 });
  assert.deepEqual(fake.of("sourcebook.bulk.apply").at(-1)!.input.action, "unlink");
});

test("Cancel stops a running run after its chunk and keeps what was written; a second run answers BUSY with its message and code", async (t) => {
  const ui = await renderPage(t);
  fake.setRunningReads(1000);
  fireEvent.click(ui.getByRole("button", { name: "Select" }));
  fireEvent.click(pick(ui, 1));
  fireEvent.click(bar(ui).getByRole("button", { name: "Tag…" }));
  fireEvent.click(within(runLine(ui)).getByRole("button", { name: "Confirm" }));
  await waitFor(() => assert.match(runLine(ui).textContent ?? "", /^Tagging 1 of 1…/));
  assert.equal(bar(ui).getByRole("button", { name: "Tag…" }).hasAttribute("disabled"), true, "one run at a time from this page");
  fireEvent.click(within(runLine(ui)).getByRole("button", { name: "Cancel" }));
  await waitFor(() => assert.equal(fake.of("sourcebook.run.cancel").length, 1));
  assert.deepEqual(fake.of("sourcebook.run.cancel")[0].input, { run_id: fake.of("sourcebook.bulk.apply")[0].operationId });
  await waitFor(() => assert.equal(ui.getByTestId("sb-gallery-run-text").textContent, "Stopped after 0 of 1; what was written stays."), { timeout: 3000 });

  fake.failures["sourcebook.bulk.apply"] = [{ code: "BUSY", message: "Another run is running (restore 1f2e); try again when it ends." }];
  fireEvent.click(bar(ui).getByRole("button", { name: "Tag…" }));
  fireEvent.click(within(runLine(ui)).getByRole("button", { name: "Confirm" }));
  await waitFor(() => assert.equal(runLine(ui).getAttribute("data-run-state"), "error"));
  assert.equal(runLine(ui).getAttribute("data-error-code"), "BUSY");
  assert.equal(runLine(ui).textContent, "Another run is running (restore 1f2e); try again when it ends.Close");
});

test("Hide everywhere on picked items saves at once (no question), leaves the view, and its Undo shows them again", async (t) => {
  const ui = await renderPage(t);
  fireEvent.click(ui.getByRole("button", { name: "Select" }));
  for (const n of [1, 2, 3]) fireEvent.click(pick(ui, n));
  fireEvent.click(bar(ui).getByRole("button", { name: "Hide everywhere" }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-gallery-run-text").textContent, "Hidden everywhere: 3 items."));
  assert.deepEqual(fake.of("sourcebook.item.hidden.set").map((call) => call.input), [{ item_ids: ["item-000", "item-001", "item-002"], hidden: true }]);
  assert.match(fake.of("sourcebook.item.hidden.set")[0].operationId ?? "", UUID);
  await waitFor(() => assert.equal(ui.getByTestId("sb-gallery-count").textContent, "117 items"));
  assert.equal(ui.queryByTestId("sb-selection-bar"), null, "the hidden picks are dropped");
  const undo = within(runLine(ui)).getByRole("button", { name: "Undo" });
  assert.equal(undo.getAttribute("data-agent-action-id"), "sb-selection-hide-undo");
  fireEvent.click(undo);
  await waitFor(() => assert.equal(ui.getByTestId("sb-gallery-run-text").textContent, "Shown again: 3 items."));
  assert.deepEqual(fake.of("sourcebook.item.hidden.set").at(-1)!.input, { item_ids: ["item-000", "item-001", "item-002"], hidden: false });
  await waitFor(() => assert.equal(ui.getByTestId("sb-gallery-count").textContent, "120 items"));
});

test("Hide everywhere goes in chunks of 200; Undo writes back only the items it hid; a view over 20,000 items is refused before anything starts", async () => {
  const catalog = { tags: [{ tag_id: red, kind: "tag" as const, name: "red gown", state: "active", merged_into: null, rev: 1, count: 0 }], loaded: true, error: null, version: 1 };
  let runs: ReturnType<typeof useTagRuns> | null = null;
  const ids = Array.from({ length: 450 }, (_, index) => `item-${String(index % 120).padStart(3, "0")}-${index}`);
  fake.hidden.add(ids[5]);
  function Harness() {
    const value = useTagRuns(galleryRequest("pictures", "", []), catalog, () => undefined, 20);
    runs = value;
    return createElement(BulkRunLine, { runs: value, catalog });
  }
  const ui = render(createElement(Harness));
  await act(async () => { await runs!.hide(ids); });
  const chunks = fake.of("sourcebook.item.hidden.set").map((call) => (call.input.item_ids as string[]).length);
  assert.deepEqual(chunks, [200, 200, 50]);
  assert.equal(ui.getByTestId("sb-gallery-run-text").textContent, "Hidden everywhere: 449 items.");
  await act(async () => { fireEvent.click(ui.getByRole("button", { name: "Undo" })); });
  await waitFor(() => assert.equal(ui.getByTestId("sb-gallery-run-text").textContent, "Shown again: 449 items."));
  const shown = fake.of("sourcebook.item.hidden.set").slice(3).flatMap((call) => call.input.item_ids as string[]);
  assert.equal(shown.length, 449);
  assert.ok(!shown.includes(ids[5]), "an item hidden before the run stays hidden");
  assert.ok(fake.hidden.has(ids[5]));

  act(() => runs!.ask({ action: "link", tagKind: "tag", target: { kind: "view", count: 25_000, plus: false } }));
  assert.equal(ui.getByTestId("sb-gallery-run-line").getAttribute("data-run-state"), "over");
  assert.equal(ui.getByTestId("sb-gallery-run-line").textContent, `${VIEW_OVER_TEXT}.Close`);
  assert.equal(fake.of("sourcebook.bulk.apply").length, 0, "nothing started");
});
