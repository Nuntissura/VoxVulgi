import assert from "node:assert/strict";
import test, { afterEach, beforeEach, type TestContext } from "node:test";
import { createElement } from "react";
import { UUID, installTauri, setupDom, type Fake } from "./wp0360FakeSourcebook.ts";
import { createDepthFake, walkOf } from "./wp0363FakeDepth.ts";

// WP-0363 MT-05 subject page (decisions subject-page, out-of-reach, mockup; VV-0363-POLICY-012, 013; A20, A25): each readable
// source's read line under "Linked"; linked out-of-reach accounts out of the table and in their block with Unlink; the pick list
// with "Linked already", Link N and Undo (also while the book update still runs); the group line of a person; the follow of a
// run_id of sourcebook.depth.sources; the fallback when that read fails. Node 24: presence checks only.
const dom = setupDom();
const fake = createDepthFake();
installTauri(dom, fake as unknown as Fake);
Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: class { observe() {} unobserve() {} disconnect() {} } });

const { cleanup, fireEvent, render, waitFor, within } = await import("@testing-library/react");
const { hydrateUiPreferences } = await import("../src/lib/persist.ts");
await hydrateUiPreferences();
const { SourcebookPage } = await import("../src/features/sourcebook/SourcebookPage.tsx");
const { resetCalendarSession } = await import("../src/features/sourcebook/CalendarTab.tsx");

let summer = "";
let group = "";
const keys: Record<string, string> = {};
beforeEach(() => {
  fake.reset();
  resetCalendarSession();
  group = fake.subject("group", ["ODD YOUTH"]);
  summer = fake.subject("person", ["Summer"], { groups: [group] });
  const add = (name: string, service: string, link: string, label: string, subscriptions = 1) => { keys[name] = fake.source(service, link, label, [], subscriptions); fake.link(summer, keys[name]); };
  add("fancam", "youtube", "youtube:@oddyouthsummer/videos", "Odd Youth's Summer fancam");
  add("eun", "youtube", "youtube:@eun-summer/videos", "은쬥 summer");
  add("insta", "instagram", "instagram:summer_oddyouth", "summer_oddyouth");
  add("tiktok", "tiktok", "tiktok:@oddyouth_summer", "oddyouth_summer");
  add("gone", "instagram", "instagram:summer.fan.pics", "summer.fan.pics", 0);
  for (const handle of ["@fansite_a", "@fansite_b"]) { keys[handle] = fake.account(handle); fake.link(summer, keys[handle]); }
  for (const handle of ["@fansite_c", "@summer_photo"]) keys[handle] = fake.account(handle);
  fake.depth.walks.set(keys.fancam, walkOf({ read_day: 20261130, start_day: 20250301, start_proven: true }));
  fake.depth.walks.set(keys.eun, walkOf({ read_day: 20261130, undated: 226, later_reason: "failed", later_a: 20261203 }));
  fake.depth.walks.set(keys.insta, walkOf({ qualifies: false, end: "reached_known", reason: "vanished", a: 3 }));
  fake.depth.groupSources.set(summer, [
    { source_key: "g1", service: "youtube", label: "ODD YOUTH official", profile_link: "youtube:@oddyouth", group_subject_id: group },
    { source_key: "g2", service: "instagram", label: "oddyouth_official", profile_link: "instagram:oddyouth_official", group_subject_id: group },
  ]);
});
afterEach(() => cleanup());

async function openSubject(t: TestContext) {
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 600);
  t.mock.getter(dom.window.Element.prototype, "clientWidth", () => 800);
  t.mock.method(console, "log", () => undefined);
  const ui = render(createElement(SourcebookPage, { visible: true }));
  fireEvent.click(ui.getByRole("tab", { name: "Subjects" }));
  await waitFor(() => assert.ok(ui.queryByTestId(`sb-subjects-row-${summer}`) !== null));
  fireEvent.click(within(ui.getByTestId(`sb-subjects-row-${summer}`)).getByRole("button"));
  fireEvent.click(await ui.findByRole("button", { name: "Manage sources" }));
  await waitFor(() => assert.ok(ui.queryByTestId("sb-subject-sources") !== null));
  return ui;
}
const readLine = (root: HTMLElement, key: string) => root.querySelector(`[data-testid="sb-subject-source-${key}"] [data-testid="sb-source-read"]`)?.textContent ?? null;
const byId = (root: HTMLElement, id: string) => root.querySelector<HTMLElement>(`[data-agent-action-id="${id}"]`);
const status = (root: HTMLElement) => root.querySelector("[data-testid='sb-subject-status']")?.textContent ?? null;

