import assert from "node:assert/strict";
import test, { afterEach, beforeEach, type TestContext } from "node:test";
import { createElement } from "react";
import { installTauri, setupDom, type Fake } from "./wp0360FakeSourcebook.ts";
import { BATCH, LABEL, createAdoptFake } from "./wp0365FakeAdopt.ts";

// WP-0365 MT-05 "No event yet" shelf on the Brought in tab (VV-0365-POLICY-023, 025 to 028; TD-033, TD-039, TD-048; A25,
// A27): the third tab, day headers newest first with their counts, the last No date group, the lane switch, Select this day
// into the existing selection bar (every picture of the day, read from the backend), the gallery's tiles and settle signal,
// and the existing viewer mounted for the shelf with its scope and the Brought in block.
const dom = setupDom();
const fake = createAdoptFake();
installTauri(dom, fake as unknown as Fake);
// VirtualCollection observes `.content` (the app shell wraps the page here, so the viewer goes into `.app-shell`); jsdom has no ResizeObserver.
Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: class { observe() {} unobserve() {} disconnect() {} } });

const { cleanup, fireEvent, render, waitFor, within } = await import("@testing-library/react");
const { hydrateUiPreferences } = await import("../src/lib/persist.ts");
await hydrateUiPreferences();
const { SourcebookPage } = await import("../src/features/sourcebook/SourcebookPage.tsx");
const { resetAdoptSession } = await import("../src/features/sourcebook/BroughtInTab.tsx");
const { answerSnapshotSettle, galleryGridAbsent, setSourcebookSurface } = await import("../src/features/sourcebook/galleryModel.ts");
const { BROUGHT_IN_HELP_SENTENCE } = await import("../src/features/sourcebook/SourcebookHelp.tsx");
const { galleryTiles, waitForGalleryTilesSettled } = await import("../src/shared/tiles/tilesSettled.ts");

beforeEach(() => {
  fake.reset();
  resetAdoptSession();
});
afterEach(() => { cleanup(); setSourcebookSurface({ visible: false, tab: "gallery" }); });

async function openTab(t: TestContext) {
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 600);
  t.mock.getter(dom.window.Element.prototype, "clientWidth", () => 800);
  t.mock.method(console, "log", () => undefined);
  const ui = render(createElement("div", { className: "app-shell" }, createElement("main", { className: "content" }, createElement(SourcebookPage, { visible: true }))));
  fireEvent.click(ui.getByRole("tab", { name: "Gallery" }));
  await ui.findByRole("button", { name: /^Open picture 1:/ });
  fireEvent.click(ui.getByRole("button", { name: "Import" }));
  return ui;
}
type Ui = Awaited<ReturnType<typeof openTab>>;
const shelf = (ui: Ui) => ui.getByTestId("sb-shelf");
const pages = () => fake.of("sourcebook.adopt.page").map((call) => call.input);

