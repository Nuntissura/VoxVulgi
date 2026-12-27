import assert from "node:assert/strict";
import test, { afterEach, beforeEach } from "node:test";
import { createElement } from "react";
import { UUID, installTauri, setupDom, undeclaredControls } from "./wp0360FakeSourcebook.ts";
import { createSubjectsFake } from "./wp0361FakeSubjects.ts";

// WP-0361 MT-05: the book in the gallery (VV-0361-POLICY-015, 017, 018, 023 to 027, 045 c to j; mock-up states
// subject-menu, book, source, select, run-confirm, run-done, hidden, viewer, viewer-hidden): Subject ▾ and the filter
// line, the book's update on that line, Everything from this source, the selection bar's book actions with their
// sentences and Undo, the viewer's Who, From, upload or download date and Hide from this book, and the tile captions.
const dom = setupDom();
const fake = createSubjectsFake();
installTauri(dom, fake);

const { cleanup, fireEvent, render, waitFor, within } = await import("@testing-library/react");
const { hydrateUiPreferences } = await import("../src/lib/persist.ts");
await hydrateUiPreferences();
const { SourcebookPage } = await import("../src/features/sourcebook/SourcebookPage.tsx");
const { formatDay } = await import("../src/features/sourcebook/galleryModel.ts");

const UPLOAD_0 = new Date(2025, 10, 30, 12).getTime();
const UPLOAD_1 = new Date(2025, 10, 28, 12).getTime();
let group = "";
let summer = "";
let hana = "";
let lune = "";
let fancam = "";
let shorts = "";
beforeEach(() => {
  fake.reset();
  group = fake.subject("group", ["ODD YOUTH"]);
  summer = fake.subject("person", ["Summer", "써머"], { groups: [group] });
  hana = fake.subject("person", ["Hana"], { groups: [group] });
  lune = fake.subject("brand", ["Maison Lune"]);
  fancam = fake.source("youtube", "youtube:@oddyouthsummer/videos", "Odd Youth's Summer fancam", ["item-000", "item-001", "item-004", "item-005"]);
  shorts = fake.source("youtube", "youtube:@odd_youth/shorts", "ODD_YOUTH shorts", ["item-000", "item-002", "item-006"], 2);
  fake.link(summer, fancam);
  fake.link(group, shorts);
  fake.book(summer, ["item-000"], { source: fancam, upload: UPLOAD_0 });
  fake.book(summer, ["item-001"], { source: fancam, upload: UPLOAD_1 });
  fake.book(summer, ["item-002"], { groupSource: shorts });
  fake.book(summer, ["item-003"], { added: true });
  fake.book(summer, ["item-004"], { source: fancam, hidden: true });
  fake.book(summer, ["item-005"], { source: fancam });
  fake.book(group, ["item-000", "item-002", "item-006"], { source: shorts });
  fake.book(lune, ["item-007"], { added: true });
});
afterEach(cleanup);

type Ui = Awaited<ReturnType<typeof renderPage>>;
async function renderPage(t: { mock: { getter: (object: object, name: string, get: () => number) => unknown } }) {
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 600);
  t.mock.getter(dom.window.Element.prototype, "clientWidth", () => 900);
  const ui = render(createElement(SourcebookPage, { visible: true }));
  fireEvent.click(ui.getByRole("tab", { name: "Gallery" })); // WP-0362: the page opens on Calendar
  await ui.findByRole("button", { name: /^Open picture 1: Stage photo 1\b/ });
  await waitFor(() => assert.equal(ui.getByTestId("sb-gallery-count").textContent, "120 items"));
  return ui;
}
const count = (ui: Ui) => ui.getByTestId("sb-gallery-count").textContent;
const lastPage = () => fake.of("sourcebook.gallery.page").at(-1)!.input;
const line = (ui: Ui) => ui.getByTestId("sb-gallery-filter-line");
const runLine = (ui: Ui) => ui.getByTestId("sb-gallery-run-line");
const tiles = (ui: Ui) => [...ui.container.querySelectorAll(".sb-tile-open")].map((button) => button.getAttribute("aria-label"));
async function chooseSubject(ui: Ui, label: string) {
  fireEvent.click(ui.getByRole("button", { name: "Subject ▾" }));
  const menu = within(ui.getByRole("group", { name: "Subjects" }));
  const option = await menu.findByRole("button", { name: new RegExp(`^(✓ )?${label.replace(/[()]/g, "\\$&")} ?\\d`) });
  fireEvent.click(option);
}

