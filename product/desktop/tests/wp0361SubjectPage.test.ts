import assert from "node:assert/strict";
import test, { afterEach, beforeEach } from "node:test";
import { createElement } from "react";
import { UUID, installTauri, setupDom, undeclaredControls } from "./wp0360FakeSourcebook.ts";
import { createSubjectsFake } from "./wp0361FakeSubjects.ts";

// WP-0361 MT-05: the subject page (VV-0361-POLICY-005 to 007, 010, 013, 020, 021, 028, 045 a, b, j; mock-up states
// person, names, group, person-sources, delete, merge): the name line, the names editor with its switches, members and
// groups, the note, the Sources table with its Not found state, Update now with its run, Delete and Merge with their
// inline questions and Undo.
const dom = setupDom();
const fake = createSubjectsFake();
installTauri(dom, fake);

const { cleanup, fireEvent, render, waitFor, within } = await import("@testing-library/react");
const { hydrateUiPreferences } = await import("../src/lib/persist.ts");
await hydrateUiPreferences();
const { SourcebookPage } = await import("../src/features/sourcebook/SourcebookPage.tsx");
const { nameLine } = await import("../src/features/sourcebook/SubjectPage.tsx");

let group = "";
let oddYouth = "";
let summer = "";
let hana = "";
let mina = "";
let fancam = "";
let gone = "";
beforeEach(() => {
  fake.reset();
  group = fake.subject("group", ["ODD YOUTH", "오드유스"], { begin: "2025" });
  oddYouth = fake.subject("group", ["Odd Youth"]);
  summer = fake.subject("person", ["Summer", "써머", "Lee Eunseo", "이은서"], { groups: [group], begin: "2004", match: [true, true, true, false] });
  hana = fake.subject("person", ["Hana"], { groups: [group] });
  mina = fake.subject("person", ["Mina"]);
  fancam = fake.source("youtube", "youtube:@oddyouthsummer/videos", "Odd Youth's Summer fancam", ["item-000", "item-001", "item-002"]);
  gone = fake.source("instagram", "instagram:summer.fan.pics", "summer.fan.pics", ["item-003"], 0);
  fake.link(summer, fancam);
  fake.link(summer, gone);
  fake.book(summer, ["item-000", "item-001", "item-002"], { source: fancam });
  fake.book(summer, ["item-003"], { source: gone, hidden: true });
  fake.notes.set(summer, { text: "Main dancer.", rev: 1 });
});
afterEach(cleanup);

type Ui = Awaited<ReturnType<typeof openSubject>>;
async function openSubject(t: { mock: { getter: (object: object, name: string, get: () => number) => unknown } }, subjectId: string, heading: string) {
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 600);
  t.mock.getter(dom.window.Element.prototype, "clientWidth", () => 900);
  const ui = render(createElement(SourcebookPage, { visible: true }));
  fireEvent.click(ui.getByRole("tab", { name: "Gallery" })); // WP-0362: the page opens on Calendar
  await ui.findByRole("button", { name: /^Open picture 1: Stage photo 1\b/ });
  fireEvent.click(ui.getByRole("tab", { name: "Subjects" }));
  await waitFor(() => assert.ok(ui.getByTestId(`sb-subjects-row-${subjectId}`)));
  fireEvent.click(within(ui.getByTestId(`sb-subjects-row-${subjectId}`)).getByRole("button"));
  await waitFor(() => assert.equal(ui.getByRole("heading", { level: 2 }).textContent, heading));
  return ui;
}
const statusText = (ui: Ui) => ui.getByTestId("sb-subject-status").textContent;

test("the name line reads like the mock-up; begin dates are born, formed or since and never an age", () => {
  assert.equal(nameLine({ kind: "person", name: "Summer", begin_date: "2004", names: [{ name: "Summer", match: true }, { name: "써머", match: true }, { name: "Lee Eunseo", match: true }, { name: "이은서", match: false }] }), "person · born 2004 · also known as 써머, Lee Eunseo, 이은서");
  assert.equal(nameLine({ kind: "group", name: "ODD YOUTH", begin_date: "2025", names: [{ name: "ODD YOUTH", match: true }] }), "group · formed 2025");
  assert.equal(nameLine({ kind: "brand", name: "Lune", begin_date: null, names: [{ name: "Lune", match: true }] }), "brand");
  assert.equal(nameLine({ kind: "other", name: "Festival", begin_date: "2019-08", names: [{ name: "Festival", match: true }] }), "other · since 2019-08");
});

