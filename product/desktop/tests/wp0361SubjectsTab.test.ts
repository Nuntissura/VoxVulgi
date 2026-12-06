import assert from "node:assert/strict";
import test, { afterEach, beforeEach } from "node:test";
import { createElement } from "react";
import { UUID, installTauri, setupDom, undeclaredControls } from "./wp0360FakeSourcebook.ts";
import { createSubjectsFake } from "./wp0361FakeSubjects.ts";

// WP-0361 MT-05: the Subjects tab (VV-0361-POLICY-002, 019; VV-0361-TD-036, TD-037, TD-047; mock-up states
// subjects and subject-new): the list, the filter, New subject… with the same-name question, and a row opening its
// page inside the tab, against a fake of interface.commands.
const dom = setupDom();
const fake = createSubjectsFake();
installTauri(dom, fake);

const { cleanup, fireEvent, render, waitFor, within } = await import("@testing-library/react");
const { hydrateUiPreferences } = await import("../src/lib/persist.ts");
await hydrateUiPreferences();
const { SourcebookPage } = await import("../src/features/sourcebook/SourcebookPage.tsx");

let group = "";
let summer = "";
let hana = "";
let lune = "";
let festival = "";
beforeEach(() => {
  fake.reset();
  group = fake.subject("group", ["ODD YOUTH", "오드유스"], { begin: "2025" });
  summer = fake.subject("person", ["Summer", "써머", "Lee Eunseo"], { groups: [group], begin: "2004" });
  hana = fake.subject("person", ["Hana"], { groups: [group] });
  lune = fake.subject("brand", ["Maison Lune"]);
  festival = fake.subject("other", ["Year-end Music Festival"]);
  const fancam = fake.source("youtube", "youtube:@oddyouthsummer/videos", "Odd Youth's Summer fancam", ["item-000", "item-001", "item-002"]);
  fake.link(summer, fancam);
  fake.book(summer, ["item-000", "item-001", "item-002"], { source: fancam });
  fake.book(lune, ["item-010"], { added: true });
});
afterEach(cleanup);

type Ui = Awaited<ReturnType<typeof renderSubjects>>;
async function renderSubjects(t: { mock: { getter: (object: object, name: string, get: () => number) => unknown } }) {
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 600);
  t.mock.getter(dom.window.Element.prototype, "clientWidth", () => 900);
  const ui = render(createElement(SourcebookPage, { visible: true }));
  fireEvent.click(ui.getByRole("tab", { name: "Gallery" })); // WP-0362: the page opens on Calendar
  await ui.findByRole("button", { name: /^Open picture 1: Stage photo 1\b/ });
  fireEvent.click(ui.getByRole("tab", { name: "Subjects" }));
  await ui.findByTestId("sb-subjects-tab");
  await waitFor(() => assert.equal(ui.getByTestId("sb-subjects-count").textContent, "5 subjects"));
  return ui;
}
const rowNames = (ui: Ui) => [...ui.getByTestId("sb-subjects-table").querySelectorAll("tbody .sb-rowbtn")].map((button) => button.textContent);