test("Subject ▾ sits before Tag ▾, lists every kind grouped with item counts and a filter; choosing one shows that book in book order with the filter line", async (t) => {
  const ui = await renderPage(t);
  const button = ui.getByRole("button", { name: "Subject ▾" });
  assert.equal(button.getAttribute("data-agent-action-id"), "sb-gallery-subject-menu");
  assert.equal(button.getAttribute("data-agent-effect-class"), "read_only");
  const strip = button.closest(".sb-strip")!;
  const buttons = [...strip.querySelectorAll("button")].map((element) => element.textContent);
  assert.ok(buttons.indexOf("Subject ▾") >= 0 && buttons.indexOf("Subject ▾") + 1 === buttons.indexOf("Tag ▾"), "right before Tag ▾");
  fireEvent.click(button);
  const menu = within(ui.getByRole("group", { name: "Subjects" }));
  await waitFor(() => assert.ok(menu.getByRole("group", { name: "Persons" })));
  assert.deepEqual([...ui.getByTestId("sb-subject-menu").querySelectorAll(".sb-opthead")].map((head) => head.textContent), ["Persons", "Groups", "Brands"]);
  assert.deepEqual([...ui.getByTestId("sb-subject-menu").querySelectorAll(".sb-opt")].map((option) => option.textContent), ["Hana (ODD YOUTH)0", "Summer (ODD YOUTH)5", "ODD YOUTH3", "Maison Lune1"]);
  const search = menu.getByRole("searchbox", { name: "Filter subjects" });
  assert.equal(search.getAttribute("data-agent-action-id"), "sb-subject-filter-search");
  fireEvent.change(search, { target: { value: "써머" } });
  assert.deepEqual([...ui.getByTestId("sb-subject-menu").querySelectorAll(".sb-opt")].map((option) => option.textContent), ["Summer (ODD YOUTH)5"]);
  const option = menu.getByRole("button", { name: /^Summer/ });
  assert.equal(option.getAttribute("data-agent-action-id"), `sb-gallery-filter-subject.${summer}`);
  assert.equal(option.getAttribute("data-agent-effect-class"), "read_only");
  assert.ok(menu.getByText("One subject at a time. A book lists newest upload first."));
  assert.deepEqual(undeclaredControls(ui.getByTestId("sb-subject-menu")), []);
  fireEvent.click(option);
  await waitFor(() => assert.equal(count(ui), "5 items"));
  assert.ok(ui.queryByRole("group", { name: "Subjects" }) === null, "choosing closes the menu");
  assert.equal(lastPage().subject_id, summer);
  assert.equal(lastPage().source_key, null);
  assert.equal(line(ui).textContent, "Showing:Subject: Summer (ODD YOUTH)×Clear filters");
  assert.deepEqual(fake.of("sourcebook.subject.get").at(-1)!.input, { subject_id: summer }, "opening a book asks for its update state");
  // Book order: book date newest first, the download date where the upload date is unknown.
  await waitFor(() => assert.deepEqual(tiles(ui), [
    "Open picture 1: Stage photo 3. Who: Summer, ODD YOUTH",
    "Open picture 2: Stage photo 4. Who: Summer",
    "Open picture 3: Stage photo 6. Who: Summer",
    "Open picture 4: Stage photo 1. Who: Summer, ODD YOUTH",
    "Open picture 5: Stage photo 2. Who: Summer",
  ]));
  const first = ui.getByRole("button", { name: /^Open picture 4: Stage photo 1\b/ }).closest("figure")!;
  await waitFor(() => assert.equal(first.querySelector(".sb-caption-line")?.textContent, `Instagram · ${formatDay(UPLOAD_0)} up`));
  assert.deepEqual([...first.querySelectorAll("[data-testid='sb-tile-who']")].map((chip) => chip.textContent), ["Summer", "ODD YOUTH"]);
  const undated = ui.getByRole("button", { name: /^Open picture 1: Stage photo 3\b/ }).closest("figure")!;
  await waitFor(() => assert.match(undated.querySelector(".sb-caption-line")?.textContent ?? "", / dl$/));

  // The Subject filter combines with a tag; Clear filters clears both; one subject at a time.
  const red = fake.seed("tag", "red gown", ["item-000", "item-003", "item-050"]);
  fireEvent.click(ui.getByRole("button", { name: "Tag ▾" }));
  fireEvent.click(await within(ui.getByRole("group", { name: "Tags" })).findByRole("button", { name: /red gown/ }));
  await waitFor(() => assert.equal(count(ui), "2 items"));
  assert.deepEqual([lastPage().subject_id, lastPage().tag_ids], [summer, [red]]);
  assert.equal(line(ui).textContent, "Showing:Subject: Summer (ODD YOUTH)×·Tag: red gown×Clear filters");
  await chooseSubject(ui, "ODD YOUTH");
  await waitFor(() => assert.equal(lastPage().subject_id, group), "another subject replaces the first");
  const remove = within(line(ui)).getByRole("button", { name: "Remove the filter Subject: ODD YOUTH" });
  assert.equal(remove.getAttribute("data-agent-action-id"), "sb-gallery-filter-subject-remove");
  fireEvent.click(remove);
  await waitFor(() => assert.equal(lastPage().subject_id, null));
  await chooseSubject(ui, "Summer (ODD YOUTH)");
  await waitFor(() => assert.equal(lastPage().subject_id, summer));
  fireEvent.click(within(line(ui)).getByRole("button", { name: "Clear filters" }));
  await waitFor(() => assert.equal(count(ui), "120 items"));
  assert.deepEqual([lastPage().subject_id, lastPage().tag_ids], [null, []]);
  // Without a Subject filter the tiles still name their subjects and keep the download date.
  await waitFor(() => assert.equal(tiles(ui)[0], "Open picture 1: Stage photo 1. Who: Summer, ODD YOUTH. Tags: red gown"), "subjects come before tags");
  const tile = ui.getByRole("button", { name: /^Open picture 1: Stage photo 1\b/ }).closest("figure")!;
  await waitFor(() => assert.equal(within(tile).getByTestId("sb-tile-tags").textContent, "SummerODD YOUTHred gown"));
  assert.doesNotMatch(tile.querySelector(".sb-caption-line")?.textContent ?? "", / (up|dl)$/, "no book date without a Subject filter");
});