test("read lines under Linked, the group line, and the out-of-reach accounts in their block, not in the table", async (t) => {
  const ui = await openSubject(t);
  const root = ui.container;
  await waitFor(() => assert.equal(readLine(root, keys.tiktok), "Not measured yet."));
  assert.equal(readLine(root, keys.fancam), "Read to its end · last full read 30 Nov 2026 · first upload 1 Mar 2025");
  assert.equal(readLine(root, keys.eun), "Read to its end · last full read 30 Nov 2026 · 226 without upload date · a later check did not count: last check failed");
  assert.equal(readLine(root, keys.insta), "Not read to its end. 3 items it listed before are no longer listed.");
  assert.equal(readLine(root, keys.gone), null, "a source not found in the subscriptions has no read line");
  assert.equal(root.querySelector(`[data-testid="sb-subject-source-${keys.fancam}"] [data-testid="sb-source-state"]`)?.textContent, "Linked", "the earlier element stays");
  assert.deepEqual([...root.querySelectorAll("[data-testid='sb-source-read']")].map((line) => line.className), ["sb-srcread", "sb-srcread", "sb-srcread sb-srcread-open", "sb-srcread sb-srcread-none"]);
  const rows = [...ui.getByTestId("sb-subject-sources").querySelectorAll("tbody tr")].map((row) => row.getAttribute("data-testid"));
  assert.deepEqual(rows, ["fancam", "eun", "insta", "tiktok", "gone"].map((name) => `sb-subject-source-${keys[name]}`), "no out-of-reach account in the table");
  assert.equal(ui.getByTestId("sb-group-line").textContent, "Linked through the group: 2 sources of ODD YOUTH.");
  const block = ui.getByTestId("sb-oor-block");
  assert.deepEqual([...block.querySelectorAll("p")].map((p) => p.textContent), ["Out of reach: 2 (known, but VoxVulgi cannot read them in this version)", "You can keep these accounts linked for reference."]);
  assert.deepEqual([...block.querySelectorAll("li")].map((li) => li.textContent), ["@fansite_aXUnlink", "@fansite_bXUnlink"]);
  assert.deepEqual([...block.querySelectorAll("button")].map((button) => [button.textContent, button.getAttribute("data-agent-action-id"), button.getAttribute("data-agent-effect-class")]), [
    ["Unlink", `sb-oor-unlink.${keys["@fansite_a"]}`, "reversible_state_change"], ["Unlink", `sb-oor-unlink.${keys["@fansite_b"]}`, "reversible_state_change"],
    ["Link accounts from an old job…", "sb-oor-open", "read_only"],
  ]);
  assert.ok(block.closest(".sb-subject-page") !== null, "the block is plain lines inside the page");
  assert.ok(block.previousElementSibling === ui.getByTestId("sb-group-line"), "under the table and the group line");
});

