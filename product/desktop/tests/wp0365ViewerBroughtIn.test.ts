import assert from "node:assert/strict";
import test, { afterEach, beforeEach, type TestContext } from "node:test";
import { createElement } from "react";
import { installTauri, setupDom, type Fake } from "./wp0360FakeSourcebook.ts";
import { BATCH, CLAIMS, LABEL, OTHER_BATCH, createAdoptFake } from "./wp0365FakeAdopt.ts";

// WP-0365 MT-05 viewer block (VV-0365-POLICY-017, 028, 042 g; TD-034, TD-048; A26): item.get's brought_in shown as
// "Brought in: <old job> · Kept · Date from the old list: 4 Apr 2026 (from the seed name)" and the disclosure "Old list" with
// the mock-up's row labels; links are text with Copy, never opened; claims_dropped is told; the block sits in the scrolling
// facts panel of the existing viewer.
const dom = setupDom();
const fake = createAdoptFake();
installTauri(dom, fake as unknown as Fake);
const copied: string[] = [];
Object.defineProperty(dom.window.navigator, "clipboard", { configurable: true, value: { writeText: async (text: string) => { copied.push(text); } } });

const { cleanup, fireEvent, render, waitFor, within } = await import("@testing-library/react");
const { hydrateUiPreferences } = await import("../src/lib/persist.ts");
await hydrateUiPreferences();
const { ViewerBroughtIn, claimedText, laneText, oldListFields, oldRowHead } = await import("../src/features/sourcebook/ViewerBroughtIn.tsx");
const { SourcebookPage } = await import("../src/features/sourcebook/SourcebookPage.tsx");
const { resetAdoptSession } = await import("../src/features/sourcebook/BroughtInTab.tsx");

beforeEach(() => {
  fake.reset();
  resetAdoptSession();
  copied.length = 0;
  fake.seedBatch("done");
});
afterEach(cleanup);

test("the block: Brought in, the lane and the date from the old list with its basis; Old list stays closed until asked", async () => {
  const ui = render(createElement(ViewerBroughtIn, { itemId: "item-000" }));
  const block = await ui.findByTestId("sb-viewer-brought-in");
  assert.deepEqual([block.tagName, block.getAttribute("data-agent-action-id"), block.getAttribute("data-agent-effect-class")], ["DL", "sb-viewer-brought-in", "read_only"]);
  assert.deepEqual(fake.of("sourcebook.item.get").map((call) => call.input), [{ item_id: "item-000" }]);
  assert.equal(block.querySelector("dt")?.textContent, "Brought in");
  const line = block.querySelector("dd")!;
  assert.equal(line.querySelector(".sb-batchname")?.textContent, LABEL);
  assert.equal(line.querySelector(".sb-batchname")?.getAttribute("title"), LABEL);
  assert.equal(line.querySelector(".sb-bi-claimed")?.textContent, "Date from the old list: 4 Apr 2026 (from the seed name)");
  const summary = block.querySelector("summary")!;
  assert.deepEqual([summary.textContent, summary.getAttribute("data-agent-action-id"), summary.getAttribute("aria-expanded")], ["Old list (2 rows)", "sb-viewer-old-list", "false"]);
  assert.equal(block.querySelectorAll("[data-testid='sb-viewer-old-row']").length, 0);
  assert.match(line.textContent ?? "", new RegExp(`^${LABEL} · Kept · Date from the old list`));
});

test("Old list: each row's head, the mock-up's labels, links as text with Copy (never opened), the closing note", async () => {
  const ui = render(createElement(ViewerBroughtIn, { itemId: "item-000" }));
  const block = await ui.findByTestId("sb-viewer-brought-in");
  fireEvent.click(block.querySelector("summary")!);
  const rows = [...block.querySelectorAll("[data-testid='sb-viewer-old-row']")];
  assert.equal(rows.length, 2);
  assert.deepEqual(rows.map((row) => row.querySelector(".sb-oldhead")?.textContent), ["media items list, line 1,204", "small pictures list, line 88"]);
  const pairs = (row: Element) => [...row.querySelectorAll("dt")].map((dt) => [dt.textContent, dt.nextElementSibling?.querySelector(".sb-oldlink")?.textContent ?? dt.nextElementSibling?.textContent]);
  assert.deepEqual(pairs(rows[0]), [
    ["Old page", "https://example.org/fansite_g/status/1910000000000000001"],
    ["Picture link", "https://example.org/media/Gx1a2b3c4d.jpg?name=orig"],
    ["Old title", "260404 MUSIC CORE daily fan meeting"],
    ["Old file name", "01_seed_kpopping_260404_music_core_daily_fanmeeting.jpg"],
    ["Source family", "kpopping"],
    ["Account", "@fansite_g"],
  ]);
  assert.deepEqual(pairs(rows[1]), [["Old page", "https://example.org/gallery/260404-music-core"], ["Old title", "Music Core 260404"], ["Source family", "fansite gallery"]]);
  const copies = within(block).getAllByRole("button", { name: /^Copy / });
  assert.deepEqual(copies.map((button) => [button.getAttribute("aria-label"), button.getAttribute("data-agent-action-id"), button.getAttribute("data-agent-effect-class")]), [
    ["Copy old page link", "sb-viewer-brought-in-copy.old_page.1", "read_only"],
    ["Copy picture link", "sb-viewer-brought-in-copy.picture_link.2", "read_only"],
    ["Copy old page link", "sb-viewer-brought-in-copy.old_page.3", "read_only"],
  ]);
  fireEvent.click(copies[1]);
  await waitFor(() => assert.deepEqual(copied, ["https://example.org/media/Gx1a2b3c4d.jpg?name=orig"]));
  assert.ok(await within(block).findByText("Copied"));
  assert.equal(block.querySelectorAll("a").length, 0, "no link VoxVulgi could open");
  assert.equal(block.querySelector(".sb-oldnote")?.textContent, "Links are text; VoxVulgi never opens them.");
  fireEvent.click(block.querySelector("summary")!);
  assert.equal(block.querySelectorAll("[data-testid='sb-viewer-old-row']").length, 0);
});

