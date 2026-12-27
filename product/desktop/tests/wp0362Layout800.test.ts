import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import test, { afterEach, beforeEach, type TestContext } from "node:test";
import { fileURLToPath } from "node:url";
import { createElement } from "react";
import { installTauri, setupDom, type Fake } from "./wp0360FakeSourcebook.ts";
import { BRUSSELS, createCalendarFake, hex, importReport } from "./wp0362FakeCalendar.ts";

// WP-0362 MT-05 layout at the hidden 800 x 600 window and at 1280 x 800 (VV-0362-POLICY-009, TD-048; decision calendar-view and
// s0-gaps 14; A39; the WP-0360 D1 and D2, WP-0361 and WP-0365 lessons): inside the Sourcebook frame (about 314 px tall at 800 x 600)
// the top line, the add line with its chips line and the year strip take at most 150 px; the list, the event page's body, No event
// yet and the import report are each the one scroller; rows are 64 px with 56 px tiles; nothing scrolls sideways at 800 px; lines
// wrap or end in an ellipsis; the viewer's picture keeps 183 px. jsdom has no layout engine, so the rules are read from
// sourcebook.css and the room is computed with the frame the hidden app measured (WP-0360) and the mock-up's 1280 x 800 frame.
const dom = setupDom();
const fake = createCalendarFake();
installTauri(dom, fake as unknown as Fake);
Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: class { observe() {} unobserve() {} disconnect() {} } });

const { cleanup, fireEvent, render, waitFor } = await import("@testing-library/react");
const { hydrateUiPreferences } = await import("../src/lib/persist.ts");
await hydrateUiPreferences();
const { SourcebookPage } = await import("../src/features/sourcebook/SourcebookPage.tsx");
const { resetCalendarSession } = await import("../src/features/sourcebook/CalendarTab.tsx");
const { resetCalendarImport } = await import("../src/features/sourcebook/CalendarImport.tsx");
const { setCalendarClock } = await import("../src/features/sourcebook/calendarApi.ts");
const { setSourcebookSurface } = await import("../src/features/sourcebook/galleryModel.ts");
setCalendarClock(BRUSSELS);

const desktop = fileURLToPath(new URL("..", import.meta.url));
const css = readFileSync(join(desktop, "src", "features", "sourcebook", "sourcebook.css"), "utf8").replace(/\r\n/g, "\n");
const calendarCss = css.slice(css.indexOf("/* WP-0362 Calendar"));
/** A CSS rule's declarations, by its exact selector, within the WP-0362 block. */
function rule(selector: string): string {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\>]/g, "\\$&");
  const match = new RegExp(`(^|[\\n}])\\s*${escaped} \\{`).exec(calendarCss);
  assert.ok(match, selector);
  const at = match.index + match[0].length;
  return calendarCss.slice(at, calendarCss.indexOf("}", at));
}
const px = (declarations: string, property: string) => Number(new RegExp(`(?:^|;)\\s*${property}: (\\d+)px`).exec(declarations)?.[1] ?? NaN);

// The Sourcebook frame the hidden app measured (WP-0360) and the 1280 x 800 frame of the mock-up; the page head is 43 px.
const FRAMES = { "800x600": { width: 756, height: 314 }, "1280x800": { width: 1236, height: 514 } };
const HEAD = 43;

beforeEach(() => { fake.reset(); resetCalendarSession(); resetCalendarImport(); fake.seedCalendar(fake.subject("person", ["Summer"])); });
afterEach(() => { cleanup(); setSourcebookSurface({ visible: false, tab: "gallery" }); });

