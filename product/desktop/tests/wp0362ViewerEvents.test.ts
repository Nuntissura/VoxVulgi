import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import test, { afterEach, beforeEach, type TestContext } from "node:test";
import { fileURLToPath } from "node:url";
import { createElement } from "react";
import { installTauri, setupDom, type Fake } from "./wp0360FakeSourcebook.ts";
import { BRUSSELS, createCalendarFake, hex } from "./wp0362FakeCalendar.ts";

// WP-0362 MT-05: the viewer's events (VV-0362-POLICY-032, 041; TD-034; decision gallery-viewer; A27's window side; mock-up state
// viewer): sourcebook.item.get `events` shown as Event (by date) with its basis, Yes, this event and Not this event (placement.set
// confirm and reject for that item), Open event (the Calendar tab on that event's page), When and Where; the block sits between the
// subjects and the Brought in block in the scrolling facts panel.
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

const MMA = hex("MMA red carpet");
beforeEach(() => { fake.reset(); resetCalendarSession(); fake.seedCalendar(fake.subject("person", ["Summer"])); });
afterEach(() => cleanup());

async function openItem(t: TestContext, index: number) {
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 600);
  t.mock.getter(dom.window.Element.prototype, "clientWidth", () => 800);
  t.mock.method(console, "log", () => undefined);
  const ui = render(createElement(SourcebookPage, { visible: true }));
  fireEvent.click(ui.getByRole("tab", { name: "Calendar" }));
  await waitFor(() => assert.ok(ui.getByTestId("sb-cal-list")));
  fireEvent.click(ui.getByRole("tab", { name: "Gallery" }));
  fireEvent.click(await ui.findByRole("button", { name: new RegExp(`^Open (picture|video) ${index + 1}: `) }));
  await waitFor(() => assert.ok(ui.getByTestId("sb-viewer-events")));
  return ui;
}
const byId = (id: string) => dom.window.document.querySelector<HTMLElement>(`[data-agent-action-id="${id}"]`);

test("a by-date item: Event with (by date) and its basis, Yes and Not this event, Open event, When and Where; the block's place in the facts", async (t) => {
  const ui = await openItem(t, 12);
  const block = ui.getByTestId("sb-viewer-events");
  assert.equal(block.textContent, "EventMMA red carpet broadcast (by date)By date: uploaded 1 Dec 2025, the day after this eventYes, this eventNot this eventOpen eventWhenSun 30 Nov 2025 · Seoul 18:00 (10:00 your time)WhereKSPO Dome, Seoul");
  assert.deepEqual(within(block).getAllByRole("button").map((button) => [button.textContent, button.getAttribute("data-agent-action-id"), button.getAttribute("data-agent-effect-class")]), [
    ["Yes, this event", "sb-viewer-event-yes", "reversible_state_change"], ["Not this event", "sb-viewer-event-no", "reversible_state_change"], ["Open event", "sb-viewer-event", "read_only"],
  ]);
  assert.deepEqual(fake.of("sourcebook.item.get").at(-1)?.input, { item_id: fake.items[12].id });
  const about = ui.getByTestId("sb-viewer").querySelector(".sb-viewer-about")!;
  const order = [...about.querySelectorAll("[data-testid]")].map((element) => element.getAttribute("data-testid")).filter((id) => ["sb-viewer-who", "sb-viewer-events", "sb-viewer-facts"].includes(id!));
  assert.deepEqual(order.filter((id) => id !== "sb-viewer-who"), ["sb-viewer-events", "sb-viewer-facts"], "the events sit above the facts");
  fireEvent.click(byId("sb-viewer-event-yes")!);
  await waitFor(() => assert.deepEqual(fake.of("sourcebook.calendar.placement.set").at(-1)?.input, { event_id: MMA, action: "confirm", item_ids: [fake.items[12].id] }));
  // D10 round 2 finding (the D18 hazard): compare presence, never the DOM node. On Node 24 a failing strictEqual diffs its actual
  // value even with a message, so each retry while the button was still there inspected the React tree (117 s in proof S1, a
  // 120 s timeout in d10r2/node_set_20261206T000718Z.log). The Saved line and the re-read without the question are awaited together.
  await waitFor(() => assert.deepEqual([
    ui.getByTestId("sb-viewer-events").textContent?.includes("Saved: it sits on MMA red carpet.") === true,
    within(ui.getByTestId("sb-viewer-events")).queryByRole("button", { name: "Yes, this event" }) === null,
  ], [true, true], "Saved, and confirmed: no question left"));
});

