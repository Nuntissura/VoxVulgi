import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import test, { afterEach, beforeEach, type TestContext } from "node:test";
import { fileURLToPath } from "node:url";
import { createElement } from "react";
import { installTauri, setupDom, type Fake } from "./wp0360FakeSourcebook.ts";
import { JOB_ROOT, createAdoptFake } from "./wp0365FakeAdopt.ts";

// WP-0365 MT-05 layout at the hidden 800 x 600 window and at 1280 x 800 (VV-0365-POLICY-029, TD-040; A26, A27; the WP-0360
// D1 and D2 and WP-0361 lessons): the Sourcebook frame is about 314 px tall at 800 x 600, so the report is the tab's one
// scroller with the folder strip above and the Bring in bar below it always reachable; with old jobs the batch lines stay
// above the shelf, which scrolls under its sticky day headers; lines wrap instead of overlapping; long names break or end in
// an ellipsis; the viewer's picture keeps its 183 px. jsdom has no layout engine, so the rules are read from sourcebook.css
// and the room is computed with the frame the hidden app measured (WP-0360) and the mock-up's 1280 x 800 frame.
const dom = setupDom();
const fake = createAdoptFake();
installTauri(dom, fake as unknown as Fake);
Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: class { observe() {} unobserve() {} disconnect() {} } });

const { cleanup, fireEvent, render, waitFor, within } = await import("@testing-library/react");
const { hydrateUiPreferences } = await import("../src/lib/persist.ts");
await hydrateUiPreferences();
const { SourcebookPage } = await import("../src/features/sourcebook/SourcebookPage.tsx");
const { resetAdoptSession } = await import("../src/features/sourcebook/BroughtInTab.tsx");
const { setSourcebookSurface } = await import("../src/features/sourcebook/galleryModel.ts");

const desktop = fileURLToPath(new URL("..", import.meta.url));
const css = readFileSync(join(desktop, "src", "features", "sourcebook", "sourcebook.css"), "utf8");

/** A CSS rule's declarations, by its exact selector (outside media queries unless `inside` names one). */
function rule(selector: string, inside = ""): string {
  const scope = inside ? css.slice(css.indexOf(inside)) : css;
  const escaped = selector.replace(/[.*+?^${}()|[\]\\>]/g, "\\$&");
  const match = new RegExp(`(^|[\\n}])\\s*${escaped} \\{`).exec(scope);
  assert.ok(match, selector);
  const at = match.index + match[0].length;
  return scope.slice(at, scope.indexOf("}", at));
}

// The Sourcebook frame as the hidden app measured it (WP-0360, also used by WP-0361) and the 1280 x 800 frame of the mock-up.
const FRAMES = { "800x600": { width: 756, height: 314 }, "1280x800": { width: 1236, height: 514 } };
// Heights of one line of each kind at the tab's 0.82rem text (13 px, line 1.3) with the strip paddings of sourcebook.css.
const H = { head: 43, strip: 43, control: 30, textLine: 18, gap: 4, rl: 26, dayhead: 29, tile: 115, tileGap: 8 };
// Widths at 12.8 px button text (about 6.6 px a character, 22 px padding) and 13 px text (about 6.6 px a character).
const W = (characters: number, padding = 0) => Math.ceil(characters * 6.6) + padding;

beforeEach(() => { fake.reset(); resetAdoptSession(); });
afterEach(() => { cleanup(); setSourcebookSurface({ visible: false, tab: "gallery" }); });

async function openTab(t: TestContext) {
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 600);
  t.mock.getter(dom.window.Element.prototype, "clientWidth", () => 800);
  t.mock.method(console, "log", () => undefined);
  const ui = render(createElement("div", { className: "app-shell" }, createElement("main", { className: "content" }, createElement(SourcebookPage, { visible: true }))));
  fireEvent.click(ui.getByRole("tab", { name: "Gallery" })); // WP-0362: the page opens on Calendar
  await ui.findByRole("button", { name: /^Open picture 1:/ });
  fireEvent.click(ui.getByRole("tab", { name: "Brought in" }));
  return ui;
}
/** The children's classes; the settle signal's own class on the shelf (sb-tiles-settled) is left out. */
const children = (root: Element) => [...root.children].map((child) => [...child.classList].filter((name) => name !== "sb-tiles-settled").join(" "));

