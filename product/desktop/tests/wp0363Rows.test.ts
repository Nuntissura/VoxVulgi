import assert from "node:assert/strict";
import test, { afterEach, beforeEach, type TestContext } from "node:test";
import { createElement } from "react";
import { installTauri, setupDom, type Fake } from "./wp0360FakeSourcebook.ts";
import { BRUSSELS, hex } from "./wp0362FakeCalendar.ts";
import { cellOf, createDepthFake } from "./wp0363FakeDepth.ts";

const dom = setupDom();
const fake = createDepthFake();
installTauri(dom, fake as unknown as Fake);
Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: class { observe() {} unobserve() {} disconnect() {} } });

const { cleanup, fireEvent, render, waitFor, within } = await import("@testing-library/react");
const { hydrateUiPreferences } = await import("../src/lib/persist.ts");
await hydrateUiPreferences();
const { SourcebookPage } = await import("../src/features/sourcebook/SourcebookPage.tsx");
const { CalendarRow } = await import("../src/features/sourcebook/CalendarRow.tsx");
const { resetCalendarSession } = await import("../src/features/sourcebook/CalendarTab.tsx");
const { resetCalendarImport } = await import("../src/features/sourcebook/CalendarImport.tsx");
const { setCalendarClock } = await import("../src/features/sourcebook/calendarApi.ts");
const { setSourcebookSurface } = await import("../src/features/sourcebook/galleryModel.ts");
setCalendarClock(BRUSSELS);

const MMA = hex("MMA red carpet");
const YEOUIDO = hex("Fan sign, Yeouido");
const AIRPORT_JOB = hex("써머 #ODDYOUTH 공항");
const CONCERT = hex("ODD YOUTH 1st fan concert");
const FANSIGN = hex("Fansign");
const YES24 = hex("Yes24 fansign");
const CLUSTER = hex("cluster20250412");
const BARE = hex("Rehearsal");

beforeEach(() => {
  fake.reset();
  resetCalendarSession();
  resetCalendarImport();
  const summer = fake.subject("person", ["Summer"]);
  fake.seedCalendar(summer);
  fake.addEvent({ name: "Rehearsal", earliest_day: 20250105, subjects: [summer] });
  fake.depth.sourceCounts.set(MMA, 9);
  fake.depth.sourceCounts.set(YEOUIDO, 1);
  const cells = fake.depth.cells;
  cells.set(MMA, cellOf("dug", "dug", { n: 22, m: 23, out_of_reach: 1 }));
  cells.set(YEOUIDO, cellOf("partly", "not_downloaded", { n: 1, m: 2, a: 2 }));
  cells.set(AIRPORT_JOB, cellOf("before_start", "before_start", { m: 2, since_day: 20250930 }));
  cells.set(CONCERT, cellOf("no_source", "no_source", { as_of_day: null }));
  cells.set(FANSIGN, cellOf("not_started", "several", { m: 3, a: 3 }));
  cells.set(YES24, cellOf("dug", "dug", { n: 1, m: 1 }));
  cells.set(CLUSTER, cellOf("not_started", "never_checked", { m: 1 }));
});
afterEach(() => { cleanup(); setSourcebookSurface({ visible: false, tab: "gallery" }); });

async function openCalendar(t: TestContext) {
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 600);
  t.mock.getter(dom.window.Element.prototype, "clientWidth", () => 800);
  t.mock.method(console, "log", () => undefined);
  const ui = render(createElement("div", { className: "app-shell" }, createElement("main", { className: "content" }, createElement(SourcebookPage, { visible: true }))));
  fireEvent.click(ui.getByRole("tab", { name: "Calendar" }));
  await waitFor(() => assert.ok(ui.getAllByTestId("sb-cal-row").length > 0));
  return ui;
}
const rowOf = (root: HTMLElement, eventId: string) => root.querySelector<HTMLElement>(`[data-testid="sb-cal-row"][data-event-id="${eventId}"]`)!;
const markOf = (root: HTMLElement, eventId: string) => rowOf(root, eventId).querySelector<HTMLElement>("[data-testid='sb-cal-row-depth']");
test("source totals replace completion labels independently of subscription history", async (t) => {
  const ui = await openCalendar(t);
  const root = ui.container;
  for (const [id, label] of [[MMA, "9 sources"], [YEOUIDO, "1 source"], [YES24, "0 sources"], [BARE, "0 sources"]]) {
    const button = within(rowOf(root, id)).getByRole("button", { name: label + ". Open event" });
    assert.equal(button.textContent, label);
    assert.equal(button.getAttribute("data-agent-action-id"), `sb-cal-row-depth-${id}`);
    assert.equal(button.getAttribute("data-agent-effect-class"), "read_only");
    assert.ok(button.parentElement?.classList.contains("sb-cl2"));
  }
  assert.equal(root.querySelector("[data-depth-label], [data-depth-colour], .sb-dchip"), null);
  assert.equal(ui.getByTestId("sb-cal-folded-2025").querySelector("[data-testid='sb-cal-row-depth']"), null);
});

