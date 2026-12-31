import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import test, { afterEach, beforeEach, type TestContext } from "node:test";
import { fileURLToPath } from "node:url";
import { createElement } from "react";
import { installTauri, setupDom, type Fake } from "./wp0360FakeSourcebook.ts";
import { BRUSSELS, hex } from "./wp0362FakeCalendar.ts";
import { cellOf, createDepthFake } from "./wp0363FakeDepth.ts";

// WP-0363 MT-05 layout at the hidden 800 x 600 window and at 1280 x 800 (decisions row, strip, colour-tokens, mockup; A22, A23, A35).
// jsdom has no layout engine, so heights are computed from sourcebook.css and App.css with the width model of
// wp0362Layout800.test.ts (6.3 px a character at the Calendar's 0.82rem, scaled by font size; the name column 756 - 12 - 8 -
// (108 + 236 + 64 + 3 x 8) = 304 px at 800 x 600): the three worst rows of decision row stay at most 88 px, a confirmed row with
// counts, a by-date line and "Partly" keeps one second line; the mark never breaks; the strip's shapes and sizes; the mark's own
// hover, pressed and focus rules outweigh App.css's button rules; the WP-0362 block's top block and 64 px rows stay as pinned; the
// rendered tab, event page and subject page keep one scroller each.
const dom = setupDom();
const fake = createDepthFake();
installTauri(dom, fake as unknown as Fake);
Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: class { observe() {} unobserve() {} disconnect() {} } });

const { cleanup, fireEvent, render, waitFor, within } = await import("@testing-library/react");
const { hydrateUiPreferences } = await import("../src/lib/persist.ts");
await hydrateUiPreferences();
const { SourcebookPage } = await import("../src/features/sourcebook/SourcebookPage.tsx");
const { resetCalendarSession } = await import("../src/features/sourcebook/CalendarTab.tsx");
const { setCalendarClock } = await import("../src/features/sourcebook/calendarApi.ts");
const { setSourcebookSurface } = await import("../src/features/sourcebook/galleryModel.ts");
setCalendarClock(BRUSSELS);

const desktop = fileURLToPath(new URL("..", import.meta.url));
const css = readFileSync(join(desktop, "src", "features", "sourcebook", "sourcebook.css"), "utf8");
const app = readFileSync(join(desktop, "src", "App.css"), "utf8");
const calendarCss = css.slice(css.indexOf("/* WP-0362 Calendar"), css.indexOf("/* WP-0363 Colours"));
const coloursCss = css.slice(css.indexOf("/* WP-0363 Colours"));
function ruleIn(text: string, selector: string): string {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\>]/g, "\\$&");
  const match = new RegExp(`(^|[\\n}])\\s*${escaped} \\{`).exec(text);
  assert.ok(match, selector);
  const at = match.index + match[0].length;
  return text.slice(at, text.indexOf("}", at));
}
const rule = (selector: string) => ruleIn(calendarCss, selector);
const colours = (selector: string) => ruleIn(coloursCss, selector);
const num = (declarations: string, property: string, unit = "px") => Number(new RegExp(`(?:^|;)\\s*${property}: ([\\d.]+)${unit}`).exec(declarations)?.[1] ?? NaN);

const ROOT = 19;
const FRAMES = { "800x600": { width: 756 }, "1280x800": { width: 1236 } };
/** The name column of a row (wp0362Layout800.test.ts): the frame less the page padding, the list padding and the other columns. */
const nameColumn = (frame: number) => frame - 12 - 8 - (108 + 236 + 64 + 3 * 8);
/** Text width: 6.3 px a character at 0.82rem (wp0362Layout800.test.ts's W), scaled by the font size in rem. */
const textWidth = (text: string, rem: number) => Math.ceil(text.length * 6.3 * (rem / 0.82));

type Item = { width: number; height: number; text?: boolean };
/** Flex wrap with a row gap of 0 and a column gap: a text item wider than the line breaks inside it (overflow-wrap: anywhere). */
function flexHeight(items: Item[], width: number, gap: number, textLine: number): { height: number; lines: number } {
  let lines = 0;
  let height = 0;
  let used = -1;
  let lineHeight = 0;
  const close = () => { if (used >= 0) { height += lineHeight; lines += 1; } used = -1; lineHeight = 0; };
  for (const item of items) {
    if (item.width > width && item.text) {
      close();
      const inner = Math.ceil(item.width / width);
      height += inner * textLine;
      lines += inner;
      continue;
    }
    if (used >= 0 && used + gap + item.width > width) close();
    used = used < 0 ? item.width : used + gap + item.width;
    lineHeight = Math.max(lineHeight, item.height);
  }
  close();
  return { height, lines };
}

