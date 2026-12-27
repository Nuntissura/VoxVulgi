import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import test, { afterEach, beforeEach, type TestContext } from "node:test";
import { fileURLToPath } from "node:url";
import { createElement } from "react";
import { UUID, installTauri, setupDom, undeclaredControls, type Fake } from "./wp0360FakeSourcebook.ts";
import { createSourcesFake } from "./wp0373FakeSources.ts";

// WP-0373 MT-01 subject page (VV-0373-POLICY-002 to 005), against the backend's final shapes (wp0373FakeSources.ts): "Add a
// source…" opens and closes its form row; each kind sends the input of sourcebook.source.add with an operation id; the three
// outcomes of a save (Added., Already listed., an account VoxVulgi already knows); a refusal shows the backend's sentence and
// keeps what was typed; the other-sources list shows the link without its prefix, who added a source, the group it comes
// through, out of reach and the note; Unlink on the subject's own rows with an Undo that puts the row back as it was, none on
// a group's; every listing (sourcebook.subject.get returns none) is in that list and never in the Sources table or the
// out-of-reach block. Node 24.
const dom = setupDom();
const fake = createSourcesFake();
installTauri(dom, fake as unknown as Fake);
Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: class { observe() {} unobserve() {} disconnect() {} } });

const { cleanup, fireEvent, render, waitFor, within } = await import("@testing-library/react");
const { hydrateUiPreferences } = await import("../src/lib/persist.ts");
await hydrateUiPreferences();
const { SourcebookPage } = await import("../src/features/sourcebook/SourcebookPage.tsx");
const { resetCalendarSession } = await import("../src/features/sourcebook/CalendarTab.tsx");
const { AGENT_ACTION_ID_PATTERN, SB_IDS } = await import("../src/features/sourcebook/galleryModel.ts");
const { ADD_WORDS, MAX_LIST_PAGES, listedCount, sourcesCellText, addOutcome, knownText, listSubjectSources, readdInput, shownLabel, shownLink, sourceByText, sourceKindText, sourceTitle, splitSources, throughText, unlinkEntry } =
  await import("../src/features/sourcebook/sourcesApi.ts");

const desktop = fileURLToPath(new URL("..", import.meta.url));
const sourcebook = (name: string) => readFileSync(join(desktop, "src", "features", "sourcebook", name), "utf8");

let summer = "";
let group = "";
let fancam = "";
beforeEach(() => {
  fake.reset();
  resetCalendarSession();
  group = fake.subject("group", ["ODD YOUTH"]);
  summer = fake.subject("person", ["Summer"], { groups: [group] });
  fancam = fake.source("youtube", "youtube:@oddyouthsummer/videos", "Odd Youth's Summer fancam", [], 1);
  fake.link(summer, fancam);
});
afterEach(() => cleanup());

/** The hidden window's size; once a test. */
function sized(t: TestContext) {
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 600);
  t.mock.getter(dom.window.Element.prototype, "clientWidth", () => 800);
  t.mock.method(console, "log", () => undefined);
}
/** Opens Summer's page; with `table`, waits for her Sources table and the first read of her sources. */
async function openPage(table = true) {
  const reads = fake.of("sourcebook.sources.list").length;
  const ui = render(createElement(SourcebookPage, { visible: true }));
  fireEvent.click(ui.getByRole("tab", { name: "Subjects" }));
  await waitFor(() => assert.ok(ui.queryByTestId(`sb-subjects-row-${summer}`) !== null));
  fireEvent.click(within(ui.getByTestId(`sb-subjects-row-${summer}`)).getByRole("button"));
  await waitFor(() => assert.ok(ui.queryByTestId("sb-subject-page")?.getAttribute("data-subject-id") === summer));
  fireEvent.click(await ui.findByRole("button", { name: "Manage sources" }));
  if (table) await waitFor(() => assert.ok(ui.queryByTestId("sb-subject-sources") !== null));
  await waitFor(() => assert.ok(fake.of("sourcebook.sources.list").length > reads));
  return ui;
}
async function openSubject(t: TestContext) {
  sized(t);
  return openPage();
}
type Ui = Awaited<ReturnType<typeof openSubject>>;
const byId = (root: ParentNode, id: string) => root.querySelector<HTMLElement>(`[data-agent-action-id="${id}"]`);
const form = (ui: Ui) => ui.queryByTestId("sb-source-add-form");
const field = <T extends HTMLElement>(ui: Ui, id: string) => byId(form(ui)!, id) as T;
const otherRows = (ui: Ui) => [...(ui.queryByTestId("sb-other-sources")?.querySelectorAll("li[data-source-key]") ?? [])].map((li) => [...li.children].map((child) => child.textContent));
/** The rows a group brings, under "Through groups (M)". */
const groupRows = (ui: Ui) => [...(ui.queryByTestId("sb-group-sources")?.querySelectorAll("li[data-source-key]") ?? [])].map((li) => [...li.children].map((child) => child.textContent));
const status = (ui: Ui) => ui.queryByTestId("sb-subject-status")?.textContent ?? null;
const typed = (ui: Ui) => [field<HTMLSelectElement>(ui, "sb-source-add-kind").value, field<HTMLInputElement>(ui, "sb-source-add-link").value, field<HTMLInputElement>(ui, "sb-source-add-note").value];
const tableKeys = (ui: Ui) => [...ui.getByTestId("sb-subject-sources").querySelectorAll("tbody tr")].map((row) => row.getAttribute("data-testid"));
function openForm(ui: Ui) {
  fireEvent.click(byId(ui.container, "sb-source-add-open")!);
  assert.ok(form(ui) !== null);
}
function type(ui: Ui, kind: string, link: string, note = "") {
  fireEvent.change(field(ui, "sb-source-add-kind"), { target: { value: kind } });
  fireEvent.change(field(ui, "sb-source-add-link"), { target: { value: link } });
  fireEvent.change(field(ui, "sb-source-add-note"), { target: { value: note } });
}
const add = (ui: Ui) => fireEvent.click(field(ui, "sb-source-add-save"));

test("Add a source… sits next to Link a subscription…, opens a form row in the page and closes it; every control is declared", async (t) => {
  const ui = await openSubject(t);
  const head = ui.container.querySelector(".sb-sourcehead")!;
  assert.deepEqual([...head.querySelectorAll("button")].map((button) => [button.textContent, button.getAttribute("data-agent-action-id"), button.getAttribute("data-agent-effect-class")]), [
    ["Link a subscription…", "sb-subject-link-open", "read_only"], ["Add a source…", "sb-source-add-open", "read_only"],
    ["Sources and leads", "sb-dig-toggle", "read_only"],
  ]);
  const open = byId(ui.container, "sb-source-add-open")!;
  assert.equal(open.getAttribute("aria-expanded"), "false");
  assert.ok(form(ui) === null, "closed at first");
  fireEvent.click(open);
  assert.equal(open.getAttribute("aria-expanded"), "true");
  const row = form(ui)!;
  assert.deepEqual([row.tagName, row.getAttribute("role"), row.getAttribute("aria-label")], ["DIV", "group", "Add a source"]);
  assert.ok(row.closest(".sb-subject-page") !== null && ui.queryByRole("dialog") === null, "a row in the page, not a dialog");
  assert.ok(row.previousElementSibling === head, "directly under the Sources head");
  assert.deepEqual([...row.querySelectorAll("label")].map((label) => label.textContent), ["Kind", "Link", "Note"]);
  const kind = field<HTMLSelectElement>(ui, "sb-source-add-kind");
  assert.deepEqual([...kind.options].map((option) => [option.value, option.textContent]), [["account", "Account"], ["site", "Site"], ["page", "Page"], ["video", "Video"]]);
  assert.deepEqual([kind.value, kind.getAttribute("data-agent-effect-class"), kind.getAttribute("data-agent-input-kind")], ["account", "read_only", "select"]);
  const link = field<HTMLInputElement>(ui, "sb-source-add-link");
  assert.deepEqual([link.type, link.getAttribute("data-agent-effect-class"), link.getAttribute("data-agent-input-kind"), link.getAttribute("placeholder")], ["text", "read_only", "text", "https://…"]);
  const note = field<HTMLInputElement>(ui, "sb-source-add-note");
  assert.deepEqual([note.type, note.getAttribute("data-agent-effect-class"), note.getAttribute("data-agent-input-kind"), note.maxLength, note.getAttribute("placeholder")], ["text", "read_only", "text", 500, "optional"]);
  const save = field<HTMLButtonElement>(ui, "sb-source-add-save");
  assert.deepEqual([save.textContent, save.getAttribute("data-agent-effect-class"), save.disabled], ["Add", "reversible_state_change", true], "Add is off without a link");
  const cancel = field<HTMLButtonElement>(ui, "sb-source-add-cancel");
  assert.deepEqual([cancel.textContent, cancel.getAttribute("data-agent-effect-class")], ["Cancel", "read_only"]);
  assert.ok(within(row).getByText("Adding lists the link. Nothing is downloaded or requested."));
  assert.deepEqual(undeclaredControls(row), []);
  assert.deepEqual(undeclaredControls(ui.getByTestId("sb-subject-page")), [], "the whole page stays declared");
  const ids = [...ui.getByTestId("sb-subject-page").querySelectorAll("[data-agent-action-id]")].map((element) => element.getAttribute("data-agent-action-id"));
  assert.equal(new Set(ids).size, ids.length, "no id repeats on the screen");
  // Cancel closes and drops what was typed; the button closes it too.
  type(ui, "site", "https://kpopping.com/", "fan site");
  fireEvent.click(cancel);
  assert.ok(form(ui) === null);
  assert.equal(open.getAttribute("aria-expanded"), "false");
  fireEvent.click(open);
  assert.deepEqual([field<HTMLSelectElement>(ui, "sb-source-add-kind").value, field<HTMLInputElement>(ui, "sb-source-add-link").value, field<HTMLInputElement>(ui, "sb-source-add-note").value], ["account", "", ""]);
  fireEvent.click(open);
  assert.ok(form(ui) === null, "the button closes the open form");
  assert.equal(fake.of("sourcebook.source.add").length, 0, "nothing was saved");
});

