import assert from "node:assert/strict";
import test, { afterEach, beforeEach, type TestContext } from "node:test";
import { createElement } from "react";
import { installTauri, setupDom, type Fake } from "./wp0360FakeSourcebook.ts";
import { BRUSSELS, createCalendarFake, hex } from "./wp0362FakeCalendar.ts";

// WP-0362 MT-05: the Calendar tab (VV-0362-POLICY-002 to 007, 017, 018; TD-014, TD-047; decisions calendar-view, ui-ids; A39):
// the tab order and the opening tab, the top line, the default view's rows with their state words, counts and by-date line, the
// held-back line, Show all with the old job's line and the folded clusters, Confirm with Saved and Undo (the button and Ctrl+Z),
// the row selection (a click, Up and Down) and Open (the button, Enter), and the next page as the list scrolls.
const dom = setupDom();
const fake = createCalendarFake();
installTauri(dom, fake as unknown as Fake);
Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: class { observe() {} unobserve() {} disconnect() {} } });

const { cleanup, fireEvent, render, waitFor, within } = await import("@testing-library/react");
const { hydrateUiPreferences } = await import("../src/lib/persist.ts");
await hydrateUiPreferences();
const { SourcebookPage } = await import("../src/features/sourcebook/SourcebookPage.tsx");
const { resetCalendarSession } = await import("../src/features/sourcebook/CalendarTab.tsx");
const { resetCalendarImport } = await import("../src/features/sourcebook/CalendarImport.tsx");
const { setCalendarClock } = await import("../src/features/sourcebook/calendarApi.ts");
const { setSourcebookSurface, galleryGridAbsent } = await import("../src/features/sourcebook/galleryModel.ts");
setCalendarClock(BRUSSELS);

