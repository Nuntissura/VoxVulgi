import assert from "node:assert/strict";
import test, { afterEach, beforeEach, type TestContext } from "node:test";
import { createElement } from "react";
import { installTauri, setupDom, type Fake } from "./wp0360FakeSourcebook.ts";
import { BRUSSELS, createCalendarFake, hex } from "./wp0362FakeCalendar.ts";

// WP-0362 MT-05: the gallery's Event ▾, When ▾ and Where ▾ (VV-0362-POLICY-039, 040; TD-034; decision gallery-viewer; A27's window
// side; mock-up states gallery, gallery-event, gallery-when): page and count carry event_id, from_day, to_day and place; tag, album,
// subject and Find still apply; one chip each with ×; an event no longer listed shows "(no longer listed)"; captions date a tile by
// its event ("by date" until confirmed) and place it by the event's city; view-wide runs wait until these filters are off.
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
const { VIEW_RUN_EVENT_TEXT, WHEN_WHERE_HINT } = await import("../src/features/sourcebook/Gallery.tsx");
const { captionLines } = await import("../src/features/sourcebook/galleryModel.ts");
setCalendarClock(BRUSSELS);

const MMA = hex("MMA red carpet");
let tag = "";
beforeEach(() => {
  fake.reset();
  resetCalendarSession();
  fake.seedCalendar(fake.subject("person", ["Summer"]));
  tag = fake.seed("tag", "red gown", ["item-000", "item-001", "item-012", "item-040"]);
});
afterEach(() => cleanup());

async function openGallery(t: TestContext) {
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 600);
  t.mock.getter(dom.window.Element.prototype, "clientWidth", () => 800);
  t.mock.method(console, "log", () => undefined);
  const ui = render(createElement("div", { className: "app-shell" }, createElement("main", { className: "content" }, createElement(SourcebookPage, { visible: true }))));
  fireEvent.click(ui.getByRole("tab", { name: "Calendar" }));
  await waitFor(() => assert.ok(ui.getByTestId("sb-cal-list")));
  fireEvent.click(ui.getByRole("tab", { name: "Gallery" }));
  await ui.findByRole("button", { name: /^Open picture 1:/ });
  return ui;
}
type Ui = Awaited<ReturnType<typeof openGallery>>;
const byId = (ui: Ui, id: string) => ui.container.querySelector<HTMLElement>(`[data-agent-action-id="${id}"]`);
const lastPage = () => fake.of("sourcebook.gallery.page").at(-1)!.input;

test("Event ▾, When ▾ and Where ▾ sit in the toolbar after Album ▾ and before Select; the Event list holds confirmed events and those with by-date pictures", async (t) => {
  const ui = await openGallery(t);
  const buttons = [...ui.container.querySelector(".sb-strip")!.querySelectorAll(":scope > * > button, :scope > button")].map((button) => button.textContent);
  const at = (label: string) => buttons.indexOf(label);
  assert.ok(at("Album ▾") < at("Event ▾") && at("Event ▾") + 1 === at("When ▾") && at("When ▾") + 1 === at("Where ▾") && at("Where ▾") + 1 === at("Select"), buttons.join(" | "));
  assert.ok(at("Subject ▾") + 1 === at("Tag ▾"), "Subject ▾ stays right before Tag ▾ (WP-0361)");
  for (const id of ["sb-gallery-filter-event", "sb-gallery-filter-when", "sb-gallery-filter-where"]) assert.equal(byId(ui, id)?.getAttribute("data-agent-effect-class"), "read_only", id);
  fireEvent.click(byId(ui, "sb-gallery-filter-event")!);
  const menu = await ui.findByTestId("sb-gallery-event-menu");
  await waitFor(() => assert.ok(menu.querySelectorAll(".sb-opt").length > 0));
  assert.deepEqual([...menu.querySelectorAll(".sb-opt")].map((option) => [...option.querySelectorAll("span")].map((span) => span.textContent).join(" | ")), [
    "14 Dec 2026 | Year-end music festival | 0", "6 Dec 2026 | Yes24 fansign | 0", "Dec 2026 | ODD YOUTH showcase | 0", "30 Nov 2025 | MMA red carpet | 24", "29 Nov 2025 | Fan sign, Yeouido | 6",
  ]);
  assert.equal(byId(ui, `sb-gallery-filter-event.${MMA}`)?.getAttribute("data-agent-effect-class"), "read_only");
  assert.deepEqual(fake.of("sourcebook.calendar.page").at(-1)?.input, { subject_id: null, show_all: true, today: 20261205, limit: 100 });
  fireEvent.change(byId(ui, "sb-gallery-event-search")!, { target: { value: "yeouido" } });
  assert.deepEqual([...menu.querySelectorAll(".sb-optname")].map((name) => name.textContent), ["Fan sign, Yeouido"]);
  assert.equal(menu.querySelector(".sb-pophint:last-child")?.textContent, "Confirmed events and events with pictures placed by date. One event at a time.");
});

