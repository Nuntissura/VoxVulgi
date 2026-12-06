import assert from "node:assert/strict";
import test, { afterEach, beforeEach, type TestContext } from "node:test";
import { createElement } from "react";
import { installTauri, setupDom, type Fake } from "./wp0360FakeSourcebook.ts";
import { BRUSSELS, createCalendarFake, hex } from "./wp0362FakeCalendar.ts";

// WP-0362 MT-05: the year strip (VV-0362-POLICY-008, TD-015; decision year-strip; s0-gaps 14; A12's window side): one line per
// year newest first, three open, More years three further back and Newer years back again; a dot per month sized by pictures in one
// colour, "*" on a month with an event to come; One line folds it and Show strip opens it; a click moves the list to that month.
const dom = setupDom();
const fake = createCalendarFake();
installTauri(dom, fake as unknown as Fake);
Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: class { observe() {} unobserve() {} disconnect() {} } });

const { cleanup, fireEvent, render, waitFor, within } = await import("@testing-library/react");
const { hydrateUiPreferences } = await import("../src/lib/persist.ts");
await hydrateUiPreferences();
const { SourcebookPage } = await import("../src/features/sourcebook/SourcebookPage.tsx");
const { resetCalendarSession } = await import("../src/features/sourcebook/CalendarTab.tsx");
const { setCalendarClock } = await import("../src/features/sourcebook/calendarApi.ts");
const { monthLabel, yearsSummary } = await import("../src/features/sourcebook/YearStrip.tsx");
setCalendarClock(BRUSSELS);

let summer = "";
beforeEach(() => {
  fake.reset();
  resetCalendarSession();
  summer = fake.subject("person", ["Summer"]);
  fake.seedCalendar(summer);
  for (const year of [2024, 2023, 2022, 2007]) {
    const id = fake.addEvent({ event_id: hex(`y${year}`), name: `Stage ${year}`, earliest_day: year * 10_000 + 916, subjects: [summer] });
    fake.place(id, [fake.items[90].id], "confirmed", "operator");
  }
});
afterEach(() => cleanup());

async function openCalendar(t: TestContext) {
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 600);
  t.mock.getter(dom.window.Element.prototype, "clientWidth", () => 800);
  t.mock.method(console, "log", () => undefined);
  const ui = render(createElement(SourcebookPage, { visible: true }));
  await waitFor(() => assert.ok(ui.getByTestId("sb-cal-strip").querySelector(".sb-mcell")));
  return ui;
}
const byId = (root: { container: HTMLElement }, id: string) => root.container.querySelector<HTMLElement>(`[data-agent-action-id="${id}"]`);

test("three years open, newest first, a dot per month sized by its pictures, '*' on a month to come, labels for agents", async (t) => {
  const ui = await openCalendar(t);
  const strip = ui.getByTestId("sb-cal-strip");
  assert.deepEqual([...strip.querySelectorAll(".sb-yy")].map((year) => year.textContent), ["2026", "2025", "2024"]);
  assert.deepEqual([...strip.querySelectorAll(".sb-yhead .sb-ym")].map((month) => month.textContent), ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"]);
  const dec2026 = byId(ui, "sb-cal-strip-2026-12")!;
  assert.equal(dec2026.getAttribute("aria-label"), "Dec 2026, no pictures, coming up");
  assert.equal(dec2026.querySelector(".sb-up")?.textContent, "*");
  assert.equal(dec2026.querySelector(".sb-sd")?.className, "sb-sd sb-sd0");
  const nov2025 = byId(ui, "sb-cal-strip-2025-11")!;
  assert.equal(nov2025.getAttribute("aria-label"), "Nov 2025, 10 to 99 pictures");
  assert.equal(nov2025.querySelector(".sb-sd")?.className, "sb-sd sb-sd2");
  assert.equal(byId(ui, "sb-cal-strip-2025-02")!.getAttribute("aria-label"), "Feb 2025, no event");
  assert.equal(byId(ui, "sb-cal-strip-2025-02")!.querySelector(".sb-sd"), null);
  assert.equal(strip.querySelectorAll(".sb-mcell").length, 36);
  assert.ok([...strip.querySelectorAll(".sb-mcell")].every((cell) => cell.getAttribute("data-agent-effect-class") === "read_only"));
  assert.doesNotMatch(strip.innerHTML, /style=/, "one neutral colour: no colour drawn by this packet");
  assert.equal(fake.of("sourcebook.calendar.strip").at(-1)?.input.today, 20261205);
});

test("More years pages three back, Newer years three forward; One line folds it to its summary and Show strip opens it", async (t) => {
  const ui = await openCalendar(t);
  fireEvent.click(byId(ui, "sb-cal-more-years")!);
  assert.deepEqual([...ui.getByTestId("sb-cal-strip").querySelectorAll(".sb-yy")].map((year) => year.textContent), ["2023", "2022", "2007"]);
  assert.equal(byId(ui, "sb-cal-more-years"), null, "no older years");
  fireEvent.click(byId(ui, "sb-cal-strip-newer")!);
  assert.deepEqual([...ui.getByTestId("sb-cal-strip").querySelectorAll(".sb-yy")].map((year) => year.textContent), ["2026", "2025", "2024"]);
  fireEvent.click(byId(ui, "sb-cal-strip-one-line")!);
  assert.equal(ui.getByTestId("sb-cal-strip").textContent, "Years: 2026 · 2025 · 2024 · 3 moreShow strip");
  fireEvent.click(byId(ui, "sb-cal-strip-show")!);
  assert.equal(ui.getByTestId("sb-cal-strip").querySelectorAll(".sb-mcell").length, 36);
});

test("a month moves the list there (around_day) under its heading, with Back to coming up; the strip outlines it", async (t) => {
  const ui = await openCalendar(t);
  fireEvent.click(byId(ui, "sb-cal-strip-2025-11")!);
  await waitFor(() => assert.equal(fake.of("sourcebook.calendar.page").at(-1)?.input.around_day, 20251101));
  await waitFor(() => assert.equal(ui.getByTestId("sb-cal-list").querySelector(".sb-bhead")?.firstChild?.textContent, "Nov 2025"));
  assert.ok(byId(ui, "sb-cal-strip-2025-11")!.classList.contains("sb-mcell-cur"));
  await waitFor(() => assert.equal(ui.getAllByTestId("sb-cal-row")[0].getAttribute("aria-label"), "MMA red carpet"));
  fireEvent.click(within(ui.getByTestId("sb-cal-list")).getByRole("button", { name: "Back to coming up" }));
  await waitFor(() => assert.equal(fake.of("sourcebook.calendar.page").at(-1)?.input.around_day, undefined));
});

test("words: the month labels and the one-line summary", () => {
  assert.equal(monthLabel(2026, 4, { month: 4, events: 2, pictures: 140, size: 3, upcoming: false, colour: null }), "Apr 2026, 100 or more pictures");
  assert.equal(monthLabel(2026, 1, { month: 1, events: 1, pictures: 3, size: 1, upcoming: false, colour: null }), "Jan 2026, 1 to 9 pictures");
  assert.equal(monthLabel(2026, 2, undefined), "Feb 2026, no event");
  assert.equal(yearsSummary({ years: [{ year: 2026, months: [] }], more_years: false }), "Years: 2026");
  assert.equal(yearsSummary(null), "Years: …");
});
