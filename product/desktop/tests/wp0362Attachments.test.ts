import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import test, { afterEach, beforeEach, type TestContext } from "node:test";
import { createElement } from "react";
import { installTauri, setupDom, type Fake } from "./wp0360FakeSourcebook.ts";
import { BRUSSELS, createCalendarFake, hex } from "./wp0362FakeCalendar.ts";

// WP-0362 MT-05: attachments (VV-0362-POLICY-037, 038; TD-040, TD-041; decision attachments; A26's window side; mock-up states event,
// event-attach): the paste event's clipboardData only; a picture file goes in parts of at most 65,536 raw bytes through the command
// registry and is added with its SHA-256 and size; one http(s) link is a link; any other text is refused and nothing is saved; a
// paste into a field stays the field's; Attach… with a link field and Choose picture…; links with Copy; thumbnails read in parts;
// Remove with Undo; Ctrl+V on a selected row of the list.
const dom = setupDom();
const fake = createCalendarFake();
installTauri(dom, fake as unknown as Fake);
Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: class { observe() {} unobserve() {} disconnect() {} } });

const { cleanup, fireEvent, render, waitFor, within } = await import("@testing-library/react");
const { hydrateUiPreferences } = await import("../src/lib/persist.ts");
await hydrateUiPreferences();
const { SourcebookPage } = await import("../src/features/sourcebook/SourcebookPage.tsx");
const { resetCalendarSession } = await import("../src/features/sourcebook/CalendarTab.tsx");
const { setCalendarClock, PASTE_REFUSED } = await import("../src/features/sourcebook/calendarApi.ts");
const { pasteContent } = await import("../src/features/sourcebook/EventAttachments.tsx");
setCalendarClock(BRUSSELS);

const MMA = hex("MMA red carpet");
beforeEach(() => { fake.reset(); resetCalendarSession(); fake.seedCalendar(fake.subject("person", ["Summer"])); });
afterEach(() => cleanup());

async function openMma(t: TestContext) {
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 600);
  t.mock.getter(dom.window.Element.prototype, "clientWidth", () => 800);
  t.mock.method(console, "log", () => undefined);
  const ui = render(createElement(SourcebookPage, { visible: true }));
  fireEvent.click(ui.getByRole("tab", { name: "Calendar" }));
  await waitFor(() => assert.ok(ui.getAllByTestId("sb-cal-row").length > 0));
  const row = ui.getAllByTestId("sb-cal-row").find((entry) => entry.getAttribute("aria-label") === "MMA red carpet")!;
  fireEvent.click(within(row).getByRole("button", { name: "Open" }));
  await waitFor(() => assert.ok(ui.getByTestId("sb-event-attachments")));
  return ui;
}
type Ui = Awaited<ReturnType<typeof openMma>>;
const byId = (ui: Ui, id: string) => ui.container.querySelector<HTMLElement>(`[data-agent-action-id="${id}"]`);
/** A paste event as WebView2 sends it: clipboardData with its files and text, no clipboard permission involved. */
function paste(target: EventTarget, data: { files?: File[]; text?: string }) {
  const event = new dom.window.Event("paste", { bubbles: true, cancelable: true });
  Object.defineProperty(event, "clipboardData", { value: { files: data.files ?? [], getData: (type: string) => (type === "text/plain" ? data.text ?? "" : "") } });
  target.dispatchEvent(event);
  return event;
}
const bytesOf = (base64: string) => Buffer.from(base64, "base64");

test("the list: a link as text with Copy (never opened) and a picture as a thumbnail read through attachment.read; Attached: 2; the paste target", async (t) => {
  const ui = await openMma(t);
  const section = ui.getByTestId("sb-event-attachments");
  assert.equal(section.querySelector("h3")?.textContent, "Attached: 2Attach…");
  const rows = ui.getAllByTestId("sb-event-attachment");
  assert.equal(rows[0].textContent, "Linkhttps://example.org/notice/mma-2025-red-carpetCopyRemove");
  assert.equal(rows[0].querySelector("a"), null, "a link is text");
  assert.equal(byId(ui, "sb-event-attachment-copy-1")?.getAttribute("aria-label"), "Copy link");
  await waitFor(() => assert.match(rows[1].querySelector("img")?.getAttribute("src") ?? "", /^blob:/));
  assert.deepEqual(fake.of("sourcebook.calendar.attachment.read").map((call) => [call.input.offset, call.input.length]), [[0, 65_536]]);
  assert.match(rows[1].textContent ?? "", /^Picture · png · 8 bytes · added 5 Dec 2026Remove$/);
  fireEvent.click(byId(ui, "sb-event-attachment-open-2")!);
  assert.ok(section.querySelector(".sb-attlarge"), "a click shows it large");
  assert.equal(section.querySelector(".sb-pastezone")?.textContent, "Ctrl+Von this page attaches a link or a picture; text is not read.");
});

