import assert from "node:assert/strict";
import test, { afterEach, beforeEach, type TestContext } from "node:test";
import { createElement } from "react";
import { installTauri, setupDom, type Fake } from "./wp0360FakeSourcebook.ts";
import { BRUSSELS, createCalendarFake } from "./wp0362FakeCalendar.ts";

// WP-0362 MT-05: the add line (VV-0362-POLICY-010 to 013, TD-012; decision quick-add; A07's window side; mock-up states add,
// add-refusal, saved): nothing is read before typing stops for 150 ms and nothing is saved by typing; the parse request carries the
// window's today, zone and offset; the chips Who, What, When (both zones) and Where with ×, which sends the spans back; a refusal
// keeps Save off; Save and Enter save exactly what the chips show; Saved with Undo.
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
const { chipsOf, defineInputOf } = await import("../src/features/sourcebook/QuickAddLine.tsx");
setCalendarClock(BRUSSELS);

const LINE = "summer fansign tomorrow 19:00 @ Yes24 Live Hall";
let summer = "";
const when = (value: string, precision: string, zone: string | null) => ({ value, precision, timezone: zone, basis: null, confidence: null });
function answers() {
  const tokens = [
    { start: 0, end: 6, role: "who", text: "summer" }, { start: 7, end: 14, role: "kind", text: "fansign" }, { start: 15, end: 23, role: "date", text: "tomorrow" },
    { start: 24, end: 29, role: "time", text: "19:00" }, { start: 30, end: 47, role: "venue", text: "@ Yes24 Live Hall" }, { start: 7, end: 14, role: "name", text: "fansign" },
  ];
  const whenAnswer = { start: when("2026-12-06T19:00:00+09:00", "minute", "Asia/Seoul"), end: null, bounds: { earliest: 20261206, latest: 20261206 }, start_ms: Date.UTC(2026, 11, 6, 10), offset_min: 540, zone: "Asia/Seoul", text: "Sun 6 Dec 2026 19:00" };
  fake.parseAnswers.set(`${LINE}\n[]`, { tokens, who: [{ subject_id: summer, name: "Summer" }], what: { name: "fansign", kind: "fansign" }, when: whenAnswer, where: { venue: "Yes24 Live Hall", city: null }, problems: [], can_save: true });
  fake.parseAnswers.set(`${LINE}\n[[0,6]]`, { tokens: tokens.slice(1), who: [], what: { name: "summer fansign", kind: "fansign" }, when: whenAnswer, where: { venue: "Yes24 Live Hall", city: null }, problems: [], can_save: true });
  fake.parseAnswers.set("summer fansign 14 dec 15 dec\n[]", { tokens: [{ start: 0, end: 6, role: "who", text: "summer" }, { start: 15, end: 21, role: "date", text: "14 dec" }, { start: 22, end: 28, role: "date", text: "15 dec" }],
    who: [{ subject_id: summer, name: "Summer" }], what: { name: "fansign", kind: "fansign" }, when: null, where: { venue: null, city: null }, problems: ["Two dates found: 14 Dec and 15 Dec. For a span write 14-15 dec."], can_save: false });
  fake.parseAnswers.set("odd youth showcase dec 2026\n*", { tokens: [{ start: 19, end: 27, role: "date", text: "dec 2026" }], who: [], what: { name: "odd youth showcase", kind: "other" },
    when: { start: when("2026-12", "month", null), end: null, bounds: { earliest: 20261201, latest: 20261231 }, start_ms: null, offset_min: null, zone: null, text: "Dec 2026" }, where: { venue: null, city: null }, problems: [], can_save: true });
  fake.parseAnswers.set("airport 14-15 dec kst\n*", { tokens: [{ start: 0, end: 7, role: "kind", text: "airport" }, { start: 8, end: 17, role: "date", text: "14-15 dec" }, { start: 18, end: 21, role: "zone", text: "kst" }], who: [], what: { name: "airport", kind: "airport" },
    when: { start: when("2026-12-14", "range", "Asia/Seoul"), end: when("2026-12-15", "date", "Asia/Seoul"), bounds: { earliest: 20261214, latest: 20261215 }, start_ms: null, offset_min: 540, zone: "Asia/Seoul", text: "14-15 Dec" }, where: { venue: null, city: null }, problems: [], can_save: true });
  fake.parseAnswers.set("써머 팬사인회 261219 영통\n*", { tokens: [{ start: 0, end: 2, role: "who", text: "써머" }, { start: 3, end: 7, role: "kind", text: "팬사인회" }, { start: 8, end: 14, role: "date", text: "261219" }], who: [{ subject_id: summer, name: "Summer" }],
    what: { name: "팬사인회 영통", kind: "fansign" }, when: { start: when("2026-12-19", "date", null), end: null, bounds: { earliest: 20261219, latest: 20261219 }, start_ms: null, offset_min: null, zone: "Asia/Seoul", text: "19 Dec 2026" }, where: { venue: null, city: null }, problems: [], can_save: true });
}

