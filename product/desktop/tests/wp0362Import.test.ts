import assert from "node:assert/strict";
import test, { afterEach, beforeEach, type TestContext } from "node:test";
import { createElement } from "react";
import { installTauri, setupDom, type Fake } from "./wp0360FakeSourcebook.ts";
import { bridgeProbe } from "./wp0365FakeAdopt.ts";
import { BRUSSELS, createCalendarFake, hex, importReport } from "./wp0362FakeCalendar.ts";

// WP-0362 MT-05: events from an old job and the notes line (VV-0362-POLICY-018 to 028; TD-017 to TD-026; decisions job-import,
// confirm, vault with the lead's amendment; s0-gaps 6, 7, 8; mock-up states show-all, import, import-report, notes): the old job's
// line with the one bulk confirm (N = those still unconfirmed) and Remove, both runs with Undo; the flow folder → Check (a read run,
// polled) → the report → About → Bring in events (its agent id only on an isolated --agent-headless profile) → the result; the notes
// line not set → Choose folder… → a refusal sentence or the folder → read; Not matched → Match to… with Undo.
const dom = setupDom();
const fake = createCalendarFake();
installTauri(dom, fake as unknown as Fake);
Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: class { observe() {} unobserve() {} disconnect() {} } });

const { cleanup, fireEvent, render, waitFor, within } = await import("@testing-library/react");
const { hydrateUiPreferences } = await import("../src/lib/persist.ts");
await hydrateUiPreferences();
const { SourcebookPage } = await import("../src/features/sourcebook/SourcebookPage.tsx");
const { CalendarTab, resetCalendarSession } = await import("../src/features/sourcebook/CalendarTab.tsx");
const { resetCalendarImport } = await import("../src/features/sourcebook/CalendarImport.tsx");
const { useGallery } = await import("../src/features/sourcebook/Gallery.tsx");
const { setCalendarClock } = await import("../src/features/sourcebook/calendarApi.ts");
setCalendarClock(BRUSSELS);

const JOB = "D:\\Old\\task_cwb_isrc_0007_01K9Z8Y7X6W5V4T3S2R1Q0P9N8";
let summer = "";
beforeEach(() => {
  fake.reset();
  resetCalendarSession();
  resetCalendarImport();
  summer = fake.subject("person", ["Summer"]);
  fake.seedCalendar(summer);
  fake.cal.importReport = importReport({ subject_id: summer, name: "Summer" });
});
afterEach(() => cleanup());

/** The Calendar tab alone with a bridge probe (an installed or an isolated --agent-headless profile). */
function Harness({ probe }: { probe?: Parameters<typeof CalendarTab>[0]["probe"] }) {
  const gallery = useGallery(false);
  return createElement("div", { className: "sb-page" }, createElement(CalendarTab, { gallery, visible: true, renderViewer: () => null, pollMs: 5, probe }));
}
async function showAll(t: TestContext, probe?: ReturnType<typeof bridgeProbe>["probe"]) {
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 600);
  t.mock.method(console, "log", () => undefined);
  const ui = probe ? render(createElement(Harness, { probe })) : render(createElement(SourcebookPage, { visible: true }));
  await waitFor(() => assert.ok(ui.getByTestId("sb-cal-list")));
  fireEvent.click(ui.container.querySelector<HTMLElement>('[data-agent-action-id="sb-cal-show-all"]')!);
  await waitFor(() => assert.ok(ui.getByTestId("sb-cal-import-line")));
  return ui;
}
type Ui = Awaited<ReturnType<typeof showAll>>;
const byId = (ui: Ui, id: string) => ui.container.querySelector<HTMLElement>(`[data-agent-action-id="${id}"]`);