/** A row's height: the name column's lines (line 1, line 2 with the mark, the by-date line), its padding and rule, at least 64 px. */
function rowHeight(row: { parts: string[]; mark: { label: string; glyph: "dug" | "partly" | "before" | "nosource" | "notstarted"; grey: boolean }; byDate: boolean }, frame: number) {
  const width = nameColumn(frame);
  const cmainLine = num(rule(".sb-cmain"), "line-height", "");
  const calRem = num(rule(".sb-cal"), "font-size", "rem");
  const cl2Rem = num(rule(".sb-cl2, .sb-cl3"), "font-size", "rem");
  const gap = num(rule(".sb-cl2, .sb-cl3").replace("gap: 0 ", "gap: "), "gap");
  const chip = colours(".sb-page .sb-dchip");
  const chipRem = num(chip, "font-size", "rem");
  const chipText = chipRem * ROOT * num(chip, "line-height", "");
  const glyph = num(colours(`.sb-dg-${row.mark.glyph}`), "width") + (row.mark.glyph === "partly" ? num(colours(".sb-dg-partly"), "margin-right") : 0);
  const border = row.mark.grey ? 2 : 0;
  const markItem = { width: 2 * 6 + border + glyph + num(chip, "gap") + textWidth(row.mark.label, chipRem), height: Math.max(num(chip, "min-height"), chipText + border) };
  const textLine = cl2Rem * ROOT * cmainLine;
  const line2 = flexHeight([...row.parts.map((part) => ({ width: textWidth(part, cl2Rem), height: textLine, text: true })), markItem], width, gap, textLine);
  const line1 = calRem * ROOT * cmainLine;
  const line3 = row.byDate ? Math.max(textLine, num(rule(".sb-page .sb-cl2 button, .sb-page .sb-cl3 button"), "min-height")) : 0;
  const crow = rule(".sb-crow");
  const content = line1 + line2.height + line3;
  // Every column is shorter: the 56 px tiles, the day column's two or three lines, the buttons.
  const outer = Math.max(num(crow, "min-height"), content + 2 * 3 + 1);
  return { height: outer, line2Lines: line2.lines, markWidth: markItem.width };
}

const WORST = [
  { name: "W1: a confirmed row with counts, Attached, a by-date line and Dug: 22 of 23 known sources", parts: ["87 pictures", " · 3 videos", " · Attached: 2"], mark: { label: "Dug: 22 of 23 known sources", glyph: "dug", grey: false }, byDate: true },
  { name: "W2: an unconfirmed old-job row with counts and Before her archives start (30 Sep 2025)", parts: ["Unconfirmed, from your old job", " · 12 pictures you placed"], mark: { label: "Before her archives start (30 Sep 2025)", glyph: "before", grey: true }, byDate: false },
  { name: "W3: a row from the notes with its passed-date sentence and No source VoxVulgi can read yet", parts: ["From your notes: Coming up (date passed, not confirmed as happened)"], mark: { label: "No source VoxVulgi can read yet", glyph: "nosource", grey: true }, byDate: false },
] as const;