test("a book's update shares the filter line: Updating this book… with Cancel while it runs, then the view reads again", async (t) => {
  const ui = await renderPage(t);
  fake.open.syncOnGet = true;
  fake.open.runningReads = 1000;
  await chooseSubject(ui, "Summer (ODD YOUTH)");
  await waitFor(() => assert.equal(ui.getByTestId("sb-book-update").getAttribute("data-update-state"), "running"));
  assert.match(line(ui).textContent ?? "", /^Showing:Subject: Summer \(ODD YOUTH\)×Clear filtersUpdating this book…Cancel$/);
  const cancel = within(line(ui)).getByRole("button", { name: "Cancel" });
  assert.equal(cancel.getAttribute("data-agent-action-id"), "sb-book-update-cancel");
  fireEvent.click(cancel);
  await waitFor(() => assert.equal(fake.of("sourcebook.run.cancel").at(-1)!.input.run_id, fake.open.lastSync));
  await waitFor(() => assert.equal(ui.getByTestId("sb-book-update").textContent, "Update stopped; what was written stays."), { timeout: 3000 });

  fake.open.runningReads = 1;
  fireEvent.click(within(line(ui)).getByRole("button", { name: "Remove the filter Subject: Summer (ODD YOUTH)" }));
  await waitFor(() => assert.equal(lastPage().subject_id, null));
  const pages = fake.of("sourcebook.gallery.page").length;
  await chooseSubject(ui, "Summer (ODD YOUTH)");
  await waitFor(() => assert.equal(ui.getByTestId("sb-book-update").textContent, "Book updated: nothing new."), { timeout: 3000 });
  await waitFor(() => assert.ok(fake.of("sourcebook.gallery.page").length > pages + 1, "the view read again when the update ended"));
  fake.open.syncOnGet = false;

  // MT-04: a book's first page (subject_id, no cursor) also answers the open-sync run id; it is followed the same way.
  fake.open.syncOnPage = true;
  fireEvent.click(within(line(ui)).getByRole("button", { name: "Remove the filter Subject: Summer (ODD YOUTH)" }));
  await waitFor(() => assert.equal(lastPage().subject_id, null));
  await chooseSubject(ui, "ODD YOUTH");
  await waitFor(() => assert.ok(fake.open.lastSync && fake.of("sourcebook.run.status").some((call) => call.input.run_id === fake.open.lastSync), "the page's sync_run_id is polled"));
  const pageRun = fake.open.lastSync;
  const firstPage = fake.of("sourcebook.gallery.page").find((call) => call.input.subject_id === group && call.input.cursor === null);
  assert.ok(firstPage, "the first page of the book had no cursor");
  await waitFor(() => assert.equal(ui.getByTestId("sb-book-update").textContent, "Book updated: nothing new."), { timeout: 3000 });
  assert.equal(fake.of("sourcebook.run.status").filter((call) => call.input.run_id === pageRun).length, 2, "followed once: one running read and one final read");
  assert.equal(fake.of("sourcebook.book.sync").length, 0, "opening a book starts no book.sync itself");
});