test("the one bulk confirm sits on the old job's line, counts what remains, runs with Undo; Remove these events is a run with Undo", async (t) => {
  const ui = await showAll(t);
  const confirm = byId(ui, "sb-cal-import-confirm-authority")!;
  assert.equal(confirm.textContent, "Confirm the 144 from the authority list");
  assert.equal(confirm.getAttribute("data-agent-effect-class"), "reversible_state_change");
  assert.equal(ui.container.querySelectorAll('[data-agent-action-id="sb-cal-import-confirm-authority"]').length, 1, "offered in exactly one place");
  fireEvent.click(confirm);
  await waitFor(() => assert.equal(ui.getByTestId("sb-cal-status").textContent, "Saved: 1 event from the authority list confirmed.Undo"));
  assert.deepEqual(fake.of("sourcebook.calendar.event.confirm").at(-1)?.input, { import_id: hex("import"), label_basis: "authority", confirmed: true });
  assert.equal(fake.events.get(hex("MMA red carpet"))?.confirm_state, "confirmed");
  assert.equal(fake.events.get(hex("Fansign"))?.confirm_state, "confirmed");
  assert.equal(fake.events.get(hex("써머 #ODDYOUTH 공항"))?.confirm_state, "unconfirmed", "caption events are confirmed one by one");
  fireEvent.click(within(ui.getByTestId("sb-cal-status")).getByRole("button", { name: "Undo" }));
  await waitFor(() => assert.equal(fake.events.get(hex("Fansign"))?.confirm_state, "unconfirmed"));
  fireEvent.click(byId(ui, "sb-cal-import-remove")!);
  await waitFor(() => assert.match(ui.getByTestId("sb-cal-status").textContent ?? "", /^Saved: the events of task_cwb_isrc_0007_01K9Z8Y7X6W5V4T3S2R1Q0P9N8 you never confirmed or edited are off the calendar; nothing is deleted\.Undo$/));
  assert.deepEqual(fake.of("sourcebook.calendar.import.retire").at(-1)?.input, { import_id: hex("import"), active: false });
  assert.equal(fake.events.get(hex("써머 #ODDYOUTH 공항"))?.state, "deleted");
  fireEvent.click(within(ui.getByTestId("sb-cal-status")).getByRole("button", { name: "Undo" }));
  await waitFor(() => assert.equal(fake.events.get(hex("써머 #ODDYOUTH 공항"))?.state, "active"));
});