test("the mark opens the event page", async (t) => {
  const ui = await openCalendar(t);
  await waitFor(() => assert.ok(markOf(ui.container, YEOUIDO) !== null));
  fireEvent.click(markOf(ui.container, YEOUIDO)!);
  await waitFor(() => assert.equal(ui.getByTestId("sb-event-head").querySelector(".sb-evname")?.textContent, "Fan sign, Yeouido"));
});

test("A19 f: the tab follows a page answer's depth_run_id with the run polling and reads the page and the strip once more when it ends", async (t) => {
  fake.depth.pageRunIds.push("colour-run-page");
  fake.colourRun("colour-run-page", () => { fake.depth.sourceCounts.set(MMA, 10); fake.depth.cells.set(MMA, cellOf("partly", "not_downloaded", { n: 21, m: 23, a: 1 })); });
  const ui = await openCalendar(t);
  await waitFor(() => assert.equal(markOf(ui.container, MMA)?.textContent, "9 sources"));
  const pages = fake.of("sourcebook.calendar.page").length;
  const strips = fake.of("sourcebook.calendar.strip").length;
  await waitFor(() => assert.equal(markOf(ui.container, MMA)?.textContent, "10 sources"), { timeout: 5000 });
  assert.ok(fake.of("sourcebook.run.status").filter((call) => call.input.run_id === "colour-run-page").length >= 2, "followed with the run polling");
  await waitFor(() => assert.equal(fake.of("sourcebook.calendar.strip").length, strips + 1));
  assert.equal(fake.of("sourcebook.calendar.page").length, pages + 1, "read once more when the run ended");
});

function stubTiles() {
  const requests: Array<{ itemId: string; mediaPath: string }> = [];
  const states: string[] = [];
  const loader = { request: (request: { itemId: string; mediaPath: string }) => { requests.push(request); return { release() {} }; } };
  const registry = { register: () => ({ setState: (state: string) => { states.push(state); }, unregister() {} }) };
  return { requests, states, loader, registry };
}

function pastRow(tiles: Array<{ item_id: string; kind: string; duration_ms: number | null }>) {
  return {
    event_id: "e".repeat(64), name: "MMA red carpet", other_names: [], kind: "broadcast", day_text: "30 Nov 2025", earliest_day: 20251130, latest_day: 20251130, precision: "date",
    start_ms: null, offset_min: null, zone: null, venue: null, city: null, confirm_state: "confirmed", origin: "quick", label_basis: "operator", folded: false, vault_status: null,
    status_word: null, passed_unproven: false, subjects: [], pictures: 2, videos: 1, hidden: 0, by_date: 0, by_date_named: 0, placed_by_you: 0, tiles, attachments: 0, upcoming: false,
    colour: null, colour_reason: null, rev: 1,
  };
}

test("decision picture-tiles: a tile of the backend's kind `picture` asks the loader for its tile (and `image` still does; `other` has no preview)", () => {
  const stub = stubTiles();
  const items = new Map([["p1", { id: "p1", media_path: "D:\\m\\1.jpg" }], ["p2", { id: "p2", media_path: "D:\\m\\2.jpg" }], ["o1", { id: "o1", media_path: "D:\\m\\3.bin" }]]);
  const row = pastRow([{ item_id: "p1", kind: "picture", duration_ms: null }, { item_id: "p2", kind: "image", duration_ms: null }, { item_id: "o1", kind: "other", duration_ms: null }]);
  render(createElement(CalendarRow, {
    row: row as never, selected: false, onSelect: () => undefined, onOpen: () => undefined, onConfirm: () => undefined, onConfirmNamed: () => undefined,
    tiles: { items: items as never, loader: stub.loader as never, registry: stub.registry as never },
  }));
  assert.deepEqual(stub.requests.map((request) => request.itemId), ["p1", "p2"], "the picture tiles ask for their tile");
  assert.deepEqual(stub.states, ["no_preview"], "only the `other` tile has no preview");
});

test("decision picture-tiles in the tab: the fake answers the backend's word `picture` and the row draws its four tiles", async (t) => {
  const ui = await openCalendar(t);
  await waitFor(() => assert.equal(rowOf(ui.container, MMA).querySelectorAll("[data-testid='sb-cal-tile']").length, 4));
  const page = fake.of("sourcebook.calendar.page")[0];
  const answer = fake.handle("sourcebook.calendar.page", page.input, null) as { rows: Array<{ event_id: string; tiles: Array<{ kind: string }> }> };
  assert.deepEqual([...new Set(answer.rows.find((row) => row.event_id === MMA)!.tiles.map((tile) => tile.kind))], ["picture"]);
});
