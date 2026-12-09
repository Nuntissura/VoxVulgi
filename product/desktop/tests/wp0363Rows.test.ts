import assert from "node:assert/strict";
import test, { afterEach, beforeEach, type TestContext } from "node:test";
import { createElement } from "react";
import { installTauri, setupDom, type Fake } from "./wp0360FakeSourcebook.ts";
import { BRUSSELS, hex } from "./wp0362FakeCalendar.ts";
import { cellOf, createDepthFake } from "./wp0363FakeDepth.ts";

// WP-0363 MT-05 rows (decisions row, picture-tiles, colour-run; VV-0363-POLICY-007, 008; A19 f, A22, A42): a past event with a cell
// shows one mark at the end of its second line, a button with its glyph and the label only; its title and accessible name begin
// with the label and carry the reason's sentence and "As of"; it opens the event page; upcoming rows, rows without a cell and the
// folded lines show none; the tab follows a page answer's depth_run_id and reads again when the run ends; a picture tile of the
// backend's kind `picture` asks for its tile. Node 24: presence checks only, never an assert on a DOM node.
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

async function openCalendar(t: TestContext, showAll = false) {
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 600);
  t.mock.getter(dom.window.Element.prototype, "clientWidth", () => 800);
  t.mock.method(console, "log", () => undefined);
  const ui = render(createElement("div", { className: "app-shell" }, createElement("main", { className: "content" }, createElement(SourcebookPage, { visible: true }))));
  await waitFor(() => assert.ok(ui.getAllByTestId("sb-cal-row").length > 0));
  if (showAll) {
    fireEvent.click(ui.container.querySelector<HTMLElement>('[data-agent-action-id="sb-cal-show-all"]')!);
    await waitFor(() => assert.ok(ui.queryByText("Rehearsal") !== null));
  }
  return ui;
}
const rowOf = (root: HTMLElement, eventId: string) => root.querySelector<HTMLElement>(`[data-testid="sb-cal-row"][data-event-id="${eventId}"]`)!;
const markOf = (root: HTMLElement, eventId: string) => rowOf(root, eventId).querySelector<HTMLElement>("[data-testid='sb-cal-row-depth']");
const facts = (mark: HTMLElement | null) => mark === null ? null : {
  className: mark.className, glyph: mark.querySelector(".sb-dg")?.className, hidden: mark.querySelector(".sb-dg")?.getAttribute("aria-hidden"), text: mark.textContent,
  title: mark.getAttribute("title"), name: mark.getAttribute("aria-label"), id: mark.getAttribute("data-agent-action-id"), effect: mark.getAttribute("data-agent-effect-class"),
  label: mark.getAttribute("data-depth-label"), colour: mark.getAttribute("data-depth-colour"), tag: mark.tagName, inLine2: mark.parentElement?.classList.contains("sb-cl2"), last: mark.parentElement?.lastElementChild === mark,
};