test("each kind sends the input of sourcebook.source.add with one operation id; the note goes only when one was typed", async (t) => {
  const ui = await openSubject(t);
  openForm(ui);
  const cases: Array<[string, string, string, Record<string, unknown>]> = [
    ["account", " https://www.youtube.com/@oddyouth_official ", "", { subject_id: summer, link: "https://www.youtube.com/@oddyouth_official", kind: "account" }],
    ["site", "https://kpopping.com/", "fan site", { subject_id: summer, link: "https://kpopping.com/", kind: "site", note: "fan site" }],
    ["page", "https://kpopping.com/profiles/idol/Summer", "  ", { subject_id: summer, link: "https://kpopping.com/profiles/idol/Summer", kind: "page" }],
    ["video", "https://www.youtube.com/watch?v=abc123", "her fancam, 4K", { subject_id: summer, link: "https://www.youtube.com/watch?v=abc123", kind: "video", note: "her fancam, 4K" }],
  ];
  for (const [kind, link, note, input] of cases) {
    const before = fake.of("sourcebook.source.add").length;
    type(ui, kind, link, note);
    add(ui);
    await waitFor(() => assert.equal(fake.of("sourcebook.source.add").length, before + 1));
    const call = fake.of("sourcebook.source.add").at(-1)!;
    assert.deepEqual(call.input, input, kind);
    assert.match(call.operationId ?? "", UUID);
    await waitFor(() => assert.equal(ui.queryByTestId("sb-source-add-done")?.textContent, "Added."));
  }
  const ids = fake.of("sourcebook.source.add").map((call) => call.operationId);
  assert.equal(new Set(ids).size, 4, "a new operation id for every save");
  // Enter in the Link field saves too.
  fireEvent.change(field(ui, "sb-source-add-link"), { target: { value: "https://example.org/summer" } });
  fireEvent.keyDown(field(ui, "sb-source-add-link"), { key: "Enter" });
  await waitFor(() => assert.equal(fake.of("sourcebook.source.add").length, 5));
  assert.deepEqual(fake.of("sourcebook.source.add").at(-1)!.input, { subject_id: summer, link: "https://example.org/summer", kind: "video" }, "the kind stays as picked");
});

/** Waits until the page has made no call for 40 ms (the reads after a save are done). */
async function settled() {
  for (let calls = -1; calls !== fake.calls.length;) {
    calls = fake.calls.length;
    await new Promise((resolve) => setTimeout(resolve, 40));
  }
}

test("the three outcomes of a save: Added. (listed, fields cleared, both reads again), Already listed., and an account VoxVulgi already knows (not linked, values kept)", async (t) => {
  const shorts = fake.source("youtube", "youtube:@summer_slice/shorts", "summer_slice", [], 1); // a subscription, not linked to Summer
  fake.account("@fansite_c"); // an old job's account, not linked to Summer
  const ui = await openSubject(t);
  assert.ok(ui.queryByTestId("sb-other-sources") === null && ui.queryByTestId("sb-other-sources-head") === null, "no added source yet: no list and no heading");
  openForm(ui);
  // created true: Added.
  type(ui, "site", "https://kpopping.com/", "fan site, updated daily");
  const reads = { subject: fake.of("sourcebook.subject.get").length, sources: fake.of("sourcebook.sources.list").length };
  add(ui);
  await waitFor(() => assert.equal(ui.queryByTestId("sb-source-add-done")?.textContent, "Added."));
  assert.equal(ui.getByTestId("sb-source-add-done").getAttribute("role"), "status");
  await waitFor(() => assert.deepEqual(otherRows(ui), [["Site", "https://kpopping.com", "added by you", "Unlink", "fan site, updated daily"]]));
  assert.ok(fake.of("sourcebook.subject.get").length > reads.subject, "the subject is read again");
  assert.ok(fake.of("sourcebook.sources.list").length > reads.sources, "its sources are read again");
  assert.deepEqual(fake.of("sourcebook.sources.list").at(-1)!.input, { subject_id: summer });
  assert.ok(form(ui) !== null, "the form stays for the next source");
  assert.deepEqual(typed(ui), ["site", "", ""]);
  assert.deepEqual(tableKeys(ui), [`sb-subject-source-${fancam}`], "the subscription row is as before");
  assert.equal(ui.getByTestId("sb-other-sources-head").textContent, "Added sources (1)");
  assert.ok(ui.queryByTestId("sb-group-sources-head") === null, "no group row: no Through groups heading");
  // created false, linked true: Already listed. (the same link again, and a subscription Summer already has)
  for (const [kind, link] of [["site", "https://kpopping.com/"], ["account", "https://www.youtube.com/@oddyouthsummer/videos"]]) {
    type(ui, kind, link);
    assert.ok(ui.queryByTestId("sb-source-add-done") === null, "typing clears the line");
    add(ui);
    await waitFor(() => assert.equal(ui.queryByTestId("sb-source-add-done")?.textContent, "Already listed."));
    assert.deepEqual(typed(ui), [kind, "", ""]);
  }
  await waitFor(() => assert.equal(otherRows(ui).length, 1));
  // Already listed with a note typed: the note is not saved, so Link and Note stay in the fields and the line says so.
  type(ui, "site", "https://kpopping.com/", "a better note");
  add(ui);
  await waitFor(() => assert.equal(ui.queryByTestId("sb-source-add-done")?.textContent, "Already listed. The note was not changed."));
  assert.equal(ui.getByTestId("sb-source-add-done").getAttribute("role"), "status");
  assert.deepEqual(typed(ui), ["site", "https://kpopping.com/", "a better note"], "the typed link and note stay");
  assert.deepEqual(fake.of("sourcebook.source.add").at(-1)!.input, { subject_id: summer, link: "https://kpopping.com/", kind: "site", note: "a better note" });
  await settled();
  assert.deepEqual(otherRows(ui), [["Site", "https://kpopping.com", "added by you", "Unlink", "fan site, updated daily"]], "the row keeps the note it had");
  assert.equal(ADD_WORDS.already_note, "Already listed. The note was not changed.");
  // created false, linked false: an account VoxVulgi knows from a subscription; this save did not link it.
  await settled();
  const listReads = fake.of("sourcebook.sources.list").length;
  type(ui, "account", "https://www.youtube.com/@summer_slice/shorts", "her shorts");
  add(ui);
  await waitFor(() => assert.equal(ui.queryByTestId("sb-source-add-known")?.textContent, "Already one of your subscriptions. Link it with \"Link a subscription…\"."));
  assert.equal(ui.getByTestId("sb-source-add-known").getAttribute("role"), "status");
  assert.ok(ui.queryByTestId("sb-source-add-done") === null && ui.queryByTestId("sb-source-add-refusal") === null, "neither Added. nor a refusal");
  assert.deepEqual(typed(ui), ["account", "https://www.youtube.com/@summer_slice/shorts", "her shorts"], "the typed values stay");
  assert.deepEqual(fake.of("sourcebook.source.add").at(-1)!.input, { subject_id: summer, link: "https://www.youtube.com/@summer_slice/shorts", kind: "account", note: "her shorts" });
  assert.equal(fake.links.get(`${summer}.${shorts}`), undefined, "it is not linked");
  assert.deepEqual(tableKeys(ui), [`sb-subject-source-${fancam}`]);
  assert.equal(fake.of("sourcebook.sources.list").length, listReads, "nothing changed, so nothing is read again");
  // The same for an old job's account, with its own pointer.
  type(ui, "account", "https://x.com/fansite_c", "her shorts");
  assert.ok(ui.queryByTestId("sb-source-add-known") === null, "typing clears the line");
  add(ui);
  await waitFor(() => assert.equal(ui.queryByTestId("sb-source-add-known")?.textContent, "Already known from an old job. Link it with \"Link accounts from an old job…\"."));
  assert.deepEqual(typed(ui), ["account", "https://x.com/fansite_c", "her shorts"]);
  assert.ok(ui.getByTestId("sb-oor-block").querySelector("li") === null, "not linked");
  assert.deepEqual([ADD_WORDS.added, ADD_WORDS.already], ["Added.", "Already listed."]);
});