test("the flow: Check is a read run polled to its report; the report's lines; About runs a new check; Bring in events starts the approved report", async (t) => {
  const ui = await showAll(t, bridgeProbe("surrealdb_normal_start_copy").probe);
  fireEvent.click(byId(ui, "sb-cal-import-open")!);
  await waitFor(() => assert.equal(ui.getByTestId("sb-calendar").getAttribute("data-view"), "import"));
  assert.equal(ui.container.querySelector(".sb-flowhint")?.textContent, "Choose the old job’s task folder (the one holding assistant_workspace and logs) or the folder above it. Check reads its event list and event index and writes nothing.");
  assert.equal(ui.getByTestId("sb-cal-strip").textContent?.startsWith("Years:"), true, "the strip folds to one line");
  fireEvent.change(byId(ui, "sb-cal-import-folder")!, { target: { value: JOB } });
  fireEvent.click(byId(ui, "sb-cal-import-check")!);
  await waitFor(() => assert.ok(ui.getByTestId("sb-cal-import-report")));
  assert.deepEqual(fake.of("sourcebook.calendar.import.preview")[0].input, { job_root: JOB, subject_id: summer });
  assert.equal(fake.of("sourcebook.calendar.import.preview")[0].operationId, null, "Check is a read");
  const report = ui.getByTestId("sb-cal-import-report");
  assert.deepEqual([...report.querySelectorAll(":scope > .sb-rl")].map((line) => line.textContent), [
    "Jobtask_cwb_isrc_0007_01K9Z8Y7X6W5V4T3S2R1Q0P9N8",
    "Events456· 182 from the authority list· 184 from captions· 90 date clusters without a name (folded)",
    "Dates453 days· 3 months· first 23 Sep 2007· last 8 Jun 2026",
    "Already in VoxVulgi0 · changed 0 · new 456",
    "Event index43 rows· 39 joined to an event of the same day· 2 joined by the date in their label",
    "AboutSummer",
  ]);
  assert.deepEqual([...report.querySelectorAll("tbody tr")].map((row) => [...row.querySelectorAll("td")].map((cell) => cell.textContent)), [
    ["assistant_workspace/notes/event_registry.jsonl", "456", "0", "2e3e0b00f37e47d0…"],
    ["logs/task_cwb_isrc_0007_01K9Z8Y7X6W5V4T3S2R1Q0P9N8.public_event_index.jsonl", "43", "0", "7c1a9e52b04d33f8…"],
  ]);
  fireEvent.click(byId(ui, "sb-cal-import-not-events")!);
  assert.deepEqual([...report.querySelectorAll(".sb-snames li")].map((li) => li.textContent), ["fansite account inventory (index line 41)", "Chinese fan archive lane (index line 43)"]);
  assert.match(report.querySelector("[data-testid='sb-cal-import-not-events'] summary")?.textContent ?? "", /2 rows that are not events: kept with the import, not on the calendar/);
  const approve = ui.getByTestId("sb-cal-import-approve");
  assert.equal(approve.querySelector(".sb-approve-counts")?.textContent, "456 events arrive unconfirmed · nothing is written in the job");
  fireEvent.change(byId(ui, "sb-cal-import-subject")!, { target: { value: "" } });
  await waitFor(() => assert.equal(fake.of("sourcebook.calendar.import.preview").length, 2));
  assert.equal(fake.of("sourcebook.calendar.import.preview")[1].input.subject_id, null, "a new subject is a new check (the report names its subject)");
  await waitFor(() => assert.ok(ui.getByTestId("sb-cal-import-report")));
  fireEvent.click(ui.getByTestId("sb-cal-import-start"));
  await waitFor(() => assert.equal(fake.of("sourcebook.calendar.import.start").length, 1));
  const start = fake.of("sourcebook.calendar.import.start")[0];
  const previews = [...fake.runs.values()].filter((run) => run.kind === "calendar_import_preview");
  assert.equal(previews.length, 2);
  assert.deepEqual(start.input, { preview_run_id: previews.at(-1)!.run_id, report_hash: "c4".repeat(32), subject_id: null }, "exactly the approved report");
  assert.ok(start.operationId, "the start's operation id is the run id");
  await waitFor(() => assert.equal(ui.getByTestId("sb-cal-status").textContent, "Brought in 456 events from task_cwb_isrc_0007_01K9Z8Y7X6W5V4T3S2R1Q0P9N8, all unconfirmed."));
  await waitFor(() => assert.equal(ui.getByTestId("sb-calendar").getAttribute("data-view"), "events"));
});

test("Bring in events carries its agent id only on an isolated --agent-headless profile; a refusal shows the backend's sentence", async (t) => {
  const installed = await showAll(t, bridgeProbe("surrealdb_installed").probe);
  fireEvent.click(byId(installed, "sb-cal-import-open")!);
  fireEvent.change(byId(installed, "sb-cal-import-folder")!, { target: { value: JOB } });
  fireEvent.click(byId(installed, "sb-cal-import-check")!);
  await waitFor(() => assert.ok(installed.getByTestId("sb-cal-import-start")));
  assert.equal(installed.getByTestId("sb-cal-import-start").getAttribute("data-agent-action-id"), null, "the installed app's start stays the operator's");
  fake.cal.importStartFailure = { code: "NOT_PERMITTED", message: "The event list changed since the check; check again." };
  fireEvent.click(installed.getByTestId("sb-cal-import-start"));
  await waitFor(() => assert.equal(installed.getByTestId("sb-cal-import-start-error").textContent, "The event list changed since the check; check again."));
  assert.equal(installed.getByTestId("sb-cal-import-start-error").getAttribute("data-error-code"), "NOT_PERMITTED");
  cleanup();
  resetCalendarSession();
  resetCalendarImport();
  const isolated = await showAll(t, bridgeProbe("surrealdb_normal_start_copy").probe);
  fireEvent.click(byId(isolated, "sb-cal-import-open")!);
  fireEvent.change(byId(isolated, "sb-cal-import-folder")!, { target: { value: JOB } });
  fireEvent.click(byId(isolated, "sb-cal-import-check")!);
  await waitFor(() => assert.equal(isolated.getByTestId("sb-cal-import-start").getAttribute("data-agent-action-id"), "sb-cal-import-start"));
  assert.equal(isolated.getByTestId("sb-cal-import-start").getAttribute("data-agent-effect-class"), "reversible_state_change");
});

