import assert from "node:assert/strict";
import test, { afterEach, beforeEach, type TestContext } from "node:test";
import { createElement } from "react";
import { installTauri, setupDom, type Fake } from "./wp0360FakeSourcebook.ts";
import { BRUSSELS, createCalendarFake, hex } from "./wp0362FakeCalendar.ts";

// WP-0362 MT-05: the event page (VV-0362-POLICY-014 to 017, 032; TD-011, TD-013, TD-030; decisions event-page, confirm; s0-gaps 8;
// mock-up states event, event-old, event-delete, event-vault): the head with Confirm or Mark unconfirmed, Delete (one inline
// question) and Merge into… (an inline list), the fields saved through event.define with Undo, a notes event's read-only fields with
// its subjects still editable, the by-date line with Confirm N and Look at the N others, the pictures through the gallery's event
// filter, the old rows as plain text, Esc.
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
setCalendarClock(BRUSSELS);

let summer = "";
beforeEach(() => { fake.reset(); resetCalendarSession(); summer = fake.subject("person", ["Summer"]); fake.seedCalendar(summer); });
afterEach(() => cleanup());

async function openEvent(t: TestContext, name: string) {
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 600);
  t.mock.getter(dom.window.Element.prototype, "clientWidth", () => 800);
  t.mock.method(console, "log", () => undefined);
  const ui = render(createElement(SourcebookPage, { visible: true }));
  fireEvent.click(ui.getByRole("tab", { name: "Calendar" }));
  await waitFor(() => assert.ok(ui.getAllByTestId("sb-cal-row").length > 0));
  await waitFor(() => assert.ok(ui.getAllByTestId("sb-cal-row").some((row) => row.getAttribute("aria-label") === name)));
  const row = ui.getAllByTestId("sb-cal-row").find((entry) => entry.getAttribute("aria-label") === name)!;
  fireEvent.click(within(row).getByRole("button", { name: "Open" }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-event-head").querySelector(".sb-evname")?.textContent, name));
  return ui;
}
type Ui = Awaited<ReturnType<typeof openEvent>>;
const byId = (ui: Ui, id: string) => ui.container.ownerDocument.querySelector<HTMLElement>(`[data-agent-action-id="${id}"]`);
const field = (ui: Ui, name: string) => byId(ui, `sb-event-edit-${name}`) as HTMLInputElement;
const status = (ui: Ui) => ui.getByTestId("sb-cal-status");

test("an old-job event: the head, its fields, Save through event.define with exactly the fields, and Undo writes the old ones back", async (t) => {
  const ui = await openEvent(t, "MMA red carpet");
  const head = within(ui.getByTestId("sb-event-head"));
  assert.equal(ui.getByTestId("sb-event-head").textContent, "← CalendarMMA red carpetConfirmedMark unconfirmedDeleteMerge into…");
  assert.deepEqual(head.getAllByRole("button").map((button) => [button.getAttribute("data-agent-action-id"), button.getAttribute("data-agent-effect-class")]), [
    ["sb-event-back", "read_only"], ["sb-event-unconfirm", "reversible_state_change"], ["sb-event-delete", "reversible_state_change"], ["sb-event-merge", "reversible_state_change"],
  ]);
  assert.deepEqual(["name", "other_names", "kind", "date", "time", "precision", "zone", "venue", "city"].map((name) => field(ui, name)?.value),
    ["MMA red carpet", "2025 MMA 레드카펫", "broadcast", "2025-11-30", "18:00", "minute", "Asia/Seoul", "KSPO Dome", "Seoul"]);
  assert.ok([...(byId(ui, "sb-event-edit-kind") as HTMLSelectElement).options].some((option) => option.value === "award_show"), "the kind table has award_show (s0-gaps 4)");
  assert.equal((byId(ui, "sb-event-save") as HTMLButtonElement).disabled, true, "nothing changed yet");
  fireEvent.change(field(ui, "venue"), { target: { value: "KSPO Dome, Olympic Park" } });
  fireEvent.click(byId(ui, "sb-event-save")!);
  await waitFor(() => assert.equal(fake.of("sourcebook.calendar.event.define").length, 1));
  const event = fake.events.get(hex("MMA red carpet"))!;
  assert.deepEqual(fake.of("sourcebook.calendar.event.define")[0].input, {
    event_id: hex("MMA red carpet"), name: "MMA red carpet", other_names: ["2025 MMA 레드카펫"], kind: "broadcast",
    when: { start: { value: "2025-11-30", precision: "minute", timezone: "Asia/Seoul", basis: null, confidence: null }, end: null },
    zone: "Asia/Seoul", venue: "KSPO Dome, Olympic Park", city: "Seoul", subject_ids: [summer], expected_rev: 1,
  }, "the event's own When goes back unchanged when no date field changed");
  assert.equal(event.venue, "KSPO Dome, Olympic Park");
  await waitFor(() => assert.equal(status(ui).textContent, "Saved: MMA red carpet.Undo"));
  fireEvent.click(within(status(ui)).getByRole("button", { name: "Undo" }));
  await waitFor(() => assert.equal(fake.of("sourcebook.calendar.event.define").length, 2));
  assert.equal(fake.of("sourcebook.calendar.event.define")[1].input.venue, "KSPO Dome");
  assert.equal(fake.of("sourcebook.calendar.event.define")[1].input.expected_rev, 2);
});

test("a changed date builds the When from the fields with the zone's offset and the window's offset of that day; a bad date is refused", async (t) => {
  const ui = await openEvent(t, "MMA red carpet");
  fireEvent.change(field(ui, "date"), { target: { value: "2025-11-29" } });
  fireEvent.click(byId(ui, "sb-event-save")!);
  await waitFor(() => assert.equal(fake.of("sourcebook.calendar.event.define").length, 1));
  const input = fake.of("sourcebook.calendar.event.define")[0].input;
  assert.deepEqual(input.when, { start: { value: "2025-11-29T18:00:00+09:00", precision: "minute", timezone: "Asia/Seoul", basis: null, confidence: null }, end: null });
  assert.equal(input.local_offset_min, 60);
  await waitFor(() => assert.equal(field(ui, "date").value, "2025-11-29"));
  fireEvent.change(field(ui, "date"), { target: { value: "2025-11-31" } });
  fireEvent.click(byId(ui, "sb-event-save")!);
  await waitFor(() => assert.equal(ui.container.querySelector(".sb-savebar [role='alert']")?.textContent, "Write the date as 2025-11-30."));
  assert.equal(fake.of("sourcebook.calendar.event.define").length, 1);
});

test("Mark unconfirmed and Confirm with Undo; Delete asks once inline, marks it deleted through a run, goes back, and Undo is the run's", async (t) => {
  const ui = await openEvent(t, "MMA red carpet");
  fireEvent.click(byId(ui, "sb-event-unconfirm")!);
  await waitFor(() => assert.equal(status(ui).textContent, "Saved: MMA red carpet is unconfirmed; its by-date placements are withdrawn and come back with Undo.Undo"));
  assert.deepEqual(fake.of("sourcebook.calendar.event.confirm").at(-1)?.input, { event_ids: [hex("MMA red carpet")], confirmed: false });
  await waitFor(() => assert.ok(byId(ui, "sb-event-confirm")));
  fireEvent.click(byId(ui, "sb-event-delete")!);
  const question = ui.getByTestId("sb-event-delete-question");
  assert.equal(question.textContent, "Delete MMA red carpet? Its pictures stay in VoxVulgi and come back with Undo.DeleteCancel");
  fireEvent.click(within(question).getByRole("button", { name: "Cancel" }));
  assert.equal(ui.queryByTestId("sb-event-delete-question"), null);
  fireEvent.click(byId(ui, "sb-event-delete")!);
  fireEvent.click(byId(ui, "sb-event-delete-confirm")!);
  await waitFor(() => assert.ok(ui.getByTestId("sb-cal-list")));
  assert.deepEqual(fake.of("sourcebook.calendar.event.retire").at(-1)?.input, { event_id: hex("MMA red carpet"), into_event_id: null });
  assert.equal(fake.events.get(hex("MMA red carpet"))!.state, "deleted");
  await waitFor(() => assert.equal(status(ui).textContent, "Saved: MMA red carpet is deleted. Its pictures stay in VoxVulgi.Undo"));
  await waitFor(() => assert.equal(ui.getAllByTestId("sb-cal-row").some((row) => row.getAttribute("aria-label") === "MMA red carpet"), false), "a deleted event leaves the list");
  fireEvent.click(within(status(ui)).getByRole("button", { name: "Undo" }));
  await waitFor(() => assert.equal(fake.events.get(hex("MMA red carpet"))!.state, "active"));
  assert.equal(fake.of("sourcebook.calendar.undo").at(-1)?.input.run_id, fake.of("sourcebook.calendar.event.retire").at(-1)?.operationId);
});

test("Merge into… lists the subject's other active events newest first with a filter; a pick merges through a run", async (t) => {
  const ui = await openEvent(t, "MMA red carpet");
  fireEvent.click(byId(ui, "sb-event-merge")!);
  const picker = await ui.findByTestId("sb-event-merge-picker");
  await waitFor(() => assert.ok(picker.querySelectorAll(".sb-opt").length > 3));
  const names = [...picker.querySelectorAll(".sb-optname")].map((name) => name.textContent);
  assert.equal(names[0], "Year-end music festival", "newest first");
  assert.ok(!names.includes("MMA red carpet"));
  fireEvent.change(byId(ui, "sb-event-merge-filter")!, { target: { value: "yeouido" } });
  assert.deepEqual([...picker.querySelectorAll(".sb-optname")].map((name) => name.textContent), ["Fan sign, Yeouido"]);
  const pick = byId(ui, `sb-event-merge-pick-${hex("Fan sign, Yeouido")}`)!;
  assert.equal(pick.getAttribute("data-agent-effect-class"), "reversible_state_change");
  fireEvent.click(pick);
  await waitFor(() => assert.deepEqual(fake.of("sourcebook.calendar.event.retire").at(-1)?.input, { event_id: hex("MMA red carpet"), into_event_id: hex("Fan sign, Yeouido") }));
  await waitFor(() => assert.equal(status(ui).textContent, "Saved: MMA red carpet is merged into Fan sign, Yeouido.Undo"));
});

test("a planned event keeps its evidence separate from the date and cannot be confirmed early", async t => {
  const event = [...fake.events.values()].find(e => e.name === "Yes24 fansign")!;
  Object.assign(event, { can_confirm: false, timeline_state: "planned", confirm_state: "unconfirmed", kind: "brand_event",
    career_phase: "Predebut", published_on: "2026-12-01", evidence_url: "https://example.org/notice/announcement" });
  const ui = await openEvent(t, event.name);
  assert.ok(within(ui.getByTestId("sb-event-head")).getByText("Planned"));
  assert.equal(ui.container.querySelector<HTMLButtonElement>('[data-agent-action-id="sb-event-confirm"]')?.disabled, true);
  assert.ok(ui.getByText("Predebut"));
  assert.ok(ui.getByText("2026-12-01"));
  assert.ok(ui.getByText("https://example.org/notice/announcement"));
  assert.ok(ui.getByRole("option", { name: "brand event" }));
});

test("a notes event: changes stay in VoxVulgi; the fields read only, its state words, and its subjects still change through event.define", async (t) => {
  const ui = await openEvent(t, "Airport departure");
  assert.equal(ui.getByTestId("sb-event-head").querySelector(".sb-state")?.textContent, "From your notes");
  assert.ok(byId(ui, "sb-event-confirm"));
  assert.equal(ui.container.querySelector(".sb-vaultnote")?.textContent, "Imported from your notes. The original fields are read-only. Subject and picture changes stay in VoxVulgi.");
  assert.equal(field(ui, "name"), null, "no field to edit");
  assert.match(ui.getByTestId("sb-event-fields").textContent ?? "", /^NameAirport departureKindairportWhenTomorrow · in Seoul, today 23:00 your timeWhereIncheon AirportStatusComing upSubjectsSummer×/);
  fireEvent.click(byId(ui, "sb-event-edit-subjects-remove-1")!);
  fireEvent.click(byId(ui, "sb-event-save")!);
  await waitFor(() => assert.equal(fake.of("sourcebook.calendar.event.define").length, 1));
  const input = fake.of("sourcebook.calendar.event.define")[0].input;
  assert.deepEqual(input.subject_ids, []);
  assert.equal(input.name, "Airport departure");
  assert.equal(byId(ui, "sb-event-old-rows")!.textContent, "From your notes (1 record)");
  fireEvent.click(byId(ui, "sb-event-old-rows")!);
  assert.equal(ui.getByTestId("sb-event-raw-row").textContent, '{"occurrence_id": "KTL-OCC-1", "sequence": 2, "transition": "confirmed"}');
});

test("the by-date line: Confirm 5 (confirm_named) and Look at the 7 others (the by-date tiles in the viewer); the pictures come from the gallery's event filter", async (t) => {
  const ui = await openEvent(t, "MMA red carpet");
  await waitFor(() => assert.equal(ui.getByTestId("sb-event-tiles").querySelectorAll(".sb-tile").length, 24));
  const page = fake.of("sourcebook.gallery.page").find((call) => call.input.event_id === hex("MMA red carpet"))!;
  assert.deepEqual({ ...page.input, cursor: null }, { view: "all", cursor: null, limit: 48, favourite_ids: [], query: null, tag_ids: [], album_id: null, subject_id: null, source_key: null, event_id: hex("MMA red carpet") });
  assert.equal(ui.getByTestId("sb-event-bydate").textContent, "12 placed by date·5 name this eventConfirm 5Look at the 7 others");
  fireEvent.click(byId(ui, "sb-event-confirm-named")!);
  await waitFor(() => assert.deepEqual(fake.of("sourcebook.calendar.placement.set").at(-1)?.input, { event_id: hex("MMA red carpet"), action: "confirm_named" }));
  await waitFor(() => assert.match(ui.getByTestId("sb-event-bydate").textContent ?? "", /^7 placed by date/));
  fireEvent.click(byId(ui, "sb-event-look-others")!);
  await waitFor(() => assert.ok(ui.getByTestId("sb-viewer")));
  assert.equal(ui.getByTestId("sb-viewer-scope").textContent, "Event · MMA red carpet");
  await waitFor(() => assert.equal(ui.getByTestId("sb-event-tiles").querySelectorAll(".sb-tile").length, 7));
});

test("the old rows are plain text (markup in them stays text); Esc and ← Calendar go back", async (t) => {
  const ui = await openEvent(t, "MMA red carpet");
  const summary = byId(ui, "sb-event-old-rows")!;
  assert.equal(summary.textContent, "Old list (2 rows)");
  fireEvent.click(summary);
  const raw = ui.getAllByTestId("sb-event-raw-row");
  assert.equal(raw.length, 2);
  assert.equal(raw[0].textContent, '{"event_id": "evt_20251130_0412", "title_en": "MMA red carpet", "source": "<b>not markup</b>"}');
  assert.equal(raw[0].querySelector("b"), null);
  assert.equal(ui.container.querySelector(".sb-rawhead")?.textContent, "Old job event list, line 182");
  fireEvent.keyDown(dom.window, { key: "Escape" });
  await waitFor(() => assert.ok(ui.getByTestId("sb-cal-list")));
});

// D1 (A39): the subject chip uses the catalog entry only when it exists, else the event's own subject name from event.get; it says
// "(no longer listed)" only when event.get says listed false.
test("D1: a subject the window's catalog does not know yet shows the event's own name; '(no longer listed)' only for listed false", async (t) => {
  const ui = await openEvent(t, "MMA red carpet");
  fireEvent.click(byId(ui, "sb-event-back")!);
  await waitFor(() => assert.ok(ui.getAllByTestId("sb-cal-row").length > 0));
  // Added after the catalog loaded (over the bridge, in the defect): event.get names her, the catalog does not.
  const karina = fake.subject("person", ["Karina"]);
  fake.events.get(hex("MMA red carpet"))!.subjects.push(karina);
  const row = ui.getAllByTestId("sb-cal-row").find((entry) => entry.getAttribute("aria-label") === "MMA red carpet")!;
  fireEvent.click(within(row).getByRole("button", { name: "Open" }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-event-head").querySelector(".sb-evname")?.textContent, "MMA red carpet"));
  await waitFor(() => assert.ok(ui.container.querySelectorAll(".sb-chip").length >= 2));
  const chips = () => [...ui.container.querySelectorAll(".sb-chip")].map((chip) => chip.firstChild?.textContent);
  assert.deepEqual(chips(), ["Summer", "Karina"]);
  assert.equal(byId(ui, "sb-event-edit-subjects-remove-2")?.getAttribute("aria-label"), "Remove Karina");
  const { eventSubjectLabel } = await import("../src/features/sourcebook/EventPage.tsx");
  const loaded = { subjects: [], loaded: true, error: null, version: 1 };
  assert.equal(eventSubjectLabel(loaded, { subjects: [{ subject_id: "a", name: "Karina", listed: true }] }, "a"), "Karina");
  assert.equal(eventSubjectLabel(loaded, { subjects: [{ subject_id: "a", name: "Karina", listed: false }] }, "a"), "(no longer listed)");
  assert.equal(eventSubjectLabel(loaded, { subjects: [] }, "a"), "(no longer listed)", "neither the catalog nor the event knows it");
  assert.equal(eventSubjectLabel({ ...loaded, loaded: false }, { subjects: [] }, "a"), "…", "the catalog has not arrived");
});