test("a refusal shows the backend's sentence under the fields with its code and keeps what was typed; nothing is listed", async (t) => {
  const ui = await openSubject(t);
  openForm(ui);
  for (const [refusal, kind, link, note] of [
    [{ code: "INVALID_INPUT", message: "weibo.com is out of reach in this version: VoxVulgi makes no request to it. Add the account instead." }, "page", "https://weibo.com/u/123456/pictures", "her own page"],
    [{ code: "INVALID_INPUT", message: "This is not a link: type one that starts with http:// or https://." }, "site", "kpopping", ""],
    [{ code: "INVALID_INPUT", message: "A note has at most 500 characters." }, "site", "https://kpopping.com/", "too long"],
    [{ code: "NOT_FOUND", message: "This subject no longer exists; reload the subjects." }, "account", "https://www.instagram.com/summer_oddyouth/", "official"],
    [{ code: "TOO_LARGE", message: "A subject has at most 64 sources (64 are linked); unlink one before linking more." }, "video", "https://www.youtube.com/watch?v=abc123", ""],
    [{ code: "TOO_MANY", message: "This seat added 50 sources today; the count starts again at 00:00." }, "video", "https://www.youtube.com/watch?v=abc123", "x"],
  ] as const) {
    fake.toolbox.addFailures.push({ ...refusal });
    type(ui, kind, link, note);
    add(ui);
    await waitFor(() => assert.equal(ui.queryByTestId("sb-source-add-refusal")?.textContent, refusal.message));
    const line = ui.getByTestId("sb-source-add-refusal");
    assert.deepEqual([line.getAttribute("role"), line.getAttribute("data-error-code")], ["alert", refusal.code]);
    assert.ok(line.closest("[data-testid='sb-source-add-form']") !== null, "under the fields");
    assert.deepEqual(typed(ui), [kind, link, note], "the typed values stay");
    assert.ok(ui.queryByTestId("sb-source-add-done") === null && ui.queryByTestId("sb-source-add-known") === null);
    assert.equal(field<HTMLButtonElement>(ui, "sb-source-add-save").disabled, false, "Add can be pressed again");
  }
  // The fake's own refusal arrives the same way: a page on a refused host.
  type(ui, "page", "https://weibo.com/u/123456/pictures");
  add(ui);
  await waitFor(() => assert.equal(ui.queryByTestId("sb-source-add-refusal")?.textContent, "weibo.com is out of reach in this version: VoxVulgi makes no request to it. Add the account instead."));
  assert.equal(fake.facts.size, 0);
  assert.ok(ui.queryByTestId("sb-other-sources") === null);
  assert.equal(status(ui), null, "the page's status line is not used for it");
  // Typing clears the sentence; the account on that host is listed, out of reach.
  type(ui, "account", "https://weibo.com/u/123456");
  assert.ok(ui.queryByTestId("sb-source-add-refusal") === null);
  add(ui);
  await waitFor(() => assert.equal(ui.queryByTestId("sb-source-add-done")?.textContent, "Added."));
  await waitFor(() => assert.deepEqual(otherRows(ui), [["Weibo account", "weibo/u/123456", "added by you", "out of reach", "Unlink"]]));
  assert.ok(ui.getByTestId("sb-oor-block").querySelector("li") === null, "a listing is not among the out-of-reach accounts");
});

test("the other-sources list: the link without its prefix, added by you, added by agent <seat>, through <group>, out of reach and the note; Unlink on the subject's own rows only", async (t) => {
  const site = fake.addedSource(summer, "site", "https://kpopping.com/", { note: "fan site" });
  const page = fake.addedSource(summer, "page", "https://kpopping.com/profiles/idol/Summer?utm_source=share&tab=pictures", { by: "seat-1" });
  const video = fake.addedSource(summer, "video", "https://www.youtube.com/watch?v=abc123", { by: "seat-2", note: "her fancam, 4K" });
  // What her group brings: three subscriptions, an old job's X account and a Weibo account an agent added to the group.
  const viaGroup: Record<string, string> = {
    youtube: fake.source("youtube", "youtube:@oddyouth", "ODD YOUTH official", [], 1),
    instagram: fake.source("instagram", "instagram:oddyouth_official", "oddyouth_official", [], 1),
    tiktok: fake.source("tiktok", "tiktok:@oddyouth", "ODD YOUTH TikTok", [], 1),
    x: fake.account("@oddyouth_twt"),
  };
  for (const key of Object.values(viaGroup)) fake.link(group, key);
  viaGroup.weibo = fake.addedSource(group, "account", "https://weibo.com/u/123", { by: "seat-1" });
  assert.deepEqual([site, page, video, viaGroup.weibo].map((key) => fake.sources.get(key)!.profile_link),
    ["site:https://kpopping.com", "page:https://kpopping.com/profiles/idol/Summer?tab=pictures", "video:https://www.youtube.com/watch?v=abc123", "x:weibo/u/123"], "the stored links carry their prefix");
  const ui = await openSubject(t);
  await waitFor(() => assert.equal(otherRows(ui).length + groupRows(ui).length, 8));
  // Her own listings, each with Unlink, under "Added sources (3)".
  assert.deepEqual(otherRows(ui), [
    ["Page", "https://kpopping.com/profiles/idol/Summer?tab=pictures", "added by agent seat-1", "Unlink"],
    ["Site", "https://kpopping.com", "added by you", "Unlink", "fan site"],
    ["Video", "https://www.youtube.com/watch?v=abc123", "added by agent seat-2", "Unlink", "her fancam, 4K"],
  ]);
  // What her group brings, each still saying through which group and none with Unlink, under "Through groups (5)".
  assert.deepEqual(groupRows(ui), [
    ["Account on Instagram", "oddyouth_official", "through ODD YOUTH"],
    ["Account on TikTok", "ODD YOUTH TikTok", "@oddyouth", "through ODD YOUTH"],
    ["X account", "@oddyouth_twt", "from an old job", "through ODD YOUTH", "out of reach"],
    ["Weibo account", "weibo/u/123", "added by agent seat-1", "through ODD YOUTH", "out of reach"],
    ["Account on YouTube", "ODD YOUTH official", "@oddyouth", "through ODD YOUTH"],
  ]);
  const list = ui.getByTestId("sb-other-sources");
  const groupList = ui.getByTestId("sb-group-sources");
  assert.deepEqual([list.tagName, list.getAttribute("aria-label")], ["UL", "Added sources"]);
  assert.deepEqual([groupList.tagName, groupList.getAttribute("aria-label"), groupList.className], ["UL", "Through groups", list.className]);
  // The two headings: the page's own sub-heading style, each with the count of the rows under it; the added part first.
  const heading = ui.getByTestId("sb-other-sources-head");
  const groupHeading = ui.getByTestId("sb-group-sources-head");
  assert.deepEqual([heading.tagName, heading.textContent, heading.className], ["H3", "Added sources (3)", "sb-section sb-othersrc-head"]);
  assert.deepEqual([groupHeading.tagName, groupHeading.textContent, groupHeading.className], ["H3", "Through groups (5)", heading.className]);
  assert.equal(ui.container.querySelector(".sb-sourcehead h3")?.className, "sb-section", "the same style as the Sources heading");
  assert.deepEqual([heading.previousElementSibling, list.previousElementSibling, groupHeading.previousElementSibling, groupList.previousElementSibling],
    [ui.getByTestId("sb-subject-sources"), heading, list, groupHeading], "Sources table, Added sources, its list, Through groups, its list");
  // N is the number the Subjects tab shows as added for her.
  const entry = (fake.handle("sourcebook.subject.get", { subject_id: summer }, null) as { subject: { sources_listed: number } }).subject;
  assert.equal(entry.sources_listed, 3);
  assert.deepEqual([...list.querySelectorAll("li[data-source-key]")].map((li) => li.getAttribute("data-source-key")), [page, site, video]);
  assert.deepEqual([...groupList.querySelectorAll("li[data-source-key]")].map((li) => li.getAttribute("data-source-key")), [viaGroup.instagram, viaGroup.tiktok, viaGroup.x, viaGroup.weibo, viaGroup.youtube]);
  assert.equal(groupList.querySelectorAll("button, a, input, select").length, 0, "no control on what a group brings");
  for (const prefix of ["site:", "page:", "video:", "youtube:", "instagram:", "tiktok:", "x:"]) assert.ok(!`${list.textContent} ${groupList.textContent}`.includes(prefix), `the stored prefix ${prefix} is not shown`);
  assert.equal(list.querySelectorAll("a, input, select").length, 0, "the link is text; nothing opens it");
  // Unlink: on her own three rows, declared like the Unlink of a subscription row; none on what the group brings.
  assert.deepEqual([...list.querySelectorAll("button")].map((button) => [button.textContent, button.getAttribute("data-agent-action-id"), button.getAttribute("data-agent-effect-class")]),
    [page, site, video].map((key) => ["Unlink", `sb-source-unlink.${key}`, "reversible_state_change"]));
  const tableUnlink = byId(ui.container, `sb-subject-unlink.${fancam}`)!;
  assert.deepEqual([tableUnlink.textContent, tableUnlink.getAttribute("data-agent-effect-class")], ["Unlink", "reversible_state_change"]);
  for (const key of Object.values(viaGroup)) assert.ok(ui.getByTestId(`sb-other-source-${key}`).querySelector("button") === null, "no Unlink on a row a group brings");
  assert.equal(within(ui.getByTestId(`sb-other-source-${viaGroup.x}`)).getByTestId("sb-source-reach").textContent, "out of reach");
  assert.equal(within(ui.getByTestId(`sb-other-source-${video}`)).getByTestId("sb-source-note").textContent, "her fancam, 4K");
  assert.equal(within(ui.getByTestId(`sb-other-source-${viaGroup.youtube}`)).getByTestId("sb-source-through").textContent, "through ODD YOUTH");
  assert.ok(list.closest(".sb-subject-page") !== null && groupList.closest(".sb-subject-page") !== null);
  // The subscription row keeps its place and controls and gains no line.
  assert.deepEqual(tableKeys(ui), [`sb-subject-source-${fancam}`]);
  const row = ui.getByTestId(`sb-subject-source-${fancam}`);
  assert.deepEqual([...row.querySelectorAll("button")].map((button) => button.textContent), ["Everything from this source", "Unlink"]);
  assert.ok(row.querySelector("[data-testid='sb-source-by']") === null);
  assert.ok(ui.getByTestId("sb-oor-block").querySelector("li") === null, "no account in the out-of-reach block");
  assert.deepEqual(undeclaredControls(ui.getByTestId("sb-subject-page")), []);
  const ids = [...ui.getByTestId("sb-subject-page").querySelectorAll("[data-agent-action-id]")].map((element) => element.getAttribute("data-agent-action-id"));
  assert.equal(new Set(ids).size, ids.length, "no id repeats on the screen");
});