beforeEach(() => { fake.reset(); resetCalendarSession(); summer = fake.subject("person", ["Summer"]); answers(); });
afterEach(() => cleanup());

async function openCalendar(t: TestContext) {
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 600);
  t.mock.getter(dom.window.Element.prototype, "clientWidth", () => 800);
  t.mock.method(console, "log", () => undefined);
  const ui = render(createElement(SourcebookPage, { visible: true }));
  fireEvent.click(ui.getByRole("tab", { name: "Calendar" }));
  await waitFor(() => assert.ok(ui.getByTestId("sb-cal-list")));
  return ui;
}
type Ui = Awaited<ReturnType<typeof openCalendar>>;
const input = (ui: Ui) => ui.getByRole("textbox", { name: "Add an event" }) as HTMLInputElement;
const save = (ui: Ui) => ui.container.querySelector<HTMLButtonElement>('[data-agent-action-id="sb-cal-add-save"]')!;
const chips = (ui: Ui) => ui.getByTestId("sb-cal-chips");
const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

test("typing reads the line only after 150 ms without typing, with the window's today, zone and offset; nothing is saved by typing", async (t) => {
  const ui = await openCalendar(t);
  assert.equal(input(ui).getAttribute("data-agent-action-id"), "sb-cal-add-line");
  assert.equal(input(ui).getAttribute("data-agent-input-kind"), "text");
  assert.equal(input(ui).getAttribute("data-agent-effect-class"), "read_only");
  assert.equal(chips(ui).textContent, "Type who, what, when and where; VoxVulgi shows what it read before you save.");
  fireEvent.change(input(ui), { target: { value: "summer" } });
  fireEvent.change(input(ui), { target: { value: LINE } });
  await sleep(60);
  assert.equal(fake.of("sourcebook.calendar.parse").length, 0, "not while typing");
  await waitFor(() => assert.equal(fake.of("sourcebook.calendar.parse").length, 1));
  assert.deepEqual(fake.of("sourcebook.calendar.parse")[0].input, { line: LINE, today: 20261205, local_zone: "Europe/Brussels", local_offset_min: 60, subject_id: null, dropped_spans: [] });
  assert.equal(fake.of("sourcebook.calendar.parse")[0].operationId, null, "a read");
  assert.equal(fake.of("sourcebook.calendar.event.define").length, 0);
});

test("the chips Who, What, When in both zones and Where, the words highlighted in the line, and × giving words back to the name", async (t) => {
  const ui = await openCalendar(t);
  fireEvent.change(input(ui), { target: { value: LINE } });
  await waitFor(() => assert.ok(ui.getByTestId("sb-cal-chip-when")));
  assert.equal(chips(ui).textContent, "WhoSummer×Whatfansign×WhenSun 6 Dec 2026 19:00 Seoul (11:00 your time)×WhereYes24 Live Hall×");
  assert.deepEqual(within(chips(ui)).getAllByRole("button").map((button) => [button.getAttribute("data-agent-action-id"), button.getAttribute("aria-label")]), [
    ["sb-cal-chip-drop-1", "Not who: make it part of the name"], ["sb-cal-chip-drop-2", "Not what: make it part of the name"],
    ["sb-cal-chip-drop-3", "Not when: make it part of the name"], ["sb-cal-chip-drop-4", "Not where: make it part of the name"],
  ]);
  assert.deepEqual([...ui.container.querySelectorAll(".sb-qa-back .sb-tk")].map((span) => span.textContent), ["summer", "fansign", "tomorrow", "19:00", "@ Yes24 Live Hall"]);
  assert.equal(save(ui).disabled, false);
  fireEvent.click(within(chips(ui)).getAllByRole("button")[0]);
  await waitFor(() => assert.equal(fake.of("sourcebook.calendar.parse").at(-1)?.input.dropped_spans?.toString(), "0,6"));
  await waitFor(() => assert.equal(chips(ui).textContent, "Whatsummer fansign (fansign)×WhenSun 6 Dec 2026 19:00 Seoul (11:00 your time)×WhereYes24 Live Hall×"));
});