test("Import opens Brought in outside the tabs; its help names the action; the snapshot settle answers no_gallery until the shelf mounts, then waits for its tiles", async (t) => {
  const ui = await openTab(t);
  assert.deepEqual(ui.getAllByRole("tab").map((tab) => [tab.textContent, tab.getAttribute("data-agent-action-id"), tab.getAttribute("data-agent-effect-class"), tab.getAttribute("aria-selected")]), [
    ["Tasks", "sb-tab-tasks", "read_only", "false"], ["Calendar", "sb-tab-calendar", "read_only", "false"], ["Gallery", "sb-tab-gallery", "read_only", "false"], ["Subjects", "sb-tab-subjects", "read_only", "false"], ["Sources", "sb-tab-sources", "read_only", "false"],
  ]);
  const action = ui.getByRole("button", { name: "Import", pressed: true });
  assert.equal(action.getAttribute("data-agent-action-id"), "sb-tab-brought-in");
  assert.equal(action.getAttribute("data-agent-effect-class"), "read_only");
  assert.ok(await ui.findByTestId("sb-adopt-empty"));
  assert.equal(ui.getByTestId("sb-page-gallery").getAttribute("data-tab"), "brought_in");
  const help = ui.getByRole("button", { name: "Help for this tab" });
  assert.equal(help.getAttribute("data-agent-action-id"), "sb-help-brought-in");
  fireEvent.click(help);
  assert.ok([...ui.container.querySelectorAll(".sb-help-body")].some((p) => p.textContent === BROUGHT_IN_HELP_SENTENCE));
  assert.equal(galleryGridAbsent(), true, "no shelf yet: no tiles to wait for");
  const answers: Array<{ settled: boolean; reason?: string }> = [];
  let waits = 0;
  await answerSnapshotSettle("req-1", { current: () => true, wait: async () => { waits += 1; return true; }, timeoutMs: 3_000, answer: async (answer) => { answers.push(answer); } });
  assert.deepEqual([answers[0].settled, answers[0].reason, waits], [true, "no_gallery", 0]);
  cleanup();

  fake.seedBatch("done");
  const second = await openTab(t);
  await waitFor(() => assert.ok(shelf(second).querySelector(".sb-tile")));
  await waitFor(() => assert.equal(galleryGridAbsent(), false, "the shelf's tiles are waited for"));
  await waitFor(() => assert.equal(galleryTiles.summary().visible_page, true));
  assert.equal(shelf(second).getAttribute("data-tiles-settled") !== null, true, "the shelf scroller is the registry's grid");
  await answerSnapshotSettle("req-2", { current: () => true, wait: (ms) => waitForGalleryTilesSettled(ms), timeoutMs: 3_000, answer: async (answer) => { answers.push(answer); } });
  assert.deepEqual([answers[1].settled, answers[1].reason], [true, undefined]);
  fireEvent.click(second.getByRole("tab", { name: "Gallery" }));
  await waitFor(() => assert.equal(galleryGridAbsent(), false));
  await second.findByRole("button", { name: /^Open picture 1:/ });
});

test("day headers newest first with their counts and 'date from the old list', No date last; the gallery's own tiles; the count line", async (t) => {
  fake.seedBatch("done");
  const ui = await openTab(t);
  await waitFor(() => assert.equal(shelf(ui).querySelectorAll(".sb-tile").length, 40));
  const heads = [...shelf(ui).querySelectorAll(".sb-dayhead")];
  assert.deepEqual(heads.map((head) => head.getAttribute("data-agent-action-id")), ["sb-shelf-day-20260404", "sb-shelf-day-20260403", "sb-shelf-day-20260329", "sb-shelf-day-0"]);
  assert.deepEqual(heads.map((head) => [...head.querySelectorAll("span")].map((span) => span.textContent).join(" ")), [
    "Sat 4 Apr 2026 · 12 pictures · date from the old list", "Fri 3 Apr 2026 · 8 pictures · date from the old list", "Sun 29 Mar 2026 · 10 pictures · date from the old list", "No date · 10",
  ]);
  assert.ok(heads.every((head) => head.getAttribute("role") === "heading" && head.getAttribute("data-agent-effect-class") === "read_only"));
  assert.deepEqual(heads.map((head) => within(head as HTMLElement).getByRole("button", { name: "Select this day" }).getAttribute("data-agent-action-id")),
    ["sb-shelf-select-day-20260404", "sb-shelf-select-day-20260403", "sb-shelf-select-day-20260329", "sb-shelf-select-day-0"]);
  assert.ok(heads.every((head) => !/event/i.test(head.textContent ?? "") || /old list/.test(head.textContent ?? "")), "the header says nothing about events");
  assert.equal(ui.queryByRole("button", { name: /Place on event/ }), null);
  const first = shelf(ui).querySelector(".sb-tile-open")!;
  assert.match(first.getAttribute("data-agent-action-id") ?? "", /^sb-gallery-tile\.item-011$/, "newest day first, then item id descending");
  assert.match(first.getAttribute("aria-label") ?? "", /^Open picture 1: Stage photo 12/);
  assert.equal(ui.getByTestId("sb-shelf-count").textContent, "40 pictures · 3 days · newest first");
  assert.equal(shelf(ui).getAttribute("data-agent-scroll-region"), "true");
  assert.deepEqual(pages()[0], { batch_id: BATCH, lane: "kept", day: null, cursor: null, limit: 200 });
  assert.deepEqual(fake.of("sourcebook.adopt.days").map((call) => call.input)[0], { batch_id: BATCH, lane: "kept" });
  assert.equal(ui.getByTestId(`sb-adopt-batch-${BATCH}`).compareDocumentPosition(ui.container.querySelector(".sb-shelfhead")!) & 4, 4, "the shelf sits below the batch line");
  assert.equal(shelf(ui).contains(ui.getByTestId(`sb-adopt-batch-${BATCH}`)), false, "the batch line does not scroll away with the shelf");
});

