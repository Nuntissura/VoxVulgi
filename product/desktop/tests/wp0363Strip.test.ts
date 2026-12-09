import assert from "node:assert/strict";
import test, { afterEach, beforeEach, type TestContext } from "node:test";
import { createElement } from "react";
import { installTauri, setupDom, type Fake } from "./wp0360FakeSourcebook.ts";
import { BRUSSELS, hex } from "./wp0362FakeCalendar.ts";
import { createDepthFake } from "./wp0363FakeDepth.ts";

// WP-0363 MT-05 year strip (decision strip; VV-0363-POLICY-010; A23): a coloured month's dot keeps its size class and gains sb-dd
// and one depth class, sb-dd-oor for a month with an out-of-reach known source; the month's name gains the words; a month
// without a colour keeps today's markup and name; the strip's HTML holds no style attribute. Shapes and sizes from the CSS are
// in wp0363Layout800.test.ts.
const dom = setupDom();
const fake = createDepthFake();
installTauri(dom, fake as unknown as Fake);
Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: class { observe() {} unobserve() {} disconnect() {} } });

const { cleanup, fireEvent, render, waitFor } = await import("@testing-library/react");
const { hydrateUiPreferences } = await import("../src/lib/persist.ts");
await hydrateUiPreferences();
const { SourcebookPage } = await import("../src/features/sourcebook/SourcebookPage.tsx");
const { resetCalendarSession } = await import("../src/features/sourcebook/CalendarTab.tsx");
const { setCalendarClock } = await import("../src/features/sourcebook/calendarApi.ts");
const { monthDepthWords } = await import("../src/features/sourcebook/coloursApi.ts");
setCalendarClock(BRUSSELS);

beforeEach(() => {
  fake.reset();
  resetCalendarSession();
  const summer = fake.subject("person", ["Summer"]);
  fake.seedCalendar(summer);
  // 2024: one event a month with 0, 1, 10 and 100 pictures (sizes 0 to 3), twice over.
  const pictures = [0, 1, 11, 112, 0, 1, 11, 112]; // every tenth item is a video: 0, 1, 10 and 101 pictures
  pictures.forEach((count, at) => {
    const id = fake.addEvent({ event_id: hex(`m${at}`), name: `Stage ${at + 1}`, earliest_day: 20240000 + (at + 1) * 100 + 10, subjects: [summer] });
    fake.place(id, fake.items.slice(0, count).map((item) => item.id), "confirmed", "operator");
  });
  const strip = fake.depth.strip;
  for (const [month, colour, ring] of [["01", "green", false], ["02", "green", false], ["03", "green", false], ["04", "green", false], ["05", "amber", true], ["06", "amber", true], ["07", "grey", true], ["08", "grey", false]] as const) {
    strip.set(`2024-${month}`, { colour, out_of_reach: ring });
  }
  strip.set("2025-11", { colour: "amber", out_of_reach: false });
});
afterEach(() => cleanup());

async function openShowAll(t: TestContext) {
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 600);
  t.mock.getter(dom.window.Element.prototype, "clientWidth", () => 800);
  t.mock.method(console, "log", () => undefined);
  const ui = render(createElement(SourcebookPage, { visible: true }));
  await waitFor(() => assert.ok(ui.getByTestId("sb-cal-strip").querySelector(".sb-mcell") !== null));
  fireEvent.click(ui.container.querySelector<HTMLElement>('[data-agent-action-id="sb-cal-show-all"]')!);
  await waitFor(() => assert.ok(ui.container.querySelector('[data-agent-action-id="sb-cal-strip-2024-08"] .sb-sd') !== null));
  return ui;
}
const cell = (root: HTMLElement, key: string) => root.querySelector<HTMLElement>(`[data-agent-action-id="sb-cal-strip-${key}"]`)!;
const dot = (root: HTMLElement, key: string) => cell(root, key).querySelector(".sb-sd")?.className ?? null;
const name = (root: HTMLElement, key: string) => cell(root, key).getAttribute("aria-label");

test("coloured months: size class, sb-dd and one depth class per colour and size, the ring, and the words in the month's name", async (t) => {
  const ui = await openShowAll(t);
  const root = ui.container;
  assert.deepEqual(["01", "02", "03", "04", "05", "06", "07", "08"].map((month) => dot(root, `2024-${month}`)), [
    "sb-sd sb-sd0 sb-dd sb-dd-green", "sb-sd sb-sd1 sb-dd sb-dd-green", "sb-sd sb-sd2 sb-dd sb-dd-green", "sb-sd sb-sd3 sb-dd sb-dd-green",
    "sb-sd sb-sd0 sb-dd sb-dd-amber sb-dd-oor", "sb-sd sb-sd1 sb-dd sb-dd-amber sb-dd-oor", "sb-sd sb-sd2 sb-dd sb-dd-grey sb-dd-oor", "sb-sd sb-sd3 sb-dd sb-dd-grey",
  ]);
  assert.deepEqual(["01", "04", "05", "07", "08"].map((month) => name(root, `2024-${month}`)), [
    "Jan 2024, no pictures, Dug",
    "Apr 2024, 100 or more pictures, Dug",
    "May 2024, no pictures, Partly, something out of reach",
    "Jul 2024, 10 to 99 pictures, Not started, before her archives start or no source VoxVulgi can read yet, something out of reach",
    "Aug 2024, 100 or more pictures, Not started, before her archives start or no source VoxVulgi can read yet",
  ]);
  assert.equal(name(root, "2025-11"), "Nov 2025, 10 to 99 pictures, Partly");
  assert.equal(dot(root, "2025-11"), "sb-sd sb-sd2 sb-dd sb-dd-amber");
  assert.doesNotMatch(ui.getByTestId("sb-cal-strip").innerHTML, /style=/, "colours come from classes only");
});

test("months without a colour keep today's markup and name: not measured yet, or only upcoming events", async (t) => {
  const ui = await openShowAll(t);
  const root = ui.container;
  assert.equal(dot(root, "2024-09"), null, "no event: no dot");
  assert.equal(name(root, "2024-09"), "Sep 2024, no event");
  assert.equal(dot(root, "2026-12"), "sb-sd sb-sd0", "only upcoming events: today's dot");
  assert.equal(name(root, "2026-12"), "Dec 2026, no pictures, coming up");
  assert.equal(dot(root, "2025-04"), "sb-sd sb-sd0", "not measured yet: today's dot");
  assert.equal(name(root, "2025-04"), "Apr 2025, no pictures");
  assert.equal(monthDepthWords(undefined), "");
  assert.equal(monthDepthWords({ colour: null, out_of_reach: true }), "", "the ring's words only on a coloured month");
});

test("the default view's strip takes a month's colour from its strip answer too; months without one keep today's dot", async (t) => {
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 600);
  t.mock.getter(dom.window.Element.prototype, "clientWidth", () => 800);
  t.mock.method(console, "log", () => undefined);
  const ui = render(createElement(SourcebookPage, { visible: true }));
  await waitFor(() => assert.equal(dot(ui.container, "2025-11"), "sb-sd sb-sd2 sb-dd sb-dd-amber"));
  assert.equal(fake.of("sourcebook.calendar.strip").at(-1)?.input.show_all, false);
  assert.equal(dot(ui.container, "2026-12"), "sb-sd sb-sd0");
});