test("a refusal is one sentence under the line and Save stays off; Enter does not save it", async (t) => {
  const ui = await openCalendar(t);
  fireEvent.change(input(ui), { target: { value: "summer fansign 14 dec 15 dec" } });
  await waitFor(() => assert.ok(ui.getByTestId("sb-cal-add-refusal")));
  assert.equal(ui.getByTestId("sb-cal-add-refusal").textContent, "Two dates found: 14 Dec and 15 Dec. For a span write 14-15 dec.");
  assert.equal(ui.getByTestId("sb-cal-add-refusal").getAttribute("role"), "alert");
  assert.equal(save(ui).disabled, true);
  fireEvent.keyDown(input(ui), { key: "Enter" });
  await sleep(20);
  assert.equal(fake.of("sourcebook.calendar.event.define").length, 0);
  fireEvent.change(input(ui), { target: { value: "no date here" } });
  await waitFor(() => assert.equal(ui.getByTestId("sb-cal-add-refusal").textContent, "No date found. Add one, for example 14 dec."));
});

test("Save (and Enter) saves exactly the chips with the event day's own offset; Saved with Undo on the status line; the new row says Saved", async (t) => {
  const ui = await openCalendar(t);
  fireEvent.change(input(ui), { target: { value: LINE } });
  await waitFor(() => assert.equal(save(ui).disabled, false));
  fireEvent.keyDown(input(ui), { key: "Enter" });
  await waitFor(() => assert.equal(fake.of("sourcebook.calendar.event.define").length, 1));
  const call = fake.of("sourcebook.calendar.event.define")[0];
  assert.deepEqual(call.input, {
    event_id: null, name: "fansign", other_names: [], kind: "fansign",
    when: { start: { value: "2026-12-06T19:00:00+09:00", precision: "minute", timezone: "Asia/Seoul", basis: null, confidence: null }, end: null },
    local_offset_min: 60, zone: "Asia/Seoul", venue: "Yes24 Live Hall", city: null, subject_ids: [summer],
  });
  assert.ok(call.operationId);
  await waitFor(() => assert.equal(ui.getByTestId("sb-cal-status").textContent, "Saved: fansign · Sun 6 Dec 2026 · Yes24 Live HallUndo"));
  assert.equal(input(ui).value, "", "the line is cleared after the store confirmed");
  await waitFor(() => assert.ok(ui.getAllByTestId("sb-cal-row").some((row) => row.getAttribute("aria-label") === "fansign" && row.textContent?.includes("Saved"))));
  fireEvent.click(within(ui.getByTestId("sb-cal-status")).getByRole("button", { name: "Undo" }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-cal-status").textContent, "Undone: the new event is off the calendar."));
  const retire = fake.of("sourcebook.calendar.event.retire").at(-1)!;
  assert.deepEqual(retire.input, { event_id: [...fake.events.values()].find((e) => e.name === "fansign")!.event_id, into_event_id: null }, "Undo of a new event marks it deleted");
  assert.ok(retire.operationId, "the retire run carries a fresh operation id");
});

test("month precision, a span with a zone word and a Hangul line: the chips and the highlighted words follow the answer's code point spans", async (t) => {
  const ui = await openCalendar(t);
  fireEvent.change(input(ui), { target: { value: "odd youth showcase dec 2026" } });
  await waitFor(() => assert.equal(ui.getByTestId("sb-cal-chip-when").textContent, "Dec 2026×"));
  fireEvent.change(input(ui), { target: { value: "airport 14-15 dec kst" } });
  await waitFor(() => assert.equal(ui.getByTestId("sb-cal-chip-when").textContent, "14-15 Dec 2026×"));
  fireEvent.change(input(ui), { target: { value: "써머 팬사인회 261219 영통" } });
  await waitFor(() => assert.equal(ui.getByTestId("sb-cal-chip-when").textContent, "Sat 19 Dec 2026×"));
  assert.deepEqual([...ui.container.querySelectorAll(".sb-qa-back .sb-tk")].map((span) => span.textContent), ["써머", "팬사인회", "261219"]);
  assert.equal(ui.getByTestId("sb-cal-chip-what").textContent, "팬사인회 영통 (fansign)×");
});

test("chipsOf and defineInputOf: the define input is exactly the answer's fields; an answer that cannot be saved gives none", () => {
  answers();
  const answer = fake.parseAnswers.get(`${LINE}\n[]`) as Parameters<typeof chipsOf>[0];
  assert.deepEqual(chipsOf(answer, BRUSSELS).map((chip) => [chip.label, chip.value, chip.spans]), [
    ["Who", "Summer", [[0, 6]]], ["What", "fansign", [[7, 14]]], ["When", "Sun 6 Dec 2026 19:00 Seoul (11:00 your time)", [[15, 23], [24, 29]]], ["Where", "Yes24 Live Hall", [[30, 47]]],
  ]);
  assert.equal(defineInputOf({ ...answer, can_save: false }, BRUSSELS), null);
  const seoul = { now: () => 0, zone: () => "Asia/Seoul", offsetAt: () => 540 };
  assert.equal(chipsOf(answer, seoul)[2].value, "Sun 6 Dec 2026 19:00 Seoul", "the operator in Seoul sees one time");
});
