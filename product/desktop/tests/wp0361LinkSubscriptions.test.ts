import assert from "node:assert/strict";
import test, { afterEach, beforeEach } from "node:test";
import { createElement } from "react";
import { UUID, installTauri, setupDom, undeclaredControls } from "./wp0360FakeSourcebook.ts";
import { createSubjectsFake } from "./wp0361FakeSubjects.ts";

// WP-0361 MT-05: Link a subscription… (VV-0361-POLICY-008, 009, 022; mock-up state link): one row per profile link,
// "subscribed twice", the filter and the service buttons read sourcebook.subscriptions.list again, linked rows show
// Linked instead of a box, Link N saves through sourcebook.source.link and the book update it answers is polled.
const dom = setupDom();
const fake = createSubjectsFake();
installTauri(dom, fake);

const { cleanup, fireEvent, render, waitFor, within } = await import("@testing-library/react");
const { hydrateUiPreferences } = await import("../src/lib/persist.ts");
await hydrateUiPreferences();
const { SourcebookPage } = await import("../src/features/sourcebook/SourcebookPage.tsx");
const { pickedText, LINK_HINT } = await import("../src/features/sourcebook/LinkSubscriptions.tsx");

let summer = "";
let fancam = "";
let shorts = "";
let reels = "";
let gallery = "";
beforeEach(() => {
  fake.reset();
  summer = fake.subject("person", ["Summer"]);
  fancam = fake.source("youtube", "youtube:@oddyouthsummer/videos", "Odd Youth's Summer fancam", ["item-000", "item-001"]);
  shorts = fake.source("youtube", "youtube:@summer_slice/shorts", "summer_slice", ["item-002", "item-003", "item-004"], 2);
  reels = fake.source("instagram", "instagram:summer.oddyouth/reels", "summer.oddyouth reels", ["item-005"]);
  gallery = fake.source("image", "image:https://example.org/gallery/summer", "Summer fan pics", ["item-006"]);
  fake.link(summer, fancam);
  fake.book(summer, ["item-000", "item-001"], { source: fancam });
});
afterEach(cleanup);

type Ui = Awaited<ReturnType<typeof openDrawer>>;
async function openDrawer(t: { mock: { getter: (object: object, name: string, get: () => number) => unknown } }) {
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 600);
  t.mock.getter(dom.window.Element.prototype, "clientWidth", () => 900);
  const ui = render(createElement(SourcebookPage, { visible: true }));
  fireEvent.click(ui.getByRole("tab", { name: "Gallery" })); // WP-0362: the page opens on Calendar
  await ui.findByRole("button", { name: /^Open picture 1: Stage photo 1\b/ });
  fireEvent.click(ui.getByRole("tab", { name: "Subjects" }));
  await waitFor(() => assert.ok(ui.getByTestId(`sb-subjects-row-${summer}`)));
  fireEvent.click(within(ui.getByTestId(`sb-subjects-row-${summer}`)).getByRole("button"));
  await waitFor(() => assert.equal(ui.getByRole("heading", { level: 2 }).textContent, "Summer"));
  fireEvent.click(await ui.findByRole("button", { name: "Manage sources" }));
  const open = await ui.findByRole("button", { name: "Link a subscription…" });
  assert.equal(open.getAttribute("data-agent-action-id"), "sb-subject-link-open");
  assert.equal(open.getAttribute("data-agent-effect-class"), "read_only");
  fireEvent.click(open);
  await waitFor(() => assert.equal(ui.getByTestId("sb-link-list").querySelectorAll(".sb-linkrow").length, 4));
  return ui;
}
const rows = (ui: Ui) => [...ui.getByTestId("sb-link-list").querySelectorAll(".sb-linkrow")].map((row) => row.textContent);