test("one row per source key with the real shapes: every listing is in the other-sources list and never in the Sources table or the out-of-reach block; a listed account the operator linked keeps who added it on its table row", async (t) => {
  const tiktok = fake.addedSource(summer, "account", "https://www.tiktok.com/@oddyouth_summer", { by: "seat-1" });
  const insta = fake.addedSource(summer, "account", "https://www.instagram.com/summer_oddyouth/", { by: "seat-1" });
  const fansite = fake.addedSource(summer, "account", "https://x.com/fansite_a");
  const site = fake.addedSource(summer, "site", "https://kpopping.com/");
  const page = fake.addedSource(summer, "page", "https://kpopping.com/profiles/idol/Summer", { by: "codex", verified: false });
  const video = fake.addedSource(summer, "video", "https://www.youtube.com/watch?v=abc123", { by: "seat-2" });
  const oldJob = fake.account("@fansite_b");
  fake.link(summer, oldJob);
  // The operator links the Instagram account an agent listed (Link a subscription…): it counts now and keeps who added it.
  fake.handle("sourcebook.source.link", { subject_id: summer, profile_links: [{ service: "instagram", profile_link: "instagram:summer_oddyouth" }], linked: true }, "00000000-0000-4000-8000-00000000aaaa");
  const ui = await openSubject(t);
  await waitFor(() => assert.equal(otherRows(ui).length, 5));
  // subject.get returns no listing; its subject row counts them apart. The depth reads list no listing either.
  const got = fake.handle("sourcebook.subject.get", { subject_id: summer }, null) as { subject: { sources: number; sources_listed: number }; sources: Array<{ source_key: string; found: boolean }> };
  assert.deepEqual(got.sources.map((source) => [source.source_key, source.found]), [[fancam, true], [insta, false], [oldJob, false]]);
  assert.deepEqual([got.subject.sources, got.subject.sources_listed], [3, 5]);
  const listed = (fake.handle("sourcebook.sources.list", { subject_id: summer }, null) as { rows: Array<{ source_key: string; listing: boolean; via: string; added_by: string | null; added_verified: boolean | null; link: string }> }).rows;
  assert.deepEqual(listed.map((row) => [row.source_key, row.listing, row.via, row.added_by, row.added_verified, row.link]), [
    [insta, false, "subscription", "seat-1", true, "instagram:summer_oddyouth"], [page, true, "agent", "codex", false, "page:https://kpopping.com/profiles/idol/Summer"],
    [site, true, "operator", "operator", true, "site:https://kpopping.com"], [tiktok, true, "agent", "seat-1", true, "tiktok:@oddyouth_summer"],
    [video, true, "agent", "seat-2", true, "video:https://www.youtube.com/watch?v=abc123"], [fansite, true, "operator", "operator", true, "x:@fansite_a"],
    [oldJob, false, "old_job", null, null, "x:@fansite_b"], [fancam, false, "subscription", null, null, "youtube:@oddyouthsummer/videos"],
  ]);
  const depth = (fake.handle("sourcebook.depth.sources", { subject_id: summer }, null) as { sources: Array<{ source_key: string }> }).sources.map((source) => source.source_key);
  assert.deepEqual(depth, [fancam, insta, oldJob]);
  const everywhere = (key: string) => ui.container.querySelectorAll(`[data-testid="sb-subject-source-${key}"], [data-testid="sb-other-source-${key}"], .sb-oor-accs li[data-source-key="${key}"]`).length;
  for (const key of [fancam, tiktok, insta, fansite, site, page, video, oldJob]) assert.equal(everywhere(key), 1, `${key} has one row`);
  // The Sources table: the subscription, and the linked account with who added it. The out-of-reach block: the old job's account.
  assert.deepEqual(tableKeys(ui), [fancam, insta].map((key) => `sb-subject-source-${key}`));
  const row = ui.getByTestId(`sb-subject-source-${insta}`);
  assert.equal(row.querySelector("[data-testid='sb-source-state']")?.textContent, "Not found in your subscriptions");
  assert.equal(row.querySelector("[data-testid='sb-source-by']")?.textContent, "added by agent seat-1");
  assert.deepEqual([...row.querySelectorAll("button")].map((button) => button.textContent), ["Everything from this source", "Unlink"], "the existing controls stay");
  assert.ok(ui.getByTestId(`sb-subject-source-${fancam}`).querySelector("[data-testid='sb-source-by']") === null, "a subscription says nothing more");
  assert.deepEqual([...ui.getByTestId("sb-oor-block").querySelectorAll("li")].map((li) => li.textContent), ["@fansite_bXUnlink"]);
  assert.equal(ui.getByTestId("sb-oor-block").querySelector(".sb-oor-line")?.textContent, "Out of reach: 1 (known, but VoxVulgi cannot read it in this version)");
  // Every listing, accounts too: in the list only, each with Unlink.
  assert.deepEqual(otherRows(ui), [
    ["Page", "https://kpopping.com/profiles/idol/Summer", "added with the full key as codex", "Unlink"],
    ["Site", "https://kpopping.com", "added by you", "Unlink"],
    ["Account on TikTok", "@oddyouth_summer", "added by agent seat-1", "Unlink"],
    ["Video", "https://www.youtube.com/watch?v=abc123", "added by agent seat-2", "Unlink"],
    ["X account", "@fansite_a", "added by you", "out of reach", "Unlink"],
  ]);
  for (const key of [tiktok, fansite, site, page, video]) {
    assert.ok(ui.getByTestId("sb-subject-sources").querySelector(`[data-testid="sb-subject-source-${key}"]`) === null, "not in the Sources table");
    assert.ok(ui.getByTestId("sb-oor-block").querySelector(`[data-source-key="${key}"]`) === null, "not among the out-of-reach accounts");
  }
  cleanup();

  // With sourcebook.sources.list failing the listings cannot be shown; the table and the block are as subject.get says.
  fake.toolbox.failing = true;
  const failed = await openPage();
  await waitFor(() => assert.ok(failed.queryByTestId("sb-other-sources-error") !== null));
  assert.ok(failed.queryByTestId("sb-other-sources") === null);
  assert.deepEqual(tableKeys(failed), [fancam, insta].map((key) => `sb-subject-source-${key}`));
  assert.deepEqual([...failed.getByTestId("sb-oor-block").querySelectorAll("li")].map((li) => li.getAttribute("data-source-key")), [oldJob]);
});