test("the tab fills the page as a column; only the report or the shelf grows and scrolls; every other line keeps its height", () => {
  for (const declaration of [/flex: 1 1 auto;/, /min-height: 0;/, /display: flex;/, /flex-direction: column;/]) assert.match(rule(".sb-brought"), declaration);
  assert.match(rule(".sb-brought > *"), /flex: 0 0 auto;/);
  for (const declaration of [/flex: 1 1 auto;/, /min-height: 0;/]) assert.match(rule(".sb-brought > .sb-report, .sb-brought > .sb-shelf"), declaration);
  for (const selector of [".sb-report", ".sb-shelf"]) {
    assert.match(rule(selector), /overflow-y: auto;/, selector);
    assert.match(rule(selector), /overflow-x: hidden;/, selector);
  }
  assert.doesNotMatch(rule(".sb-approve"), /overflow/, "the Bring in bar never scrolls away or clips");
  for (const declaration of [/position: sticky;/, /top: 0;/, /z-index: 2;/]) assert.match(rule(".sb-dayhead"), declaration);
  assert.match(rule(".sb-shelfgrid"), /grid-template-columns: repeat\(auto-fill, 92px\);/);
  for (const declaration of [/max-height: 112px;/, /overflow-y: auto;/]) assert.match(rule(".sb-accwrap"), declaration);
  for (const declaration of [/max-height: 120px;/, /overflow-y: auto;/]) assert.match(rule(".sb-snames"), declaration);
  // The page frame keeps clipping (WP-0361), so nothing escapes it.
  assert.match(rule(".sb-page"), /overflow: hidden;/);
});

test("lines wrap instead of overlapping; long names break or end in an ellipsis; the narrow window drops the label column", () => {
  for (const selector of [".sb-bline", ".sb-shelfhead", ".sb-rl", ".sb-approve", ".sb-warnline", ".sb-dayhead", "details.sb-prob > summary", ".sb-strip"]) assert.match(rule(selector), /flex-wrap: wrap;/, selector);
  for (const selector of [".sb-fpath", ".sb-snames li", ".sb-oldrow dd", ".sb-oldlink", ".sb-biline", ".sb-rl"]) assert.match(rule(selector), /overflow-wrap: anywhere;/, selector);
  for (const selector of [".sb-page .sb-blabel", ".sb-batchname", ".sb-acch", ".sb-rjob"]) {
    assert.match(rule(selector), /text-overflow: ellipsis;/, selector);
    assert.match(rule(selector), /white-space: nowrap;/, selector);
  }
  assert.match(rule(".sb-page .sb-blabel"), /max-width: 230px;/);
  assert.match(rule(".sb-folder input[type=\"text\"]"), /min-width: 0;/);
  assert.match(rule(".sb-approve .sb-approve-counts"), /flex: 1 1 100%;/);
  assert.match(rule(".sb-warnline"), /flex: 1 1 100%;/);
  const narrow = css.slice(css.lastIndexOf("@media (max-width: 960px)"));
  assert.match(narrow, /\.sb-rl-k \{ min-width: 0; \}/);
  assert.match(narrow, /\.sb-snames \{ margin-left: 12px; \}/);
});

test("the room at 800 x 600 and 1280 x 800: the report keeps lines between the folder strip and the Bring in bar; the shelf keeps a day header and a tile row; the head fits one line", () => {
  // Worst case of the bar: another disk (the warning wraps to two lines at 800 px), the tick, the book box and the button.
  const tick = W(34, 22);
  const book = W(23) + 6 + 210;
  const button = W(23, 22);
  const warning = W(150) + W(30, 22);
  for (const [name, frame] of Object.entries(FRAMES)) {
    const inner = frame.width - 8;
    const warningLines = Math.ceil(warning / inner);
    const controlRows = tick + book + button + 2 * 12 <= inner ? 1 : 2;
    const bar = warningLines * H.textLine + 6 + H.gap + controlRows * H.control + (controlRows - 1) * H.gap + H.gap + H.textLine + 9;
    const report = frame.height - H.head - H.strip - bar;
    if (name === "800x600") assert.ok(report >= 3 * H.rl, `${name}: the report keeps ${report} px (three lines) and scrolls for the rest`);
    else assert.ok(report >= 300, `${name}: the report keeps ${report} px`);
    // The batch line: label (at most 230 px), state, counts, accounts and Check again wrap to three lines at 800 px.
    const pieces = [230, W(25, 16), W(76), W(64), W(24, 22)];
    let lines = 1;
    let used = 0;
    for (const width of pieces) {
      if (used && used + 10 + width > inner) { lines += 1; used = width; } else used += (used ? 10 : 0) + width;
    }
    const batch = lines * (H.control - 4) + 10;
    const shelfHead = (W(12) + 205 + W(40) + 20 <= inner ? 1 : 2) * H.control + 10;
    const shelf = frame.height - H.head - batch - shelfHead;
    assert.ok(shelf >= H.dayhead + 0.8 * H.tile, `${name}: the shelf keeps ${shelf} px: a sticky day header and most of a tile row; it scrolls for the rest`);
    // The head: title, three tabs, Bring pictures in from an old job… and ? (14 px gaps) fit one line.
    const head = 124 + W(7, 22) + W(8, 22) + W(10, 22) + W(34, 22) + 32 + 4 * 14 + 8;
    assert.ok(head <= frame.width, `${name}: the head needs ${head} px of ${frame.width}`);
  }
});