test("pasting a picture: parts of at most 65,536 raw bytes in order with one uuid upload id, then add with its SHA-256 and size; Saved with Undo", async (t) => {
  const ui = await openMma(t);
  const bytes = new Uint8Array(150_000).map((_, index) => (index * 31) % 251);
  const file = new File([bytes], "screenshot.png", { type: "image/png" });
  const event = paste(dom.window.document.body, { files: [file] });
  assert.equal(event.defaultPrevented, true);
  await waitFor(() => assert.equal(fake.of("sourcebook.calendar.attachment.add").length, 1));
  const parts = fake.of("sourcebook.calendar.attachment.part");
  assert.deepEqual(parts.map((call) => [call.input.index, call.input.total, bytesOf(call.input.data_base64 as string).length]), [[0, 3, 65_536], [1, 3, 65_536], [2, 3, 18_928]]);
  assert.equal(new Set(parts.map((call) => call.input.upload_id)).size, 1);
  assert.match(parts[0].input.upload_id as string, /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/);
  assert.ok(parts.every((call) => call.operationId), "each part is a write");
  const add = fake.of("sourcebook.calendar.attachment.add")[0].input;
  assert.deepEqual(add, { event_id: MMA, upload_id: parts[0].input.upload_id, sha256: createHash("sha256").update(bytes).digest("hex"), size: 150_000 });
  assert.deepEqual(Buffer.concat(parts.map((call) => bytesOf(call.input.data_base64 as string))), Buffer.from(bytes), "the bytes arrive whole");
  await waitFor(() => assert.equal(ui.getByTestId("sb-cal-status").textContent, "Saved: picture attached (150 KB).Undo"));
  fireEvent.click(within(ui.getByTestId("sb-cal-status")).getByRole("button", { name: "Undo" }));
  await waitFor(() => assert.deepEqual(fake.of("sourcebook.calendar.attachment.set").at(-1)?.input, { attachment_id: hex(`${MMA}.${add.sha256}`), state: "removed" }));
});