test("a source her group lists, added to her own sources: Added., although the source existed; her own row then has Unlink", async (t) => {
  const sources = fake.sources.size;
  const groupSite = fake.addedSource(group, "site", "https://fan.example.com/", { by: "seat-1" });
  const ui = await openSubject(t);
  await waitFor(() => assert.deepEqual(groupRows(ui), [["Site", "https://fan.example.com", "added by agent seat-1", "through ODD YOUTH"]]));
  assert.equal(ui.getByTestId("sb-group-sources-head").textContent, "Through groups (1)");
  assert.ok(ui.queryByTestId("sb-other-sources-head") === null && ui.queryByTestId("sb-other-sources") === null, "nothing of her own: no Added sources part");
  assert.ok(ui.getByTestId("sb-group-sources-head").previousElementSibling === ui.getByTestId("sb-subject-sources"), "the group part then follows the Sources table");
  openForm(ui);
  type(ui, "site", "https://fan.example.com/");
  add(ui);
  await waitFor(() => assert.equal(ui.queryByTestId("sb-source-add-done")?.textContent, "Added."));
  assert.equal(fake.sources.size, sources + 1, "no second source: the answer was created false, linked true");
  await waitFor(() => assert.deepEqual(otherRows(ui), [["Site", "https://fan.example.com", "added by you", "Unlink"]]));
  assert.equal(ui.getByTestId("sb-other-sources-head").textContent, "Added sources (1)");
  assert.ok(ui.queryByTestId("sb-group-sources-head") === null && ui.queryByTestId("sb-group-sources") === null, "her own row replaces the group's: no Through groups part");
  assert.equal(ui.getByTestId("sb-other-sources").querySelector("li")?.getAttribute("data-source-key"), groupSite);
  // The same link once more: it is among her own sources now.
  type(ui, "site", "https://fan.example.com");
  add(ui);
  await waitFor(() => assert.equal(ui.queryByTestId("sb-source-add-done")?.textContent, "Already listed."));
});

test("Unlink on a listing sends sourcebook.source.link with the stored link and reads the list again; Undo adds it again with no note and the row reads as before", async (t) => {
  const site = fake.addedSource(summer, "site", "https://kpopping.com/", { note: "fan site" });
  const page = fake.addedSource(summer, "page", "https://kpopping.com/profiles/idol/Summer", { by: "seat-1", note: "her profile" });
  const tiktok = fake.addedSource(summer, "account", "https://www.tiktok.com/@oddyouth_summer", { by: "seat-2" });
  const ui = await openSubject(t);
  const before = [
    ["Page", "https://kpopping.com/profiles/idol/Summer", "added by agent seat-1", "Unlink", "her profile"],
    ["Site", "https://kpopping.com", "added by you", "Unlink", "fan site"],
    ["Account on TikTok", "@oddyouth_summer", "added by agent seat-2", "Unlink"],
  ];
  await waitFor(() => assert.deepEqual(otherRows(ui), before));
  const facts = JSON.stringify([...fake.linkFacts]);
  const undo = () => within(ui.getByTestId("sb-subject-status")).getByRole("button", { name: "Undo" });
  // The site.
  const reads = fake.of("sourcebook.sources.list").length;
  fireEvent.click(byId(ui.container, `sb-source-unlink.${site}`)!);
  await waitFor(() => assert.equal(status(ui), "Unlinked https://kpopping.com. Undo"));
  const unlink = fake.of("sourcebook.source.link").at(-1)!;
  assert.deepEqual(unlink.input, { subject_id: summer, profile_links: [{ service: "site", profile_link: "site:https://kpopping.com" }], linked: false });
  assert.match(unlink.operationId ?? "", UUID);
  await waitFor(() => assert.deepEqual(otherRows(ui), [before[0], before[2]]));
  assert.ok(fake.of("sourcebook.sources.list").length > reads, "the list is read again");
  assert.equal(fake.links.get(`${summer}.${site}`), false);
  await waitFor(() => assert.ok(fake.of("sourcebook.run.status").some((call) => call.input.run_id === fake.open.lastSync), "the update the unlink started is followed"));
  assert.equal(undo().getAttribute("data-agent-action-id"), "sb-subject-undo", "the status line's existing Undo");
  fireEvent.click(undo());
  await waitFor(() => assert.match(status(ui) ?? "", /^Undone\./));
  assert.deepEqual(fake.of("sourcebook.source.add").at(-1)!.input, { subject_id: summer, link: "https://kpopping.com", kind: "site" }, "no note is sent: the backend keeps the one it had");
  await waitFor(() => assert.deepEqual(otherRows(ui), before));
  // An agent's page: after Undo it still reads added by agent seat-1, with its note.
  fireEvent.click(byId(ui.container, `sb-source-unlink.${page}`)!);
  await waitFor(() => assert.equal(status(ui), "Unlinked https://kpopping.com/profiles/idol/Summer. Undo"));
  assert.deepEqual(fake.of("sourcebook.source.link").at(-1)!.input, { subject_id: summer, profile_links: [{ service: "page", profile_link: "page:https://kpopping.com/profiles/idol/Summer" }], linked: false });
  await waitFor(() => assert.deepEqual(otherRows(ui), [before[1], before[2]]));
  fireEvent.click(undo());
  await waitFor(() => assert.match(status(ui) ?? "", /^Undone\./));
  assert.deepEqual(fake.of("sourcebook.source.add").at(-1)!.input, { subject_id: summer, link: "https://kpopping.com/profiles/idol/Summer", kind: "page" });
  await waitFor(() => assert.deepEqual(otherRows(ui), before));
  // A listed account: unlinked by its stored link, put back by the link of that form.
  fireEvent.click(byId(ui.container, `sb-source-unlink.${tiktok}`)!);
  await waitFor(() => assert.equal(status(ui), "Unlinked @oddyouth_summer. Undo"));
  assert.deepEqual(fake.of("sourcebook.source.link").at(-1)!.input, { subject_id: summer, profile_links: [{ service: "tiktok", profile_link: "tiktok:@oddyouth_summer" }], linked: false });
  await waitFor(() => assert.deepEqual(otherRows(ui), [before[0], before[1]]));
  fireEvent.click(undo());
  await waitFor(() => assert.match(status(ui) ?? "", /^Undone\./));
  assert.deepEqual(fake.of("sourcebook.source.add").at(-1)!.input, { subject_id: summer, link: "https://www.tiktok.com/@oddyouth_summer", kind: "account" });
  await waitFor(() => assert.deepEqual(otherRows(ui), before));
  assert.ok(fake.of("sourcebook.source.link").every((call) => call.input.linked === false), "Undo never links a listing: that would make it count");
  assert.equal(JSON.stringify([...fake.linkFacts]), facts, "who added each, when and the notes are as before");
  assert.ok([site, page, tiktok].every((key) => fake.isListing(summer, key)), "still listings");
  // A refused unlink says so on the status line and keeps the row.
  fake.subjectFailures["sourcebook.source.link"] = [{ code: "STORE_UNAVAILABLE", message: "The store did not answer." }];
  fireEvent.click(byId(ui.container, `sb-source-unlink.${site}`)!);
  await waitFor(() => assert.equal(status(ui), "The store did not answer."));
  assert.equal(ui.getByTestId("sb-subject-status").getAttribute("data-error-code"), "STORE_UNAVAILABLE");
  assert.equal(otherRows(ui).length, 3);
});

