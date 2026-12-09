import assert from "node:assert/strict";
import test, { afterEach, beforeEach, type TestContext } from "node:test";
import { createElement } from "react";
import { UUID, installTauri, setupDom, type Fake } from "./wp0360FakeSourcebook.ts";
import { BRUSSELS, hex } from "./wp0362FakeCalendar.ts";
import { cellOf, createDepthFake, type SourceCell } from "./wp0363FakeDepth.ts";

// WP-0363 MT-05 event page section "How far VoxVulgi dug" (decision event-page; VV-0363-POLICY-011; A24): between Fields and By
// date; the mark with its label, the reason's sentence, "as of" the day and time, Check again and the table of sources with the
// state words, short reasons and sentences; Check again starts the run, follows it and reads again; a run_id of the read and a
// save of the event are followed the same way; an upcoming event and an event without a cell show their sentences; Safe Mode
// answers its sentence; a failed read draws no section. Node 24: presence checks only.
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
setCalendarClock(BRUSSELS);

const MMA = hex("MMA red carpet");
const YEOUIDO = hex("Fan sign, Yeouido");
const YES24 = hex("Yes24 fansign");
const source = (key: string, label: string, service: string, values: Partial<SourceCell>): SourceCell => ({
  source_key: key, service, label, profile_link: `${service}:${label}`, group: "reachable", state: "open", reason: "never_checked", a: null, b: null, via_group: false, ...values,
});

beforeEach(() => {
  fake.reset();
  resetCalendarSession();
  const summer = fake.subject("person", ["Summer"]);
  fake.seedCalendar(summer);
  fake.depth.cells.set(MMA, cellOf("partly", "not_downloaded", { n: 2, m: 5, out_of_reach: 1, a: 2 }));
  fake.depth.eventSources.set(MMA, [
    source("k1", "Odd Youth's Summer fancam", "youtube", { state: "open", reason: "not_downloaded", a: 2, b: 1 }),
    source("k2", "은쬥 summer", "youtube", { state: "covered", reason: "read_past", a: 20261130, b: 226 }),
    source("k3", "summer_oddyouth", "instagram", { state: "covered", reason: "read_past_then_failed", a: 20261201, b: 20261203 }),
    source("k4", "summer reels", "instagram", { state: "open", reason: "partial_kinds", a: 4 }),
    source("k5", "summer channel", "youtube", { state: "open", reason: "not_read_since", a: 20251129, b: 20251202 }),
    source("k6", "oddyouth_summer", "tiktok", { state: "starts_after", reason: "starts_later", a: 20260301 }),
    source("k7", "@fansite_a", "x", { group: "out_of_reach", state: null, reason: "out_of_reach" }),
  ]);
  fake.depth.moreSources.set(MMA, 1);
});
afterEach(() => cleanup());

async function openEvent(t: TestContext, eventId: string) {
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 600);
  t.mock.getter(dom.window.Element.prototype, "clientWidth", () => 800);
  t.mock.method(console, "log", () => undefined);
  const ui = render(createElement(SourcebookPage, { visible: true }));
  await waitFor(() => assert.ok(ui.container.querySelector(`[data-agent-action-id="sb-cal-row-${eventId}"]`) !== null));
  fireEvent.click(ui.container.querySelector<HTMLElement>(`[data-agent-action-id="sb-cal-row-${eventId}"]`)!);
  await waitFor(() => assert.ok(ui.queryByTestId("sb-event-head") !== null));
  return ui;
}
const sectionText = (ui: { queryByTestId: (id: string) => HTMLElement | null }) => ui.queryByTestId("sb-event-depth")?.textContent ?? null;
const cells = (row: Element) => [...row.querySelectorAll("td")].map((cell) => cell.textContent);
const checkButton = (root: HTMLElement) => root.querySelector<HTMLButtonElement>('[data-agent-action-id="sb-event-depth-check"]');