test("the pick list: already linked accounts ticked and disabled with Linked already and not counted; Link N, the status line and Undo of exactly those", async (t) => {
  const ui = await openSubject(t);
  const root = ui.container;
  await waitFor(() => assert.ok(byId(root, "sb-oor-open") !== null));
  fireEvent.click(byId(root, "sb-oor-open")!);
  await waitFor(() => assert.equal(ui.getByTestId("sb-oor-list").querySelectorAll("li[data-source-key]").length, 4));
  const drawer = ui.getByTestId("sb-oor-drawer");
  assert.ok(drawer.closest(".sb-subject-page") === null, "the drawer is outside the page's scroller");
  assert.equal(drawer.querySelector("h2")?.textContent, "Accounts from your old jobs");
  const filter = byId(drawer, "sb-oor-filter") as HTMLInputElement;
  assert.deepEqual([filter.getAttribute("placeholder"), filter.getAttribute("data-agent-effect-class"), filter.getAttribute("data-agent-input-kind")], ["Filter accounts", "read_only", "text"]);
  const lines = [...ui.getByTestId("sb-oor-list").querySelectorAll("li[data-source-key]")].map((li) => {
    const box = li.querySelector("input") as HTMLInputElement;
    return [li.textContent, box.checked, box.disabled, box.getAttribute("data-agent-action-id")];
  });
  assert.deepEqual(lines, [
    ["@fansite_aXLinked already", true, true, `sb-oor-pick.${keys["@fansite_a"]}`], ["@fansite_bXLinked already", true, true, `sb-oor-pick.${keys["@fansite_b"]}`],
    ["@fansite_cX", false, false, `sb-oor-pick.${keys["@fansite_c"]}`], ["@summer_photoX", false, false, `sb-oor-pick.${keys["@summer_photo"]}`],
  ]);
  const confirm = () => byId(drawer, "sb-oor-confirm") as HTMLButtonElement;
  assert.deepEqual([confirm().textContent, confirm().disabled, confirm().getAttribute("data-agent-effect-class")], ["Link 0", true, "reversible_state_change"]);
  assert.equal(byId(drawer, "sb-oor-close")?.textContent, "Close");
  fireEvent.click(byId(drawer, `sb-oor-pick.${keys["@fansite_c"]}`)!);
  fireEvent.click(byId(drawer, `sb-oor-pick.${keys["@summer_photo"]}`)!);
  assert.equal(confirm().textContent, "Link 2", "the linked ones are not counted");
  const sourceReads = fake.of("sourcebook.depth.sources").length;
  fireEvent.click(confirm());
  await waitFor(() => assert.equal(status(root), "Linked 2 accounts as out of reach. Undo"));
  const [linked] = fake.of("sourcebook.source.link");
  assert.deepEqual(linked.input, { subject_id: summer, profile_links: [{ service: "x", profile_link: "x:@fansite_c" }, { service: "x", profile_link: "x:@summer_photo" }], linked: true });
  assert.match(linked.operationId ?? "", UUID);
  assert.ok(ui.queryByTestId("sb-oor-drawer") === null, "the drawer closes");
  await waitFor(() => assert.equal(ui.getByTestId("sb-oor-block").querySelector(".sb-oor-line")?.textContent, "Out of reach: 4 (known, but VoxVulgi cannot read them in this version)"));
  assert.ok(fake.of("sourcebook.depth.sources").length > sourceReads, "the read lines are read again after the link");
  const undo = within(root.querySelector<HTMLElement>("[data-testid='sb-subject-status']")!).getByRole("button", { name: "Undo" });
  assert.equal(undo.getAttribute("data-agent-action-id"), "sb-subject-undo", "the status line's existing Undo");
  fireEvent.click(undo);
  await waitFor(() => assert.match(status(root) ?? "", /^Undone\./));
  assert.deepEqual(fake.of("sourcebook.source.link").at(-1)!.input, { subject_id: summer, profile_links: [{ service: "x", profile_link: "x:@fansite_c" }, { service: "x", profile_link: "x:@summer_photo" }], linked: false });
  await waitFor(() => assert.equal(ui.getByTestId("sb-oor-block").querySelector(".sb-oor-line")?.textContent, "Out of reach: 2 (known, but VoxVulgi cannot read them in this version)"));
});

test("Undo while the book update still runs: refused as busy after the write's retries, it says so and keeps its Undo; pressed again it unlinks", async (t) => {
  const ui = await openSubject(t);
  const root = ui.container;
  await waitFor(() => assert.ok(byId(root, "sb-oor-open") !== null));
  fireEvent.click(byId(root, "sb-oor-open")!);
  await waitFor(() => assert.ok(byId(root, `sb-oor-pick.${keys["@fansite_c"]}`) !== null));
  fireEvent.click(byId(root, `sb-oor-pick.${keys["@fansite_c"]}`)!);
  fireEvent.click(byId(root, "sb-oor-confirm")!);
  await waitFor(() => assert.equal(status(root), "Linked 1 account as out of reach. Undo"));
  const busy = { code: "BUSY", message: "Saves are busy.", retry_after_ms: 1 };
  fake.subjectFailures["sourcebook.source.link"] = [busy, busy, busy, busy];
  const calls = fake.of("sourcebook.source.link").length;
  fireEvent.click(within(root.querySelector<HTMLElement>("[data-testid='sb-subject-status']")!).getByRole("button", { name: "Undo" }));
  await waitFor(() => assert.match(status(root) ?? "", /^The books are still being updated; press Undo again in a moment\./));
  assert.equal(fake.of("sourcebook.source.link").length, calls + 4, "one operation id tried four times");
  assert.ok(root.querySelector("[data-testid='sb-subject-status'] button") !== null, "Undo stays");
  fireEvent.click(within(root.querySelector<HTMLElement>("[data-testid='sb-subject-status']")!).getByRole("button", { name: "Undo" }));
  await waitFor(() => assert.match(status(root) ?? "", /^Undone\./));
  assert.deepEqual(fake.of("sourcebook.source.link").at(-1)!.input.profile_links, [{ service: "x", profile_link: "x:@fansite_c" }]);
});