test("A22: the three worst rows at 800 x 600 are at most 88 px, a Partly row keeps one second line, and at 1280 x 800 every mark stays on line 2", () => {
  assert.match(app, /:root \{[^}]*font-size: calc\(19px \* var\(--font-scale, 1\)\);[^}]*line-height: 1\.5;/, "the app's 19 px root");
  assert.match(app, /\* \{\n  box-sizing: border-box;\n\}/, "border-box: the 64 px min-height holds the padding and the rule");
  assert.equal(nameColumn(FRAMES["800x600"].width), 304);
  const heights = WORST.map((row) => rowHeight(row as never, FRAMES["800x600"].width));
  const report = WORST.map((row, index) => `${row.name.slice(0, 2)} ${heights[index].height.toFixed(1)} px, line 2 in ${heights[index].line2Lines} lines`).join("; ");
  for (const [index, row] of WORST.entries()) assert.ok(heights[index].height <= 88, `${row.name}: ${heights[index].height.toFixed(1)} px (${report})`);
  for (const [index, row] of WORST.entries()) assert.ok(heights[index].height > 64, `${row.name} takes the one more line the amended rule allows (${report})`);
  console.log(`[WP-0363 layout] 800x600 computed: ${report}`);
  const partly = rowHeight({ parts: ["87 pictures", " · 3 videos"], mark: { label: "Partly", glyph: "partly", grey: false }, byDate: true }, FRAMES["800x600"].width);
  assert.equal(partly.line2Lines, 1, `a confirmed row with counts, a by-date line and Partly keeps one second line (${partly.height.toFixed(1)} px)`);
  for (const row of WORST) {
    const wide = rowHeight(row as never, FRAMES["1280x800"].width);
    assert.ok(wide.height <= 88, `${row.name} at 1280 x 800: ${wide.height.toFixed(1)} px`);
    if (row.parts.join("").length < 60) assert.equal(wide.line2Lines, 1, `${row.name} at 1280 x 800`);
  }
  // The mark never breaks inside and is narrower than the name column.
  assert.match(colours(".sb-page .sb-dchip"), /white-space: nowrap;/);
  assert.ok(Math.max(...heights.map((entry) => entry.markWidth)) < nameColumn(FRAMES["800x600"].width));
});

test("the WP-0362 block is unchanged where it pins the layout: the 150 px top block, 15 px strip rows and 64 px rows; the WP-0363 block adds no rule for them", () => {
  assert.deepEqual([num(rule(".sb-ctop"), "height"), num(rule(".sb-addline"), "height"), num(rule(".sb-chipsline"), "height"), num(rule(".sb-yhead"), "height"), num(rule(".sb-yrow"), "height")], [30, 30, 24, 14, 15]);
  assert.ok(30 + 30 + 24 + (3 + 14 + 3 * 15 + 1) + 2 <= 150);
  assert.equal(num(rule(".sb-crow"), "min-height"), 64);
  for (const selector of [".sb-crow", ".sb-cmain", ".sb-cl2", ".sb-ctop", ".sb-ystrip", ".sb-yrow", ".sb-mcell", ".sb-clist", ".sb-evbody", ".sb-subject-page"]) {
    assert.doesNotMatch(coloursCss, new RegExp(`(^|[\\s,}])\\${selector}[ ,{:]`, "m"), `${selector} is not restyled`);
  }
});

test("A23: strip shapes and sizes from the CSS: coloured 7, 9, 11, 13 px; ringed 7, 8, 9, 10 px and at most 14 px with the ring; half discs; grey rings with a hole of 3 px or more; the neutral square (size 3 at 11 px)", () => {
  const size = (selector: string) => [num(colours(selector), "width"), num(colours(selector), "height")];
  assert.deepEqual([0, 1, 2, 3].map((n) => size(`.sb-dd.sb-sd${n}`)), [[7, 7], [9, 9], [11, 11], [13, 13]]);
  assert.deepEqual([0, 1, 2, 3].map((n) => size(`.sb-dd.sb-dd-oor.sb-sd${n}`)), [[7, 7], [8, 8], [9, 9], [10, 10]]);
  const ring = colours(".sb-dd-oor");
  const ringExtra = 2 * (num(ring, "outline-offset") + num(ring.replace("outline: ", "outline-width: "), "outline-width"));
  for (const n of [0, 1, 2, 3]) assert.ok(num(colours(`.sb-dd.sb-dd-oor.sb-sd${n}`), "height") + ringExtra <= 14, `ringed size ${n}`);
  assert.ok(13 <= num(rule(".sb-yrow"), "height") && 10 + ringExtra < 15, "inside the 15 px line");
  // Amber: the left half of a disc, half as wide as it is high.
  assert.match(colours(".sb-dd.sb-dd-amber"), /border-radius: 100% 0 0 100% \/ 50% 0 0 50%;/);
  assert.deepEqual([0, 1, 2, 3].map((n) => num(colours(`.sb-dd.sb-dd-amber.sb-sd${n}`), "width")), [3.5, 4.5, 5.5, 6.5]);
  assert.deepEqual([1, 2, 3].map((n) => num(colours(`.sb-dd.sb-dd-amber.sb-dd-oor.sb-sd${n}`), "width")), [4, 4.5, 5]);
  // Grey: a ring with a 2 px line; with box-sizing border-box the hole is the size less two lines.
  const line = num(colours(".sb-dd.sb-dd-grey"), "border", "px solid");
  assert.equal(line, 2);
  assert.match(colours(".sb-dd"), /box-sizing: border-box;/);
  for (const height of [7, 9, 11, 13, 7, 8, 9, 10]) assert.ok(height - 2 * line >= 3, `hole at ${height} px`);
  // Green: today's .sb-sd disc (border-radius 50%) filled; not measured yet: a small square, size 3 drawn 11 px.
  assert.match(rule(".sb-sd"), /border-radius: 50%;/);
  assert.match(colours(".sb-page .sb-sd:not(.sb-dd)"), /border-radius: 1px;/);
  assert.deepEqual(size(".sb-page .sb-sd3:not(.sb-dd)"), [11, 11]);
  assert.deepEqual([num(rule(".sb-sd0"), "width"), num(rule(".sb-sd1"), "width"), num(rule(".sb-sd2"), "width")], [3, 6, 9], "today's neutral sizes");
});