test("the lane switch Kept | Small | Your rejects; your rejects show the Hidden mark on their tiles", async (t) => {
  fake.seedBatch("done");
  const ui = await openTab(t);
  await waitFor(() => assert.equal(shelf(ui).querySelectorAll(".sb-tile").length, 40));
  const lanes = within(ui.getByRole("group", { name: "Folder" }));
  assert.deepEqual(lanes.getAllByRole("button").map((button) => [button.textContent, button.getAttribute("data-agent-action-id"), button.getAttribute("aria-pressed")]), [
    ["Kept", "sb-shelf-lane-kept", "true"], ["Small", "sb-shelf-lane-small", "false"], ["Your rejects", "sb-shelf-lane-rejects", "false"],
  ]);
  fireEvent.click(lanes.getByRole("button", { name: "Your rejects" }));
  await waitFor(() => assert.equal(shelf(ui).getAttribute("data-lane"), "rejects"));
  await waitFor(() => assert.equal(shelf(ui).querySelectorAll(".sb-tile").length, 10));
  assert.equal(pages().at(-1)!.lane, "rejects");
  assert.equal(ui.getByTestId("sb-shelf-count").textContent, "10 pictures, hidden everywhere · newest first");
  const marks = [...shelf(ui).querySelectorAll("[data-testid='sb-tile-hidden-mark']")];
  assert.equal(marks.length, 10);
  assert.ok(marks.every((mark) => mark.textContent === "Hidden everywhere"));
  assert.match(shelf(ui).querySelector(".sb-tile-open")!.getAttribute("aria-label") ?? "", /\. Hidden everywhere$/);
  assert.equal(shelf(ui).querySelector("button.sb-showagain, button[aria-label^='Show again']"), null, "Show again sits in the viewer (VV-0365-POLICY-042 c)");
  assert.deepEqual([...shelf(ui).querySelectorAll(".sb-dayhead")].map((head) => head.getAttribute("data-agent-action-id")), ["sb-shelf-day-20260404", "sb-shelf-day-0"]);
  fireEvent.click(lanes.getByRole("button", { name: "Small" }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-shelf-count").textContent, "10 pictures · 1 day · newest first"));
});

test("pages continue from the server's keyset cursor as the shelf scrolls; Select this day reads every picture of the day into the existing selection bar", async (t) => {
  fake.seedBatch("done");
  fake.adopt.pageCap = 5;
  const ui = await openTab(t);
  await waitFor(() => assert.equal(shelf(ui).querySelectorAll(".sb-tile").length, 5));
  fireEvent.scroll(shelf(ui));
  await waitFor(() => assert.equal(shelf(ui).querySelectorAll(".sb-tile").length, 10));
  const lastFirst = fake.of("sourcebook.adopt.page").map((call) => call.input)[1];
  assert.deepEqual(lastFirst.cursor, { claim_day: 20260404, item_id: "item-007" }, "the next page starts after the last row's (claim_day, item_id)");
  const head = ui.getByTestId("sb-shelf-day-20260404");
  fireEvent.click(within(head).getByRole("button", { name: "Select this day" }));
  const bar = await ui.findByTestId("sb-selection-bar");
  assert.equal(within(bar).getByTestId("sb-selection-count").textContent, "12 selected", "all 12 of the day, not the 10 loaded");
  const dayCalls = pages().filter((input) => input.day === 20260404);
  assert.ok(dayCalls.length >= 3 && dayCalls.every((input) => input.limit === 400 && input.lane === "kept"));
  assert.deepEqual(within(bar).getAllByRole("button").map((button) => button.textContent), ["Tag…", "Remove tag…", "Add to album…", "Remove from album…", "Add to book…", "Hide everywhere", "Clear"]);
  const picked = [...shelf(ui).querySelectorAll(".sb-tile-open[aria-pressed='true']")];
  assert.equal(picked.length, 10);
  assert.match(picked[0].getAttribute("data-agent-action-id") ?? "", /^sb-gallery-tile-pick\./);
  fireEvent.click(within(bar).getByRole("button", { name: "Hide everywhere" }));
  await waitFor(() => assert.equal(fake.of("sourcebook.item.hidden.set").length, 1));
  assert.deepEqual([...(fake.of("sourcebook.item.hidden.set")[0].input.item_ids as string[])].sort(), Array.from({ length: 12 }, (_, index) => `item-${String(index).padStart(3, "0")}`));
  await waitFor(() => assert.ok(ui.queryByTestId("sb-selection-bar") === null));
  await waitFor(() => assert.ok(within(ui.getByTestId("sb-gallery-run-line")).getByText("Hidden everywhere: 12 items.")));
  assert.ok(within(ui.getByTestId("sb-gallery-run-line")).getByRole("button", { name: "Undo" }), "the existing session Undo");
});

test("the shelf's viewer: the existing viewer over the lane, its scope, the Brought in block; Next walks the shelf; Show again for a reject", async (t) => {
  fake.seedBatch("done");
  const ui = await openTab(t);
  await waitFor(() => assert.equal(shelf(ui).querySelectorAll(".sb-tile").length, 40));
  fireEvent.click(shelf(ui).querySelector(".sb-tile-open")!);
  const viewer = await ui.findByRole("dialog", { name: "Viewer" });
  assert.ok(viewer.closest(".app-shell"), "mounted into the app shell like the gallery's viewer");
  await waitFor(() => assert.equal(ui.getByTestId("sb-viewer-position").textContent, "1 / 40"));
  assert.equal(ui.getByTestId("sb-viewer-scope").textContent, "No event yet · Kept · Sat 4 Apr 2026");
  const block = await ui.findByTestId("sb-viewer-brought-in");
  assert.equal(block.querySelector("dt")?.textContent, "Brought in");
  assert.equal(block.querySelector("dd")?.firstElementChild?.textContent, LABEL);
  assert.match(block.textContent ?? "", / · Kept · Date from the old list: 4 Apr 2026 \(from the seed name\)Old list \(1 row\)/);
  fireEvent.click(within(viewer).getByRole("button", { name: "Next" }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-viewer-position").textContent, "2 / 40"));
  fireEvent.keyDown(dom.window, { key: "Escape" });
  await waitFor(() => assert.ok(ui.queryByRole("dialog") === null));
  fireEvent.click(within(ui.getByRole("group", { name: "Folder" })).getByRole("button", { name: "Your rejects" }));
  await waitFor(() => assert.equal(shelf(ui).querySelectorAll(".sb-tile").length, 10));
  fireEvent.click(shelf(ui).querySelector(".sb-tile-open")!);
  const reject = await ui.findByRole("dialog", { name: "Viewer" });
  await waitFor(() => assert.equal(ui.getByTestId("sb-viewer-scope").textContent, "No event yet · Your rejects · Sat 4 Apr 2026"));
  const again = await within(reject).findByRole("button", { name: "Show again" });
  assert.equal(again.getAttribute("data-agent-action-id"), "sb-viewer-unhide");
  fireEvent.click(again);
  await waitFor(() => assert.equal(fake.of("sourcebook.item.hidden.set").at(-1)!.input.hidden, false));
  await waitFor(() => assert.ok(within(reject).getByRole("button", { name: "Hide everywhere" })));
});