test("the section between Fields and By date: the mark, as of, Check again, the sentence and each source's state, short reason and sentence", async (t) => {
  const ui = await openEvent(t, MMA);
  await waitFor(() => assert.ok(ui.queryByTestId("sb-event-depth") !== null));
  const section = ui.getByTestId("sb-event-depth");
  assert.deepEqual([section.previousElementSibling?.getAttribute("aria-label"), section.getAttribute("aria-label"), section.nextElementSibling?.getAttribute("aria-label")], ["Fields", "How far VoxVulgi dug", "By date"]);
  assert.equal(section.querySelector("h3")?.textContent, "How far VoxVulgi dug");
  const mark = section.querySelector(".sb-dchip");
  assert.deepEqual([mark?.tagName, mark?.className, mark?.textContent, mark?.querySelector(".sb-dg")?.className], ["SPAN", "sb-dchip sb-dchip-amber", "Partly", "sb-dg sb-dg-partly"], "the mark as plain text");
  assert.equal(section.querySelector(".sb-evdasof")?.textContent, "as of 7 Dec 2026, 14:05");
  const check = checkButton(section);
  assert.deepEqual([check?.textContent, check?.getAttribute("data-agent-effect-class")], ["Check again", "reversible_state_change"]);
  assert.equal(ui.getByTestId("sb-event-depth-sentence").textContent, "2 listed items are not downloaded yet.");
  const table = ui.getByTestId("sb-event-depth-sources");
  assert.deepEqual([...table.querySelectorAll("th")].map((th) => th.textContent), ["Source", "State", "Why"]);
  assert.deepEqual([...table.querySelectorAll("tbody tr")].map(cells), [
    ["Odd Youth's Summer fancamYouTube", "Not finished: 2 not downloaded yet", "2 listed items are not downloaded yet. 1 of them has no upload date, so it could be from these days."],
    ["은쬥 summerYouTube", "Read past this day", "Read to its end on 30 Nov 2026; nothing it lists from these days is still to download. 226 of its items have no upload date."],
    ["summer_oddyouthInstagram", "Read past this day", "Read to its end on 1 Dec 2026; a later check failed on 3 Dec 2026."],
    ["summer reelsInstagram", "Not finished: settings changed after the last check", "The subscription's settings changed after its last check, so the source counts as read to its end only after the next check."],
    ["summer channelYouTube", "Not finished: too early to count", "Read on 29 Nov 2025; uploads for these days can still appear until 2 Dec 2025, so it counts after a full read later than that."],
    ["oddyouth_summerTikTok", "Starts after this event", "Its first upload is 1 Mar 2026, after this event."],
    ["@fansite_aX", "Out of reach", "Out of reach: VoxVulgi cannot read this in this version. It never makes anything green."],
  ]);
  assert.deepEqual([...table.querySelectorAll("tbody tr td:nth-child(2) span")].map((span) => span.className),
    ["sb-evdst-open", "sb-evdst-covered", "sb-evdst-covered", "sb-evdst-open", "sb-evdst-open", "sb-evdst-after", "sb-evdst-oor"]);
  assert.equal(section.querySelector(".sb-evdmore")?.textContent, "and 1 more source");
  assert.doesNotMatch(section.textContent ?? "", /Dig deeper|Waiting/);
  assert.deepEqual(fake.of("sourcebook.depth.event")[0].input, { event_id: MMA, today: 20261205 }, "one read with the window's today");
});

test("Check again starts sourcebook.depth.check for this event with an operation id, follows the run and reads once more when it ends", async (t) => {
  const ui = await openEvent(t, MMA);
  await waitFor(() => assert.ok(checkButton(ui.container) !== null));
  const reads = fake.of("sourcebook.depth.event").length;
  fake.depth.runningReads = 2;
  fireEvent.click(checkButton(ui.container)!);
  await waitFor(() => assert.equal(fake.of("sourcebook.depth.check").length, 1));
  const [started] = fake.of("sourcebook.depth.check");
  assert.deepEqual(started.input, { event_id: MMA });
  assert.match(started.operationId ?? "", UUID);
  fake.depth.runs.get(started.operationId!)!.onEnd = () => { fake.depth.cells.set(MMA, cellOf("dug", "dug", { n: 4, m: 5, out_of_reach: 1 })); };
  await waitFor(() => assert.equal(checkButton(ui.container)?.disabled, true));
  await waitFor(() => assert.equal(ui.getByTestId("sb-event-depth").querySelector(".sb-dchip")?.textContent, "Dug: 4 of 5 known sources"), { timeout: 5000 });
  assert.equal(fake.of("sourcebook.depth.event").length, reads + 1, "read once more when the run ended");
  assert.equal(ui.getByTestId("sb-event-depth-sentence").textContent, "Every source VoxVulgi can read was read to its end after this event, and nothing they list from these days is still to download. 1 known source is out of reach.");
  assert.equal(checkButton(ui.container)?.disabled, false);
});