test("the top line, the add line, the chips line and the strip take at most 150 px; the list keeps two 64 px rows at 800 x 600", () => {
  const top = px(rule(".sb-ctop"), "height");
  const add = px(rule(".sb-addline"), "height");
  const chips = px(rule(".sb-chipsline"), "height");
  const stripRow = px(rule(".sb-yrow"), "height");
  assert.equal(px(rule(".sb-page .sb-yright button"), "height"), stripRow);
  assert.match(rule(".sb-yrow"), /grid-template-rows: 100%/);
  const stripHead = px(rule(".sb-yhead"), "height");
  // The strip: its padding (1 + 2 px), the month names and three open years, and its rule; the top and chips lines' rules.
  const strip = 3 + stripHead + 3 * stripRow + 1;
  const total = top + add + chips + strip + 2;
  assert.deepEqual([top, add, chips, stripHead, stripRow], [30, 30, 24, 14, 15]);
  assert.ok(total <= 150, `${total} px`);
  for (const [name, frame] of Object.entries(FRAMES)) {
    const list = frame.height - HEAD - total;
    const row = px(rule(".sb-crow"), "min-height");
    assert.equal(row, 64);
    assert.ok(list >= (name === "800x600" ? 2 : 5) * row - 10, `${name}: the list keeps ${list} px`);
  }
  // The strip folds to its one line (No event yet, the import flow, One line): 18 px and its paddings.
  assert.equal(px(rule(".sb-ycompact"), "height"), 18);
});

test("a row fits 800 px: day, the name column, four 56 px tiles and the buttons; nothing scrolls sideways; long text ends in an ellipsis or wraps", () => {
  assert.match(rule(".sb-crow"), /grid-template-columns: 108px minmax\(0, 1fr\) 236px 64px;/);
  assert.equal(px(rule(".sb-ctile"), "width"), 56);
  assert.equal(px(rule(".sb-ctile"), "height"), 56);
  assert.ok(4 * 56 + 3 * 4 <= 236, "four tiles fit their column");
  for (const [name, frame] of Object.entries(FRAMES)) {
    const main = frame.width - 12 - 8 - (108 + 236 + 64 + 3 * 8);
    assert.ok(main >= (name === "800x600" ? 280 : 700), `${name}: the name column keeps ${main} px`);
  }
  for (const selector of [".sb-clist", ".sb-cshelf", ".sb-evbody"]) {
    assert.match(rule(selector), /overflow-y: auto;/, selector);
    assert.match(rule(selector), /overflow-x: hidden;/, selector);
  }
  for (const selector of [".sb-cl1", ".sb-ctoday", ".sb-cstatus-text", ".sb-evname", ".sb-srclbl"]) assert.match(rule(selector), /text-overflow: ellipsis;/, selector);
  for (const selector of [".sb-cl2, .sb-cl3", ".sb-cheld", ".sb-srcline", ".sb-srcsub", ".sb-evhead", ".sb-attrow", ".sb-confirmline", ".sb-foldline", ".sb-mergehead"]) assert.match(rule(selector), /flex-wrap: wrap;/, selector);
  for (const selector of [".sb-ctop", ".sb-chipsline"]) {
    assert.match(rule(selector), /flex-wrap: nowrap;/, selector);
    assert.match(rule(selector), /overflow: hidden;/, `${selector} keeps its one line`);
  }
  for (const selector of [".sb-rawrow", ".sb-attlink", ".sb-vid"]) assert.match(rule(selector), /overflow-wrap: anywhere;/, selector);
  // The top line at 800 px: Who (label and the widest select), today, the switch and Show all with 8 px gaps.
  const W = (characters: number, padding = 0) => Math.ceil(characters * 6.3) + padding;
  const top = W(4) + 190 + W(36) + W(6, 16) + W(12, 16) + W(8, 16) + 5 * 8 + 8;
  assert.ok(top <= FRAMES["800x600"].width, `the top line needs ${top} px`);
});