test("the names editor: switches, Move up, Add name, Remove, kind and date; Save sends subject.define with expected_rev; Undo saves the previous names", async (t) => {
  const ui = await openSubject(t, summer, "Summer");
  assert.equal(ui.getByTestId("sb-subject-line").textContent, "· person · born 2004 · also known as 써머, Lee Eunseo, 이은서");
  const edit = ui.getByRole("button", { name: "Edit" });
  assert.equal(edit.getAttribute("data-agent-action-id"), "sb-subject-edit");
  fireEvent.click(edit);
  const names = within(ui.getByTestId("sb-subject-names"));
  assert.ok(names.getByText(/Use this name to find titles/, { selector: ".sb-muted" }), "the hint uses the kind-neutral switch name");
  const switches = names.getAllByRole("checkbox", { name: "Use this name to find titles" }) as HTMLInputElement[];
  assert.deepEqual(switches.map((box) => box.checked), [true, true, true, false]);
  assert.deepEqual(switches.map((box) => box.getAttribute("data-agent-action-id")), [0, 1, 2, 3].map((n) => `sb-subject-name-match.${n}`));
  const inputs = () => names.getAllByRole("textbox").filter((box) => box.getAttribute("aria-label")?.startsWith("Name ")) as HTMLInputElement[];
  assert.deepEqual(inputs().map((box) => [box.value, box.getAttribute("data-agent-action-id"), box.getAttribute("data-agent-input-kind")]), [
    ["Summer", "sb-subject-name-input.0", "text"], ["써머", "sb-subject-name-input.1", "text"], ["Lee Eunseo", "sb-subject-name-input.2", "text"], ["이은서", "sb-subject-name-input.3", "text"],
  ]);
  assert.equal((names.getAllByRole("button", { name: "Move up" })[0] as HTMLButtonElement).disabled, true, "the first name is already shown");
  fireEvent.click(switches[0]);
  fireEvent.click(names.getAllByRole("button", { name: "Move up" })[2]);
  fireEvent.click(names.getAllByRole("button", { name: "Remove" })[2]);
  fireEvent.click(names.getByRole("button", { name: "Add name" }));
  fireEvent.change(inputs()[3], { target: { value: " Eunseo  Lee " } });
  const kind = names.getByRole("combobox", { name: "Kind" });
  assert.equal(kind.getAttribute("data-agent-action-id"), "sb-subject-kind");
  const begin = names.getByRole("textbox", { name: "Born" });
  assert.equal(begin.getAttribute("data-agent-action-id"), "sb-subject-begin");
  fireEvent.change(begin, { target: { value: "2004-02" } });
  assert.equal(names.getByRole("button", { name: "Cancel" }).getAttribute("data-agent-action-id"), "sb-subject-names-cancel");
  assert.deepEqual(undeclaredControls(ui.getByTestId("sb-subject-names")), []);
  const save = names.getByRole("button", { name: "Save" });
  assert.equal(save.getAttribute("data-agent-action-id"), "sb-subject-save");
  fireEvent.click(save);
  await waitFor(() => assert.match(statusText(ui) ?? "", /^Saved Summer\./));
  // MT-04: a names change of a group member answers the book update it started (define's sync_run_id); it is followed.
  const defineSync = fake.open.lastSync;
  assert.ok(defineSync, "define answered a sync_run_id");
  await waitFor(() => assert.ok(fake.of("sourcebook.run.status").some((call) => call.input.run_id === defineSync), "define's sync_run_id is polled"));
  await waitFor(() => assert.equal(statusText(ui), "Saved Summer. Undo"), { timeout: 3000 });
  const [saved] = fake.of("sourcebook.subject.define");
  assert.deepEqual(saved.input, {
    subject_id: summer, kind: "person", begin_date: "2004-02", expected_rev: 1, confirm_duplicate: false,
    names: [{ name: "Summer", match: false }, { name: "Lee Eunseo", match: true }, { name: "이은서", match: false }, { name: "Eunseo Lee", match: true }],
  });
  assert.match(saved.operationId ?? "", UUID);
  await waitFor(() => assert.equal(ui.getByTestId("sb-subject-line").textContent, "· person · born 2004-02 · also known as Lee Eunseo, 이은서, Eunseo Lee"));

  const undo = within(ui.getByTestId("sb-subject-status")).getByRole("button", { name: "Undo" });
  assert.equal(undo.getAttribute("data-agent-action-id"), "sb-subject-undo");
  assert.equal(undo.getAttribute("data-agent-effect-class"), "reversible_state_change");
  fireEvent.click(undo);
  await waitFor(() => assert.match(statusText(ui) ?? "", /^Undone\./));
  await waitFor(() => assert.equal(statusText(ui), "Undone."), { timeout: 3000 });
  assert.deepEqual(fake.of("sourcebook.subject.define").at(-1)!.input, {
    subject_id: summer, kind: "person", begin_date: "2004", expected_rev: 2, confirm_duplicate: false,
    names: [{ name: "Summer", match: true }, { name: "써머", match: true }, { name: "Lee Eunseo", match: true }, { name: "이은서", match: false }],
  });
  await waitFor(() => assert.equal(ui.getByTestId("sb-subject-line").textContent, "· person · born 2004 · also known as 써머, Lee Eunseo, 이은서"));

  // A stale revision is refused by the store and shown; the editor keeps the typed names.
  fireEvent.click(ui.getByRole("button", { name: "Edit" }));
  fake.subjects.get(summer)!.rev += 5;
  fireEvent.change(within(ui.getByTestId("sb-subject-names")).getAllByRole("textbox")[0], { target: { value: "Summer!" } });
  fireEvent.click(within(ui.getByTestId("sb-subject-names")).getByRole("button", { name: "Save" }));
  await waitFor(() => assert.equal(within(ui.getByTestId("sb-subject-names")).getByRole("alert").textContent, "The subject changed elsewhere; reload it."));
  fireEvent.change(within(ui.getByTestId("sb-subject-names")).getByRole("textbox", { name: "Born" }), { target: { value: "June 2004" } });
  fireEvent.click(within(ui.getByTestId("sb-subject-names")).getByRole("button", { name: "Save" }));
  await waitFor(() => assert.match(within(ui.getByTestId("sb-subject-names")).getByRole("alert").textContent ?? "", /^The date is a year, a year and month or a full date/));
  fireEvent.click(within(ui.getByTestId("sb-subject-names")).getByRole("button", { name: "Cancel" }));
  assert.ok(ui.queryByTestId("sb-subject-names") === null);

  const other = fake.subject("other", ["Year-end Music Festival"]);
  cleanup();
  const page = await openSubject(t, other, "Year-end Music Festival");
  fireEvent.click(page.getByRole("button", { name: "Edit" }));
  assert.ok(within(page.getByTestId("sb-subject-names")).getByRole("textbox", { name: "Since" }), "the begin date of kind other is labelled Since");
});