test("Not this event rejects that item's placement; a confirmed placement asks nothing", async (t) => {
  const ui = await openItem(t, 20);
  fireEvent.click(byId("sb-viewer-event-no")!);
  await waitFor(() => assert.deepEqual(fake.of("sourcebook.calendar.placement.set").at(-1)?.input, { event_id: MMA, action: "reject", item_ids: [fake.items[20].id] }));
  await waitFor(() => assert.equal(fake.placements.get(`${MMA}.${fake.items[20].id}`)?.state, "rejected"));
  fireEvent.click(ui.getByRole("button", { name: "Next" }));
  fireEvent.click(ui.getByRole("button", { name: "Previous" }));
  fireEvent.click(ui.getByRole("button", { name: "Previous" }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-viewer-position").textContent?.startsWith("20 /"), true));
  await waitFor(() => assert.equal(ui.getByTestId("sb-viewer-events").textContent?.includes("(by date)"), true));
  cleanup();
  const confirmed = await openItem(t, 3);
  assert.ok(within(confirmed.getByTestId("sb-viewer-events")).queryByRole("button", { name: "Yes, this event" }) === null);
  assert.equal(confirmed.getByTestId("sb-viewer-events").textContent?.includes("(by date)"), false);
});

test("Open event shows the Calendar tab on that event's page and closes the viewer", async (t) => {
  const ui = await openItem(t, 12);
  fireEvent.click(byId("sb-viewer-event")!);
  await waitFor(() => assert.equal(ui.getByRole("tab", { name: "Calendar" }).getAttribute("aria-selected"), "true"));
  await waitFor(() => assert.equal(ui.getByTestId("sb-event-head").querySelector(".sb-evname")?.textContent, "MMA red carpet"));
  assert.ok(ui.queryByTestId("sb-viewer") === null);
});

test("an item on no event shows no block; Viewer.tsx mounts the block once, after the subjects", async (t) => {
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 600);
  t.mock.getter(dom.window.Element.prototype, "clientWidth", () => 800);
  t.mock.method(console, "log", () => undefined);
  const plain = render(createElement(SourcebookPage, { visible: true }));
  fireEvent.click(plain.getByRole("tab", { name: "Calendar" }));
  await waitFor(() => assert.ok(plain.getByTestId("sb-cal-list")));
  fireEvent.click(plain.getByRole("tab", { name: "Gallery" }));
  fireEvent.click(await plain.findByRole("button", { name: /^Open (picture|video) 26: / }));
  await waitFor(() => assert.ok(plain.getByTestId("sb-viewer-facts")));
  await waitFor(() => assert.equal(fake.of("sourcebook.item.get").at(-1)?.input.item_id, fake.items[25].id));
  assert.ok(plain.queryByTestId("sb-viewer-events") === null);
  const viewer = readFileSync(join(fileURLToPath(new URL("..", import.meta.url)), "src", "features", "sourcebook", "Viewer.tsx"), "utf8");
  const about = viewer.slice(viewer.indexOf('<div className="sb-viewer-about">'), viewer.indexOf('<div className="sb-viewer-actions">'));
  assert.equal(about.split("<ViewerEvents").length, 2);
  assert.ok(about.indexOf("<ViewerWhoRows who={who} />") < about.indexOf("<ViewerEvents itemId={item.id} />") && about.indexOf("<ViewerEvents") < about.indexOf("<ViewerBroughtIn"));
});