test("Unlink of one account; the empty pick list; a refused link keeps the drawer with the sentence", async (t) => {
  const ui = await openSubject(t);
  const root = ui.container;
  await waitFor(() => assert.ok(byId(root, `sb-oor-unlink.${keys["@fansite_a"]}`) !== null));
  fireEvent.click(byId(root, `sb-oor-unlink.${keys["@fansite_a"]}`)!);
  await waitFor(() => assert.equal(status(root), "Unlinked @fansite_a. Undo"));
  assert.deepEqual(fake.of("sourcebook.source.link").at(-1)!.input, { subject_id: summer, profile_links: [{ service: "x", profile_link: "x:@fansite_a" }], linked: false });
  await waitFor(() => assert.equal(ui.getByTestId("sb-oor-block").querySelectorAll("li").length, 1));
  // A refused call (the backend's sentence) keeps the drawer open with it.
  fireEvent.click(byId(root, "sb-oor-open")!);
  await waitFor(() => assert.ok(byId(root, `sb-oor-pick.${keys["@fansite_c"]}`) !== null));
  fireEvent.click(byId(root, `sb-oor-pick.${keys["@fansite_c"]}`)!);
  fake.subjectFailures["sourcebook.source.link"] = [{ code: "INVALID_INPUT", message: "Only accounts named in a brought-in old job can be linked as out of reach." }];
  fireEvent.click(byId(root, "sb-oor-confirm")!);
  await waitFor(() => assert.equal(ui.queryByTestId("sb-oor-drawer")?.querySelector("[role='alert']")?.textContent, "Only accounts named in a brought-in old job can be linked as out of reach."));
  fireEvent.click(byId(root, "sb-oor-close")!);
  assert.ok(ui.queryByTestId("sb-oor-drawer") === null);
  // No account an old job named: the empty sentence.
  for (const handle of ["@fansite_a", "@fansite_b", "@fansite_c", "@summer_photo"]) fake.sources.delete(keys[handle]);
  fireEvent.click(byId(root, "sb-oor-open")!);
  await waitFor(() => assert.equal(ui.queryByTestId("sb-oor-empty")?.textContent, "No accounts yet. Bringing in an old job lists the accounts it named."));
  assert.equal((byId(root, "sb-oor-confirm") as HTMLButtonElement).textContent, "Link 0");
});

test("a run_id of sourcebook.depth.sources is followed and read once more, so no line stays Not measured yet.", async (t) => {
  fake.depth.sourcesRunIds.push("colour-run-subject");
  fake.colourRun("colour-run-subject", () => { fake.depth.walks.set(keys.tiktok, walkOf({ read_day: 20261201 })); });
  const ui = await openSubject(t);
  await waitFor(() => assert.equal(readLine(ui.container, keys.tiktok), "Read to its end · last full read 1 Dec 2026"), { timeout: 5000 });
  assert.ok(fake.of("sourcebook.run.status").some((call) => call.input.run_id === "colour-run-subject"));
});

test("with sourcebook.depth.sources failing: no read line and no group line; the out-of-reach accounts are still in the block (by service)", async (t) => {
  fake.depth.failing.add("sourcebook.depth.sources");
  const ui = await openSubject(t);
  await waitFor(() => assert.ok(fake.of("sourcebook.depth.sources").length > 0));
  await waitFor(() => assert.equal(ui.getByTestId("sb-oor-block").querySelectorAll("li").length, 2));
  assert.equal(ui.container.querySelectorAll("[data-testid='sb-source-read']").length, 0);
  assert.ok(ui.queryByTestId("sb-group-line") === null);
  assert.equal(ui.getByTestId("sb-subject-sources").querySelectorAll("tbody tr").length, 5);
});