test("members and groups: a person's Member of with + Add to a group… and ×; a group's Members with + Add member…; each change polls the book update it started and has Undo", async (t) => {
  const ui = await openSubject(t, summer, "Summer");
  const groups = within(ui.getByTestId("sb-subject-groups"));
  assert.match(ui.getByTestId("sb-subject-groups").textContent ?? "", /^Member of:ODD YOUTH×/);
  const add = groups.getByRole("combobox", { name: "Add to a group" }) as HTMLSelectElement;
  assert.equal(add.getAttribute("data-agent-action-id"), "sb-subject-group-add");
  assert.equal(add.getAttribute("data-agent-input-kind"), "select");
  assert.equal(add.getAttribute("data-agent-effect-class"), "reversible_state_change");
  assert.deepEqual([...add.options].map((option) => option.textContent), ["+ Add to a group…", "Odd Youth"], "groups she is not in yet");
  fireEvent.change(add, { target: { value: oddYouth } });
  await waitFor(() => assert.match(statusText(ui) ?? "", /^Added Summer to Odd Youth\./));
  assert.deepEqual(fake.of("sourcebook.member.set")[0].input, { group_id: oddYouth, person_id: summer, linked: true });
  assert.match(fake.of("sourcebook.member.set")[0].operationId ?? "", UUID);
  // sync_run_id is polled until the run ends; then the page reads again.
  await waitFor(() => assert.ok(fake.of("sourcebook.run.status").some((call) => call.input.run_id === fake.open.lastSync)));
  await waitFor(() => assert.match(ui.getByTestId("sb-subject-groups").textContent ?? "", /ODD YOUTH×Odd Youth×/));
  const remove = groups.getByRole("button", { name: "Remove Summer from ODD YOUTH" });
  assert.equal(remove.getAttribute("data-agent-action-id"), `sb-subject-group-remove.${group}`);
  fireEvent.click(remove);
  await waitFor(() => assert.match(statusText(ui) ?? "", /^Removed Summer from ODD YOUTH\./));
  assert.deepEqual(fake.of("sourcebook.member.set").at(-1)!.input, { group_id: group, person_id: summer, linked: false });
  assert.equal(fake.members.get(`${group}.${summer}`), false, "the link is detached, not deleted");
  fireEvent.click(within(ui.getByTestId("sb-subject-status")).getByRole("button", { name: "Undo" }));
  await waitFor(() => assert.equal(fake.members.get(`${group}.${summer}`), true));
  cleanup();

  const page = await openSubject(t, group, "ODD YOUTH");
  const members = within(page.getByTestId("sb-subject-members"));
  assert.match(page.getByTestId("sb-subject-members").textContent ?? "", /^Members:Summer×Hana×/);
  assert.ok(members.getByText("A video from the group’s sources enters a member’s book only when its title names that member."));
  const addMember = members.getByRole("combobox", { name: "Add member" }) as HTMLSelectElement;
  assert.equal(addMember.getAttribute("data-agent-action-id"), "sb-subject-member-add");
  assert.deepEqual([...addMember.options].map((option) => option.textContent), ["+ Add member…", "Mina"]);
  fireEvent.change(addMember, { target: { value: mina } });
  await waitFor(() => assert.match(statusText(page) ?? "", /^Added Mina to ODD YOUTH\./));
  assert.deepEqual(fake.of("sourcebook.member.set").at(-1)!.input, { group_id: group, person_id: mina, linked: true });
  await waitFor(() => assert.match(page.getByTestId("sb-subject-members").textContent ?? "", /Mina×/));
  assert.equal(members.getByRole("button", { name: "Remove Hana from ODD YOUTH" }).getAttribute("data-agent-action-id"), `sb-subject-member-remove.${hana}`);
  assert.deepEqual(undeclaredControls(page.getByTestId("sb-subject-page")), []);
});