test("the tab is a column: only one part grows and scrolls in each view; the page still clips", () => {
  for (const declaration of [/flex: 1 1 auto;/, /min-height: 0;/, /display: flex;/, /flex-direction: column;/]) assert.match(rule(".sb-cal"), declaration);
  assert.match(rule(".sb-cal > *"), /flex: 0 0 auto;/);
  assert.match(rule(".sb-cal > .sb-clist, .sb-cal > .sb-cshelf, .sb-cal > .sb-cflow, .sb-cal > .sb-cevent"), /flex: 1 1 auto;/);
  assert.match(rule(".sb-cevent > .sb-evbody"), /flex: 1 1 auto;/);
  assert.match(rule(".sb-cflow > .sb-report"), /flex: 1 1 auto;/);
  assert.match(rule(".sb-bhead"), /position: sticky;/);
  assert.match(rule(".sb-mergelist"), /max-height: 120px;/, "Merge into… lists at most a few rows and scrolls");
  assert.match(css, /\.sb-page \{[^}]*overflow: hidden;/);
});

async function open800(t: TestContext) {
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 600);
  t.mock.getter(dom.window.Element.prototype, "clientWidth", () => 800);
  t.mock.method(console, "log", () => undefined);
  const ui = render(createElement("div", { className: "app-shell" }, createElement("main", { className: "content" }, createElement(SourcebookPage, { visible: true }))));
  fireEvent.click(ui.getByRole("tab", { name: "Calendar" }));
  await waitFor(() => assert.ok(ui.getAllByTestId("sb-cal-row").length > 0));
  return ui;
}
const children = (root: Element) => [...root.children].map((child) => [...child.classList].filter((name) => name !== "sb-tiles-settled").join(" "));
const scrollers = (root: Element) => [...root.querySelectorAll("[data-agent-scroll-region='true']")].map((element) => element.getAttribute("data-testid"));

test("the DOM at 800 x 600 in each view: the fixed lines, then one scroller", async (t) => {
  const ui = await open800(t);
  const byId = (id: string) => ui.container.querySelector<HTMLElement>(`[data-agent-action-id="${id}"]`)!;
  const tab = ui.getByTestId("sb-calendar");
  assert.deepEqual(children(tab), ["sb-ctop", "sb-addline", "sb-chipsline", "sb-ystrip", "sb-clist"]);
  assert.deepEqual(scrollers(tab), ["sb-cal-list"]);
  fireEvent.click(byId("sb-cal-show-all"));
  await waitFor(() => assert.ok(ui.getByTestId("sb-cal-held")));
  assert.ok(ui.getByTestId("sb-cal-list").firstElementChild?.classList.contains("sb-cheld"), "the held-back line is the list's first row (s0-gaps 14)");
  fireEvent.click(byId(`sb-cal-row-${hex("MMA red carpet")}`));
  await waitFor(() => assert.ok(ui.getByTestId("sb-event-head")));
  const event = ui.getByTestId("sb-event-page");
  assert.deepEqual(children(event), ["sb-evhead", "sb-evbody"]);
  assert.deepEqual(scrollers(ui.getByTestId("sb-calendar")), ["sb-event-body"]);
  fireEvent.click(byId("sb-event-delete"));
  assert.deepEqual(children(event), ["sb-evhead", "sb-confirmline", "sb-evbody"]);
  fireEvent.click(byId("sb-event-back"));
  await waitFor(() => assert.ok(ui.getByTestId("sb-cal-list")));
  fireEvent.click(byId("sb-cal-show-all"));
  await waitFor(() => assert.ok(byId("sb-cal-import-open")));
  fireEvent.click(byId("sb-cal-import-open"));
  await waitFor(() => assert.deepEqual(children(ui.getByTestId("sb-calendar")), ["sb-ctop", "sb-addline", "sb-chipsline", "sb-ystrip sb-ystrip-one", "sb-cflow"]));
  fireEvent.click(byId("sb-cal-import-cancel"));
  fireEvent.change(ui.getByLabelText("Who:"), { target: { value: fake.subjects.keys().next().value } });
  fireEvent.click(byId("sb-cal-switch-unplaced"));
  await waitFor(() => assert.deepEqual(children(ui.getByTestId("sb-calendar")), ["sb-ctop", "sb-addline", "sb-chipsline", "sb-ystrip sb-ystrip-one", "sb-cshelf"]));
  assert.deepEqual(scrollers(ui.getByTestId("sb-calendar")), ["sb-cal-unplaced"]);
});