test("each label on its row: the glyph and the label words only, the colour class, the title and name beginning with the label with the sentence and As of", async (t) => {
  const ui = await openCalendar(t, true);
  const root = ui.container;
  await waitFor(() => assert.ok(markOf(root, MMA) !== null));
  const expected: Array<[string, string, string, string, string]> = [
    [MMA, "green", "dug", "Dug: 22 of 23 known sources", "Dug: 22 of 23 known sources. Every source VoxVulgi can read was read to its end after this event, and nothing they list from these days is still to download. 1 known source is out of reach. As of 7 Dec 2026."],
    [YEOUIDO, "amber", "partly", "Partly", "Partly. 2 listed items are not downloaded yet. As of 7 Dec 2026."],
    [AIRPORT_JOB, "grey", "before", "Before her archives start (30 Sep 2025)", "Before her archives start (30 Sep 2025). Every source VoxVulgi can read starts after this event. The earliest first upload is 30 Sep 2025. As of 7 Dec 2026."],
    [CONCERT, "grey", "nosource", "No source VoxVulgi can read yet", "No source VoxVulgi can read yet. No source is linked to this event's subjects yet. Link a subscription on a subject's page."],
    [FANSIGN, "grey", "notstarted", "Not started", "Not started. 3 sources are not finished for this event; the list says why. As of 7 Dec 2026."],
  ];
  for (const [eventId, colour, glyph, label, title] of expected) {
    const got = facts(markOf(root, eventId));
    assert.ok(got !== null, label);
    assert.deepEqual(got, {
      className: `sb-dchip sb-dchip-${colour}`, glyph: `sb-dg sb-dg-${glyph}`, hidden: "true", text: label, title, name: title, id: `sb-cal-row-depth-${eventId}`, effect: "read_only",
      label: got.label, colour, tag: "BUTTON", inLine2: true, last: true,
    }, label);
    assert.ok(title.startsWith(`${label}.`), "the name begins with the visible words (WCAG 2.5.3)");
    const sentence = title.slice(label.length + 2).replace(/ As of 7 Dec 2026\.$/, "");
    assert.ok(!rowOf(root, eventId).textContent!.includes(sentence), `${label}: no reason words on the row`);
  }
  assert.deepEqual(expected.map(([eventId]) => markOf(root, eventId)?.getAttribute("data-depth-label")), ["dug", "partly", "before_start", "no_source", "not_started"]);
  // Upcoming rows (even with a cell), rows without a cell and the folded line show none.
  assert.ok(markOf(root, YES24) === null, "upcoming: no mark");
  assert.ok(markOf(root, BARE) === null, "no cell: no mark");
  const fold = ui.getByTestId("sb-cal-folded-2025");
  assert.equal(fold.querySelectorAll("[data-testid='sb-cal-row-depth']").length, 0, "the folded line shows no mark");
  assert.equal(rowOf(root, BARE).querySelector(".sb-cl2")?.textContent, "0 pictures", "a row without a cell keeps today's line");
  assert.equal(rowOf(root, YEOUIDO).querySelector(".sb-cl2")?.textContent, "6 picturesPartly", "the mark follows the counts at the end of line 2");
  // The row's own buttons are unchanged; the mark is one more button with its own id.
  assert.deepEqual(within(rowOf(root, AIRPORT_JOB)).getAllByRole("button").map((button) => button.getAttribute("data-agent-action-id")),
    [`sb-cal-row-depth-${AIRPORT_JOB}`, `sb-cal-row-confirm-${AIRPORT_JOB}`, `sb-cal-row-${AIRPORT_JOB}`]);
});

test("the mark opens the event page", async (t) => {
  const ui = await openCalendar(t);
  await waitFor(() => assert.ok(markOf(ui.container, YEOUIDO) !== null));
  fireEvent.click(markOf(ui.container, YEOUIDO)!);
  await waitFor(() => assert.equal(ui.getByTestId("sb-event-head").querySelector(".sb-evname")?.textContent, "Fan sign, Yeouido"));
});

test("A19 f: the tab follows a page answer's depth_run_id with the run polling and reads the page and the strip once more when it ends", async (t) => {
  fake.depth.pageRunIds.push("colour-run-page");
  fake.colourRun("colour-run-page", () => { fake.depth.cells.set(MMA, cellOf("partly", "not_downloaded", { n: 21, m: 23, a: 1 })); });
  const ui = await openCalendar(t);
  await waitFor(() => assert.equal(markOf(ui.container, MMA)?.textContent, "Dug: 22 of 23 known sources"));
  const pages = fake.of("sourcebook.calendar.page").length;
  const strips = fake.of("sourcebook.calendar.strip").length;
  await waitFor(() => assert.equal(markOf(ui.container, MMA)?.textContent, "Partly"), { timeout: 5000 });
  assert.ok(fake.of("sourcebook.run.status").filter((call) => call.input.run_id === "colour-run-page").length >= 2, "followed with the run polling");
  await waitFor(() => assert.equal(fake.of("sourcebook.calendar.strip").length, strips + 1));
  assert.equal(fake.of("sourcebook.calendar.page").length, pages + 1, "read once more when the run ended");
  assert.equal(markOf(ui.container, MMA)?.getAttribute("title"), "Partly. 1 listed item is not downloaded yet. As of 7 Dec 2026.");
});

test("decision row, minor 18: line 2 is drawn for the mark also when the mark is its only content (CalendarRow source)", async () => {
  const { readFileSync } = await import("node:fs");
  const source = readFileSync(new URL("../src/features/sourcebook/CalendarRow.tsx", import.meta.url), "utf8");
  assert.match(source, /\{l2\.length \|\| monthAhead \|\| saved \|\| mark \? <div className="sb-cl2">/);
  assert.match(source, /const mark = !row\.upcoming && colours\.depth && colours\.colour/);
  assert.doesNotMatch(source, /colour\?: string \| null;/, "the ignored colour prop is dropped");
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
