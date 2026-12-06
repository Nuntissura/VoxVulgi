import assert from "node:assert/strict";
import test, { afterEach, beforeEach } from "node:test";
import { createElement } from "react";
import { UUID, createFake, installTauri, setupDom, undeclaredControls } from "./wp0360FakeSourcebook.ts";

// WP-0360 MT-04: Tag ▾ and Album ▾ filters, the filter line, Tag this view… with its run line and Undo, New
// album…, and the Manage drawer (rename with Undo, merge, delete with its inline question), against a stateful
// fake of interface.commands (VV-0360-POLICY-007, 009, 011, 012, 027; VV-0360-TD-030, TD-037).
const dom = setupDom();
const fake = createFake();
installTauri(dom, fake);

const { cleanup, fireEvent, render, waitFor, within } = await import("@testing-library/react");
const { hydrateUiPreferences } = await import("../src/lib/persist.ts");
await hydrateUiPreferences();
const { SourcebookPage } = await import("../src/features/sourcebook/SourcebookPage.tsx");
const { AGENT_ACTION_ID_PATTERN } = await import("../src/features/sourcebook/galleryModel.ts");

let red = "";
let stage = "";
let best = "";
beforeEach(() => {
  fake.reset();
  red = fake.seed("tag", "red gown", ["item-000", "item-001", "item-002", "item-003", "item-004"]);
  stage = fake.seed("tag", "stage", ["item-000", "item-002"]);
  best = fake.seed("album", "best", ["item-005", "item-001", "item-003"]);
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
const runLine = (ui: Ui) => ui.getByTestId("sb-gallery-run-line");
const openMenu = (ui: Ui, kind: "Tag" | "Album") => {
  fireEvent.click(ui.getByRole("button", { name: `${kind} ▾` }));
  return within(ui.getByRole("group", { name: kind === "Tag" ? "Tags" : "Albums" }));
};

test("Tag ▾ lists tags with counts; choosing filters every view call; tags combine (all must match), at most 4; the filter line removes and clears", async (t) => {
  const ui = await renderPage(t);
  assert.equal(ui.queryByTestId("sb-gallery-filter-line"), null, "no line while no filter is on");
  const tagButton = ui.getByRole("button", { name: "Tag ▾" });
  assert.equal(tagButton.getAttribute("data-agent-action-id"), "sb-gallery-tag-menu");
  assert.ok(tagButton.closest(".sb-strip"), "Tag ▾ sits in the toolbar");
  let menu = openMenu(ui, "Tag");
  await waitFor(() => assert.ok(menu.getByRole("button", { name: /red gown/ })));
  const redOption = menu.getByRole("button", { name: /red gown/ });
  assert.equal(redOption.textContent, "red gown5");
  assert.equal(redOption.getAttribute("data-agent-action-id"), `sb-gallery-filter-tag.${red}`);
  assert.equal(redOption.getAttribute("data-agent-effect-class"), "read_only");
  assert.match(menu.getByRole("searchbox", { name: "Filter tags" }).getAttribute("data-agent-action-id") ?? "", /^sb-tag-filter-search$/);
  assert.ok(menu.getByText("Up to 4 tags; an item must carry all of them. Counts are tagged items."));

  fireEvent.click(redOption);
  await waitFor(() => assert.equal(count(ui), "5 items"));
  assert.deepEqual(lastPage().tag_ids, [red]);
  assert.equal(lastPage().album_id, null);
  assert.equal(menu.getByRole("button", { name: /red gown/ }).getAttribute("aria-pressed"), "true");
  fireEvent.click(menu.getByRole("button", { name: /stage/ }));
  await waitFor(() => assert.equal(count(ui), "2 items"));
  assert.deepEqual(lastPage().tag_ids, [red, stage]);
  const line = ui.getByTestId("sb-gallery-filter-line");
  assert.equal(line.textContent, "Showing:Tag: red gown×·Tag: stage×Clear filters");

  fireEvent.change(menu.getByRole("searchbox", { name: "Filter tags" }), { target: { value: "STA" } });
  assert.deepEqual(menu.getAllByRole("button", { name: /stage|red gown/ }).map((button) => button.textContent), ["✓ stage2"], "the filter field narrows by name, ignoring case");
  fireEvent.click(ui.getByRole("button", { name: "Tag ▾" }));

  const remove = within(line).getByRole("button", { name: "Remove the filter Tag: red gown" });
  assert.equal(remove.getAttribute("data-agent-action-id"), `sb-gallery-filter-remove.${red}`);
  fireEvent.click(remove);
  await waitFor(() => assert.equal(count(ui), "2 items"));
  assert.deepEqual(lastPage().tag_ids, [stage]);
  fireEvent.click(within(ui.getByTestId("sb-gallery-filter-line")).getByRole("button", { name: "Clear filters" }));
  await waitFor(() => assert.equal(count(ui), "120 items"));
  assert.equal(ui.queryByTestId("sb-gallery-filter-line"), null);

  for (const name of ["a", "b"]) fake.seed("tag", name, ["item-000"]);
  menu = openMenu(ui, "Tag");
  // Options by their name cell (the accessible name joins the name and count cells).
  const option = (name: string) => menu.getAllByRole("button").find((button) => button.querySelector(".sb-optname")?.textContent?.replace("✓ ", "") === name) as HTMLButtonElement;
  await waitFor(() => assert.ok(option("b")));
  for (const name of ["red gown", "stage", "a", "b"]) fireEvent.click(option(name));
  await waitFor(() => assert.equal(count(ui), "1 item"));
  assert.equal(lastPage().tag_ids.length, 4);
  fake.seed("tag", "c", ["item-000"]);
  fireEvent.click(ui.getByRole("button", { name: "Tag ▾" }));
  menu = openMenu(ui, "Tag");
  await waitFor(() => assert.ok(option("c")));
  assert.equal(option("c").disabled, true, "a fifth tag cannot be added");
  assert.equal(option("a").disabled, false, "a filter that is on can still be turned off");
});

test("Album ▾ shows one album in its own order; choosing another replaces it; New album… makes an album with an operation id", async (t) => {
  const ui = await renderPage(t);
  let menu = openMenu(ui, "Album");
  await waitFor(() => assert.ok(menu.getByRole("button", { name: /best/ })));
  assert.ok(menu.getByText("One album at a time; it shows in the album's own order."));
  const option = menu.getByRole("button", { name: /best/ });
  assert.equal(option.getAttribute("data-agent-action-id"), `sb-gallery-filter-album.${best}`);
  fireEvent.click(option);
  await waitFor(() => assert.equal(count(ui), "3 items"));
  assert.equal(ui.queryByRole("group", { name: "Albums" }), null, "choosing an album closes the menu");
  assert.equal(lastPage().album_id, best);
  assert.deepEqual(lastPage().tag_ids, []);
  const tiles = () => [...ui.container.querySelectorAll(".sb-tile-open")].map((button) => button.getAttribute("aria-label"));
  await waitFor(() => assert.deepEqual(tiles(), ["Open picture 1: Stage photo 6", "Open picture 2: Stage photo 2. Tags: red gown", "Open picture 3: Stage photo 4. Tags: red gown"]));
  assert.equal(ui.getByTestId("sb-gallery-filter-line").textContent, "Showing:Album: best×Clear filters");

  const trip = fake.seed("album", "trip", ["item-010"]);
  menu = openMenu(ui, "Album");
  await waitFor(() => assert.ok(menu.getByRole("button", { name: /trip/ })));
  fireEvent.click(menu.getByRole("button", { name: /trip/ }));
  await waitFor(() => assert.equal(count(ui), "1 item"));
  assert.equal(lastPage().album_id, trip, "a second album replaces the first");

  menu = openMenu(ui, "Album");
  const make = menu.getByRole("button", { name: "New album…" });
  assert.equal(make.getAttribute("data-agent-action-id"), "sb-gallery-album-new");
  assert.equal(make.getAttribute("data-agent-effect-class"), "reversible_state_change");
  fireEvent.click(make);
  const field = menu.getByRole("textbox", { name: "New album name" });
  assert.equal(field.getAttribute("data-agent-action-id"), "sb-album-new-name");
  fireEvent.change(field, { target: { value: "  for   the book " } });
  fireEvent.click(menu.getByRole("button", { name: "Make album" }));
  await waitFor(() => assert.ok(menu.getByText("The album for the book is ready.")));
  const [define] = fake.of("sourcebook.tag.define");
  assert.deepEqual(define.input, { tag_id: null, kind: "album", name: "for the book", expected_rev: 0 });
  assert.match(define.operationId ?? "", UUID);
  await waitFor(() => assert.ok(menu.getByRole("button", { name: /for the book/ })));
});

test("Tag this view… asks with the view's count, sends the whole view as the target, shows progress and the fixed sentence; Undo runs bulk.undo", async (t) => {
  const ui = await renderPage(t);
  fireEvent.click(within(ui.getByRole("group", { name: "Kind" })).getByRole("button", { name: "Pictures" }));
  await waitFor(() => assert.equal(count(ui), "108 items"));
  const menu = openMenu(ui, "Tag");
  await waitFor(() => assert.ok(menu.getByRole("button", { name: /red gown/ })));
  const tagView = menu.getByRole("button", { name: "Tag this view…" });
  assert.equal(tagView.getAttribute("data-agent-action-id"), "sb-gallery-tag-view");
  assert.equal(tagView.getAttribute("data-agent-effect-class"), "reversible_state_change");
  fireEvent.click(tagView);
  assert.equal(runLine(ui).getAttribute("data-run-state"), "confirm");
  assert.match(runLine(ui).textContent ?? "", /^Tag the 108 items of this view withChoose a tagred gownstage\?ConfirmCancelEvery item of the view is changed, not only the ones on screen\.$/);
  const confirm = within(runLine(ui)).getByRole("button", { name: "Confirm" }) as HTMLButtonElement;
  assert.equal(confirm.getAttribute("data-agent-action-id"), "sb-gallery-run-confirm");
  assert.equal(confirm.disabled, true, "a tag must be chosen first");
  const picker = within(runLine(ui)).getByRole("combobox", { name: "Tag" });
  assert.equal(picker.getAttribute("data-agent-action-id"), "sb-tag-picker");
  assert.equal(picker.getAttribute("data-agent-effect-class"), "read_only");
  assert.equal(picker.getAttribute("data-agent-input-kind"), "select", "agents choose the tag with select_option");
  fireEvent.change(picker, { target: { value: red } });
  fireEvent.click(within(runLine(ui)).getByRole("button", { name: "Confirm" }));
  await waitFor(() => assert.equal(runLine(ui).getAttribute("data-run-state"), "running"));
  const [apply] = fake.of("sourcebook.bulk.apply");
  assert.deepEqual(apply.input, { action: "link", tag_id: red, target: { view: { view: "pictures", query: null, favourite_ids: [], tag_ids: [], album_id: null, subject_id: null, source_key: null } } });
  assert.match(apply.operationId ?? "", UUID);
  assert.match(runLine(ui).textContent ?? "", /^Tagging 1 of 108…/);
  assert.equal(within(runLine(ui)).getByRole("button", { name: "Cancel" }).getAttribute("data-agent-action-id"), "sb-gallery-run-cancel");
  await waitFor(() => assert.equal(runLine(ui).getAttribute("data-run-state"), "done"), { timeout: 3000 });
  assert.equal(ui.getByTestId("sb-gallery-run-text").textContent, "Added the tag red gown to 103 items.");
  assert.ok(within(runLine(ui)).getByText("5 already had it."));
  assert.ok(within(runLine(ui)).getByText("Undo is available until VoxVulgi closes."));
  assert.equal(fake.items.filter((item) => fake.links.get(`${red}.${item.id}`)?.linked).length, 108);

  const undo = within(runLine(ui)).getByRole("button", { name: "Undo" });
  assert.equal(undo.getAttribute("data-agent-action-id"), "sb-gallery-run-undo");
  fireEvent.click(undo);
  await waitFor(() => assert.equal(ui.getByTestId("sb-gallery-run-text").textContent, "Undone: 103 items put back."), { timeout: 3000 });
  assert.deepEqual(fake.of("sourcebook.bulk.undo")[0].input, { run_id: apply.operationId });
  assert.equal(fake.items.filter((item) => fake.links.get(`${red}.${item.id}`)?.linked).length, 5, "only the run's own changes went back");
  assert.equal(within(runLine(ui)).queryByRole("button", { name: "Undo" }), null);
  fireEvent.click(within(runLine(ui)).getByRole("button", { name: "Close" }));
  assert.equal(ui.queryByTestId("sb-gallery-run-line"), null);
});

test("Manage tags: rename with Undo, a held name refused with the sentence, merge into another tag, delete asks inline; Undo brings it back", async (t) => {
  const ui = await renderPage(t);
  fireEvent.click(openMenu(ui, "Tag").getByRole("button", { name: "Manage tags…" }));
  const drawer = within(ui.getByRole("complementary", { name: "Manage tags" }));
  await waitFor(() => assert.ok(drawer.getByRole("button", { name: "Close" })));
  assert.equal(drawer.getByRole("button", { name: "Close" }).getAttribute("data-agent-action-id"), "sb-tags-drawer-close");
  const row = () => within(ui.getByTestId(`sb-tags-row-${red}`));
  assert.equal(ui.getByTestId(`sb-tags-row-${red}`).textContent, "red gown5RenameMerge into…Delete");

  fireEvent.click(row().getByRole("button", { name: "Rename" }));
  const field = row().getByRole("textbox", { name: "New name for red gown" });
  assert.equal(field.getAttribute("data-agent-action-id"), `sb-tags-rename-input.${red}`);
  fireEvent.change(field, { target: { value: "STAGE" } });
  fireEvent.click(row().getByRole("button", { name: "Save name" }));
  await waitFor(() => assert.equal(drawer.getByRole("alert").textContent, "A tag named stage exists; merge into it instead"));
  fireEvent.change(row().getByRole("textbox", { name: "New name for red gown" }), { target: { value: "gala gown" } });
  fireEvent.click(row().getByRole("button", { name: "Save name" }));
  await waitFor(() => assert.equal(ui.getByTestId("sb-gallery-run-text").textContent, "Renamed red gown to gala gown."));
  assert.deepEqual(fake.of("sourcebook.tag.define").at(-1)!.input, { tag_id: red, name: "gala gown", expected_rev: 1 });
  const renameUndo = within(runLine(ui)).getByRole("button", { name: "Undo" });
  assert.equal(renameUndo.getAttribute("data-agent-action-id"), "sb-tags-rename-undo");
  fireEvent.click(renameUndo);
  await waitFor(() => assert.equal(ui.getByTestId("sb-gallery-run-text").textContent, "Renamed gala gown to red gown."));
  assert.equal(fake.tags.get(red)!.name, "red gown");

  await waitFor(() => assert.match(ui.getByTestId(`sb-tags-row-${stage}`).textContent ?? "", /^stage2/));
  fireEvent.click(within(ui.getByTestId(`sb-tags-row-${stage}`)).getByRole("button", { name: "Merge into…" }));
  const target = drawer.getByRole("combobox", { name: "Merge stage into" });
  assert.equal(target.getAttribute("data-agent-action-id"), `sb-tags-merge-target.${stage}`);
  assert.equal(target.getAttribute("data-agent-input-kind"), "select");
  fireEvent.change(target, { target: { value: red } });
  const merge = drawer.getByRole("button", { name: "Merge" });
  assert.equal(merge.getAttribute("data-agent-action-id"), `sb-tags-merge-confirm.${stage}`);
  fireEvent.click(merge);
  await waitFor(() => assert.equal(ui.getByTestId("sb-gallery-run-text").textContent, "Merged stage into red gown: 2 items."), { timeout: 3000 });
  assert.deepEqual(fake.of("sourcebook.tag.retire")[0].input, { tag_id: stage, into_tag_id: red });
  assert.equal(fake.tags.get(stage)!.state, "merged");
  await waitFor(() => assert.ok(ui.queryByTestId(`sb-tags-row-${stage}`) === null, "a merged tag leaves the list"));
  fireEvent.click(within(runLine(ui)).getByRole("button", { name: "Undo" }));
  await waitFor(() => assert.equal(fake.tags.get(stage)!.state, "active"), { timeout: 3000 });
  await waitFor(() => assert.ok(ui.getByTestId(`sb-tags-row-${stage}`)));

  fireEvent.click(row().getByRole("button", { name: "Delete" }));
  assert.equal(ui.getByTestId("sb-tags-delete-question").textContent, "Remove the tag red gown from 5 items?");
  fireEvent.click(drawer.getByRole("button", { name: "Cancel" }));
  assert.equal(ui.queryByTestId("sb-tags-delete-question"), null);
  fireEvent.click(row().getByRole("button", { name: "Delete" }));
  const remove = drawer.getByRole("button", { name: "Remove" });
  assert.equal(remove.getAttribute("data-agent-action-id"), `sb-tags-delete-confirm.${red}`);
  fireEvent.click(remove);
  await waitFor(() => assert.equal(ui.getByTestId("sb-gallery-run-text").textContent, "Deleted the tag red gown."), { timeout: 3000 });
  assert.deepEqual(fake.of("sourcebook.tag.retire").at(-1)!.input, { tag_id: red, into_tag_id: null });
  assert.equal(fake.items.filter((item) => fake.links.get(`${red}.${item.id}`)?.linked).length, 0, "delete detached every item; no item was deleted");
  assert.equal(fake.items.length, 120);
  fireEvent.click(within(runLine(ui)).getByRole("button", { name: "Undo" }));
  await waitFor(() => assert.equal(fake.items.filter((item) => fake.links.get(`${red}.${item.id}`)?.linked).length, 5), { timeout: 3000 });
  assert.equal(fake.tags.get(red)!.state, "active");

  fireEvent.click(drawer.getByRole("button", { name: "Close" }));
  fireEvent.click(openMenu(ui, "Album").getByRole("button", { name: "Manage albums…" }));
  const albums = within(ui.getByRole("complementary", { name: "Manage albums" }));
  await waitFor(() => assert.ok(albums.getByRole("button", { name: "Delete" })));
  fireEvent.click(albums.getByRole("button", { name: "Delete" }));
  assert.equal(ui.getByTestId("sb-tags-delete-question").textContent, "Delete the album best? Its 3 items stay in the library; only the album and its order go.");
  assert.equal(albums.getByRole("button", { name: "Cancel" }).getAttribute("data-agent-action-id"), `sb-tags-delete-cancel.${best}`);
});

test("menus, filter line, run line and drawer declare every control with the contract's ids and effect classes; nothing is a card", async (t) => {
  const ui = await renderPage(t);
  const effects: Record<string, string> = {};
  const collect = () => {
    assert.deepEqual(undeclaredControls(ui.container).map((element) => element.outerHTML.slice(0, 80)), []);
    for (const element of ui.container.querySelectorAll("[data-agent-action-id]")) {
      const id = element.getAttribute("data-agent-action-id")!;
      assert.match(id, AGENT_ACTION_ID_PATTERN);
      effects[id.replace(/\.[0-9a-f-]{36}$/, ".<id>").replace(/^sb-gallery-tile\.item-\d+$/, "sb-gallery-tile.<item>")] = element.getAttribute("data-agent-effect-class")!;
    }
  };
  openMenu(ui, "Tag");
  fireEvent.click(await within(ui.getByRole("group", { name: "Tags" })).findByRole("button", { name: /red gown/ }));
  openMenu(ui, "Album");
  fireEvent.click(within(ui.getByRole("group", { name: "Albums" })).getByRole("button", { name: "New album…" }));
  await waitFor(() => assert.ok(ui.getByTestId("sb-gallery-filter-line")));
  collect();
  fireEvent.click(within(ui.getByRole("group", { name: "Albums" })).getByRole("button", { name: "Manage albums…" }));
  fireEvent.click(within(ui.getByRole("group", { name: "Tags" })).getByRole("button", { name: "Tag this view…" }));
  await waitFor(() => assert.ok(ui.getByRole("complementary", { name: "Manage albums" })));
  collect();
  for (const [id, effect] of Object.entries({
    "sb-gallery-tag-menu": "read_only", "sb-gallery-album-menu": "read_only", "sb-gallery-select": "read_only", "sb-gallery-filter-tag.<id>": "read_only",
    "sb-gallery-tag-view": "reversible_state_change", "sb-gallery-album-new": "reversible_state_change", "sb-gallery-tags-manage": "read_only",
    "sb-gallery-filter-remove.<id>": "read_only", "sb-gallery-filters-clear": "read_only", "sb-tag-filter-search": "read_only", "sb-album-new-name": "read_only",
    "sb-tag-picker": "read_only", "sb-gallery-run-confirm": "reversible_state_change", "sb-gallery-run-cancel": "read_only",
    "sb-tags-rename.<id>": "reversible_state_change", "sb-tags-merge.<id>": "reversible_state_change", "sb-tags-delete.<id>": "reversible_state_change", "sb-tags-drawer-close": "read_only",
  })) assert.equal(effects[id], effect, id);
  assert.equal(ui.container.querySelectorAll('[class*="card"]').length, 0);
});

test("D2: an open menu measures the Sourcebook page that clips it and sets its left, width and height from placePopover", async (t) => {
  const ui = await renderPage(t);
  const page = ui.getByTestId("sb-page-gallery");
  page.style.overflow = "hidden";
  const box = (left: number, top: number, width: number, height: number) => ({ x: left, y: top, left, top, width, height, right: left + width, bottom: top + height, toJSON: () => ({}) });
  t.mock.method(dom.window.Element.prototype, "getBoundingClientRect", function (this: Element) {
    if (this === page) return box(17, 269, 756, 314);
    if (this.classList.contains("sb-anchor") && this.textContent?.startsWith("Album")) return box(659, 324, 73, 30);
    return box(0, 0, 0, 0);
  });
  fireEvent.click(ui.getByRole("button", { name: "Album ▾" }));
  const pop = ui.getByTestId("sb-album-menu");
  await waitFor(() => assert.equal(pop.style.left, "-194px"));
  assert.equal(pop.style.width, "300px");
  assert.equal(pop.style.maxHeight, "217px", "from the button's bottom (+4 px) to the page's bottom (-8 px)");
  assert.equal(pop.classList.contains("sb-pop-up"), false);
  assert.ok(within(pop).getByRole("button", { name: "Manage albums…" }), "the footer is part of the capped, scrolling popover");
});