test("choosing an event sends event_id with page and count, shows its chip, its tiles with event captions; × takes it off", async (t) => {
  const ui = await openGallery(t);
  fireEvent.click(byId(ui, "sb-gallery-filter-event")!);
  await waitFor(() => assert.ok(byId(ui, `sb-gallery-filter-event.${MMA}`)));
  fireEvent.click(byId(ui, `sb-gallery-filter-event.${MMA}`)!);
  await waitFor(() => assert.equal(lastPage().event_id, MMA));
  // The count is asked only while the walk has more rows; when it is, it carries the same filters (the call wrapper adds them to both).
  for (const call of fake.of("sourcebook.gallery.count").filter((entry) => fake.of("sourcebook.gallery.page").indexOf(entry) === -1 && entry.input.event_id !== undefined)) assert.equal(call.input.event_id, MMA);
  assert.equal(ui.getByTestId("sb-gallery-event-filter-line").textContent, "Showing:Event: MMA red carpet×Clear filters");
  await waitFor(() => assert.equal(ui.getByTestId("sb-gallery-count").textContent, "24 items"));
  const captions = [...ui.container.querySelectorAll(".sb-caption-line")].map((line) => line.textContent);
  assert.ok(captions.some((line) => /· 30 Nov 2025 · Seoul$/.test(line ?? "")), captions.join(" | "));
  assert.ok(captions.some((line) => /30 Nov 2025 by date · Seoul$/.test(line ?? "")), "a by-date tile says so until it is confirmed");
  fireEvent.click(byId(ui, "sb-gallery-filter-event-remove")!);
  await waitFor(() => assert.equal(lastPage().event_id, undefined));
  assert.equal(ui.queryByTestId("sb-gallery-event-filter-line"), null);
});