/** Specificity (ids, classes and pseudo-classes, elements) of a selector, :not counting its argument. */
function specificity(selector: string): [number, number, number] {
  const plain = selector.replace(/:not\(([^)]*)\)/g, " $1");
  const classes = (plain.match(/\.[\w-]+|:(?:hover|active|focus-visible|disabled)/g) ?? []).length;
  const elements = (plain.replace(/\.[\w-]+|:[\w-]+/g, " ").match(/(^|[\s>+~])[a-z]+/g) ?? []).length;
  return [(plain.match(/#[\w-]+/g) ?? []).length, classes, elements];
}
const outweighs = (a: [number, number, number], b: [number, number, number]) => a[0] > b[0] || (a[0] === b[0] && (a[1] > b[1] || (a[1] === b[1] && a[2] > b[2])));

test("A22: the mark's hover, pressed and focus looks are its own rules, weightier than App.css's button rules; the grey mark's border and the no-source glyph's 1.5 px line", () => {
  for (const [state, global] of [["hover", "button:hover:not(:disabled)"], ["active", "button:active:not(:disabled)"]] as const) {
    assert.ok(app.includes(`${global},`), global);
    for (const colour of ["green", "amber", "grey"]) {
      const selector = `.sb-page .sb-dchip-${colour}:${state}:not(:disabled)`;
      assert.ok(outweighs(specificity(selector), specificity(global)), `${selector} over ${global}`);
      const body = coloursCss.slice(coloursCss.indexOf(selector));
      const declarations = body.slice(body.indexOf("{") + 1, body.indexOf("}"));
      assert.match(declarations, new RegExp(`background: var\\(--sb-depth-${colour}-bg\\); color: var\\(--sb-depth-${colour}-ink\\);`), `${selector} keeps its face`);
      assert.match(declarations, /box-shadow: none;/);
    }
  }
  assert.match(colours(".sb-page .sb-dchip:hover:not(:disabled)"), /text-decoration: underline;/);
  const focus = colours(".sb-page .sb-dchip:focus-visible");
  assert.match(focus, /outline: 2px solid #2f74c9; outline-offset: 1px;/);
  assert.ok(outweighs(specificity(".sb-page .sb-dchip:focus-visible"), specificity("button:focus-visible")));
  assert.ok(outweighs(specificity(".sb-page .sb-dchip"), specificity(".sb-page button")), "over the page's 30 px buttons");
  assert.match(colours(".sb-page .sb-dchip-grey"), /border: 1px solid rgba\(47, 58, 71, 0\.35\);/);
  assert.match(colours(".sb-page .sb-dchip-grey:hover:not(:disabled), .sb-page .sb-dchip-grey:active:not(:disabled)"), /border-color: rgba\(47, 58, 71, 0\.35\);/);
  assert.match(colours(".sb-dg-nosource"), /border: 1\.5px solid currentColor;/);
  assert.match(colours(".sb-dg-notstarted"), /border: 2px solid currentColor;/);
  assert.match(colours(".sb-dg-before"), /width: 9px; height: 3px;/);
  assert.match(colours(".sb-dg"), /height: 9px;/);
  assert.doesNotMatch(coloursCss, /content:/, "no font character draws a glyph");
});

const MMA = hex("MMA red carpet");
beforeEach(() => {
  fake.reset();
  resetCalendarSession();
  const summer = fake.subject("person", ["Summer"]);
  fake.seedCalendar(summer);
  fake.depth.cells.set(MMA, cellOf("dug", "dug", { n: 22, m: 23, out_of_reach: 1 }));
  fake.depth.eventSources.set(MMA, [{ source_key: "k1", service: "youtube", label: "fancam", profile_link: "youtube:@fancam", group: "reachable", state: "covered", reason: "read_past", a: 20261130, b: null, via_group: false }]);
  const x = fake.account("@fansite_a");
  fake.link(summer, x);
});
afterEach(() => { cleanup(); setSourcebookSurface({ visible: false, tab: "gallery" }); });

async function open(t: TestContext, width: number, height: number) {
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => height);
  t.mock.getter(dom.window.Element.prototype, "clientWidth", () => width);
  t.mock.method(console, "log", () => undefined);
  const ui = render(createElement("div", { className: "app-shell" }, createElement("main", { className: "content" }, createElement(SourcebookPage, { visible: true }))));
  fireEvent.click(ui.getByRole("tab", { name: "Calendar" }));
  await waitFor(() => assert.ok(ui.container.querySelector("[data-testid='sb-cal-row-depth']") !== null));
  return ui;
}
const children = (root: Element) => [...root.children].map((child) => [...child.classList].filter((name) => name !== "sb-tiles-settled").join(" "));
const scrollers = (root: Element) => [...root.querySelectorAll("[data-agent-scroll-region='true']")].map((element) => element.getAttribute("data-testid") ?? element.className);

for (const [size, width, height] of [["800x600", 800, 600], ["1280x800", 1280, 800]] as const) {
  test(`A35 at ${size}: the tab, the event page and the subject page keep their fixed lines and one scroller with the colours drawn`, async (t) => {
    const ui = await open(t, width, height);
    assert.deepEqual(children(ui.getByTestId("sb-calendar")), ["sb-ctop", "sb-addline", "sb-chipsline", "sb-ystrip", "sb-clist"]);
    assert.deepEqual(scrollers(ui.getByTestId("sb-calendar")), ["sb-cal-list"]);
    fireEvent.click(ui.container.querySelector<HTMLElement>(`[data-agent-action-id="sb-cal-row-depth-${MMA}"]`)!);
    await waitFor(() => assert.ok(ui.queryByTestId("sb-event-depth") !== null));
    assert.deepEqual(children(ui.getByTestId("sb-event-page")), ["sb-evhead", "sb-evbody"]);
    assert.ok(ui.getByTestId("sb-event-depth").closest("[data-testid='sb-event-body']") !== null, "the section scrolls with the event body");
    assert.deepEqual(scrollers(ui.getByTestId("sb-calendar")), ["sb-event-body"]);
    fireEvent.click(ui.getByRole("tab", { name: "Subjects" }));
    const row = await ui.findByTestId(/^sb-subjects-row-/);
    fireEvent.click(within(row).getByRole("button"));
    fireEvent.click(await ui.findByRole("button", { name: "Manage sources" }));
    await waitFor(() => assert.ok(ui.queryByTestId("sb-oor-block") !== null));
    fireEvent.click(ui.container.querySelector<HTMLElement>('[data-agent-action-id="sb-oor-open"]')!);
    await waitFor(() => assert.ok(ui.queryByTestId("sb-oor-list") !== null));
    const page = ui.getByTestId("sb-subject-page");
    assert.deepEqual(scrollers(page), ["sb-subject-page"], "nothing inside .sb-subject-page scrolls; the drawer's list is outside it");
    assert.ok(ui.getByTestId("sb-oor-drawer").closest(".sb-subject-page") === null);
    for (const name of ["sb-oor-block", "sb-oor-line", "sb-oor-hint", "sb-oor-accs", "sb-groupline", "sb-srcread"]) {
      for (const match of css.matchAll(/([^{}]+)\{([^}]*)\}/g)) {
        if (new RegExp(`\\.${name}(?![a-z0-9_-])`).test(match[1])) assert.doesNotMatch(match[2], /overflow(-y)?:\s*(auto|scroll)/, `${match[1].trim()} must not scroll`);
      }
    }
    assert.match(ruleIn(css, ".sb-linkdrawer > .sb-linklist"), /flex: 1 1 auto;/, "the drawer's list is its one flexible part");
  });
}