test("the DOM at 800 x 600: the report between the folder strip and the bar; while checking only the status line; with old jobs the batch line, the shelf head and the shelf", async (t) => {
  const ui = await openTab(t);
  fireEvent.click(await ui.findByRole("button", { name: "Bring pictures in from an old job…" }));
  const tab = ui.getByTestId("sb-brought-in");
  assert.deepEqual(children(tab), ["sb-strip sb-folder", "sb-flowhint"]);
  fake.adopt.runningReads = 1_000;
  fake.adopt.variant = "other";
  fireEvent.change(ui.getByRole("textbox", { name: "Old job folder" }), { target: { value: JOB_ROOT } });
  fireEvent.click(ui.getByRole("button", { name: "Check" }));
  await waitFor(() => assert.deepEqual(children(tab), ["sb-strip sb-folder", "sb-runline"]));
  fake.adopt.runningReads = 0;
  await waitFor(() => assert.deepEqual(children(tab), ["sb-strip sb-folder", "sb-report", "sb-approve"]), { timeout: 3_000 });
  const report = ui.getByTestId("sb-adopt-report");
  assert.deepEqual([...tab.querySelectorAll("[data-agent-scroll-region='true']")], [report], "one scroller in the tab");
  assert.equal(report.contains(ui.getByTestId("sb-adopt-approve")), false, "the bar stays under the report");
  assert.equal(ui.getByTestId("sb-adopt-approve").querySelector("select")?.tagName, "SELECT", "the book box is the native list: no popover to place inside the frame");
  assert.equal(ui.container.querySelectorAll(".sb-pop").length, 0);
  cleanup();

  fake.reset();
  resetAdoptSession();
  fake.seedBatch("done");
  const shelfUi = await openTab(t);
  const shelfTab = await shelfUi.findByTestId("sb-brought-in");
  await waitFor(() => assert.ok(shelfUi.getByTestId("sb-shelf").querySelector(".sb-tile")));
  assert.deepEqual(children(shelfTab), ["sb-adopt-batchrow", "sb-shelfhead", "sb-shelf"]);
  const shelf = shelfUi.getByTestId("sb-shelf");
  assert.deepEqual([...shelfTab.querySelectorAll("[data-agent-scroll-region='true']")], [shelf]);
  assert.ok([...shelf.querySelectorAll(".sb-dayhead")].every((head) => head.parentElement?.className === "sb-dayblock" && head.nextElementSibling?.className === "sb-shelfgrid"), "each header sticks within its own day");
  fireEvent.click(within(shelfUi.getByTestId("sb-shelf-day-20260404")).getByRole("button", { name: "Select this day" }));
  await shelfUi.findByTestId("sb-selection-bar");
  assert.deepEqual(children(shelfTab), ["sb-adopt-batchrow", "sb-shelfhead", "sb-selline", "sb-shelf"], "the selection bar sits between the shelf head and the shelf");
  fireEvent.click(shelfUi.getByTestId(`sb-adopt-batch-${"a1".repeat(32)}`).querySelector("summary")!);
  assert.deepEqual(children(shelfTab.querySelector(".sb-adopt-batchrow")!), ["sb-bline", "sb-accwrap"], "the accounts list opens under its batch line, outside the shelf");
});

test("the viewer keeps its picture at 183 px or more: the Brought in block sits in the scrolling facts panel", () => {
  assert.match(rule(".sb-viewer-stage"), /min-height: calc\(183px \+ 24px\);/);
  for (const declaration of [/flex: 0 1 auto;/, /min-height: 0;/, /overflow-y: auto;/]) assert.match(rule(".sb-viewer-meta"), declaration);
  assert.doesNotMatch(rule(".sb-oldrow"), /overflow|position/, "the Old list rows flow inside the scrolling panel");
  assert.match(rule(".sb-viewer .sb-oldrow button"), /min-height: 20px;/, "Copy is small next to its link");
  assert.ok(600 - 47 - (183 + 24) >= 300, "the meta panel keeps about 346 px and scrolls");
});