test("a long note stays whole in the row and in its title; the stylesheet shows two lines of it", async (t) => {
  const note = Array.from({ length: 50 }, (_, index) => `word${String(index).padStart(5, "0")}`).join(" ").concat("!");
  assert.equal(note.length, 500);
  const site = fake.addedSource(summer, "site", "https://kpopping.com/", { note });
  const page = fake.addedSource(summer, "page", "https://kpopping.com/profiles/idol/Summer", { by: "seat-1" });
  const ui = await openSubject(t);
  await waitFor(() => assert.equal(otherRows(ui).length, 2));
  const shown = within(ui.getByTestId(`sb-other-source-${site}`)).getByTestId("sb-source-note");
  assert.equal(shown.textContent, note, "the whole note is in the element (the agent audit reads it)");
  assert.equal(shown.getAttribute("title"), note, "and in its title");
  assert.equal(shown.className, "sb-othersrc-note");
  assert.ok(ui.getByTestId(`sb-other-source-${page}`).querySelector("[data-testid='sb-source-note']") === null, "no note, no element");
  const css = sourcebook("sourcebook.css");
  const rule = /\n\.sb-othersrc-note \{([^}]*)\}/.exec(css)![1];
  for (const declaration of ["display: -webkit-box;", "-webkit-box-orient: vertical;", "-webkit-line-clamp: 2;", "overflow: hidden;"]) assert.ok(rule.includes(declaration), declaration);
  assert.doesNotMatch(sourcebook("SubjectSources.tsx"), /\.slice\(|substring|…"\s*\)|truncate/i, "the note is cut by the stylesheet only");
});

test("the Subjects tab: the Sources cell says the measured number, and the added ones after it when there are any", async (t) => {
  for (let index = 0; index < 11; index += 1) fake.addedSource(summer, "page", `https://example.org/summer/${index}`, { by: "seat-1" });
  const second = fake.source("youtube", "youtube:@eun-summer/videos", "eun summer", [], 1);
  fake.link(summer, second);
  sized(t);
  const ui = render(createElement(SourcebookPage, { visible: true }));
  fireEvent.click(ui.getByRole("tab", { name: "Subjects" }));
  await waitFor(() => assert.ok(ui.queryByTestId(`sb-subjects-row-${summer}`) !== null));
  const cell = (subjectId: string) => [...ui.getByTestId(`sb-subjects-row-${subjectId}`).querySelectorAll("td")][3];
  assert.equal(cell(summer).textContent, "2 · 11 added");
  assert.equal(cell(summer).className, "sb-num", "the same cell, plain text");
  assert.equal(cell(summer).children.length, 0);
  assert.equal(cell(group).textContent, "0", "none added: the number alone");
  const rows = (fake.handle("sourcebook.subjects.list", { include_retired: false, with_counts: true, query: null }, null) as { subjects: Array<{ subject_id: string; sources: number; sources_listed: number }> }).subjects;
  assert.deepEqual(rows.filter((row) => row.subject_id === summer).map((row) => [row.sources, row.sources_listed]), [[2, 11]]);
  // The words: a missing or empty value is 0; digits are grouped like every number of the tab.
  assert.deepEqual([listedCount({}), listedCount({ sources_listed: null }), listedCount({ sources_listed: 0 }), listedCount({ sources_listed: 11 }), listedCount(undefined)], [0, 0, 0, 11, 0]);
  assert.deepEqual([sourcesCellText(2, 11), sourcesCellText(2, 0), sourcesCellText(0, 3), sourcesCellText(1234, 5678)], ["2 · 11 added", "2", "0 · 3 added", "1,234 · 5,678 added"]);
  assert.match(sourcebook("SubjectsTab.tsx"), /<td className="sb-num">\{sourcesCellText\(sourceCount\(entry\), listedCount\(entry as WithListed\)\)\}<\/td>/);
});

test("the add form's line of its last save goes when an Unlink or an Undo starts and when Link or Note is edited; what was typed stays", async (t) => {
  const page = fake.addedSource(summer, "page", "https://kpopping.com/profiles/idol/Summer", { by: "seat-1" });
  const ui = await openSubject(t);
  openForm(ui);
  const lines = () => ["sb-source-add-done", "sb-source-add-refusal", "sb-source-add-known"].map((id) => ui.queryByTestId(id)?.textContent ?? null);
  // Added., then Unlink of a row: the page's status line speaks, the form's line is gone.
  type(ui, "site", "https://kpopping.com/");
  add(ui);
  await waitFor(() => assert.deepEqual(lines(), ["Added.", null, null]));
  await waitFor(() => assert.equal(otherRows(ui).length, 2));
  fireEvent.click(byId(ui.container, `sb-source-unlink.${page}`)!);
  await waitFor(() => assert.equal(status(ui), "Unlinked https://kpopping.com/profiles/idol/Summer. Undo"));
  assert.deepEqual(lines(), [null, null, null], "no Added. beside Unlinked …");
  assert.ok(form(ui) !== null && within(form(ui)!).queryByText(ADD_WORDS.hint) !== null, "the form stays, with its hint again");
  // Already listed. with a note, then Undo: gone again, and the typed link and note stay.
  type(ui, "site", "https://kpopping.com/", "a note");
  add(ui);
  await waitFor(() => assert.deepEqual(lines(), ["Already listed. The note was not changed.", null, null]));
  fireEvent.click(within(ui.getByTestId("sb-subject-status")).getByRole("button", { name: "Undo" }));
  await waitFor(() => assert.match(status(ui) ?? "", /^Undone\./));
  assert.deepEqual(lines(), [null, null, null]);
  assert.deepEqual(typed(ui), ["site", "https://kpopping.com/", "a note"]);
  // A refusal, then the Unlink of a subscription row: gone too.
  fake.toolbox.addFailures.push({ code: "INVALID_INPUT", message: "A note has at most 500 characters." });
  add(ui);
  await waitFor(() => assert.deepEqual(lines(), [null, "A note has at most 500 characters.", null]));
  fireEvent.click(byId(ui.container, `sb-subject-unlink.${fancam}`)!);
  await waitFor(() => assert.match(status(ui) ?? "", /^Unlinked Odd Youth's Summer fancam\./));
  assert.deepEqual(lines(), [null, null, null]);
  assert.deepEqual(typed(ui), ["site", "https://kpopping.com/", "a note"]);
  // Editing Link or Note clears the line as well.
  fake.toolbox.addFailures.push({ code: "INVALID_INPUT", message: "A note has at most 500 characters." });
  add(ui);
  await waitFor(() => assert.equal(lines()[1], "A note has at most 500 characters."));
  fireEvent.change(field(ui, "sb-source-add-note"), { target: { value: "a shorter note" } });
  assert.deepEqual(lines(), [null, null, null]);
  add(ui);
  await waitFor(() => assert.equal(lines()[0], "Already listed. The note was not changed."));
  fireEvent.change(field(ui, "sb-source-add-link"), { target: { value: "https://kpopping.com/x" } });
  assert.deepEqual(lines(), [null, null, null]);
});

test("pages are followed by next_cursor; a failed read says so and keeps the Sources table; with no source at all the empty sentence stays", async (t) => {
  for (let index = 0; index < 5; index += 1) fake.addedSource(summer, "page", `https://example.org/summer/${index}`, { by: "seat-1" });
  fake.toolbox.pageSize = 2;
  const ui = await openSubject(t);
  await waitFor(() => assert.equal(otherRows(ui).length, 5));
  const calls = fake.of("sourcebook.sources.list").map((call) => call.input);
  assert.deepEqual(calls.slice(0, 3), [{ subject_id: summer }, { subject_id: summer, cursor: "2" }, { subject_id: summer, cursor: "4" }], "the cursor is the answer's own");
  assert.match(fake.of("sourcebook.sources.list")[0].requestId, /^sb-sourcebook\.sources\.list-subjects-/);
  assert.equal(fake.of("sourcebook.sources.list")[0].operationId, null, "a read has no operation id");
  // At most MAX_LIST_PAGES pages; past them the answer says there are more.
  fake.toolbox.pageSize = 1;
  for (let index = 5; index < MAX_LIST_PAGES + 4; index += 1) fake.addedSource(summer, "page", `https://example.org/summer/${index}`, { by: "seat-1" });
  const cut = await listSubjectSources(summer);
  assert.deepEqual([cut.rows.length, cut.more], [MAX_LIST_PAGES, true]);
  cleanup();

  // A failed read: the sentence, the table as before, and Add a source… still there.
  fake.toolbox.failing = true;
  const failed = await openPage();
  await waitFor(() => assert.equal(failed.queryByTestId("sb-other-sources-error")?.textContent, "Could not read the added sources: The store did not answer."));
  assert.equal(failed.getByTestId("sb-other-sources-error").getAttribute("role"), "alert");
  assert.deepEqual(tableKeys(failed), [`sb-subject-source-${fancam}`]);
  assert.ok(byId(failed.container, "sb-source-add-open") !== null);
  cleanup();

  // A subject with no source at all keeps its sentence; with one added source the sentence goes.
  fake.toolbox.failing = false;
  fake.facts.clear();
  fake.linkFacts.clear();
  fake.links.clear();
  const empty = await openPage(false);
  await waitFor(() => assert.ok(empty.queryByText(/^No sources yet\./) !== null));
  fireEvent.click(byId(empty.container, "sb-source-add-open")!);
  fireEvent.change(byId(empty.container, "sb-source-add-link")!, { target: { value: "https://fan.example.com/" } });
  fireEvent.change(byId(empty.container, "sb-source-add-kind")!, { target: { value: "site" } });
  fireEvent.click(byId(empty.container, "sb-source-add-save")!);
  await waitFor(() => assert.equal(empty.queryByTestId("sb-other-sources")?.querySelectorAll("li[data-source-key]").length, 1));
  assert.ok(empty.queryByText(/^No sources yet\./) === null);
});

test("the words and the split: the shown link of every prefix, kinds, who added, the three outcomes, through a group, one row per source key", () => {
  const shown = (service: string, link: string) => shownLink({ service, link });
  assert.deepEqual([
    shown("site", "site:https://kpopping.com"), shown("site", "site:http://localhost:8080"), shown("page", "page:https://kpopping.com/profiles/idol/Summer?tab=pictures"),
    shown("video", "video:https://www.youtube.com/watch?v=abc123"), shown("youtube", "youtube:@oddyouth"), shown("instagram", "instagram:oddyouth_official"), shown("tiktok", "tiktok:@oddyouth"),
    shown("x", "x:@fansite_a"), shown("x", "x:weibo/u/123"), shown("image", "image:https://example.org/gallery/summer"), shown("site", "https://no-prefix.example"),
  ], [
    "https://kpopping.com", "http://localhost:8080", "https://kpopping.com/profiles/idol/Summer?tab=pictures", "https://www.youtube.com/watch?v=abc123", "@oddyouth", "oddyouth_official", "@oddyouth",
    "@fansite_a", "weibo/u/123", "https://example.org/gallery/summer", "https://no-prefix.example",
  ]);
  // The backend's own labels repeat the link (a site's host, a page's link without its scheme, an account's stored link): not shown twice.
  assert.equal(shownLabel({ service: "site", link: "site:https://www.kpopping.com", label: "www.kpopping.com" }), "");
  assert.equal(shownLabel({ service: "page", link: "page:https://kpopping.com/profiles/idol/Summer", label: "kpopping.com/profiles/idol/Summer" }), "");
  assert.equal(shownLabel({ service: "youtube", link: "youtube:@oddyouth", label: "youtube:@oddyouth" }), "");
  assert.equal(shownLabel({ service: "x", link: "x:@fansite_a", label: "@fansite_a" }), "");
  assert.equal(shownLabel({ service: "youtube", link: "youtube:@oddyouth", label: "ODD YOUTH official" }), "ODD YOUTH official");
  assert.equal(sourceTitle({ service: "site", link: "site:https://kpopping.com", label: "kpopping.com" }), "https://kpopping.com");
  assert.equal(sourceTitle({ service: "youtube", link: "youtube:@oddyouth", label: "ODD YOUTH official" }), "ODD YOUTH official");
  assert.deepEqual(unlinkEntry({ service: "site", link: "site:https://kpopping.com" }), { service: "site", profile_link: "site:https://kpopping.com" }, "the stored form goes to the call");
  assert.deepEqual(readdInput({ service: "page", link: "page:https://kpopping.com/a?b=1" }), { kind: "page", link: "https://kpopping.com/a?b=1" });
  // Undo of a listed account's Unlink: the link of its stored form; a form no link is known for has no Undo.
  assert.deepEqual([
    ["youtube", "youtube:@oddyouth/shorts"], ["youtube", "youtube:channel/UCabcDEF_123-x/streams"], ["youtube", "youtube:playlist/PLfq6T_F4yVoagYifXC1lpr2Os5W-SCFWP"], ["instagram", "instagram:odd.youth_official/reels"],
    ["tiktok", "tiktok:@odd.youth"], ["x", "x:@fansite_a"], ["x", "x:weibo/u/123"],
  ].map(([service, link]) => readdInput({ service, link })?.link), [
    "https://www.youtube.com/@oddyouth/shorts", "https://www.youtube.com/channel/UCabcDEF_123-x/streams", "https://www.youtube.com/playlist?list=PLfq6T_F4yVoagYifXC1lpr2Os5W-SCFWP", "https://www.instagram.com/odd.youth_official/reels",
    "https://www.tiktok.com/@odd.youth", "https://x.com/fansite_a", "https://weibo.com/u/123",
  ]);
  assert.equal(readdInput({ service: "x", link: "x:@fansite_a" })?.kind, "account");
  assert.deepEqual([["youtube", "youtube:c/Odd Youth"], ["youtube", "youtube:user/OddYouth"], ["youtube", "youtube:raw:https://youtu.be/abc"], ["image", "image:https://example.org/g"]].map(([service, link]) => readdInput({ service, link })), [null, null, null, null]);
  assert.deepEqual(["youtube", "instagram", "tiktok", "image", "x", "site", "page", "video", "weibo"].map((service) => sourceKindText(service)),
    ["Account on YouTube", "Account on Instagram", "Account on TikTok", "Image Archive source", "X account", "Site", "Page", "Video", "weibo"]);
  assert.equal(sourceKindText("x", "x:weibo/u/123"), "Weibo account");
  assert.equal(sourceKindText("x", "x:@fansite_a"), "X account");

  const answer = (created: boolean, linked: boolean) => ({ created, linked, source_key: "k1" });
  assert.deepEqual([addOutcome(answer(true, true)), addOutcome(answer(false, true), new Set(["k1"])), addOutcome(answer(false, true), new Set(["k2"])), addOutcome(answer(false, false), new Set(["k1"]))],
    ["added", "already", "added", "known"], "linked and new, or not among the subject's sources before: Added.");
  assert.equal(knownText({ service: "youtube" }), "Already one of your subscriptions. Link it with \"Link a subscription…\".");
  assert.equal(knownText({ service: "x" }), "Already known from an old job. Link it with \"Link accounts from an old job…\".");

  assert.equal(sourceByText({ via: "operator", added_by: null }), "added by you");
  assert.equal(sourceByText({ via: "operator", added_by: "operator" }), "added by you");
  assert.equal(sourceByText({ via: "agent", added_by: "operator" }), "added by you", "an agent's source the operator added to this subject");
  assert.equal(sourceByText({ via: "agent", added_by: "seat-1" }), "added by agent seat-1");
  assert.equal(sourceByText({ via: "agent", added_by: "seat-1", added_verified: true }), "added by agent seat-1");
  assert.equal(sourceByText({ via: "agent", added_by: "codex", added_verified: false }), "added with the full key as codex");
  assert.equal(sourceByText({ via: "agent", added_by: "seat-1", added_verified: null }), "added by agent seat-1", "null: as before");
  assert.equal(sourceByText({ via: "operator", added_by: "operator", added_verified: true }), "added by you");
  assert.equal(sourceByText({ via: "subscription", added_by: "seat-1", added_verified: true }), "added by agent seat-1", "a counting source that keeps its added facts");
  assert.equal(sourceByText({ via: "agent", added_by: null }), "added by an agent");
  assert.equal(sourceByText({ via: "old_job", added_by: null }), "from an old job");
  assert.equal(sourceByText({ via: "subscription", added_by: null }), "");
  const names = (id: string) => (id === "g-1" ? "ODD YOUTH" : "");
  assert.equal(throughText({ through_group: null, subjects: [] }, names), "");
  assert.equal(throughText({ through_group: "g-1", subjects: [] }, names), "through ODD YOUTH", "an id the page knows");
  assert.equal(throughText({ through_group: "g-2", subjects: [{ subject_id: "g-2", name: "Odd Youth Japan" }] }, names), "through Odd Youth Japan", "an id the row names");

  const subjectSource = (source_key: string, service: string) => ({ source_key, service, profile_link: `${service}:${source_key}`, label: source_key, linked: true, found: false, subscriptions: [], items: 0, not_downloaded: 0, synced_at_ms: null });
  const row = (source_key: string, service: string, via: string, added_by: string | null = null) =>
    ({ source_key, service, link: `${service}:${source_key}`, label: "", state: "listed", via, added_by, added_at_ms: 1, note: null, subjects: [], through_group: null, site_key: null, read: { state: "not_measured", reason: null, as_of_ms: null } });
  const split = splitSources(
    [subjectSource("a", "youtube"), subjectSource("b", "tiktok"), subjectSource("c", "site"), subjectSource("d", "video"), subjectSource("f", "x")],
    [row("a", "youtube", "subscription"), row("b", "tiktok", "agent", "seat-1"), row("c", "site", "operator", "operator"), row("e", "page", "agent", "seat-2"), row("e", "page", "agent", "seat-2"), row("f", "x", "old_job")],
  );
  assert.deepEqual(split.kept.map((source) => source.source_key), ["a", "b", "f"]);
  assert.deepEqual([...split.by], [["b", "added by agent seat-1"]], "a subscription and an old job's account say nothing more");
  assert.deepEqual(split.other.map((source) => [source.source_key, source.link, source.via]), [["c", "site:c", "operator"], ["e", "page:e", "agent"], ["d", "video:d", null]], "d: a video only subject.get lists still gets its row, with its stored link");
  // With the listing flag the flag decides, whatever the service; without it the earlier rule does.
  const flagged = (source_key: string, service: string, listing: boolean, via: string, added_by: string | null = null) => ({ ...row(source_key, service, via, added_by), listing, added_verified: added_by ? true : null });
  const byFlag = splitSources(
    [subjectSource("a", "youtube"), subjectSource("b", "instagram"), subjectSource("g", "tiktok")],
    [flagged("a", "youtube", false, "subscription"), flagged("b", "instagram", false, "subscription", "seat-1"), flagged("g", "tiktok", true, "agent", "seat-1"), flagged("h", "site", true, "operator", "operator"), flagged("i", "x", true, "agent", "seat-2")],
  );
  assert.deepEqual(byFlag.kept.map((source) => source.source_key), ["a", "b"], "g: a listing leaves the table even if subject.get named it");
  assert.deepEqual([...byFlag.by], [["b", "added by agent seat-1"]]);
  assert.deepEqual(byFlag.other.map((source) => [source.source_key, source.listing, source.added_verified]), [["g", true, true], ["h", true, true], ["i", true, true]]);
  assert.deepEqual(splitSources([subjectSource("a", "youtube")], []), { kept: [subjectSource("a", "youtube")], other: [], by: new Map() }, "without the read the page is as before");
});

test("source: the ids are in SB_IDS above the WP-0363 block, follow the action id pattern and sit on their controls; one module calls the two commands; no banned word or call", () => {
  const model = sourcebook("galleryModel.ts");
  const block = model.slice(model.indexOf("  // WP-0373 MT-01"), model.indexOf("  // WP-0363 decision ui-ids"));
  const keys = [...block.matchAll(/^\s+(\w+): "([^"]+)",/gm)].map((match) => [match[1], match[2]]);
  assert.deepEqual(keys, [
    ["sourceAddOpen", "sb-source-add-open"], ["sourceAddKind", "sb-source-add-kind"], ["sourceAddLink", "sb-source-add-link"], ["sourceAddNote", "sb-source-add-note"],
    ["sourceAddSave", "sb-source-add-save"], ["sourceAddCancel", "sb-source-add-cancel"], ["sourceUnlink", "sb-source-unlink."],
  ]);
  const ids = SB_IDS as Record<string, string>;
  const files = ["SubjectSources.tsx", "SubjectPage.tsx"].map(sourcebook).join("\n");
  const effects: Record<string, string> = {
    sourceAddOpen: "read_only", sourceAddKind: "read_only", sourceAddLink: "read_only", sourceAddNote: "read_only", sourceAddSave: "reversible_state_change", sourceAddCancel: "read_only",
    sourceUnlink: "reversible_state_change",
  };
  for (const [key, id] of keys) {
    assert.equal(ids[key], id);
    assert.match(id.endsWith(".") ? `${id}${"a1".repeat(16)}` : id, AGENT_ACTION_ID_PATTERN);
    const uses = [...files.matchAll(new RegExp(`data-agent-action-id=\\{(?:idFor\\()?SB_IDS\\.${key}\\b[^}]*\\}\\s+data-agent-effect-class="([a-z_]+)"`, "g"))].map((match) => match[1]);
    assert.deepEqual(uses, [effects[key]], id);
  }
  // Unlink of a row is declared like the Unlink of a subscription row.
  assert.match(sourcebook("SubjectPage.tsx"), /disabled=\{disabled\} data-agent-action-id=\{idFor\(SB_IDS\.subjectUnlink, source\.source_key\)\} data-agent-effect-class="reversible_state_change"/);
  assert.match(sourcebook("SubjectSources.tsx"), /disabled=\{disabled\} data-agent-action-id=\{idFor\(SB_IDS\.sourceUnlink, source\.source_key\)\} data-agent-effect-class="reversible_state_change"/);
  assert.equal(new Set(Object.values(ids)).size, Object.values(ids).length, "no two keys share an id");
  const api = sourcebook("sourcesApi.ts");
  assert.match(api, /export const SOURCES_LIST_COMMAND = "sourcebook\.sources\.list";/);
  assert.match(api, /export const SOURCE_ADD_COMMAND = "sourcebook\.source\.add";/);
  assert.match(api, /sourcebookWrite<SourceAddAnswer>\(SOURCE_ADD_COMMAND, \{ subject_id: subjectId, link, kind, \.\.\.\(note\.trim\(\) \? \{ note \} : \{\}\) \}, "subjects"\)/);
  assert.match(sourcebook("sourcebookApi.ts"), /\| "OPERATION_REUSED" \| "TOO_LARGE" \| "TOO_MANY" \| "UNKNOWN";/, "the error codes name TOO_MANY");
  assert.match(sourcebook("SubjectPage.tsx"), /const result = await linkSources\(subjectId, \[unlinkEntry\(source\)\], false\);\r?\n\s+book\.track\(result\.sync_run_id\);/);
  for (const name of ["SubjectSources.tsx", "SubjectPage.tsx", "SubjectReach.tsx"]) {
    const text = sourcebook(name);
    assert.doesNotMatch(text, /sourcebookInvoke\(|sourcebookWrite[<(]|"sourcebook\.[a-z_.]+"|\binvoke\b/, `${name} calls the backend through sourcesApi.ts and sourcebookApi.ts`);
  }
  for (const name of ["SubjectSources.tsx", "sourcesApi.ts"]) {
    const text = sourcebook(name);
    assert.doesNotMatch(text, /\bcard\b/i, `${name}: the word is banned`);
    assert.doesNotMatch(text, /dangerouslySetInnerHTML|innerHTML|\.focus\(|scrollIntoView|\.scrollTo\(|autoFocus|window\.confirm|[^A-Za-z]confirm\(/, name);
    assert.doesNotMatch(text, /fetch\(|XMLHttpRequest|openUrl|plugin-opener|@tauri-apps|\bIntl\b|\.toLocale/, name);
  }
  const css = sourcebook("sourcebook.css");
  const own = css.slice(css.indexOf("/* WP-0373 MT-01"));
  assert.ok(css.indexOf("/* WP-0373 MT-01") > css.indexOf("/* WP-0363 Colours"), "the block is the last one");
  assert.doesNotMatch(own, /\bcard\b|overflow(?:-y)?: (?:auto|scroll)|box-shadow|border-radius/, "lines and a row: no box, nothing that scrolls");
});