test("the notes line: not set · Choose folder…; a refused folder shows the one sentence; a set folder reads its counts; Refresh; Match to… with Undo", async (t) => {
  const ui = await showAll(t);
  await waitFor(() => assert.equal(ui.getByTestId("sb-cal-notes-line").textContent, "Your notesnot setChoose folder…"));
  fireEvent.click(byId(ui, "sb-cal-notes-folder")!);
  const path = byId(ui, "sb-cal-notes-folder-path") as HTMLInputElement;
  assert.equal(path.getAttribute("data-agent-input-kind"), "text");
  fake.cal.notesSetRefusal = "That folder holds no timeline-maintenance.yaml; choose the timeline project folder of your notes.";
  fireEvent.change(path, { target: { value: "D:\\Notes\\Wrong" } });
  fireEvent.click(byId(ui, "sb-cal-notes-folder-save")!);
  await waitFor(() => assert.equal(ui.getByTestId("sb-cal-notes-refused").textContent, "That folder holds no timeline-maintenance.yaml; choose the timeline project folder of your notes."));
  fake.cal.notesSetRefusal = null;
  fake.cal.notes.unmatched = [{ vault_id: "~KTL-MBR-odd-youth-maika", label: "odd-youth-maika" }];
  fireEvent.change(path, { target: { value: "D:\\Notes\\Characters\\Timeline project" } });
  fireEvent.click(byId(ui, "sb-cal-notes-folder-save")!);
  await waitFor(() => assert.deepEqual(fake.of("sourcebook.calendar.notes.set").at(-1)?.input, { folder: "D:\\Notes\\Characters\\Timeline project" }));
  await waitFor(() => assert.match(ui.getByTestId("sb-cal-notes-line").textContent ?? "", /^Your notesD:\\Notes\\…\\Timeline project5 events· 2 planned· read 18:02· read, never writtenRefresh from your notesChange folder…$/));
  await waitFor(() => assert.ok(fake.of("sourcebook.calendar.notes.refresh").length >= 1, "the folder is read once it is set"));
  const match = byId(ui, "sb-cal-notes-match-1") as HTMLSelectElement;
  assert.equal(ui.getByTestId("sb-cal-notes-unmatched").textContent?.startsWith("Not matched:odd-youth-maikaMatch to…"), true);
  assert.deepEqual([...match.options].map((option) => option.textContent), ["Choose a subject", "Summer", "Nobody"]);
  fireEvent.change(match, { target: { value: summer } });
  await waitFor(() => assert.deepEqual(fake.of("sourcebook.calendar.notes.match").at(-1)?.input, { vault_id: "~KTL-MBR-odd-youth-maika", subject_id: summer }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-cal-status").textContent, "Saved: odd-youth-maika is Summer; 2 events updated.Undo"));
  fireEvent.click(within(ui.getByTestId("sb-cal-status")).getByRole("button", { name: "Undo" }));
  await waitFor(() => assert.deepEqual(fake.of("sourcebook.calendar.notes.match").at(-1)?.input, { vault_id: "~KTL-MBR-odd-youth-maika", subject_id: null }));
  fireEvent.click(byId(ui, "sb-cal-notes-refresh")!);
  await waitFor(() => assert.equal(ui.getByTestId("sb-cal-status").textContent, "Read your notes again; only what changed was saved."));
});