test("no block for an item never brought in; claims_dropped is told; an item found by two old jobs has two lines", async () => {
  const none = render(createElement(ViewerBroughtIn, { itemId: "item-100" }));
  await waitFor(() => assert.equal(fake.of("sourcebook.item.get").length, 1));
  await new Promise((resolve) => setTimeout(resolve, 10));
  assert.equal(none.container.childElementCount, 0);
  cleanup();
  const capture = fake.captures.get(`${BATCH}.item-000`)!;
  capture.claims_dropped = 3;
  fake.captures.set(`${OTHER_BATCH}.item-000`, { ...capture, lane: "small", lanes: ["small"], claim_day: 0, claim_day_basis: null, claims: [CLAIMS[1]], claims_dropped: 0 });
  const ui = render(createElement(ViewerBroughtIn, { itemId: "item-000" }));
  const block = await ui.findByTestId("sb-viewer-brought-in");
  assert.deepEqual([...block.querySelectorAll(":scope > .sb-fact > dt")].map((dt) => dt.textContent), ["Brought in", "Brought in"]);
  assert.deepEqual([...block.querySelectorAll("summary")].map((summary) => summary.textContent), ["Old list (2 rows; 3 more not kept)", "Old list (1 row)"]);
  assert.match(block.textContent ?? "", /task_other · Small · No date in the old list/);
});

test("the block's words: the six bases, no date, a picture in two folders, row heads and the fields each row may lack", () => {
  for (const [basis, words] of [["event_date", "event date"], ["event_date_token", "event date token"], ["label", "event label"], ["event_id", "event id"], ["seed", "seed name"], ["file_name", "file name"]]) {
    assert.equal(claimedText({ claim_day: 20251231, claim_day_basis: basis }), `Date from the old list: 31 Dec 2025 (from the ${words})`);
  }
  assert.equal(claimedText({ claim_day: 0, claim_day_basis: null }), "No date in the old list");
  assert.equal(laneText({ lane: "kept", lanes: ["kept"] }), "Kept");
  assert.equal(laneText({ lane: "rejects", lanes: ["kept", "rejects"] }), "Your rejects (also kept)");
  assert.equal(oldRowHead({ ledger: "media_items", line: 12345 }), "media items list, line 12,345");
  assert.equal(oldRowHead({ ledger: "sub1080", line: 3 }), "small pictures list, line 3");
  assert.deepEqual(oldListFields({ ledger: "media_items", line: 1, canonical_filename: "a.jpg", source: { source_url: "https://example.org/p", event_label: "260101 stage" } }).map((field) => [field.label, field.value, field.link]), [
    ["Old page", "https://example.org/p", true], ["Old title", "260101 stage", false], ["Old file name", "a.jpg", false],
  ]);
  assert.deepEqual(oldListFields({ ledger: "sub1080", line: 2 }), []);
});

test("in the gallery's viewer the block sits in the scrolling facts panel after Who and before the facts; the stage is unchanged", async (t: TestContext) => {
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 600);
  t.mock.getter(dom.window.Element.prototype, "clientWidth", () => 800);
  const ui = render(createElement(SourcebookPage, { visible: true }));
  fireEvent.click(ui.getByRole("tab", { name: "Gallery" })); // WP-0362: the page opens on Calendar
  fireEvent.click(await ui.findByRole("button", { name: /^Open picture 1:/ }));
  const viewer = await ui.findByRole("dialog", { name: "Viewer" });
  const block = await within(viewer).findByTestId("sb-viewer-brought-in");
  const about = viewer.querySelector(".sb-viewer-about")!;
  assert.ok(about.contains(block), "inside the meta panel, which scrolls (WP-0360 D1)");
  assert.equal(viewer.querySelector(".sb-viewer-stage")!.contains(block), false, "nothing new over the picture");
  const order = [...about.children].map((child) => child.getAttribute("data-testid"));
  assert.ok(order.indexOf("sb-viewer-who") < order.indexOf("sb-viewer-brought-in") && order.indexOf("sb-viewer-brought-in") < order.indexOf("sb-viewer-facts"), order.join(","));
  assert.equal(ui.queryByTestId("sb-viewer-scope"), null, "the gallery's viewer has no shelf scope");
});