test("Everything from this source on the subject page shows that source's items in the Gallery with Source: on the filter line", async (t) => {
  const ui = await renderPage(t);
  fireEvent.click(ui.getByRole("tab", { name: "Subjects" }));
  await waitFor(() => assert.ok(ui.getByTestId(`sb-subjects-row-${group}`)));
  fireEvent.click(within(ui.getByTestId(`sb-subjects-row-${group}`)).getByRole("button"));
  fireEvent.click(await ui.findByRole("button", { name: "Manage sources" }));
  await waitFor(() => assert.ok(ui.getByTestId(`sb-subject-source-${shorts}`)));
  fireEvent.click(within(ui.getByTestId(`sb-subject-source-${shorts}`)).getByRole("button", { name: "Everything from this source" }));
  await waitFor(() => assert.equal(ui.getByRole("tab", { name: "Gallery" }).getAttribute("aria-selected"), "true"));
  await waitFor(() => assert.equal(count(ui), "3 items"));
  assert.deepEqual([lastPage().source_key, lastPage().subject_id], [shorts, null]);
  assert.equal(line(ui).textContent, "Showing:Source: ODD_YOUTH shorts×Clear filters");
  const remove = within(line(ui)).getByRole("button", { name: "Remove the filter Source: ODD_YOUTH shorts" });
  assert.equal(remove.getAttribute("data-agent-action-id"), "sb-gallery-filter-source-remove");
  fireEvent.click(remove);
  await waitFor(() => assert.equal(count(ui), "120 items"));
  assert.equal(lastPage().source_key, null);
});