test("the drawer lists every profile link once, marks subscribed twice and Linked, and every control is declared", async (t) => {
  const ui = await openDrawer(t);
  const drawer = within(ui.getByTestId("sb-link-drawer"));
  assert.equal(ui.getByTestId("sb-link-drawer").tagName, "ASIDE", "a drawer, not a dialog");
  assert.ok(ui.queryByRole("dialog") === null);
  assert.deepEqual(fake.of("sourcebook.subscriptions.list")[0].input, { service: null, query: null, subject_id: summer });
  assert.deepEqual(rows(ui), [
    "✓Odd Youth's Summer fancamyoutube:@oddyouthsummer/videosYouTubeLinked",
    "summer_sliceyoutube:@summer_slice/shortssubscribed twiceYouTube",
    "summer.oddyouth reelsinstagram:summer.oddyouth/reelsInstagram",
    "Summer fan picsimage:https://example.org/gallery/summerImage",
  ]);
  assert.ok(within(ui.getByTestId(`sb-link-row-${fancam}`)).queryByRole("checkbox") === null, "a linked source has no box");
  const pick = drawer.getByRole("checkbox", { name: "Link summer_slice" });
  assert.equal(pick.getAttribute("data-agent-action-id"), `sb-link-pick.${shorts}`);
  assert.equal(pick.getAttribute("data-agent-effect-class"), "read_only");
  assert.deepEqual(drawer.getAllByRole("button").filter((button) => button.closest(".sb-linkservices")).map((button) => [button.textContent, button.getAttribute("data-agent-action-id")]), [
    ["All", "sb-link-service.all"], ["YouTube", "sb-link-service.youtube"], ["Instagram", "sb-link-service.instagram"], ["TikTok", "sb-link-service.tiktok"], ["Image", "sb-link-service.image"],
  ]);
  const filter = drawer.getByRole("searchbox", { name: "Filter subscriptions" });
  assert.equal(filter.getAttribute("data-agent-action-id"), "sb-link-filter");
  assert.equal(drawer.getByRole("button", { name: "× Close" }).getAttribute("data-agent-action-id"), "sb-link-close");
  const confirmButton = drawer.getByRole("button", { name: "Link 0" }) as HTMLButtonElement;
  assert.equal(confirmButton.getAttribute("data-agent-action-id"), "sb-link-confirm");
  assert.equal(confirmButton.getAttribute("data-agent-effect-class"), "reversible_state_change");
  assert.equal(confirmButton.disabled, true);
  assert.ok(drawer.getByText(`0 picked of 4 shown. ${LINK_HINT}`));
  assert.deepEqual(undeclaredControls(ui.getByTestId("sb-link-drawer")), []);
  fireEvent.click(drawer.getByRole("button", { name: "× Close" }));
  assert.ok(ui.queryByTestId("sb-link-drawer") === null);
});

test("the filter (after the Find delay) and the service buttons ask the backend again; picks stay across filters", async (t) => {
  const ui = await openDrawer(t);
  const drawer = within(ui.getByTestId("sb-link-drawer"));
  fireEvent.click(drawer.getByRole("checkbox", { name: "Link summer.oddyouth reels" }));
  fireEvent.click(drawer.getByRole("button", { name: "YouTube" }));
  await waitFor(() => assert.deepEqual(fake.of("sourcebook.subscriptions.list").at(-1)!.input, { service: "youtube", query: null, subject_id: summer }));
  await waitFor(() => assert.equal(rows(ui).length, 2));
  assert.equal(drawer.getByRole("button", { name: "YouTube" }).getAttribute("aria-pressed"), "true");
  assert.ok(drawer.getByText(`1 picked of 2 shown. ${LINK_HINT}`), "the reels pick stays while it is filtered out");
  fireEvent.change(drawer.getByRole("searchbox", { name: "Filter subscriptions" }), { target: { value: " SLICE " } });
  await waitFor(() => assert.deepEqual(fake.of("sourcebook.subscriptions.list").at(-1)!.input, { service: "youtube", query: "SLICE", subject_id: summer }));
  await waitFor(() => assert.deepEqual(rows(ui), ["summer_sliceyoutube:@summer_slice/shortssubscribed twiceYouTube"]));
  fireEvent.click(drawer.getByRole("button", { name: "All" }));
  fireEvent.change(drawer.getByRole("searchbox", { name: "Filter subscriptions" }), { target: { value: "nothing like it" } });
  await waitFor(() => assert.ok(drawer.getByText("Nothing matches.")));
  assert.equal(pickedText(3, 2_000, 2_412), "3 picked of 2,000 shown. Showing 2,000 of 2,412; type to narrow.");
});

