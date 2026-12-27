import assert from "node:assert/strict";
import test, { afterEach, beforeEach, type TestContext } from "node:test";
import { createElement } from "react";
import { installTauri, setupDom, type Fake } from "./wp0360FakeSourcebook.ts";
import { BATCH } from "./wp0365FakeAdopt.ts";
import { BRUSSELS, createCalendarFake, hex } from "./wp0362FakeCalendar.ts";

// WP-0362 MT-05: "No event yet" (VV-0362-POLICY-034 to 036; TD-032, TD-035; decisions no-event-yet, attach-from-batch; s0-gaps 8,
// 10; mock-up states unplaced, shelf, attach-preview): the Calendar's book groups by day with their basis, Select this day into the
// selection bar, the nearest events with one click (Place, or Confirm and place), Check placements; the Brought in shelf's day
// headers with the nearest events (batch_day); Attach to events… with its preview, start and Undo.
const dom = setupDom();
const fake = createCalendarFake();
installTauri(dom, fake as unknown as Fake);
Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: class { observe() {} unobserve() {} disconnect() {} } });

const { cleanup, fireEvent, render, waitFor, within } = await import("@testing-library/react");
const { hydrateUiPreferences } = await import("../src/lib/persist.ts");
await hydrateUiPreferences();
const { SourcebookPage } = await import("../src/features/sourcebook/SourcebookPage.tsx");
const { resetCalendarSession } = await import("../src/features/sourcebook/CalendarTab.tsx");
const { resetAdoptSession } = await import("../src/features/sourcebook/BroughtInTab.tsx");
const { setCalendarClock } = await import("../src/features/sourcebook/calendarApi.ts");
setCalendarClock(BRUSSELS);

const MMA = hex("MMA red carpet");
const AIRPORT = hex("Airport 2025");
let summer = "";
beforeEach(() => {
  fake.reset();
  resetCalendarSession();
  resetAdoptSession();
  summer = fake.subject("person", ["Summer"]);
  fake.seedCalendar(summer);
  fake.book(summer, fake.items.slice(0, 80).map((item) => item.id), { added: true });
  const ids = fake.items.map((item) => item.id);
  const mma = { event_id: MMA, name: "MMA red carpet", day_text: "Sun 30 Nov 2025", confirm_state: "confirmed" };
  const airport = { event_id: AIRPORT, name: "Airport", day_text: "Mon 1 Dec 2025", confirm_state: "unconfirmed" };
  fake.addEvent({ event_id: AIRPORT, name: "Airport", earliest_day: 20251201, confirm_state: "unconfirmed", subjects: [summer] });
  fake.cal.unplaced.groups = [
    { day: 20251201, basis: "uploaded", items: 14, nearest: [mma, airport] },
    { day: 20251130, basis: "title", items: 9, nearest: [mma] },
    { day: 20251130, basis: "downloaded", items: 3, nearest: [mma] },
    { day: 20260307, basis: "downloaded", items: 31, nearest: [] },
  ];
  fake.cal.unplaced.pages.set("20251201.uploaded", ids.slice(40, 54));
  fake.cal.unplaced.pages.set("20251130.title", ids.slice(54, 63));
  fake.cal.unplaced.pages.set("20251130.downloaded", ids.slice(63, 66));
  fake.cal.unplaced.pages.set("20260307.downloaded", ids.slice(66, 97));
});
afterEach(() => cleanup());