test("the selection bar's book actions: Add to book… asks which book, the others act on the Subject filter's book; fixed sentences and Undo", async (t) => {
  const ui = await renderPage(t);
  fireEvent.click(ui.getByRole("button", { name: "Select" }));
  fireEvent.click(ui.getByRole("button", { name: /^Pick picture 1:/ }));
  const bar = () => within(ui.getByTestId("sb-selection-bar"));
  assert.equal(bar().getByRole("button", { name: "Add to book…" }).getAttribute("data-agent-action-id"), "sb-selection-book-add");
  assert.ok(bar().queryByRole("button", { name: "Hide from this book" }) === null, "without a Subject filter only Add to book…");
  fireEvent.click(bar().getByRole("button", { name: "Clear" }));
  fireEvent.click(ui.getByRole("button", { name: "Select" }));

  await chooseSubject(ui, "Summer (ODD YOUTH)");
  await waitFor(() => assert.equal(count(ui), "5 items"));
  fireEvent.click(ui.getByRole("button", { name: "Select" }));
  fireEvent.click(await ui.findByRole("button", { name: /^Pick picture 1: Stage photo 3\b/ }));
  fireEvent.click(ui.getByRole("button", { name: /^Pick picture 3: Stage photo 6\b/ }));
  assert.equal(ui.getByTestId("sb-selection-bar").textContent, "2 selected|Tag…Remove tag…Add to album…Remove from album…Add to book…Remove from this bookHide from this bookShow in this bookHide everywhereClearClick a picture or press Space to pick it; up to 2,000.");
  for (const [name, id] of [["Remove from this book", "sb-selection-book-remove"], ["Hide from this book", "sb-selection-book-hide"], ["Show in this book", "sb-selection-book-show"]]) {
    assert.equal(bar().getByRole("button", { name }).getAttribute("data-agent-action-id"), id, name);
    assert.equal(bar().getByRole("button", { name }).getAttribute("data-agent-effect-class"), "reversible_state_change", name);
  }

  fireEvent.click(bar().getByRole("button", { name: "Add to book…" }));
  assert.equal(runLine(ui).getAttribute("data-run-state"), "confirm");
  const picker = within(runLine(ui)).getByRole("combobox", { name: "Book to add to" }) as HTMLSelectElement;
  assert.equal(picker.getAttribute("data-agent-action-id"), "sb-book-picker");
  assert.deepEqual([...picker.options].map((option) => option.textContent), ["Choose a subject", "Hana (ODD YOUTH)", "Maison Lune", "ODD YOUTH"], "the open book is not offered");
  assert.match(runLine(ui).textContent ?? "", /^Add the 2 selected items to the book of/);
  assert.equal((within(runLine(ui)).getByRole("button", { name: "Confirm" }) as HTMLButtonElement).disabled, true);
  fireEvent.change(picker, { target: { value: hana } });
  fireEvent.click(within(runLine(ui)).getByRole("button", { name: "Confirm" }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-gallery-run-text").textContent, "Added 2 items to the book of Hana (ODD YOUTH); 0 were in it already."), { timeout: 3000 });
  const [apply] = fake.of("sourcebook.bulk.apply");
  assert.deepEqual(apply.input, { action: "book_add", subject_id: hana, target: { item_ids: ["item-002", "item-005"] } });
  assert.match(apply.operationId ?? "", UUID);
  fireEvent.click(within(runLine(ui)).getByRole("button", { name: "Undo" }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-gallery-run-text").textContent, "Undone: 2 items put back."), { timeout: 3000 });
  assert.equal(fake.books.get(`${hana}.item-002`)?.added, false);

  fireEvent.click(bar().getByRole("button", { name: "Hide from this book" }));
  assert.equal(runLine(ui).textContent, "Hide the 2 selected items in the book of Summer (ODD YOUTH)?ConfirmCancelThey stay in the gallery, in other books and in the Media Library.");
  fireEvent.click(within(runLine(ui)).getByRole("button", { name: "Confirm" }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-gallery-run-text").textContent, "Hidden 2 items in the book of Summer (ODD YOUTH)."), { timeout: 3000 });
  assert.deepEqual(fake.of("sourcebook.bulk.apply").at(-1)!.input, { action: "book_hide", subject_id: summer, target: { item_ids: ["item-002", "item-005"] } });
  await waitFor(() => assert.equal(count(ui), "3 items"), { timeout: 3000 });
  assert.equal(fake.books.get(`${summer}.item-002`)?.hidden, true);
  assert.equal(fake.books.get(`${group}.item-002`)?.hidden, false, "only that book");
  assert.ok(!fake.hidden.has("item-002"), "not hidden everywhere");

  // In the book's Hidden view the tiles carry their reason; Show in this book brings them back.
  fireEvent.click(ui.getByRole("button", { name: "Hidden" }));
  await waitFor(() => assert.equal(count(ui), "3 items"));
  assert.ok(ui.getByTestId("sb-book-hidden-note"));
  await waitFor(() => assert.deepEqual([...ui.container.querySelectorAll("[data-testid='sb-tile-hidden-mark']")].map((mark) => mark.textContent), ["Hidden from this book", "Hidden from this book", "Hidden from this book"]));
  assert.match(tiles(ui)[0] ?? "", /\. Hidden from this book$/);
  fireEvent.click(ui.getByRole("button", { name: /^Pick picture 1:/ }));
  fireEvent.click(bar().getByRole("button", { name: "Show in this book" }));
  fireEvent.click(within(runLine(ui)).getByRole("button", { name: "Confirm" }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-gallery-run-text").textContent, "Shown 1 item in the book of Summer (ODD YOUTH) again."), { timeout: 3000 });
  assert.equal(fake.of("sourcebook.bulk.apply").at(-1)!.input.action, "book_show");

  fireEvent.click(ui.getByRole("button", { name: "All" }));
  await waitFor(() => assert.equal(count(ui), "4 items"), { timeout: 3000 });
  fireEvent.click(ui.getByRole("button", { name: /^Pick picture \d: Stage photo 4\b/ }));
  fireEvent.click(bar().getByRole("button", { name: "Remove from this book" }));
  assert.match(runLine(ui).textContent ?? "", /Only items you added leave; an item a source brings stays\.$/);
  fireEvent.click(within(runLine(ui)).getByRole("button", { name: "Confirm" }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-gallery-run-text").textContent, "Removed 1 item from the book of Summer (ODD YOUTH)."), { timeout: 3000 });
  assert.equal(fake.of("sourcebook.bulk.apply").at(-1)!.input.action, "book_remove_added");
});

test("the viewer: Who chips with their reasons, + Add to a book…, From with Everything from this source, the upload or download date, and Hide from this book with Undo", async (t) => {
  const ui = await renderPage(t);
  await chooseSubject(ui, "Summer (ODD YOUTH)");
  await waitFor(() => assert.equal(count(ui), "5 items"));
  fireEvent.click(await ui.findByRole("button", { name: /^Open picture 4: Stage photo 1\b/ }));
  const viewer = within(ui.getByTestId("sb-viewer"));
  assert.equal(ui.getByTestId("sb-viewer-subject").textContent, "Subject: Summer (ODD YOUTH)");
  await waitFor(() => assert.deepEqual(viewer.getAllByTestId("sb-viewer-who-chip").map((chip) => chip.getAttribute("aria-label")), ["Summer: from its own source", "ODD YOUTH: from its own source"]));
  await waitFor(() => assert.deepEqual([...ui.getByTestId("sb-viewer-facts").querySelectorAll("dt")].map((dt) => dt.textContent), ["Title", "Source", "Uploaded", "Size", "Kind"]));
  assert.equal(ui.getByTestId("sb-viewer-facts").querySelectorAll("dd")[2].textContent, formatDay(UPLOAD_0));
  assert.equal(ui.getByTestId("sb-viewer-who").querySelectorAll("dd")[1].textContent, "ODD_YOUTH shorts (YouTube) · Everything from this source; Odd Youth's Summer fancam (YouTube) · Everything from this source");
  assert.deepEqual(viewer.getAllByRole("button", { name: "Everything from this source" }).map((button) => button.getAttribute("data-agent-action-id")), [`sb-viewer-source-view.${shorts}`, `sb-viewer-source-view.${fancam}`]);
  assert.ok(ui.getByTestId("sb-viewer-who").closest(".sb-viewer-meta"), "Who and From sit in the scrolling facts panel, not over the picture");
  assert.deepEqual(undeclaredControls(ui.getByTestId("sb-viewer")), []);

  // + Add to a book… by its listed name; Undo removes the add.
  const input = viewer.getByRole("combobox", { name: "Add to a book" });
  assert.equal(input.getAttribute("data-agent-action-id"), "sb-viewer-book-input");
  const whoAdd = () => within(ui.getByTestId("sb-viewer-who")).getByRole("button", { name: "Add" });
  assert.equal(whoAdd().getAttribute("data-agent-action-id"), "sb-viewer-book-add");
  fireEvent.change(input, { target: { value: "hana (odd youth)" } });
  fireEvent.click(whoAdd());
  await waitFor(() => assert.equal(ui.getByTestId("sb-viewer-book-state").textContent, "Added to the book of Hana (ODD YOUTH). Undo"));
  assert.deepEqual(fake.of("sourcebook.book.set").at(-1)!.input, { subject_id: hana, item_ids: ["item-000"], action: "add" });
  assert.match(fake.of("sourcebook.book.set").at(-1)!.operationId ?? "", UUID);
  await waitFor(() => assert.equal(viewer.getByRole("button", { name: "Remove Hana’s add" }).getAttribute("data-agent-action-id"), `sb-viewer-book-remove.${hana}`));
  assert.equal(viewer.getAllByTestId("sb-viewer-who-chip").find((chip) => chip.textContent?.startsWith("Hana"))?.getAttribute("aria-label"), "Hana: added by you");
  const undo = within(ui.getByTestId("sb-viewer-book-state")).getByRole("button", { name: "Undo" });
  assert.equal(undo.getAttribute("data-agent-action-id"), "sb-viewer-book-undo");
  fireEvent.click(undo);
  await waitFor(() => assert.deepEqual(fake.of("sourcebook.book.set").at(-1)!.input, { subject_id: hana, item_ids: ["item-000"], action: "remove_added" }));
  fireEvent.change(input, { target: { value: "Nobody" } });
  fireEvent.click(whoAdd());
  await waitFor(() => assert.equal(ui.getByTestId("sb-viewer-book-state").textContent, "No subject is named Nobody. The Subjects tab makes one."));

  // Hide from this book: one book only, with Undo; the item leaves the book view.
  const hide = viewer.getByRole("button", { name: "Hide from this book" });
  assert.equal(hide.getAttribute("data-agent-action-id"), "sb-viewer-book-hide");
  fireEvent.click(hide);
  await waitFor(() => assert.equal(ui.getByTestId("sb-viewer-book-state").textContent, "Hidden from this book. Undo"));
  assert.deepEqual(fake.of("sourcebook.book.set").at(-1)!.input, { subject_id: summer, item_ids: ["item-000"], action: "hide" });
  await waitFor(() => assert.equal(count(ui), "4 items"));
  fireEvent.click(within(ui.getByTestId("sb-viewer-book-state")).getByRole("button", { name: "Undo" }));
  await waitFor(() => assert.deepEqual(fake.of("sourcebook.book.set").at(-1)!.input, { subject_id: summer, item_ids: ["item-000"], action: "show" }));
  await waitFor(() => assert.equal(count(ui), "5 items"));

  // The group-video reason, and the download date of an undated item.
  fireEvent.click(viewer.getByRole("button", { name: "Close viewer" }));
  fireEvent.click(await ui.findByRole("button", { name: /^Open picture \d: Stage photo 3\b/ }));
  await waitFor(() => assert.deepEqual(within(ui.getByTestId("sb-viewer")).getAllByTestId("sb-viewer-who-chip").map((chip) => chip.getAttribute("aria-label")), ["Summer: from a group source, named in the title", "ODD YOUTH: from its own source"]));
  await waitFor(() => assert.equal([...ui.getByTestId("sb-viewer-facts").querySelectorAll("dt")][2].textContent, "Downloaded"));
  assert.match(ui.getByTestId("sb-viewer-facts").querySelectorAll("dd")[2].textContent ?? "", /^\d+ [A-Z][a-z]{2} \d{4} \(upload date unknown\)$/);

  // Everything from this source in the viewer: the viewer closes on that source's items, without the Subject filter.
  fireEvent.click(within(ui.getByTestId("sb-viewer")).getAllByRole("button", { name: "Everything from this source" })[0]);
  await waitFor(() => assert.ok(ui.queryByTestId("sb-viewer") === null));
  await waitFor(() => assert.deepEqual([lastPage().source_key, lastPage().subject_id], [shorts, null]));
  assert.equal(line(ui).textContent, "Showing:Source: ODD_YOUTH shorts×Clear filters");
});

test("in a book's Hidden view the viewer offers Show in this book again; without a Subject filter there is no book button and an item in no book keeps Downloaded", async (t) => {
  const ui = await renderPage(t);
  fireEvent.click(await ui.findByRole("button", { name: /^Open picture 9: Stage photo 9\b/ }));
  await waitFor(() => assert.ok(within(ui.getByTestId("sb-viewer-who")).getByText("in no book")));
  assert.ok(within(ui.getByTestId("sb-viewer")).queryByRole("button", { name: "Hide from this book" }) === null);
  await waitFor(() => assert.deepEqual([...ui.getByTestId("sb-viewer-facts").querySelectorAll("dt")].map((dt) => dt.textContent), ["Title", "Source", "Downloaded", "Size", "Kind"]));
  assert.doesNotMatch(ui.getByTestId("sb-viewer-facts").textContent ?? "", /upload date unknown/);
  fireEvent.click(within(ui.getByTestId("sb-viewer")).getByRole("button", { name: "Close viewer" }));

  await chooseSubject(ui, "Summer (ODD YOUTH)");
  fireEvent.click(ui.getByRole("button", { name: "Hidden" }));
  await waitFor(() => assert.equal(count(ui), "1 item"));
  fireEvent.click(await ui.findByRole("button", { name: /^Open picture 1: Stage photo 5\b/ }));
  const show = await within(ui.getByTestId("sb-viewer")).findByRole("button", { name: "Show in this book again" });
  assert.equal(show.getAttribute("data-agent-action-id"), "sb-viewer-book-show");
  assert.equal(within(ui.getByTestId("sb-viewer")).getAllByTestId("sb-viewer-who-chip")[0].getAttribute("aria-label"), "Summer: from its own source; hidden from this book");
  fireEvent.click(show);
  await waitFor(() => assert.equal(ui.getByTestId("sb-viewer-book-state").textContent, "Shown in this book again. Undo"));
  assert.deepEqual(fake.of("sourcebook.book.set").at(-1)!.input, { subject_id: summer, item_ids: ["item-004"], action: "show" });
  await waitFor(() => assert.equal(count(ui), "0 items"));
});