test("the note on a subject: loaded from subject.get, saved through note.set with subject_id and expected_rev", async (t) => {
  const ui = await openSubject(t, summer, "Summer");
  const note = within(ui.getByTestId("sb-subject-note-box")).getByRole("textbox", { name: "Note on this subject" }) as HTMLTextAreaElement;
  await waitFor(() => assert.equal(note.value, "Main dancer."));
  assert.equal(note.getAttribute("data-agent-action-id"), "sb-subject-note");
  assert.equal(note.getAttribute("data-agent-input-kind"), "text");
  fireEvent.change(note, { target: { value: "Main dancer. Shorts are duplicates." } });
  fireEvent.click(within(ui.getByTestId("sb-subject-note-box")).getByRole("button", { name: "Save" }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-subject-note-state").textContent, "Saved"));
  const [set] = fake.of("sourcebook.note.set");
  assert.deepEqual(set.input, { subject_id: summer, text: "Main dancer. Shorts are duplicates.", expected_rev: 1 });
  assert.match(set.operationId ?? "", UUID);
  assert.equal(fake.notes.get(summer)?.text, "Main dancer. Shorts are duplicates.");
  assert.equal(fake.of("sourcebook.item.get").length, 0, "a subject note never reads an item");
});

test("the Sources table: Linked and Not found in your subscriptions, Everything from this source, Unlink with Undo; the book line; Update now runs book.sync, is off while it runs, and Cancel stops it", async (t) => {
  const ui = await openSubject(t, summer, "Summer");
  assert.equal(ui.getByTestId("sb-subject-book-line").textContent, "4 items·1 hidden from this book·4 without upload date·Updated 2 min agoUpdate now");
  fireEvent.click(await ui.findByRole("button", { name: "Manage sources" }));
  const table = await ui.findByTestId("sb-subject-sources");
  assert.deepEqual([...table.querySelectorAll("thead th")].map((th) => th.textContent), ["Source", "Service", "Subscriptions", "In book", "Not downloaded yet", "Last checked", "State", "Actions"]);
  const row = (key: string) => [...ui.getByTestId(`sb-subject-source-${key}`).querySelectorAll("td")].map((cell) => cell.textContent);
  assert.deepEqual(row(fancam).slice(0, 7), ["Odd Youth's Summer fancamyoutube:@oddyouthsummer/videos", "YouTube", "1", "3", "2", "30 Nov 2026, 14:05", "Linked"]);
  assert.deepEqual(row(gone).slice(0, 7), ["summer.fan.picsinstagram:summer.fan.pics", "Instagram", "0", "1", "–", "–", "Not found in your subscriptions"]);
  assert.equal(ui.getByTestId(`sb-subject-source-${gone}`).className, "sb-row-warn");
  const view = within(ui.getByTestId(`sb-subject-source-${fancam}`)).getByRole("button", { name: "Everything from this source" });
  assert.equal(view.getAttribute("data-agent-action-id"), `sb-subject-source-view.${fancam}`);
  assert.equal(view.getAttribute("data-agent-effect-class"), "read_only");

  const unlink = within(ui.getByTestId(`sb-subject-source-${gone}`)).getByRole("button", { name: "Unlink" });
  assert.equal(unlink.getAttribute("data-agent-action-id"), `sb-subject-unlink.${gone}`);
  fireEvent.click(unlink);
  await waitFor(() => assert.match(statusText(ui) ?? "", /^Unlinked summer\.fan\.pics\./));
  assert.deepEqual(fake.of("sourcebook.source.link")[0].input, { subject_id: summer, profile_links: [{ service: "instagram", profile_link: "instagram:summer.fan.pics" }], linked: false });
  await waitFor(() => assert.ok(ui.queryByTestId(`sb-subject-source-${gone}`) === null, "the unlinked source left the table"));
  assert.equal(fake.links.get(`${summer}.${gone}`), false, "the link is detached, not deleted");
  fireEvent.click(within(ui.getByTestId("sb-subject-status")).getByRole("button", { name: "Undo" }));
  await waitFor(() => assert.ok(ui.getByTestId(`sb-subject-source-${gone}`)));
  assert.deepEqual(fake.of("sourcebook.source.link").at(-1)!.input.linked, true);

  fireEvent.click(ui.getByRole("button", { name: "View subject" }));
  await ui.findByRole("button", { name: "Update now" });
  fake.open.runningReads = 1000;
  const sync = ui.getByRole("button", { name: "Update now" });
  assert.equal(sync.getAttribute("data-agent-action-id"), "sb-subject-sync");
  assert.equal(sync.getAttribute("data-agent-effect-class"), "reversible_state_change");
  await waitFor(() => assert.equal((ui.getByRole("button", { name: "Update now" }) as HTMLButtonElement).disabled, false));
  fireEvent.click(ui.getByRole("button", { name: "Update now" }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-subject-book-line").querySelector("[data-testid='sb-book-update']")?.getAttribute("data-update-state"), "running"));
  const [started] = fake.of("sourcebook.book.sync");
  assert.deepEqual(started.input, { subject_id: summer });
  assert.match(started.operationId ?? "", UUID);
  assert.equal((ui.getByRole("button", { name: "Update now" }) as HTMLButtonElement).disabled, true, "Update now is off while an update runs");
  assert.match(ui.getByTestId("sb-subject-book-line").textContent ?? "", /Updating this book…/);
  const cancel = within(ui.getByTestId("sb-subject-book-line")).getByRole("button", { name: "Cancel" });
  assert.equal(cancel.getAttribute("data-agent-action-id"), "sb-book-update-cancel");
  assert.equal(cancel.getAttribute("data-agent-effect-class"), "read_only");
  fireEvent.click(cancel);
  await waitFor(() => assert.deepEqual(fake.of("sourcebook.run.cancel").at(-1)!.input, { run_id: started.operationId }));
  await waitFor(() => assert.match(ui.getByTestId("sb-subject-book-line").textContent ?? "", /Update stopped; what was written stays\./), { timeout: 3000 });
  assert.equal((ui.getByRole("button", { name: "Update now" }) as HTMLButtonElement).disabled, false);

  fake.open.runningReads = 1;
  fake.subjectFailures["sourcebook.book.sync"] = [{ code: "BUSY", message: "Another run is running (book_sync 5f2e); try again when it ends." }];
  fireEvent.click(ui.getByRole("button", { name: "Update now" }));
  await waitFor(() => assert.match(ui.getByTestId("sb-subject-book-line").textContent ?? "", /Another run is running \(book_sync 5f2e\)/));
  fireEvent.click(ui.getByRole("button", { name: "Update now" }));
  await waitFor(() => assert.match(ui.getByTestId("sb-subject-book-line").textContent ?? "", /Book updated: nothing new\./), { timeout: 3000 });

  const openBook = ui.getByRole("button", { name: "Open book" });
  assert.equal(openBook.getAttribute("data-agent-action-id"), "sb-subject-open-book");
  fireEvent.click(openBook);
  await waitFor(() => assert.equal(ui.getByRole("tab", { name: "Gallery" }).getAttribute("aria-selected"), "true"));
  await waitFor(() => assert.equal(fake.of("sourcebook.gallery.page").at(-1)!.input.subject_id, summer));
});

test("an update the backend started when the page opened is followed: the book line shows it and the page reads again when it ends", async (t) => {
  fake.open.syncOnGet = true;
  const ui = await openSubject(t, summer, "Summer");
  await waitFor(() => assert.ok(fake.of("sourcebook.run.status").some((call) => call.input.run_id === fake.open.lastSync)));
  const reads = fake.of("sourcebook.subject.get").length;
  await waitFor(() => assert.ok(fake.of("sourcebook.subject.get").length > reads, "the page read again after the update"), { timeout: 3000 });
  fake.open.syncOnGet = false;
  assert.equal(fake.of("sourcebook.book.sync").length, 0, "opening a page never starts book.sync itself");
});

test("Delete… asks once with the kind-neutral sentence, runs subject.retire, and Undo brings the subject back; Merge into… lists same-kind subjects only", async (t) => {
  const ui = await openSubject(t, summer, "Summer");
  const remove = ui.getByRole("button", { name: "Delete…" });
  assert.equal(remove.getAttribute("data-agent-action-id"), "sb-subject-delete");
  fireEvent.click(remove);
  const ask = within(ui.getByTestId("sb-subject-delete-ask"));
  assert.equal(ui.getByTestId("sb-subject-delete-ask").textContent, "Delete Summer? Its book goes; its items stay in the library and in other books.DeleteCancel");
  assert.equal(ask.getByRole("button", { name: "Cancel" }).getAttribute("data-agent-action-id"), `sb-subject-delete-cancel.${summer}`);
  fireEvent.click(ask.getByRole("button", { name: "Cancel" }));
  assert.ok(ui.queryByTestId("sb-subject-delete-ask") === null);
  assert.equal(fake.of("sourcebook.subject.retire").length, 0);
  fireEvent.click(ui.getByRole("button", { name: "Delete…" }));
  const confirmButton = within(ui.getByTestId("sb-subject-delete-ask")).getByRole("button", { name: "Delete" });
  assert.equal(confirmButton.getAttribute("data-agent-action-id"), "sb-subject-delete-confirm");
  fireEvent.click(confirmButton);
  await waitFor(() => assert.equal(statusText(ui), "Deleted Summer (ODD YOUTH). Undo"), { timeout: 3000 });
  const [retire] = fake.of("sourcebook.subject.retire");
  assert.deepEqual(retire.input, { subject_id: summer, into_subject_id: null });
  assert.match(retire.operationId ?? "", UUID);
  assert.equal(fake.subjects.get(summer)!.state, "deleted");
  assert.ok(ui.getByTestId("sb-subject-retired"));
  fireEvent.click(within(ui.getByTestId("sb-subject-status")).getByRole("button", { name: "Undo" }));
  await waitFor(() => assert.equal(statusText(ui), "Undone."), { timeout: 3000 });
  assert.deepEqual(fake.of("sourcebook.bulk.undo").at(-1)!.input, { run_id: retire.operationId });
  assert.equal(fake.subjects.get(summer)!.state, "active");
  await waitFor(() => assert.equal(ui.getByRole("heading", { level: 2 }).textContent, "Summer"));
  cleanup();

  const page = await openSubject(t, oddYouth, "Odd Youth");
  fireEvent.click(page.getByRole("button", { name: "Merge into…" }));
  const merge = within(page.getByTestId("sb-subject-merge-ask"));
  const target = merge.getByRole("combobox", { name: "Merge Odd Youth into" }) as HTMLSelectElement;
  assert.equal(target.getAttribute("data-agent-action-id"), `sb-subject-merge-target.${oddYouth}`);
  assert.deepEqual([...target.options].map((option) => option.textContent), ["Choose a group", "ODD YOUTH"], "only the other group, already chosen");
  assert.equal(target.value, group);
  assert.equal(merge.getByRole("button", { name: "Cancel" }).getAttribute("data-agent-action-id"), `sb-subject-merge-cancel.${oddYouth}`);
  assert.ok(merge.getByText("Its names, sources, members and the items you added to or hid from its book move there; Odd Youth is marked merged. Undo brings both back."));
  const go = merge.getByRole("button", { name: "Merge" });
  assert.equal(go.getAttribute("data-agent-action-id"), "sb-subject-merge-confirm");
  fireEvent.click(go);
  await waitFor(() => assert.equal(statusText(page), "Merged Odd Youth into ODD YOUTH. Undo"), { timeout: 3000 });
  assert.deepEqual(fake.of("sourcebook.subject.retire").at(-1)!.input, { subject_id: oddYouth, into_subject_id: group });
  assert.equal(fake.subjects.get(oddYouth)!.state, "merged");
  assert.ok(fake.subjects.get(group)!.names.some((n) => n.name === "Odd Youth") === false, "same fold: the name is not added twice");
  fireEvent.click(within(page.getByTestId("sb-subject-status")).getByRole("button", { name: "Undo" }));
  await waitFor(() => assert.equal(fake.subjects.get(oddYouth)!.state, "active"), { timeout: 3000 });

  // A refused merge shows its sentence and writes nothing.
  fake.subjectFailures["sourcebook.subject.retire"] = [{ code: "TOO_LARGE", message: "The merged subject would have more than 32 names." }];
  await waitFor(() => assert.equal((page.getByRole("button", { name: "Merge into…" }) as HTMLButtonElement).disabled, false));
  fireEvent.click(page.getByRole("button", { name: "Merge into…" }));
  fireEvent.click(within(page.getByTestId("sb-subject-merge-ask")).getByRole("button", { name: "Merge" }));
  await waitFor(() => assert.equal(statusText(page), "The merged subject would have more than 32 names."));
  assert.equal(page.getByTestId("sb-subject-status").getAttribute("data-error-code"), "TOO_LARGE");
});