test("the gallery's Event, When and Where popovers are placed inside the frame like Tag ▾ (WP-0360 D2); the viewer keeps its picture at 183 px", () => {
  const gallery = readFileSync(join(desktop, "src", "features", "sourcebook", "Gallery.tsx"), "utf8").replace(/\r\n/g, "\n");
  assert.equal(gallery.split("const place = useFramePopover(open, anchor);").length - 1, 3);
  assert.match(gallery, /const next = placePopover\(\{ left: rect\.left, top: rect\.top, right: rect\.right, bottom: rect\.bottom \}, \{ width: POP_WIDTH, height: element\.scrollHeight \}, frameBox\(button\)\);/);
  assert.match(css, /\.sb-viewer-stage \{[^}]*min-height: calc\(183px \+ 24px\);/);
  assert.match(css, /\.sb-viewer-meta \{[^}]*overflow-y: auto;/);
  assert.doesNotMatch(rule(".sb-evacts"), /position|overflow/, "the events block flows inside the scrolling facts panel");
});

// D3 (A39): Show all has the pressed look of the Events | No event yet switch (the .sb-seg pressed colours).
test("D3: Show all is drawn pressed with the .sb-seg pressed colours while Show all is on", async (t) => {
  assert.match(css, /\.sb-seg button\[aria-pressed="true"\],\n\.sb-toggle\[aria-pressed="true"\] \{\n  color: #ffffff;\n  border-color: var\(--sb-aqua-edge\);\n  background: var\(--sb-aqua-face\);/);
  const ui = await open800(t);
  const showAll = ui.container.querySelector<HTMLElement>('[data-agent-action-id="sb-cal-show-all"]')!;
  assert.equal(showAll.className, "sb-toggle");
  assert.equal(showAll.getAttribute("aria-pressed"), "true");
  fireEvent.click(showAll);
  await waitFor(() => assert.equal(showAll.getAttribute("aria-pressed"), "false"));
});

// D10 (A39): at 800 x 600 the import check's report shows the Job line, the files table (head and two files) and the Events line
// above About … Bring in events, as mock-up import-report (order Job, files, Events). jsdom has no layout engine, so the heights come
// from the hidden app's real layout before round 2: wp_runs/WP-0362/rem_mt06/proof/a39_import/import_report_audit.json (ui_audit
// rects, 800 x 600, build 0.2.1) and import_report_800x600_1796511031230.png. There the chips (hint) line was y 372 h 24, the one-line
// year strip y 396 h 23, the flow y 419 h 158, the folder line 28 (419 to 447), the report y 447 h 102, its Job line 28 (447 to the
// table at 475), the table h 80 (head and two files), the Events line y 555 h 28 (behind the bar) and the bar y 549 h 28. The line
// model below reproduces those measured heights from the CSS within 1 px, then computes the new ones from the round 2 rules.
const A39 = { chips: 24, strip: 23, flowY: 419, report: { y: 447, height: 102 }, tableY: 475, table: 80, events: 28, bar: 28 };
const app = readFileSync(join(desktop, "src", "App.css"), "utf8");
const rem = (declarations: string) => Number(/font-size: ([\d.]+)rem/.exec(declarations)?.[1] ?? NaN);
test("D10: the import report keeps the Job line, the files table and the Events line at 800 x 600 with 12 px to spare; the bar is one line", () => {
  assert.match(app, /:root \{[^}]*font-size: calc\(19px \* var\(--font-scale, 1\)\);[^}]*line-height: 1\.5;/, "the app's 19 px root and 1.5 line height");
  const root = 19;
  const calFont = rem(rule(".sb-cal"));
  const thFont = rem(/table\.sb-reptable th \{([^}]*)\}/.exec(css)![1]);
  const pathFont = rem(/\.sb-pathv \{([^}]*)\}/.exec(css)![1]);
  const globalTable = rem(/\ntable \{([^}]*)\}/.exec(app)![1]);
  assert.deepEqual([calFont, thFont, pathFont, globalTable], [0.82, 0.76, 0.78, 0.87]);
  // A text line: 2 + 2 px padding, the line box, the 1 px rule; a table line: 1 + 1 px padding, the tallest cell's line box, its rule.
  const textLine = (font: number, lh: number) => 2 + font * root * lh + 2 + 1;
  const tableLine = (fonts: number[], lh: number) => 1 + Math.max(...fonts) * root * lh + 1 + 1;
  // Before round 2 (1.5 line height, the table in the global 0.87rem font) the model gives the measured 28 and 80 px.
  const near = (model: number, measured: number, name: string) => assert.ok(Math.abs(model - measured) <= 1, `${name}: model ${model.toFixed(2)} px, measured ${measured} px`);
  near(textLine(calFont, 1.5), A39.report.y - A39.flowY, "folder line");
  near(textLine(calFont, 1.5), A39.tableY - A39.report.y, "Job line");
  near(textLine(calFont, 1.5), A39.events, "Events line");
  near(tableLine([thFont], 1.5) + 2 * tableLine([globalTable, pathFont], 1.5), A39.table, "table");

  // Round 2: the report's 1.25 line height, the table in the Calendar's own font; the folder line and the bar stay 28 px.
  assert.match(calendarCss, /\n\.sb-cflow > \.sb-report \{ padding: 0 4px 4px; line-height: 1\.25; \}/);
  assert.match(rule(".sb-cflow table.sb-reptable"), /table-layout: fixed; margin: 0; font-size: inherit;/);
  assert.match(rule(".sb-cflow .sb-rl"), /padding: 2px 0;/);
  assert.match(rule(".sb-cflow table.sb-reptable th, .sb-cflow table.sb-reptable td"), /padding: 1px 6px;/);
  assert.deepEqual([px(rule(".sb-cflow > .sb-folder"), "height"), px(rule(".sb-cflow > .sb-approve"), "height")], [28, A39.bar]);
  assert.match(rule(".sb-cflow > .sb-folder"), /flex-wrap: nowrap;/);
  assert.match(rule(".sb-cflow > .sb-approve"), /flex-wrap: nowrap;/);
  assert.match(rule(".sb-cflow > .sb-approve .sb-approve-counts"), /flex: 1 1 auto; order: 0; min-width: 0; overflow: hidden; text-overflow: ellipsis;/, "the counts stay on the bar's line");
  const lh = 1.25;
  const job = textLine(calFont, lh);
  const table = tableLine([thFont], lh) + 2 * tableLine([calFont, pathFont], lh);
  const events = textLine(calFont, lh);
  const needed = job + table + events + 4 /* the report's bottom padding */;
  // The report's room: the measured 102 px plus the hint line and the year strip, which fold while the report is open.
  const room = A39.report.height + A39.chips + A39.strip;
  assert.ok(room - needed >= 12, `the report keeps ${room} px; the Job line, the table and the Events line need ${needed.toFixed(1)} px`);
});