test("a run_id answered by the read is followed and read once more; right after a save of the event the section reads at once", async (t) => {
  fake.depth.eventRunIds.push("colour-run-event");
  fake.colourRun("colour-run-event", () => { fake.depth.cells.set(MMA, cellOf("not_started", "never_checked", { m: 5 })); });
  const ui = await openEvent(t, MMA);
  await waitFor(() => assert.equal(ui.queryByTestId("sb-event-depth")?.querySelector(".sb-dchip")?.textContent, "Not started"), { timeout: 5000 });
  assert.ok(fake.of("sourcebook.run.status").some((call) => call.input.run_id === "colour-run-event"));
  const reads = fake.of("sourcebook.depth.event").length;
  // A save of the event (its date moved): the section reads again at once and follows the run that read answers.
  fake.depth.eventRunIds.push("colour-run-save");
  fake.colourRun("colour-run-save", () => { fake.depth.cells.set(MMA, cellOf("dug", "dug", { n: 5, m: 5 })); });
  fireEvent.change(ui.container.querySelector<HTMLElement>('[data-agent-action-id="sb-event-edit-venue"]')!, { target: { value: "KSPO Dome, Olympic Park" } });
  fireEvent.click(ui.container.querySelector<HTMLElement>('[data-agent-action-id="sb-event-save"]')!);
  await waitFor(() => assert.ok(fake.of("sourcebook.depth.event").length > reads, "read again right after the save"));
  await waitFor(() => assert.equal(ui.getByTestId("sb-event-depth").querySelector(".sb-dchip")?.textContent, "Dug: 5 of 5 known sources"), { timeout: 5000 });
  assert.ok(fake.of("sourcebook.run.status").some((call) => call.input.run_id === "colour-run-save"), "the save's colour run is followed");
});

test("an upcoming event: Coming up: nothing to dig yet.; an event without a cell: Not measured yet. with Check again; Safe Mode answers its sentence", async (t) => {
  const ui = await openEvent(t, YES24);
  await waitFor(() => assert.equal(sectionText(ui), "How far VoxVulgi dugComing up: nothing to dig yet."));
  assert.ok(checkButton(ui.container) === null, "nothing to check for an upcoming event");
  cleanup();
  resetCalendarSession();
  fake.depth.checkFailure = { code: "NOT_PERMITTED", message: "Calendar changes need normal mode." };
  const page = await openEvent(t, YEOUIDO);
  await waitFor(() => assert.equal(sectionText(page), "How far VoxVulgi dugNot measured yet.Check again"));
  fireEvent.click(checkButton(page.container)!);
  await waitFor(() => assert.equal(page.queryByTestId("sb-event-depth-say")?.textContent, "Calendar changes need normal mode."));
  assert.equal(page.getByTestId("sb-event-depth").querySelectorAll("table").length, 0);
});

test("a failed read draws no section and no error sentence (the earlier fakes do not know the command)", async (t) => {
  fake.depth.failing.add("sourcebook.depth.event");
  const ui = await openEvent(t, MMA);
  await waitFor(() => assert.ok(fake.of("sourcebook.depth.event").length > 0));
  await waitFor(() => assert.ok(ui.queryByTestId("sb-event-bydate") !== null));
  assert.ok(ui.queryByTestId("sb-event-depth") === null, "no section");
  assert.doesNotMatch(ui.getByTestId("sb-event-page").textContent ?? "", /How far VoxVulgi dug|store did not answer/);
});