test("the page opens on Gallery; the Subjects tab lists every kind with groups, members, sources and book counts, persons with their groups", async (t) => {
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 600);
  t.mock.getter(dom.window.Element.prototype, "clientWidth", () => 900);
  const first = render(createElement(SourcebookPage, { visible: true }));
  assert.equal(first.getByRole("tab", { name: "Calendar" }).getAttribute("aria-selected"), "true"); // WP-0362: the page opens on Calendar
  fireEvent.click(first.getByRole("tab", { name: "Gallery" })); // WP-0362: the page opens on Calendar
  await first.findByRole("button", { name: /^Open picture 1: Stage photo 1\b/ });
  assert.deepEqual(first.getAllByRole("tab").map((tab) => [tab.textContent, tab.getAttribute("aria-selected"), tab.getAttribute("data-agent-action-id"), tab.getAttribute("data-agent-effect-class")]), [
    ["Calendar", "false", "sb-tab-calendar", "read_only"],
    ["Gallery", "true", "sb-tab-gallery", "read_only"],
    ["Subjects", "false", "sb-tab-subjects", "read_only"],
    ["Brought in", "false", "sb-tab-brought-in", "read_only"],
  ]);
  first.unmount();

  const ui = await renderSubjects(t);
  assert.equal(ui.getByRole("tab", { name: "Subjects" }).getAttribute("aria-selected"), "true");
  assert.equal(ui.getByRole("button", { name: "Help for this tab" }).getAttribute("data-agent-action-id"), "sb-help-subjects");
  assert.deepEqual(rowNames(ui), ["Hana (ODD YOUTH)", "Maison Lune", "ODD YOUTH", "Summer (ODD YOUTH)", "Year-end Music Festival"], "persons show their groups; byte order of the fold");
  const cells = (id: string) => [...ui.getByTestId(`sb-subjects-row-${id}`).querySelectorAll("td")].map((cell) => cell.textContent);
  assert.deepEqual(cells(summer), ["Summer (ODD YOUTH)", "Person", "ODD YOUTH", "1", "3"]);
  assert.deepEqual(cells(group), ["ODD YOUTH", "Group", "Summer, Hana", "0", "0"]);
  assert.deepEqual(cells(lune), ["Maison Lune", "Brand", "–", "0", "1"]);
  assert.deepEqual(cells(festival), ["Year-end Music Festival", "Other", "–", "0", "0"]);
  assert.deepEqual([...ui.getByTestId("sb-subjects-table").querySelectorAll("thead th")].map((th) => th.textContent), ["Name", "Kind", "Groups or Members", "Sources", "Items in book"]);
  const row = within(ui.getByTestId(`sb-subjects-row-${summer}`)).getByRole("button");
  assert.equal(row.getAttribute("data-agent-action-id"), `sb-subjects-row.${summer}`);
  assert.equal(row.getAttribute("data-agent-effect-class"), "read_only");
  assert.deepEqual(fake.of("sourcebook.subjects.list")[0].input, { include_retired: false, with_counts: true, query: null });
  assert.deepEqual(undeclaredControls(ui.getByTestId("sb-subjects-tab")), []);
  assert.ok(ui.container.querySelector("[class*='card']") === null);

  const filter = ui.getByRole("searchbox", { name: "Filter subjects" });
  assert.equal(filter.getAttribute("data-agent-action-id"), "sb-subjects-filter");
  assert.equal(filter.getAttribute("data-agent-input-kind"), "text");
  fireEvent.change(filter, { target: { value: "써머" } });
  assert.deepEqual(rowNames(ui), ["Summer (ODD YOUTH)"], "the filter matches every name, not only the first");
  assert.equal(ui.getByTestId("sb-subjects-count").textContent, "1 of 5 subjects");
  fireEvent.change(filter, { target: { value: "odd" } });
  assert.deepEqual(rowNames(ui), ["Hana (ODD YOUTH)", "ODD YOUTH", "Summer (ODD YOUTH)"]);
  fireEvent.change(filter, { target: { value: "nobody" } });
  assert.ok(ui.getByText("Nothing matches."));
});