// D10: while a check or its report is open the hint line and the year strip fold (decision mt06-defects); they are back when the
// report closes (Cancel, or after Bring in events). Typing on the Add line brings the chips line back.
test("D10: the hint line and the year strip are not rendered while the import report is open and are back after Cancel and after Bring in", async (t) => {
  fake.cal.importReport = importReport({ subject_id: null, name: null });
  const ui = await open800(t);
  const byId = (id: string) => ui.container.querySelector<HTMLElement>(`[data-agent-action-id="${id}"]`);
  const tab = ui.getByTestId("sb-calendar");
  const check = async () => {
    if (byId("sb-cal-show-all")!.getAttribute("aria-pressed") !== "true") fireEvent.click(byId("sb-cal-show-all")!);
    await waitFor(() => assert.ok(byId("sb-cal-import-open") !== null));
    fireEvent.click(byId("sb-cal-import-open")!);
    await waitFor(() => assert.equal(tab.getAttribute("data-view"), "import"));
    assert.ok(ui.queryByTestId("sb-cal-chips") !== null && ui.queryByTestId("sb-cal-strip") !== null, "the folder step keeps the hint and the strip");
    fireEvent.change(byId("sb-cal-import-folder")!, { target: { value: "D:\\Old\\task_cwb_isrc_0007_01K9Z8Y7X6W5V4T3S2R1Q0P9N8" } });
    fireEvent.click(byId("sb-cal-import-check")!);
    await waitFor(() => assert.ok(ui.queryByTestId("sb-cal-import-report") !== null), { timeout: 5000 });
    assert.ok(ui.queryByTestId("sb-cal-chips") === null, "the hint line is folded");
    assert.ok(ui.queryByTestId("sb-cal-strip") === null, "the year strip is folded");
    assert.deepEqual(children(tab), ["sb-ctop", "sb-addline", "sb-cflow"]);
    // The mock-up's order: the Job line, the files table, the Events line.
    assert.deepEqual([...ui.getByTestId("sb-cal-import-report").children].slice(0, 3).map((child) => child.getAttribute("data-testid") ?? child.tagName.toLowerCase()), ["div", "table", "sb-cal-import-events"]);
  };
  await check();
  fireEvent.change(ui.getByLabelText("Add an event"), { target: { value: "summer fansign" } });
  await waitFor(() => assert.ok(ui.queryByTestId("sb-cal-chips") !== null, "typing brings the chips line back"));
  fireEvent.change(ui.getByLabelText("Add an event"), { target: { value: "" } });
  await waitFor(() => assert.ok(ui.queryByTestId("sb-cal-chips") === null));
  fireEvent.click(byId("sb-cal-import-cancel")!);
  await waitFor(() => assert.ok(ui.queryByTestId("sb-cal-chips") !== null && ui.queryByTestId("sb-cal-strip") !== null, "back after Cancel"));
  assert.ok(ui.queryByTestId("sb-cal-import-report") === null);
  await check();
  fireEvent.click(ui.getByTestId("sb-cal-import-start"));
  await waitFor(() => assert.equal(tab.getAttribute("data-view"), "events"), { timeout: 5000 });
  assert.ok(ui.queryByTestId("sb-cal-chips") !== null && ui.queryByTestId("sb-cal-strip") !== null, "back after Bring in events");
});