test("Link N saves the picked profile links with an operation id, closes the drawer, polls sync_run_id, and Undo unlinks them", async (t) => {
  const ui = await openDrawer(t);
  const drawer = within(ui.getByTestId("sb-link-drawer"));
  fireEvent.click(drawer.getByRole("checkbox", { name: "Link summer_slice" }));
  fireEvent.click(drawer.getByRole("checkbox", { name: "Link Summer fan pics" }));
  fireEvent.click(drawer.getByRole("button", { name: "Link 2" }));
  await waitFor(() => assert.ok(ui.queryByTestId("sb-link-drawer") === null, "the drawer closed"));
  const [link] = fake.of("sourcebook.source.link");
  assert.deepEqual(link.input, { subject_id: summer, profile_links: [{ service: "youtube", profile_link: "youtube:@summer_slice/shorts" }, { service: "image", profile_link: "image:https://example.org/gallery/summer" }], linked: true });
  assert.match(link.operationId ?? "", UUID);
  await waitFor(() => assert.match(ui.getByTestId("sb-subject-status").textContent ?? "", /^Linked 2 sources\./));
  const syncRun = fake.open.lastSync!;
  await waitFor(() => assert.ok(fake.of("sourcebook.run.status").some((call) => call.input.run_id === syncRun), "the update source.link started is followed"));
  await waitFor(() => assert.ok(ui.getByTestId(`sb-subject-source-${shorts}`)));
  await waitFor(() => assert.equal(within(ui.getByTestId(`sb-subject-source-${shorts}`)).getAllByRole("cell")[3].textContent, "3"), { timeout: 3000 });
  assert.equal(fake.of("sourcebook.book.sync").length, 0, "the update came from source.link's answer; nothing else started one");
  fireEvent.click(within(ui.getByTestId("sb-subject-status")).getByRole("button", { name: "Undo" }));
  await waitFor(() => assert.ok(ui.queryByTestId(`sb-subject-source-${gallery}`) === null, "the image source left the table"));
  assert.deepEqual(fake.of("sourcebook.source.link").at(-1)!.input, { subject_id: summer, profile_links: [{ service: "youtube", profile_link: "youtube:@summer_slice/shorts" }, { service: "image", profile_link: "image:https://example.org/gallery/summer" }], linked: false });
  assert.equal(fake.links.get(`${summer}.${shorts}`), false);
  assert.equal(fake.links.get(`${summer}.${fancam}`), true, "the source linked before stays");

  // A failed link keeps the drawer and its picks, with the store's sentence.
  fireEvent.click(ui.getByRole("button", { name: "Link a subscription…" }));
  await waitFor(() => assert.ok(ui.getByTestId("sb-link-drawer")));
  fake.subjectFailures["sourcebook.source.link"] = [{ code: "TOO_LARGE", message: "A subject holds at most 64 sources." }];
  await waitFor(() => assert.ok(within(ui.getByTestId("sb-link-drawer")).getByRole("checkbox", { name: "Link summer.oddyouth reels" })));
  fireEvent.click(within(ui.getByTestId("sb-link-drawer")).getByRole("checkbox", { name: "Link summer.oddyouth reels" }));
  fireEvent.click(within(ui.getByTestId("sb-link-drawer")).getByRole("button", { name: "Link 1" }));
  await waitFor(() => assert.equal(within(ui.getByTestId("sb-link-drawer")).getByRole("alert").textContent, "A subject holds at most 64 sources."));
  assert.ok(ui.getByTestId("sb-link-drawer"), "the drawer stays open");
  assert.equal(fake.links.get(`${summer}.${reels}`), undefined, "nothing was linked");
});