async function render800(t: TestContext) {
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 600);
  t.mock.getter(dom.window.Element.prototype, "clientWidth", () => 800);
  t.mock.method(console, "log", () => undefined);
  const ui = render(createElement("div", { className: "app-shell" }, createElement("main", { className: "content" }, createElement(SourcebookPage, { visible: true }))));
  fireEvent.click(ui.getByRole("tab", { name: "Calendar" }));
  await waitFor(() => assert.ok(ui.getByTestId("sb-cal-list")));
  return ui;
}
type Ui = Awaited<ReturnType<typeof render800>>;
const byId = (ui: Ui, id: string) => ui.container.querySelector<HTMLElement>(`[data-agent-action-id="${id}"]`);
async function openUnplaced(t: TestContext) {
  const ui = await render800(t);
  await waitFor(() => assert.equal((ui.getByLabelText("Who:") as HTMLSelectElement).options.length, 2));
  fireEvent.change(ui.getByLabelText("Who:"), { target: { value: summer } });
  fireEvent.click(byId(ui, "sb-cal-switch-unplaced")!);
  await waitFor(() => assert.ok(ui.getByTestId("sb-cal-unplaced").querySelector(".sb-tile")));
  return ui;
}

test("No event yet needs one subject; with one it groups the book by day, newest first, with the basis words, its count and the room sentence", async (t) => {
  const ui = await render800(t);
  fireEvent.click(byId(ui, "sb-cal-switch-unplaced")!);
  await waitFor(() => assert.equal(ui.getByTestId("sb-cal-unplaced").textContent, "Choose who: No event yet lists one subject’s book."));
  cleanup();
  resetCalendarSession();
  const shelf = await openUnplaced(t);
  assert.equal(shelf.getByTestId("sb-calendar").getAttribute("data-view"), "unplaced");
  assert.equal(shelf.getByTestId("sb-cal-strip").textContent?.startsWith("Years:"), true, "the strip folds to its one line here");
  assert.equal(shelf.getByTestId("sb-cal-unplaced-held").textContent, "43 of Summer’s 80 items have no upload date; they are grouped here by the date in their title or the day they were downloaded and are never placed by themselves.Check placements");
  assert.deepEqual([...shelf.getByTestId("sb-cal-unplaced").querySelectorAll(".sb-cdayhead")].map((head) => [...head.querySelectorAll(":scope > span")].slice(0, 5).map((span) => span.textContent).join(" ")), [
    "Mon 1 Dec 2025 · 14 items · uploaded", "Sun 30 Nov 2025 · 9 items · date in the title", "Sun 30 Nov 2025 · 3 items · downloaded, upload date unknown", "Sat 7 Mar 2026 · 31 items · downloaded, upload date unknown",
  ]);
  assert.deepEqual(fake.of("sourcebook.calendar.unplaced.days").at(-1)?.input, { subject_id: summer });
  await waitFor(() => assert.equal(shelf.getByTestId("sb-cal-unplaced").querySelectorAll(".sb-tile").length, 14 + 9 + 3 + 31));
  assert.deepEqual(fake.of("sourcebook.calendar.unplaced.page").slice(0, 2).map((call) => call.input), [
    { subject_id: summer, day: 20251201, basis: "uploaded", cursor: null, limit: 48 }, { subject_id: summer, day: 20251130, basis: "title", cursor: null, limit: 48 },
  ]);
  assert.equal(shelf.getByTestId("sb-unplaced-group-20260307-downloaded").textContent?.includes("Nearest:no event from 7 days before to 2 days after"), true);
});