// D13 (A39): the gallery's When ▾ keeps From and To on one line with 26 px fields, so its help line stays inside the 800 x 600 frame.
test("D13: When ▾ puts From and To on one line inside the popover's width, with 26 px fields", () => {
  const gallery = readFileSync(join(desktop, "src", "features", "sourcebook", "Gallery.tsx"), "utf8").replace(/\r\n/g, "\n");
  assert.match(gallery, /<div className="sb-poprow sb-poprow-dates">\n\s*<label>From <input[^\n]*\n\s*<label>To <input/);
  assert.match(css, /\.sb-pop \.sb-poprow-dates \{ flex-wrap: nowrap; white-space: nowrap; \}/);
  const field = /\.sb-page \.sb-pop \.sb-poprow-dates input \{ width: (\d+)px; min-height: 26px; height: 26px;/.exec(css);
  assert.ok(field, "the date fields' rule");
  // The popover is 300 px with 8 px padding; "From" and "To" are about 32 and 16 px, each label has a 4 px gap, the row 6 px.
  assert.ok(32 + 4 + Number(field[1]) + 6 + 16 + 4 + Number(field[1]) <= 300 - 16, "From and To fit one line");
  // Its height: 8 + 26 + 4 (dates) + 30 + 4 (Apply, Clear) + three lines of help (3 x 16) + 8 stays inside the room under When ▾ at
  // 800 x 600: about 190 px from the popover's top (y 398) to the frame's bottom (y 588) in p20_ui_states/gallery_when_800x600, where
  // the two-line form (8 + 2 x 50 + 30 + 48 + 8 = 194 px) was cut.
  assert.ok(8 + 26 + 4 + 30 + 4 + 3 * 16 + 8 <= 190 - 40, "the one-line form leaves 40 px to spare");
});