test("New subject… makes a subject with an operation id; a held name asks 'Make another?' and saves only with confirm_duplicate; the new subject's page opens", async (t) => {
  const ui = await renderSubjects(t);
  const make = ui.getByRole("button", { name: "New subject…" });
  assert.equal(make.getAttribute("data-agent-action-id"), "sb-subjects-new");
  assert.equal(make.getAttribute("data-agent-effect-class"), "reversible_state_change");
  fireEvent.click(make);
  const row = within(ui.getByTestId("sb-subjects-new-row"));
  const name = row.getByRole("textbox", { name: "Name of the new subject" });
  const kind = row.getByRole("combobox", { name: "Kind of the new subject" }) as HTMLSelectElement;
  assert.equal(name.getAttribute("data-agent-action-id"), "sb-subject-new-name");
  assert.equal(kind.getAttribute("data-agent-action-id"), "sb-subject-new-kind");
  assert.equal(kind.getAttribute("data-agent-input-kind"), "select");
  assert.deepEqual([...kind.options].map((option) => option.textContent), ["Person", "Group", "Brand", "Other"]);
  assert.equal(row.getByRole("button", { name: "Cancel" }).getAttribute("data-agent-action-id"), "sb-subject-new-cancel");
  assert.deepEqual(undeclaredControls(ui.getByTestId("sb-subjects-new-row")), []);

  fireEvent.click(row.getByRole("button", { name: "Save" }));
  await waitFor(() => assert.equal(row.getByRole("alert").textContent, "Type a name."));
  assert.equal(fake.of("sourcebook.subject.define").length, 0, "nothing is sent without a name");

  fireEvent.change(name, { target: { value: "  Summer " } });
  fireEvent.click(row.getByRole("button", { name: "Save" }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-subjects-similar").textContent, "A person named Summer exists (ODD YOUTH). Make another?"));
  const [ask] = fake.of("sourcebook.subject.define");
  assert.deepEqual(ask.input, { subject_id: null, kind: "person", names: [{ name: "Summer", match: true }], begin_date: null, expected_rev: 0, confirm_duplicate: false });
  assert.match(ask.operationId ?? "", UUID);
  const again = row.getByRole("button", { name: "Make another" });
  assert.equal(again.getAttribute("data-agent-action-id"), "sb-subjects-new-save");
  fireEvent.click(again);
  await ui.findByTestId("sb-subject-page");
  const made = fake.of("sourcebook.subject.define").at(-1)!;
  assert.equal(made.input.confirm_duplicate, true);
  assert.notEqual(made.operationId, ask.operationId, "a new save has a new operation id");
  const created = [...fake.subjects.values()].filter((subject) => subject.names[0].name === "Summer");
  assert.equal(created.length, 2);
  await waitFor(() => assert.equal(ui.getByTestId("sb-subject-page").getAttribute("data-subject-id"), created[1].subject_id));
  await waitFor(() => assert.equal(ui.getByRole("heading", { level: 2 }).textContent, "Summer"));

  fireEvent.click(ui.getByRole("button", { name: "← Subjects" }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-subjects-count").textContent, "6 subjects"));
  fireEvent.click(ui.getByRole("button", { name: "New subject…" }));
  fireEvent.change(ui.getByRole("textbox", { name: "Name of the new subject" }), { target: { value: "Maison Lune" } });
  fireEvent.change(ui.getByRole("combobox", { name: "Kind of the new subject" }), { target: { value: "group" } });
  fireEvent.click(within(ui.getByTestId("sb-subjects-new-row")).getByRole("button", { name: "Cancel" }));
  assert.ok(ui.queryByTestId("sb-subjects-new-row") === null);
});

test("a row opens the subject's page inside the tab (no dialog); ← Subjects returns to the list", async (t) => {
  const ui = await renderSubjects(t);
  fireEvent.click(within(ui.getByTestId(`sb-subjects-row-${hana}`)).getByRole("button"));
  await ui.findByTestId("sb-subject-page");
  await waitFor(() => assert.equal(ui.getByRole("heading", { level: 2 }).textContent, "Hana"));
  assert.deepEqual(fake.of("sourcebook.subject.get").at(-1)!.input, { subject_id: hana });
  assert.ok(ui.queryByRole("dialog") === null, "no modal");
  const back = ui.getByRole("button", { name: "← Subjects" });
  assert.equal(back.getAttribute("data-agent-action-id"), "sb-subject-back");
  fireEvent.click(back);
  await ui.findByTestId("sb-subjects-table");
  // A click anywhere on the row opens it too.
  fireEvent.click(ui.getByTestId(`sb-subjects-row-${lune}`).querySelectorAll("td")[1]);
  await waitFor(() => assert.equal(ui.getByRole("heading", { level: 2 }).textContent, "Maison Lune"));
  fireEvent.click(ui.getByRole("tab", { name: "Gallery" }));
  await ui.findByRole("button", { name: /^Open picture 1:/ });
  fireEvent.click(ui.getByRole("tab", { name: "Subjects" }));
  await waitFor(() => assert.equal(ui.getByRole("heading", { level: 2 }).textContent, "Maison Lune"), { timeout: 2000 });
});