let summer = "";
beforeEach(() => {
  fake.reset();
  resetCalendarSession();
  resetCalendarImport();
  summer = fake.subject("person", ["Summer"]);
  fake.seedCalendar(summer);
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
type Ui = Awaited<ReturnType<typeof openCalendar>>;
const rows = (ui: Ui) => ui.getAllByTestId("sb-cal-row");
const byId = (ui: Ui, id: string) => ui.container.querySelector<HTMLElement>(`[data-agent-action-id="${id}"]`)!;
const rowNamed = (ui: Ui, name: string) => rows(ui).find((row) => row.getAttribute("aria-label") === name)!;

test("selecting Calendar keeps the primary tab order; the help button is the Calendar's", async (t) => {
  const ui = await openCalendar(t);
  assert.deepEqual(ui.getAllByRole("tab").map((tab) => [tab.textContent, tab.getAttribute("data-agent-action-id"), tab.getAttribute("data-agent-effect-class"), tab.getAttribute("aria-selected")]), [
    ["Tasks", "sb-tab-tasks", "read_only", "false"], ["Calendar", "sb-tab-calendar", "read_only", "true"], ["Gallery", "sb-tab-gallery", "read_only", "false"], ["Subjects", "sb-tab-subjects", "read_only", "false"], ["Sources", "sb-tab-sources", "read_only", "false"],
  ]);
  assert.equal(ui.getByTestId("sb-page-gallery").getAttribute("data-tab"), "calendar");
  const help = ui.getByRole("button", { name: "Help for this tab" });
  assert.equal(help.getAttribute("data-agent-action-id"), "sb-cal-help");
  fireEvent.click(help);
  assert.ok(ui.getByTestId("sb-cal-help-body").textContent?.startsWith("Calendar: type an event on the Add line"));
  assert.equal(ui.getByRole("button", { name: "Close help" }).getAttribute("data-agent-action-id"), "sb-cal-help-close");
  // The settle signal: the list's row tiles are the grid once they mount (no_gallery before).
  await waitFor(() => assert.equal(galleryGridAbsent(), false));
  // Another tab and back keeps the Calendar's choices (the page stays mounted while VoxVulgi runs).
  fireEvent.click(byId(ui, "sb-cal-show-all"));
  fireEvent.click(ui.getByRole("tab", { name: "Subjects" }));
  fireEvent.click(ui.getByRole("tab", { name: "Calendar" }));
  await waitFor(() => assert.equal(byId(ui, "sb-cal-show-all").getAttribute("aria-pressed"), "false"));
});

test("the top line: Who with Everyone, today in Brussels and Seoul, Events | No event yet, Show all", async (t) => {
  const ui = await openCalendar(t);
  const who = ui.getByLabelText("Who:") as HTMLSelectElement;
  assert.equal(who.getAttribute("data-agent-action-id"), "sb-cal-who");
  assert.equal(who.getAttribute("data-agent-input-kind"), "select");
  await waitFor(() => assert.deepEqual([...who.options].map((option) => option.textContent), ["Everyone", "Summer"]));
  assert.equal(ui.getByTestId("sb-cal-today").textContent, "Today: Sat 5 Dec · Seoul: Sun 6 Dec 02:10");
  const seg = within(ui.getByRole("group", { name: "Events or No event yet" }));
  assert.deepEqual(seg.getAllByRole("button").map((button) => [button.textContent, button.getAttribute("aria-pressed"), button.getAttribute("data-agent-action-id")]),
    [["Events", "true", "sb-cal-switch-events"], ["No event yet", "false", "sb-cal-switch-unplaced"]]);
  assert.equal(byId(ui, "sb-cal-show-all").textContent, "Show all");
  fireEvent.change(who, { target: { value: summer } });
  await waitFor(() => assert.equal(fake.of("sourcebook.calendar.page").at(-1)?.input.subject_id, summer));
  assert.equal(fake.of("sourcebook.calendar.page").at(-1)?.input.today, 20261205, "today is the window's own day");
});

test("filtered view: Coming up soonest first (by first day), then the past newest first; both zones, state words, counts, by-date line and buttons", async (t) => {
  const ui = await openCalendar(t);
  fireEvent.click(byId(ui, "sb-cal-show-all"));
  await waitFor(() => assert.ok(ui.getByTestId("sb-cal-held")));
  // The answer's order (sort_day = the first day; a month event starts on its first day): the window keeps it.
  // Two events share Sun 6 Dec: their event ids break the tie (ascending in the coming block).
  const tie = ["Airport departure", "Yes24 fansign"].sort((a, b) => (hex(a) < hex(b) ? -1 : 1));
  assert.deepEqual(rows(ui).map((row) => row.getAttribute("aria-label")), ["ODD YOUTH showcase", ...tie, "Year-end music festival", "MMA red carpet", "Fan sign, Yeouido"]);
  const list = ui.getByTestId("sb-cal-list");
  assert.equal(list.querySelector(".sb-bhead")?.textContent, "Coming up");
  const day = (name: string) => rowNamed(ui, name).querySelector(".sb-cday")!;
  assert.equal(day("Yes24 fansign").textContent, "TomorrowSeoul 19:00 (11:00 your time)");
  assert.equal(day("Airport departure").textContent, "Tomorrowin Seoul, today 23:00 your time");
  assert.equal(day("Year-end music festival").textContent, "14-15 DecSeoul time");
  assert.equal(day("ODD YOUTH showcase").textContent, "Dec 2026month");
  assert.equal(day("MMA red carpet").textContent, "Sun 30 Nov 2025Seoul 18:00 (10:00 your time)");
  assert.equal(rowNamed(ui, "MMA red carpet").classList.contains("sb-crow-pastfirst"), true);
  assert.equal(rowNamed(ui, "Airport departure").querySelector(".sb-cl2")?.textContent, "From your notes: Coming up · Unconfirmed");
  assert.equal(rowNamed(ui, "ODD YOUTH showcase").querySelector(".sb-cl2")?.textContent, "no day yet");
  assert.equal(rowNamed(ui, "Yes24 fansign").querySelector(".sb-cl1")?.textContent, "Yes24 fansign · fansign · Yes24 Live Hall, Seoul");
  const mma = rowNamed(ui, "MMA red carpet");
  assert.equal(mma.querySelector(".sb-cl2")?.textContent, "22 pictures · 2 videos · Attached: 2");
  assert.equal(mma.querySelector(".sb-cl3")?.textContent, "12 by date · 5 name this eventConfirm 5");
  assert.equal(within(mma).getByRole("button", { name: "Confirm 5" }).getAttribute("data-agent-action-id"), `sb-cal-row-confirm-named-${hex("MMA red carpet")}`);
  assert.equal(mma.querySelectorAll("[data-testid='sb-cal-tile']").length, 4, "up to four tiles");
  assert.equal(rowNamed(ui, "Yes24 fansign").querySelector(".sb-cnotiles")?.textContent, "no pictures yet");
  const airport = within(rowNamed(ui, "Airport departure"));
  assert.deepEqual(airport.getAllByRole("button").map((button) => [button.textContent, button.getAttribute("data-agent-effect-class")]), [["Confirm", "reversible_state_change"], ["Open", "read_only"]]);
  assert.equal(airport.getByRole("button", { name: "Open" }).getAttribute("data-agent-action-id"), `sb-cal-row-${hex("Airport departure")}`);
  assert.equal(within(rowNamed(ui, "Yes24 fansign")).queryByRole("button", { name: "Confirm" }), null, "Confirm only on unconfirmed events");
  assert.equal(ui.getByTestId("sb-cal-held").textContent, "415 unconfirmed events from your old job· 7 from your notes·Show all·Your notes: not set · Choose folder…");
  assert.equal(within(ui.getByTestId("sb-cal-held")).getByRole("button", { name: "Show all" }).getAttribute("data-agent-action-id"), "sb-cal-show-all-link");
});

test("Show all: the old job's line, the notes line, the unconfirmed rows and one folded line per year that opens", async (t) => {
  const ui = await openCalendar(t);
  assert.equal(byId(ui, "sb-cal-show-all").getAttribute("aria-pressed"), "true");
  await waitFor(() => assert.ok(ui.getByTestId("sb-cal-import-line")));
  const line = ui.getByTestId("sb-cal-import-line");
  assert.match(line.textContent ?? "", /^Old jobtask_cwb_isrc_0007_01K9Z8Y7X6W5V4T3S2R1Q0P9N8456 events · 418 unconfirmedConfirm the 144 from the authority listRemove these events from the calendarBring in events from an old job…$/);
  await waitFor(() => assert.match(ui.getByTestId("sb-cal-notes-line").textContent ?? "", /^Your notesnot setChoose folder…$/));
  await waitFor(() => assert.ok(rowNamed(ui, "써머 #ODDYOUTH 공항")));
  assert.equal(rowNamed(ui, "써머 #ODDYOUTH 공항").querySelector(".sb-cl2")?.textContent, "Unconfirmed, from your old job · 0 pictures");
  assert.equal(rowNamed(ui, "ODD YOUTH 1st fan concert").querySelector(".sb-cl2")?.textContent, "From your notes: Coming up (date passed, not confirmed as happened)");
  const fold = ui.getByTestId("sb-cal-folded-2025");
  assert.equal(fold.textContent, "2025·3 dates with pictures from fan accounts, no nameOpen");
  assert.equal(rows(ui).some((row) => row.getAttribute("aria-label") === "Pictures from fan accounts"), false, "folded until opened");
  fireEvent.click(within(fold).getByRole("button", { name: "Open" }));
  assert.equal(rows(ui).filter((row) => row.getAttribute("aria-label") === "Pictures from fan accounts").length, 3);
  assert.equal(fake.of("sourcebook.calendar.page").at(-1)?.input.show_all, true);
});

test("Confirm on a row saves, says Saved with Undo, and Undo (the button or Ctrl+Z) takes it back", async (t) => {
  const ui = await openCalendar(t);
  const before = rows(ui).length;
  fireEvent.click(within(rowNamed(ui, "Airport departure")).getByRole("button", { name: "Confirm" }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-cal-status").textContent, "Saved: Airport departure is confirmed.Undo"));
  assert.deepEqual(fake.of("sourcebook.calendar.event.confirm").at(-1)?.input, { event_ids: [hex("Airport departure")], confirmed: true });
  assert.ok(fake.of("sourcebook.calendar.event.confirm").at(-1)?.operationId, "a write carries an operation id");
  assert.equal(within(ui.getByTestId("sb-cal-status")).getByRole("button", { name: "Undo" }).getAttribute("data-agent-action-id"), "sb-status-undo");
  fireEvent.keyDown(dom.window, { key: "z", ctrlKey: true });
  await waitFor(() => assert.equal(ui.getByTestId("sb-cal-status").textContent, "Undone."));
  assert.deepEqual(fake.of("sourcebook.calendar.event.confirm").at(-1)?.input, { event_ids: [hex("Airport departure")], confirmed: false });
  assert.ok(rows(ui).length > 0, "Undo read the list again without emptying it");
  await waitFor(() => assert.ok(within(rowNamed(ui, "MMA red carpet")).getByRole("button", { name: "Confirm 5" })));
  fireEvent.click(within(rowNamed(ui, "MMA red carpet")).getByRole("button", { name: "Confirm 5" }));
  await waitFor(() => assert.match(ui.getByTestId("sb-cal-status").textContent ?? "", /^Saved: 5 placements confirmed on MMA red carpet\.Undo$/));
  assert.deepEqual(fake.of("sourcebook.calendar.placement.set").at(-1)?.input, { event_id: hex("MMA red carpet"), action: "confirm_named" });
  fireEvent.click(within(ui.getByTestId("sb-cal-status")).getByRole("button", { name: "Undo" }));
  await waitFor(() => assert.equal(fake.of("sourcebook.calendar.undo").length, 1));
  await waitFor(() => assert.equal(rows(ui).length, before), "the list stays on screen while it reads again");
});

test("a click selects a row, Up and Down move the selection, Enter and Open open the event page, ← Calendar and Esc go back", async (t) => {
  const ui = await openCalendar(t);
  const names = rows(ui).map((row) => row.getAttribute("aria-label")!);
  fireEvent.click(rowNamed(ui, names[2]));
  assert.equal(rowNamed(ui, names[2]).getAttribute("aria-current"), "true");
  fireEvent.keyDown(dom.window, { key: "ArrowDown" });
  assert.equal(rowNamed(ui, names[3]).getAttribute("aria-current"), "true");
  fireEvent.keyDown(dom.window, { key: "ArrowUp" });
  fireEvent.keyDown(dom.window, { key: "ArrowUp" });
  assert.equal(rowNamed(ui, names[1]).getAttribute("aria-current"), "true");
  assert.equal(rows(ui).filter((row) => row.getAttribute("aria-current") === "true").length, 1);
  fireEvent.keyDown(dom.window, { key: "Enter" });
  await waitFor(() => assert.equal(ui.getByTestId("sb-event-head").querySelector(".sb-evname")?.textContent, names[1]));
  fireEvent.keyDown(dom.window, { key: "Escape" });
  await waitFor(() => assert.ok(ui.getByTestId("sb-cal-list")));
  assert.equal(rowNamed(ui, names[1]).getAttribute("aria-current"), "true", "back on the row it came from");
  fireEvent.click(within(rowNamed(ui, "MMA red carpet")).getByRole("button", { name: "Open" }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-event-head").querySelector(".sb-evname")?.textContent, "MMA red carpet"));
  fireEvent.click(ui.getByRole("button", { name: "← Calendar" }));
  await waitFor(() => assert.ok(ui.getByTestId("sb-cal-list")));
});

test("pages of 50: the next page loads as the list scrolls to its end, from the server's cursor", async (t) => {
  for (let index = 0; index < 60; index += 1) fake.addEvent({ event_id: hex(`bulk${index}`), name: `Event ${index}`, earliest_day: 20250101 + (index % 28), subjects: [summer] });
  for (let index = 0; index < 60; index += 1) fake.place(hex(`bulk${index}`), [fake.items[100].id], "confirmed", "operator");
  const ui = await openCalendar(t);
  fireEvent.click(byId(ui, "sb-cal-show-all"));
  await waitFor(() => assert.ok(ui.getByTestId("sb-cal-held")));
  await waitFor(() => assert.equal(rows(ui).length, 50));
  const list = ui.getByTestId("sb-cal-list");
  Object.defineProperty(list, "scrollHeight", { configurable: true, value: 1_000 });
  Object.defineProperty(list, "scrollTop", { configurable: true, value: 600 });
  fireEvent.scroll(list);
  await waitFor(() => assert.equal(rows(ui).length, 66));
  const second = fake.of("sourcebook.calendar.page").at(-1)!.input;
  assert.deepEqual(Object.keys(second.cursor as object).sort(), ["event_id", "phase", "sort_day"]);
  assert.equal(new Set(rows(ui).map((row) => row.getAttribute("data-event-id"))).size, 66, "no row twice");
});

test("every key has its button: Enter is Save, Ctrl+Z is Undo, Up and Down are a click on a row, Enter on a row is Open, Esc is ← Calendar, Ctrl+V is Attach…", async (t) => {
  const ui = await openCalendar(t);
  assert.equal(byId(ui, "sb-cal-add-save").textContent, "Save");
  fireEvent.click(within(rowNamed(ui, "Airport departure")).getByRole("button", { name: "Confirm" }));
  await waitFor(() => assert.equal(within(ui.getByTestId("sb-cal-status")).getByRole("button", { name: "Undo" }).getAttribute("data-agent-action-id"), "sb-status-undo"));
  assert.ok(rows(ui).every((row) => within(row).getByRole("button", { name: "Open" }).getAttribute("data-agent-action-id")?.startsWith("sb-cal-row-")));
  fireEvent.click(within(rowNamed(ui, "Yes24 fansign")).getByRole("button", { name: "Open" }));
  await waitFor(() => assert.ok(byId(ui, "sb-event-back")));
  assert.equal(byId(ui, "sb-event-back").textContent, "← Calendar");
  assert.equal(byId(ui, "sb-event-attach").textContent, "Attach…");
});

// D13 (A39): a status line belongs to the view that wrote it and clears when the view changes, so an event page never shows another
// event's "Saved … Undo"; an event page's own Saved stays on that page and leaves with it; Ctrl+Z undoes only what is shown.
test("D13: the list's Saved … Undo is not shown on an event page, nor after coming back; the event page's own status stays on its page", async (t) => {
  const ui = await openCalendar(t);
  fireEvent.click(within(rowNamed(ui, "Airport departure")).getByRole("button", { name: "Confirm" }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-cal-status").textContent, "Saved: Airport departure is confirmed.Undo"));
  fireEvent.click(within(rowNamed(ui, "MMA red carpet")).getByRole("button", { name: "Open" }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-event-head").querySelector(".sb-evname")?.textContent, "MMA red carpet"));
  assert.equal(ui.queryByTestId("sb-cal-status"), null, "another event's Saved … Undo is not on this page");
  const confirms = fake.of("sourcebook.calendar.event.confirm").length;
  fireEvent.keyDown(dom.window, { key: "z", ctrlKey: true });
  await new Promise((resolve) => setTimeout(resolve, 30));
  assert.equal(fake.of("sourcebook.calendar.event.confirm").length, confirms, "Ctrl+Z does not undo a change this page does not show");
  fireEvent.click(byId(ui, "sb-event-unconfirm"));
  await waitFor(() => assert.match(ui.getByTestId("sb-cal-status").textContent ?? "", /MMA red carpet/));
  fireEvent.click(byId(ui, "sb-event-back"));
  await waitFor(() => assert.ok(ui.getByTestId("sb-cal-list")));
  assert.equal(ui.queryByTestId("sb-cal-status"), null, "the event page's status left with the page; the list's earlier one was cleared");
});

// D13 (A39): Coming up and its rows are one section, so its sticky header leaves with them; the past rows are never under it
// (mock-up show-all-end).
test("D13: the sticky Coming up header sits in the coming section with the upcoming rows only; the past rows follow outside it", async (t) => {
  const ui = await openCalendar(t);
  const list = ui.getByTestId("sb-cal-list");
  const section = ui.getByTestId("sb-cal-coming");
  assert.equal(section.parentElement, list);
  assert.equal(section.firstElementChild?.classList.contains("sb-bhead"), true);
  assert.equal(section.firstElementChild?.textContent, "Coming up");
  const inside = [...section.querySelectorAll('[data-testid="sb-cal-row"]')].map((row) => row.getAttribute("aria-label"));
  const tie = ["Airport departure", "Yes24 fansign"].sort((a, b) => (hex(a) < hex(b) ? -1 : 1));
  assert.deepEqual(inside, ["ODD YOUTH showcase", ...tie, "Year-end music festival"]);
  for (const name of ["MMA red carpet", "Fan sign, Yeouido"]) assert.equal(section.contains(rowNamed(ui, name)), false, `${name} is not under Coming up`);
  assert.equal(list.querySelectorAll(".sb-bhead").length, 1);
  await waitFor(() => assert.ok(ui.getByTestId("sb-cal-import-line")));
  await waitFor(() => assert.ok(rows(ui).some((row) => row.getAttribute("aria-label") === "Fansign")));
  const coming = ui.getByTestId("sb-cal-coming");
  assert.equal(coming.contains(rowNamed(ui, "Fansign")), false, "a past old-job row under Show all is outside Coming up");
  assert.equal(coming.contains(ui.getByTestId("sb-cal-folded-2025")), false, "the folded lines too");
});

test("WP-0384 explicit scope, kit keys, complete counts and bounded event pages survive Calendar return", async t => {
  const prior = fake.handle;
  const requests: Record<string, unknown>[] = [];
  const eventId = hex("Yes24 fansign");
  let release: () => void;
  const pending = new Promise<void>(resolve => { release = resolve; });
  t.mock.method(fake, "handle", async (command: string, input: Record<string, unknown>, op: string | null) => {
    if (command !== "sourcebook.calendar.grid") return prior(command, input, op);
    requests.push(input);
    if (input.scope === "unassigned") throw new Error("Unassigned lookup failed");
    if (input.key === "ArrowRight") await pending;
    const focus = input.key === "PageUp" ? "2024-02-29" : input.key === "ArrowRight" ? "2024-02-29"
      : input.key === "ArrowLeft" ? "2024-02-28" : String(input.focus);
    const year = input.view === "year";
    const cells = Array.from({ length: year ? 12 : 35 }, (_, i) => {
      const day = year ? focus.slice(0, 5) + String(i + 1).padStart(2, "0") + "-01"
        : i < 29 ? focus.slice(0, 8) + String(i + 1).padStart(2, "0") : null;
      return { day, tab_stop: day && focus.startsWith(day.slice(0, year ? 7 : 10)), selected: day === input.selected, count: i === 28 || year ? 27 : i === 0 ? 1 : 0 };
    });
    if (!input.scope) return { focus, cells };
    return { focus, cells, total: input.selected ? 27 : 28, period_total: input.scope === "combined" ? 1 : 28, partial_count: 1, rows: [
      { event_id: eventId, subject_ids: [summer], name: input.cursor ? "Last event" : "Signing", media_count: 0,
        day_text: "29 Feb 2024", kind: "fansign", timeline_state: "planned", time_text: "19:00 Seoul time" },
    ], next_cursor: input.cursor ? null : "more" };
  });
  const ui = await openCalendar(t);
  const click = (id: string) => fireEvent.click(byId(ui, "sb-cal-" + id));
  const scope = (value: string) => fireEvent.change(ui.getByLabelText("Who:"), { target: { value } });
  click("switch-year");
  await ui.findByText(/Choose a subject, Combined/);
  assert.equal(requests.length, 0);
  scope(summer);
  await ui.findByText("Signing");
  assert.equal(requests.at(-1)?.subject_id, summer);
  assert.equal(dom.window.document.activeElement, dom.window.document.body);
  fireEvent.change(ui.getByLabelText(/Jump to date/), { target: { value: "2024-03-01" } });
  click("go");
  await ui.findByRole("grid", { name: "2024" });
  click("month-2024-03");
  await ui.findByRole("grid", { name: "Mar 2024" });
  const march = byId(ui, "sb-cal-day-2024-03-01");
  assert.equal(march.getAttribute("aria-label"), "2024-03-01, 1 event");
  march.focus();
  fireEvent.keyDown(march, { key: "PageUp" });
  await ui.findByRole("grid", { name: "Feb 2024" });
  const leap = byId(ui, "sb-cal-day-2024-02-29");
  assert.equal(dom.window.document.activeElement === leap, true);
  assert.equal(leap.getAttribute("aria-label"), "2024-02-29, 27 events");
  fireEvent.keyDown(leap, { key: "ArrowLeft" });
  const active = () => dom.window.document.activeElement?.getAttribute("data-agent-action-id");
  await waitFor(() => assert.equal(active(), "sb-cal-day-2024-02-28"));
  fireEvent.keyDown(byId(ui, "sb-cal-day-2024-02-28"), { key: "ArrowRight" });
  ui.getByLabelText(/Jump to date/).focus();
  release!();
  await waitFor(() => assert.equal(leap.tabIndex, 0));
  assert.equal(active(), "sb-cal-date");
  click("day-2024-02-29");
  await ui.findByText("Whole month");
  assert.equal(requests.at(-1)?.selected, "2024-02-29");
  click("range-next");
  fireEvent.click(await ui.findByText("Last event"));
  await ui.findByTestId("sb-event-head");
  fireEvent.click(byId(ui, "sb-event-back"));
  await ui.findByText("Last event");
  assert.equal(requests.at(-1)?.cursor, "more");
  assert.equal(requests.at(-1)?.selected, "2024-02-29");
  click("whole");
  await ui.findByText("Signing");
  assert.equal(requests.at(-1)?.selected, undefined);
  scope("combined");
  await ui.findByText("Signing");
  assert.equal(requests.at(-1)?.scope, "combined");
  assert.ok(ui.getByText("1 event this month · 1 partial date"));
  scope("unassigned");
  await ui.findByText(/Unassigned lookup failed/);
  assert.equal(ui.queryByText("Signing"), null);
});