test("the nearest events with one click: Place 14 on a confirmed event, Confirm and place 14 on an unconfirmed one; ids unique on one day", async (t) => {
  const ui = await openUnplaced(t);
  const head = within(ui.getByTestId("sb-unplaced-group-20251201-uploaded"));
  assert.deepEqual(head.getAllByRole("button").map((button) => [button.textContent, button.getAttribute("data-agent-action-id"), button.getAttribute("data-agent-effect-class")]), [
    ["Select this day", "sb-unplaced-day-20251201-uploaded", "read_only"],
    ["Place 14 on MMA red carpet", "sb-unplaced-place-20251201-1", "reversible_state_change"],
    ["Confirm and place 14 on Airport", "sb-unplaced-place-20251201-2", "reversible_state_change"],
  ]);
  const sameDay = [...ui.container.querySelectorAll('[data-agent-action-id^="sb-unplaced-place-20251130-"]')].map((button) => button.getAttribute("data-agent-action-id"));
  assert.deepEqual(sameDay, ["sb-unplaced-place-20251130-1", "sb-unplaced-place-20251130-2"], "two groups on one day number their buttons on");
  fireEvent.click(head.getByRole("button", { name: "Confirm and place 14 on Airport" }));
  await waitFor(() => assert.deepEqual(fake.of("sourcebook.calendar.placement.set").at(-1)?.input, { event_id: AIRPORT, action: "place", book_day: { subject_id: summer, day: 20251201, basis: "uploaded" }, confirm_event: true }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-cal-status").textContent, "Saved: placed 14 items on Airport and confirmed it.Undo"));
  assert.equal(fake.events.get(AIRPORT)?.confirm_state, "confirmed", "the event is confirmed first, in the same save");
  // D6 (decision mt04-points): placement.set's run_id is an Undo handle, never polled as a run; the groups are read again instead.
  await waitFor(() => assert.ok(fake.of("sourcebook.calendar.unplaced.days").length >= 2, "the groups are read again"));
  const placeRuns = [...fake.runs.values()].filter((run) => run.kind === "placement_set").map((run) => run.run_id);
  assert.ok(placeRuns.length >= 1, "the answer carried an Undo handle");
  await new Promise((resolve) => setTimeout(resolve, 50));
  assert.deepEqual(fake.of("sourcebook.run.status").filter((call) => placeRuns.includes(call.input.run_id as string)), [], "no sourcebook.run.status for the Undo handle");
  fireEvent.click(within(ui.getByTestId("sb-unplaced-group-20251130-title")).getByRole("button", { name: "Place 9 on MMA red carpet" }));
  await waitFor(() => assert.deepEqual(fake.of("sourcebook.calendar.placement.set").at(-1)?.input, { event_id: MMA, action: "place", book_day: { subject_id: summer, day: 20251130, basis: "title" }, confirm_event: false }));
  fireEvent.click(within(ui.getByTestId("sb-cal-status")).getByRole("button", { name: "Undo" }));
  await waitFor(() => assert.equal(fake.of("sourcebook.calendar.undo").length, 1));
});

test("Select this day reads every item of that day and basis into the existing selection bar; Check placements runs the sync and says what it did", async (t) => {
  const ui = await openUnplaced(t);
  fireEvent.click(byId(ui, "sb-unplaced-day-20260307-downloaded")!);
  await waitFor(() => assert.equal(ui.getByTestId("sb-selection-count").textContent, "31 selected"));
  assert.deepEqual(within(ui.getByTestId("sb-selection-bar")).getAllByRole("button").map((button) => button.textContent), ["Tag…", "Remove tag…", "Add to album…", "Remove from album…", "Add to book…", "Hide everywhere", "Clear"]);
  fireEvent.click(byId(ui, "sb-cal-sync")!);
  await waitFor(() => assert.equal(ui.getByTestId("sb-cal-status").textContent, "Placements checked: 3 added by date, 1 withdrawn, 20 unchanged."));
  assert.deepEqual(fake.of("sourcebook.calendar.sync").at(-1)?.input, { subject_id: summer });
  assert.ok(fake.of("sourcebook.calendar.sync").at(-1)?.operationId, "the run's operation id");
  assert.ok(fake.of("sourcebook.run.status").some((call) => call.input.run_id === fake.of("sourcebook.calendar.sync").at(-1)?.operationId), "the {run_id} answer is polled");
});

async function openShelf(t: TestContext) {
  fake.seedBatch("done");
  fake.cal.nearestDays = {
    "20260404": [{ event_id: hex("Music Core"), name: "Music Core daily fan meeting", day_text: "Sat 4 Apr 2026", confirm_state: "unconfirmed" }],
    "20260403": [{ event_id: hex("Hongdae"), name: "Fan sign, Hongdae", day_text: "Fri 3 Apr 2026", confirm_state: "confirmed" }, { event_id: hex("Airport 0404"), name: "Airport", day_text: "Sat 4 Apr 2026", confirm_state: "unconfirmed" }],
  };
  fake.addEvent({ event_id: hex("Music Core"), name: "Music Core daily fan meeting", earliest_day: 20260404, confirm_state: "unconfirmed", subjects: [summer] });
  const ui = await render800(t);
  fireEvent.click(ui.getByRole("button", { name: "Import" }));
  await waitFor(() => assert.ok(ui.getByTestId("sb-shelf").querySelector(".sb-tile")));
  return ui;
}

test("Brought in: each dated header shows its nearest events with one click each; placing sends the batch day of the lane shown", async (t) => {
  const ui = await openShelf(t);
  await waitFor(() => assert.ok(ui.getByTestId("sb-shelf-nearest-20260404")));
  assert.equal(ui.getByTestId("sb-shelf-nearest-20260404").textContent, "Nearest:Music Core daily fan meeting (Sat 4 Apr 2026, unconfirmed)Confirm and place 12 on Music Core daily fan meeting");
  assert.deepEqual([...ui.getByTestId("sb-shelf-nearest-20260403").querySelectorAll("button")].map((button) => [button.textContent, button.getAttribute("data-agent-action-id")]), [
    ["Place 8 on Fan sign, Hongdae", "sb-shelf-place-20260403-1"], ["Confirm and place 8 on Airport", "sb-shelf-place-20260403-2"],
  ]);
  assert.equal(ui.queryByTestId("sb-shelf-nearest-0"), null, "No date has no nearest events");
  assert.deepEqual(fake.of("sourcebook.calendar.nearest").at(-1)?.input, { subject_id: null, days: [20260404, 20260403, 20260329] });
  fireEvent.click(byId(ui, "sb-shelf-place-20260404-1")!);
  await waitFor(() => assert.deepEqual(fake.of("sourcebook.calendar.placement.set").at(-1)?.input, { event_id: hex("Music Core"), action: "place", batch_day: { batch_id: BATCH, lane: "kept", day: 20260404 }, confirm_event: true }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-shelf-placed").textContent, "Saved: 12 pictures placed on Music Core daily fan meeting, now confirmed. Undo"));
  fireEvent.click(within(ui.getByTestId("sb-shelf-placed")).getByRole("button", { name: "Undo" }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-shelf-placed").textContent, "Undone."));
});

test("Attach to events…: the preview by the old list's dates (only confirmed events), Attach N pictures by date (a run), the result with Undo, Cancel", async (t) => {
  fake.cal.attachPreview = {
    preview_hash: "d5".repeat(32), days_one_event: 31, pictures_to_place: 1204, days_unconfirmed_only: [{ day: 20260404, event_id: hex("Music Core"), name: "Music Core daily fan meeting", pictures: 37 }, { day: 20260329, event_id: hex("Airport 0329"), name: "Airport", pictures: 21 }],
    days_no_event: 120, pictures_no_event: 2926, pictures_no_day: 512, already_placed: 0,
  };
  const ui = await openShelf(t);
  const open = byId(ui, "sb-adopt-attach-events")!;
  assert.equal(open.textContent, "Attach to events…");
  assert.equal(open.getAttribute("data-agent-effect-class"), "read_only");
  fireEvent.click(open);
  await waitFor(() => assert.ok(ui.getByTestId("sb-adopt-attach-report").textContent?.includes("1,204")));
  assert.deepEqual(fake.of("sourcebook.calendar.attach_batch.preview").at(-1)?.input, { batch_id: BATCH, subject_id: summer });
  const report = ui.getByTestId("sb-adopt-attach-report");
  assert.deepEqual([...report.querySelectorAll(".sb-rl, details > summary")].map((line) => line.textContent), [
    "Days with one confirmed event31 days·1,204 pictures to place by date",
    "Only an unconfirmed event2 days, 58 pictures: confirm the event firstShow days",
    "Days with no event120 days · 2,926 pictures", "No date from the old list512 pictures", "Already placed0", "Not counted10 of your rejects (hidden)",
  ]);
  fireEvent.click(byId(ui, "sb-adopt-attach-days")!);
  assert.deepEqual([...report.querySelectorAll(".sb-snames li")].map((li) => li.textContent), ["Sat 4 Apr 2026 · Music Core daily fan meeting · 37 pictures", "Sun 29 Mar 2026 · Airport · 21 pictures"]);
  assert.equal(ui.queryByTestId("sb-shelf"), null, "the preview takes the shelf's place");
  const start = byId(ui, "sb-adopt-attach-start") as HTMLButtonElement;
  assert.equal(start.textContent, "Attach 1,204 pictures by date");
  assert.equal(start.getAttribute("data-agent-effect-class"), "reversible_state_change");
  fireEvent.click(start);
  await waitFor(() => assert.equal(ui.getByTestId("sb-adopt-attach-result").textContent, "Saved: 1,204 pictures placed by date on their events; they stay By date until you say yes. Undo"));
  const call = fake.of("sourcebook.calendar.attach_batch.start").at(-1)!;
  assert.deepEqual(call.input, { batch_id: BATCH, subject_id: summer, preview_hash: "d5".repeat(32) });
  assert.ok(call.operationId);
  fireEvent.click(within(ui.getByTestId("sb-adopt-attach-result")).getByRole("button", { name: "Undo" }));
  await waitFor(() => assert.equal(fake.of("sourcebook.calendar.undo").at(-1)?.input.run_id, call.operationId));
  fireEvent.click(byId(ui, "sb-adopt-attach-cancel")!);
  await waitFor(() => assert.ok(ui.getByTestId("sb-shelf")));
});

// D4 (A25; decision attach-from-batch, made exact by D-2026-12-05-wp0362-mt06-defects): Attach to events… defaults to the batch's
// book_subject_id when that subject is active, else the only subject, else asks.
test("D4: Attach to events… defaults its subject to the batch's book subject among several; with none it asks", async (t) => {
  fake.cal.attachPreview = { preview_hash: "d5".repeat(32), days_one_event: 1, pictures_to_place: 12, days_unconfirmed_only: [], days_no_event: 0, pictures_no_event: 0, pictures_no_day: 10, already_placed: 0 };
  const karina = fake.subject("person", ["Karina"]);
  fake.adopt.bookSubjectId = summer;
  const ui = await openShelf(t);
  fireEvent.click(byId(ui, "sb-adopt-attach-events")!);
  await waitFor(() => assert.ok(ui.getByTestId("sb-adopt-attach-report").textContent?.includes("12 pictures to place by date")));
  assert.equal((byId(ui, "sb-adopt-attach-subject") as HTMLSelectElement).value, summer);
  assert.deepEqual(fake.of("sourcebook.calendar.attach_batch.preview").at(-1)?.input, { batch_id: BATCH, subject_id: summer });
  fireEvent.change(byId(ui, "sb-adopt-attach-subject")!, { target: { value: karina } });
  await waitFor(() => assert.deepEqual(fake.of("sourcebook.calendar.attach_batch.preview").at(-1)?.input, { batch_id: BATCH, subject_id: karina }), "a pick wins");
  const { attachDefaultSubject } = await import("../src/features/sourcebook/BroughtInTab.tsx");
  const two = [{ subject_id: summer }, { subject_id: karina }];
  assert.equal(attachDefaultSubject({ book_subject_id: summer }, two), summer);
  assert.equal(attachDefaultSubject({ book_subject_id: "gone" }, two), "", "a book subject no longer active is not taken; two subjects ask");
  assert.equal(attachDefaultSubject({ book_subject_id: "gone" }, [{ subject_id: karina }]), karina, "else the only subject");
  assert.equal(attachDefaultSubject({ book_subject_id: null }, two), "");
});