test("When ▾ and Where ▾: a date range and a place go as from_day, to_day and place; a bad day is refused in the popover; tag filters still apply", async (t) => {
  const ui = await openGallery(t);
  fireEvent.click(byId(ui, "sb-gallery-filter-when")!);
  const when = within(await ui.findByTestId("sb-gallery-when-menu"));
  assert.equal(ui.getByTestId("sb-gallery-when-menu").querySelector(".sb-pophint")?.textContent, WHEN_WHERE_HINT);
  fireEvent.change(byId(ui, "sb-gallery-when-from")!, { target: { value: "2025-11-31" } });
  fireEvent.click(when.getByRole("button", { name: "Apply" }));
  assert.equal(within(ui.getByTestId("sb-gallery-when-menu")).getByRole("alert").textContent, "Write the days as 2025-11-01.");
  fireEvent.change(byId(ui, "sb-gallery-when-from")!, { target: { value: "2025-11-01" } });
  fireEvent.change(byId(ui, "sb-gallery-when-to")!, { target: { value: "2025-12-31" } });
  fireEvent.click(byId(ui, "sb-gallery-when-apply")!);
  await waitFor(() => assert.deepEqual([lastPage().from_day, lastPage().to_day], [20251101, 20251231]));
  fireEvent.click(byId(ui, "sb-gallery-filter-where")!);
  fireEvent.change(byId(ui, "sb-gallery-where-place")!, { target: { value: "Seoul" } });
  fireEvent.click(byId(ui, "sb-gallery-where-apply")!);
  await waitFor(() => assert.equal(lastPage().place, "Seoul"));
  assert.equal(ui.getByTestId("sb-gallery-event-filter-line").textContent, `Showing:When: 1 Nov 2025 – 31 Dec 2025×·Where: Seoul×Clear filters${WHEN_WHERE_HINT}`);
  fireEvent.click(byId(ui, "sb-gallery-tag-menu")!);
  fireEvent.click(byId(ui, `sb-gallery-filter-tag.${tag}`)!);
  await waitFor(() => assert.deepEqual(lastPage().tag_ids, [tag]));
  assert.deepEqual([lastPage().from_day, lastPage().place], [20251101, "Seoul"], "the event filters stay with the tag filter");
  await waitFor(() => assert.ok(ui.getByTestId("sb-gallery-filter-line")));
  assert.equal(ui.getByTestId("sb-gallery-event-filter-line").textContent?.startsWith("Showing:"), false, "one Showing: and one Clear filters on screen");
  assert.equal(ui.container.querySelectorAll('[data-agent-action-id="sb-gallery-filters-clear"]').length, 1);
  fireEvent.click(byId(ui, "sb-gallery-filters-clear")!);
  await waitFor(() => assert.deepEqual([lastPage().from_day, lastPage().place, lastPage().tag_ids], [undefined, undefined, []]));
});

test("an event no longer listed: the chip says (no longer listed) as the page answers; Tag this view… and Send to Facial… wait for the filters to be off", async (t) => {
  const ui = await openGallery(t);
  fireEvent.click(byId(ui, "sb-gallery-filter-event")!);
  await waitFor(() => assert.ok(byId(ui, `sb-gallery-filter-event.${MMA}`)));
  fake.events.get(MMA)!.state = "deleted";
  fireEvent.click(byId(ui, `sb-gallery-filter-event.${MMA}`)!);
  await waitFor(() => assert.equal(ui.getByTestId("sb-gallery-event-filter-line").textContent, "Showing:Event: (no longer listed)×Clear filters"));
  await waitFor(() => assert.equal(ui.getByTestId("sb-gallery-count").textContent, "0 items"));
  fireEvent.click(byId(ui, "sb-gallery-tag-menu")!);
  fireEvent.click(byId(ui, "sb-gallery-tag-view")!);
  await waitFor(() => assert.ok([...ui.container.querySelectorAll(".sb-notice")].some((notice) => notice.textContent === VIEW_RUN_EVENT_TEXT)));
  fireEvent.click(byId(ui, "sb-gallery-facial")!);
  await waitFor(() => assert.ok([...ui.container.querySelectorAll(".sb-notice")].some((notice) => notice.textContent === VIEW_RUN_EVENT_TEXT)));
  assert.equal(fake.of("sourcebook.bulk.apply").length, 0);
  assert.equal(fake.of("sourcebook.facial.preview").length, 0);
});

test("captionLines: an event's day (by date until confirmed) and its city; without an event the line is as before", () => {
  const item = { id: "x", title: "Fan sign day", media_path: "D:\\m\\1.jpg", created_at_ms: new Date(2026, 10, 29, 12).getTime(), canonical_service: "instagram" } as never;
  assert.deepEqual(captionLines(item), { title: "Fan sign day", line: "Instagram · 29 Nov 2026" });
  assert.deepEqual(captionLines({ ...(item as object), sb_event: { event_id: MMA, name: "MMA red carpet", day_text: "30 Nov 2025", city: "Seoul", state: "by_date" } } as never), { title: "Fan sign day", line: "Instagram · 30 Nov 2025 by date · Seoul" });
  assert.deepEqual(captionLines({ ...(item as object), sb_event: { event_id: MMA, name: "MMA red carpet", day_text: "30 Nov 2025", city: null, state: "confirmed" } } as never), { title: "Fan sign day", line: "Instagram · 30 Nov 2025" });
});