test("pasting one link saves a link; pasting other text is refused with one sentence and nothing is saved; a paste into a field stays the field's", async (t) => {
  const ui = await openMma(t);
  paste(dom.window.document.body, { text: "https://example.org/notice/second" });
  await waitFor(() => assert.deepEqual(fake.of("sourcebook.calendar.attachment.add").at(-1)?.input, { event_id: MMA, link: "https://example.org/notice/second" }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-cal-status").textContent, "Saved: link attached.Undo"));
  paste(dom.window.document.body, { text: "251130 MMA red carpet arrivals https://example.org" });
  await waitFor(() => assert.equal(ui.getByTestId("sb-event-attach-refused").textContent, PASTE_REFUSED));
  assert.equal(PASTE_REFUSED, "Paste a link or a picture; text is not read.");
  paste(dom.window.document.body, { files: [new File(["x"], "notes.txt", { type: "text/plain" })] });
  assert.equal(fake.of("sourcebook.calendar.attachment.add").length, 1, "nothing more saved");
  assert.equal(fake.of("sourcebook.calendar.attachment.part").length, 0);
  fireEvent.click(byId(ui, "sb-event-attach")!);
  const linkField = byId(ui, "sb-event-attach-link") as HTMLInputElement;
  const inField = paste(linkField, { text: "https://example.org/typed" });
  assert.equal(inField.defaultPrevented, false, "the link field takes its own paste");
  assert.equal(fake.of("sourcebook.calendar.attachment.add").length, 1);
});

test("Attach…: the link field, Choose picture… and Save; a text that is not a link is refused; Cancel closes it", async (t) => {
  const ui = await openMma(t);
  fireEvent.click(byId(ui, "sb-event-attach")!);
  const form = within(ui.getByRole("group", { name: "Attach" }));
  assert.deepEqual(form.getAllByRole("button").map((button) => [button.textContent, button.getAttribute("data-agent-action-id"), button.getAttribute("data-agent-effect-class")]), [
    ["Choose picture…", "sb-event-attach-choose", "read_only"], ["Save", "sb-event-attach-save", "reversible_state_change"], ["Cancel", "sb-event-attach-cancel", "read_only"],
  ]);
  const linkField = byId(ui, "sb-event-attach-link") as HTMLInputElement;
  assert.equal(linkField.getAttribute("data-agent-input-kind"), "text");
  fireEvent.change(linkField, { target: { value: "not a link" } });
  fireEvent.click(byId(ui, "sb-event-attach-save")!);
  await waitFor(() => assert.equal(ui.getByTestId("sb-event-attach-refused").textContent, PASTE_REFUSED));
  fireEvent.change(linkField, { target: { value: "https://example.org/notice/form" } });
  fireEvent.click(byId(ui, "sb-event-attach-save")!);
  await waitFor(() => assert.deepEqual(fake.of("sourcebook.calendar.attachment.add").at(-1)?.input, { event_id: MMA, link: "https://example.org/notice/form" }));
  await waitFor(() => assert.ok(ui.queryByRole("group", { name: "Attach" }) === null, "the form closes after the save"));
});

test("a picture over 10 MiB is refused before any part is sent", async (t) => {
  const ui = await openMma(t);
  paste(dom.window.document.body, { files: [new File([new Uint8Array(10_485_761)], "big.png", { type: "image/png" })] });
  await waitFor(() => assert.equal(ui.getByTestId("sb-event-attach-refused").textContent, "A pasted picture is at most 10 MiB."));
  assert.equal(fake.of("sourcebook.calendar.attachment.part").length, 0);
});

test("Remove marks it removed (the file stays) with Undo", async (t) => {
  const ui = await openMma(t);
  fireEvent.click(byId(ui, "sb-event-attachment-remove-1")!);
  await waitFor(() => assert.equal(ui.getByTestId("sb-cal-status").textContent, "Removed the attachment; its file stays.Undo"));
  const id = fake.of("sourcebook.calendar.attachment.set").at(-1)!.input.attachment_id;
  assert.equal(fake.attachments.get(id as string)?.state, "removed");
  fireEvent.click(within(ui.getByTestId("sb-cal-status")).getByRole("button", { name: "Undo" }));
  await waitFor(() => assert.equal(fake.attachments.get(id as string)?.state, "active"));
});

test("Ctrl+V on a selected row of the list attaches to that row's event", async (t) => {
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 600);
  t.mock.method(console, "log", () => undefined);
  const ui = render(createElement(SourcebookPage, { visible: true }));
  fireEvent.click(ui.getByRole("tab", { name: "Calendar" }));
  await waitFor(() => assert.ok(ui.getAllByTestId("sb-cal-row").length > 0));
  const row = ui.getAllByTestId("sb-cal-row").find((entry) => entry.getAttribute("aria-label") === "Yes24 fansign")!;
  paste(dom.window.document.body, { text: "https://example.org/none" });
  assert.equal(fake.of("sourcebook.calendar.attachment.add").length, 0, "no row selected: nothing");
  fireEvent.click(row);
  paste(dom.window.document.body, { text: "https://example.org/notice/yes24-2" });
  await waitFor(() => assert.deepEqual(fake.of("sourcebook.calendar.attachment.add").at(-1)?.input, { event_id: hex("Yes24 fansign"), link: "https://example.org/notice/yes24-2" }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-cal-status").textContent, "Saved: link attached.Undo"));
});

test("pasteContent reads clipboardData alone: one picture file, one link, else refused", () => {
  const data = (files: File[], text = "") => ({ files: files as unknown as FileList, getData: () => text });
  assert.equal(pasteContent(data([new File(["a"], "a.webp", { type: "image/webp" })])).kind, "picture");
  assert.equal(pasteContent(data([new File(["a"], "a.png", { type: "image/png" }), new File(["b"], "b.png", { type: "image/png" })])).kind, "refused");
  assert.equal(pasteContent(data([new File(["a"], "a.svg", { type: "image/svg+xml" })])).kind, "refused");
  assert.deepEqual(pasteContent(data([], " https://example.org/a ")), { kind: "link", link: "https://example.org/a" });
  assert.equal(pasteContent(data([], "plain words")).kind, "refused");
  assert.equal(pasteContent(null).kind, "refused");
});

test("uploadPicture reports its progress part by part (the window's line 'Attaching the picture: part N of M…')", async () => {
  const { uploadPicture } = await import("../src/features/sourcebook/EventAttachments.tsx");
  const seen: Array<[number, number]> = [];
  const answer = await uploadPicture(MMA, new Blob([new Uint8Array(200_000)], { type: "image/png" }), (sent, total) => seen.push([sent, total]), () => "11111111-2222-4333-8444-555555555555");
  assert.deepEqual(seen, [[0, 4], [1, 4], [2, 4], [3, 4], [4, 4]]);
  assert.equal(answer.kind, "picture");
  assert.deepEqual(fake.of("sourcebook.calendar.attachment.part").map((call) => call.input.upload_id), Array(4).fill("11111111-2222-4333-8444-555555555555"));
});
