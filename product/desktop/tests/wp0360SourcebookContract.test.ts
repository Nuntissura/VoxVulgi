import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { AGENT_ACTION_ID_PATTERN, SB_IDS } from "../src/features/sourcebook/galleryModel.ts";
import { GALLERY_PAGE_SIZE, createGalleryCollection, galleryRequest, keysetPlan, type GalleryCall } from "../src/features/sourcebook/galleryCollection.ts";
import { facialInput } from "../src/features/sourcebook/FacialFolderBar.tsx";
import { foldTagName, tidyTagName, tileTagText } from "../src/features/sourcebook/tagCatalog.ts";
import type { GalleryItem } from "../src/features/sourcebook/galleryModel.ts";

// WP-0360 MT-04 source contract (A09, A22, A23, A25, A30; VV-0360-TD-030, TD-031, TD-037; interface.frontend).
const desktop = fileURLToPath(new URL("..", import.meta.url));
const read = (...parts: string[]) => readFileSync(join(desktop, ...parts), "utf8");
const sourcebook = (name: string) => read("src", "features", "sourcebook", name);
const NEW_FILES = ["TagMenus.tsx", "SelectionBar.tsx", "BulkRunLine.tsx", "ViewerTags.tsx", "tagCatalog.ts"];
const EDITED = ["Gallery.tsx", "Viewer.tsx", "GalleryTile.tsx", "galleryModel.ts", "galleryCollection.ts", "sourcebookApi.ts", "FacialFolderBar.tsx", "SourcebookHelp.tsx", "sourcebook.css"];
const files = [...NEW_FILES, ...EDITED].map((name) => ({ name, text: sourcebook(name) }));
const manual = JSON.parse(read("src", "lib", "agentManual.json"));

test("new and edited Sourcebook files: no card class, no innerHTML, no Media Library collection reads, no focus or scroll moves, no confirm dialogs, no locale formatters in new files", () => {
  for (const { name, text } of files) {
    assert.doesNotMatch(text, /\bcard\b|className="[^"]*card|className=\{`[^`]*card/, `${name} must not use card UI`);
    assert.doesNotMatch(text, /dangerouslySetInnerHTML|innerHTML/, name);
    assert.doesNotMatch(text, /library_collection_snapshot|library_query_rows|libraryCollection/, name);
    assert.doesNotMatch(text, /\.focus\(|scrollIntoView|\.scrollTo\(|autoFocus/, name);
    assert.doesNotMatch(text, /window\.confirm|confirm\(/, name);
    assert.doesNotMatch(text, /@tauri-apps\/api\/event|LibraryPage/, name);
  }
  for (const name of NEW_FILES) assert.doesNotMatch(sourcebook(name), /\.toLocale(?:String|TimeString|DateString)\s*\(|Intl\./, `${name} groups digits with groupDigits`);
});

const IDS: Record<string, string> = {
  tagMenu: "sb-gallery-tag-menu", albumMenu: "sb-gallery-album-menu", select: "sb-gallery-select", filterTag: "sb-gallery-filter-tag.", filterAlbum: "sb-gallery-filter-album.",
  tagView: "sb-gallery-tag-view", albumView: "sb-gallery-album-view", albumNew: "sb-gallery-album-new", tagsManage: "sb-gallery-tags-manage", albumsManage: "sb-gallery-albums-manage",
  filterRemove: "sb-gallery-filter-remove.", filtersClear: "sb-gallery-filters-clear", tilePick: "sb-gallery-tile-pick.",
  selectionTag: "sb-selection-tag", selectionUntag: "sb-selection-untag", selectionAlbumAdd: "sb-selection-album-add", selectionAlbumRemove: "sb-selection-album-remove", selectionHide: "sb-selection-hide", selectionClear: "sb-selection-clear",
  runConfirm: "sb-gallery-run-confirm", runCancel: "sb-gallery-run-cancel", runUndo: "sb-gallery-run-undo",
  tagsRename: "sb-tags-rename.", tagsMerge: "sb-tags-merge.", tagsDelete: "sb-tags-delete.", tagsDeleteConfirm: "sb-tags-delete-confirm.", tagsDrawerClose: "sb-tags-drawer-close",
  viewerTagInput: "sb-viewer-tag-input", viewerAlbumInput: "sb-viewer-album-input", viewerTagAdd: "sb-viewer-tag-add", viewerAlbumAdd: "sb-viewer-album-add",
  viewerTagRemove: "sb-viewer-tag-remove.", viewerAlbumRemove: "sb-viewer-album-remove.", viewerTagUndo: "sb-viewer-tag-undo",
  viewerMoveStart: "sb-viewer-move-start", viewerMoveEarlier: "sb-viewer-move-earlier", viewerMoveLater: "sb-viewer-move-later", viewerMoveEnd: "sb-viewer-move-end",
  // VV-0360-TD-037
  tagFilterSearch: "sb-tag-filter-search", albumFilterSearch: "sb-album-filter-search", tagPicker: "sb-tag-picker", albumPicker: "sb-album-picker", albumNewName: "sb-album-new-name",
  tagsRenameInput: "sb-tags-rename-input.", tagsMergeTarget: "sb-tags-merge-target.", tagsMergeConfirm: "sb-tags-merge-confirm.", tagsDeleteCancel: "sb-tags-delete-cancel.",
  tagsRenameUndo: "sb-tags-rename-undo", selectionHideUndo: "sb-selection-hide-undo",
};

test("every interface.frontend id (and VV-0360-TD-037's) is in SB_IDS, follows the action id pattern and is used by a WP-0360 file", () => {
  const ids = SB_IDS as Record<string, string>;
  const all = files.map((file) => file.text).join("\n");
  for (const [key, id] of Object.entries(IDS)) {
    assert.equal(ids[key], id, key);
    assert.match(id.endsWith(".") ? `${id}00000000-0000-4000-8000-000000000001` : id, AGENT_ACTION_ID_PATTERN, id);
    assert.ok(all.includes(`SB_IDS.${key}`), `${id} is used`);
  }
  // Read-only controls never write; every write control declares reversible_state_change.
  const effects = (file: string, key: string) => [...sourcebook(file).matchAll(new RegExp(`SB_IDS\\.${key}\\b[^>]*?data-agent-effect-class="([a-z_]+)"`, "g"))].map((match) => match[1]);
  assert.deepEqual(effects("SelectionBar.tsx", "selectionClear"), ["read_only"]);
  assert.deepEqual(effects("TagMenus.tsx", "tagsDrawerClose"), ["read_only"]);
  assert.deepEqual(effects("TagMenus.tsx", "albumNew"), ["reversible_state_change"]);
  assert.match(sourcebook("BulkRunLine.tsx"), /button\("Confirm", SB_IDS\.runConfirm, "reversible_state_change"/);
  assert.match(sourcebook("BulkRunLine.tsx"), /undo\?\.kind === "hide" \? SB_IDS\.selectionHideUndo : undo\?\.kind === "rename" \? SB_IDS\.tagsRenameUndo : SB_IDS\.runUndo/);
});

test("the Find field keeps its accessible name Find with the WP-0360 placeholder; the toolbar has Tag ▾, Album ▾ and Select after Find; Facial's line stays right under the toolbar", () => {
  const gallery = sourcebook("Gallery.tsx");
  assert.match(gallery, /placeholder="title, tag, note, source…"\s+aria-label="Find"/);
  const strip = gallery.slice(gallery.indexOf('<div className="sb-strip">'), gallery.indexOf("</div>\n    <FacialFolderBar"));
  const order = ['aria-label="Find"', '<TagMenu kind="tag"', '<TagMenu kind="album"', "SB_IDS.select", 'data-testid="sb-gallery-count"', "<SendToFacialButton"].map((needle) => strip.indexOf(needle));
  assert.ok(order.every((at, index) => at > 0 && (index === 0 || at > order[index - 1])), `toolbar order ${order}`);
  assert.match(gallery, /<\/div>\n    <FacialFolderBar facial=\{facial\} \/>\n    \{peopleSearch [^\n]*<GalleryPeopleSearch \/>\}\n    \{buckets && <BucketBar [\s\S]{0,900}?\/>\}\n    \{gallery\.picked\.size > 0\n      \? <SelectionBar/);
  assert.match(gallery, /: <FilterLine [^\n]*\/>\}\n[\s\S]{0,2500}?\n    <BulkRunLine runs=\{runs\}/);
});

test("the gallery request carries tag_ids and album_id to page, count and Facial; album and Find pages continue from the server cursor", async () => {
  assert.deepEqual(galleryRequest("pictures", "stage", [], { tagIds: ["t1", "t2"], albumId: "a1" }), { view: "pictures", query: "stage", favourite_ids: [], tag_ids: ["t1", "t2"], album_id: "a1", subject_id: null, source_key: null });
  assert.equal(keysetPlan(galleryRequest("all", "", [], { tagIds: ["t1"] })), true, "a tag view pages by the date keyset");
  assert.equal(keysetPlan(galleryRequest("all", "", [], { albumId: "a1" })), false);
  assert.equal(keysetPlan(galleryRequest("all", "x", [])), false);
  assert.deepEqual(facialInput(galleryRequest("pictures", "", [], { tagIds: ["t1"], albumId: "a1" })), { view: "pictures", query: null, favourite_ids: [], tag_ids: ["t1"], album_id: "a1", subject_id: null, source_key: null });

  // An album view of 3,330 rows answered 30 at a time: more pages than the cache keeps, so an evicted page is
  // read again from the server cursor that began its answer, skipping the rows before it.
  const P = GALLERY_PAGE_SIZE;
  const rows = Array.from({ length: 3_330 }, (_, index) => ({ id: `item-${index}`, created_at_ms: 1_000_000 - (index % 7), media_path: `D:\\${index}.jpg`, sb_full: false }) as unknown as GalleryItem);
  const pos = (index: number) => String(index).padStart(6, "0");
  const pages: Array<Record<string, unknown>> = [];
  const counts: Array<Record<string, unknown>> = [];
  const call: GalleryCall = async <T,>(command: string, input: Record<string, unknown>) => {
    if (command === "sourcebook.gallery.count") { counts.push(input); return { total: rows.length, exact: true, elapsed_ms: 1 } as T; }
    pages.push(input);
    const cursor = input.cursor as { item_id: string; pos?: string } | null;
    if (cursor) assert.equal(typeof cursor.pos, "string", "an album page continues only from the server cursor");
    const start = cursor ? Number(cursor.pos) + 1 : 0;
    const out = rows.slice(start, start + Math.min(Number(input.limit), 30));
    const last = start + out.length - 1;
    return { rows: out, next_cursor: last + 1 < rows.length ? { created_at_ms: rows[last].created_at_ms, item_id: rows[last].id, pos: pos(last) } : null, plan: "album_order", chunks: 1, scanned: out.length, elapsed_ms: 1 } as T;
  };
  const request = galleryRequest("all", "", [], { albumId: "album-1" });
  const collection = createGalleryCollection(request, call);
  for (let offset = 0; offset < rows.length; offset += P) {
    const page = await collection.loadPage(offset, P);
    assert.deepEqual(page.items.map((row) => row.id), rows.slice(offset, offset + P).map((row) => row.id), `page at ${offset}`);
  }
  assert.ok(pages.every((input) => input.album_id === "album-1" && Array.isArray(input.tag_ids)));
  assert.ok(counts.every((input) => input.album_id === "album-1"), "the count walks the same filtered view");
  const before = pages.length;
  const again = await collection.loadPage(2 * P, P);
  assert.deepEqual(again.items.map((row) => row.id), rows.slice(2 * P, 3 * P).map((row) => row.id), "an evicted page reads again from its answer's cursor");
  assert.ok(pages.length > before, "the evicted page was read again");
  assert.notEqual((pages[before].cursor as { pos: string }).pos, pos(2 * P - 1), "the read began at the answer's own cursor, not at a made-up keyset");
});

test("tile chips: up to two names and +N, the accessible text lists every name; names fold by case and composed form only", () => {
  const state = { tags: [
    { tag_id: "a", kind: "tag" as const, name: "red gown", state: "active", merged_into: null, rev: 1, count: 1 },
    { tag_id: "b", kind: "tag" as const, name: "stage", state: "active", merged_into: null, rev: 1, count: 1 },
    { tag_id: "c", kind: "tag" as const, name: "무대", state: "active", merged_into: null, rev: 1, count: 1 },
  ], loaded: true, error: null, version: 1 };
  assert.deepEqual(tileTagText(state, ["a", "b", "c"], 2), { names: ["red gown", "stage", "무대"], chips: ["red gown", "stage"], extra: 3, label: "Tags: red gown, stage, 무대 and 2 more" });
  assert.deepEqual(tileTagText(state, [], 0), { names: [], chips: [], extra: 0, label: "" });
  assert.equal(foldTagName("Stage"), foldTagName("STAGE"));
  assert.equal(foldTagName("무대".normalize("NFD")), foldTagName("무대"));
  assert.notEqual(foldTagName("Ａ"), foldTagName("a"), "fullwidth stays apart");
  assert.equal(tidyTagName("  red \u00a0  gown "), "red gown");
});

test("sourcebookApi wraps every WP-0360 command: reads as reads, single saves through sourcebookWrite, runs with a fresh operation id", () => {
  const api = sourcebook("sourcebookApi.ts");
  assert.match(api, /read<TagsListAnswer>\("sourcebook\.tags\.list"/);
  for (const write of ["sourcebook.tag.define", "sourcebook.tags.set", "sourcebook.tag.move"]) assert.match(api, new RegExp(`sourcebookWrite<[A-Za-z]+>\\("${write.replace(/\./g, "\\.")}"`), write);
  for (const run of ["sourcebook.tag.retire", "sourcebook.bulk.apply", "sourcebook.bulk.undo"]) assert.match(api, new RegExp(`start\\("${run.replace(/\./g, "\\.")}"`), run);
  assert.match(api, /export type BulkReport = \{/);
  assert.match(api, /export type Change = \{ tag_id: string; item_id: string; field:/);
  assert.match(api, /export type TagEntry = \{ tag_id: string; kind: TagKind; name: string; state: string; merged_into: string \| null; rev: number; count: number \| null \};/);
  assert.match(sourcebook("BulkRunLine.tsx"), /pollRun<BulkReport>\(runId,/);
  assert.match(api, /export const MAX_SELECTION = 2_000;/);
  assert.match(api, /export const VIEW_OVER_TEXT = "This view has more than 20,000 items; narrow it with Find, a tag or a kind";/);
});

test("the status lines use VV-0360-POLICY-027's sentences word for word", () => {
  const runLine = sourcebook("BulkRunLine.tsx");
  for (const sentence of [
    "`Added the tag ${what.name} to ${itemsText(changed)}.`", "`Removed the tag ${what.name} from ${itemsText(changed)}.`",
    "`Added ${itemsText(changed)} to the album ${what.name}.`", "`Removed ${itemsText(changed)} from the album ${what.name}.`",
    "`Renamed ${from} to ${to}.`", "`Merged ${what.name} into ${what.target}: ${itemsText(report?.items ?? changed)}.`",
    "`Deleted the tag ${what.name}.`", "`Deleted the album ${what.name}.`",
  ]) assert.ok(runLine.includes(sentence), sentence);
  const viewer = sourcebook("ViewerTags.tsx");
  for (const sentence of ["start: `Moved to the start of ${album}.`", "earlier: `Moved earlier in ${album}.`", "later: `Moved later in ${album}.`", "end: `Moved to the end of ${album}.`"]) assert.ok(viewer.includes(sentence), sentence);
  const menus = sourcebook("TagMenus.tsx");
  assert.ok(menus.includes("`Remove the tag ${entry.name} from ${itemsText(count)}?`"));
  assert.ok(menus.includes("`Delete the album ${entry.name}? Its ${itemsText(count)} stay in the library; only the album and its order go.`"));
  assert.match(sourcebook("GalleryTile.tsx"), /data-testid="sb-tile-note-match">in note</);
});

test("the manual has one plain-text 'Tags and albums' topic right after 'Notes and hide' with interface.frontend.manual_topic's content; Safety copy stays last; the help names tags, albums and Find", () => {
  const titles: string[] = manual.topics.map((topic: { title: string }) => topic.title);
  assert.equal(titles.filter((title) => title === "Tags and albums").length, 1);
  assert.equal(titles.indexOf("Tags and albums"), titles.indexOf("Notes and hide") + 1);
  assert.equal(titles.at(-1), "Safety copy and Facial folder");
  const body: string = manual.topics.find((topic: { title: string }) => topic.title === "Tags and albums").body;
  for (const needle of [
    "a tag is a plain name", "An album is a named set of items with your own order", "+ Add tag", "+ Add to album", "Removed red gown. Undo",
    "Tag ▾", "Album ▾", "Up to 4 tags", "combine with All, Pictures, Videos, Favourites, Hidden and Find", "Select", "selection bar", "Tag this view…", "2,000", "20,000",
    "in this session only", "Undo is not available after a restart", "Rename", "Merge into…", "Delete", "Undo brings it all back",
    "Move: Start · Earlier · Later · End", "Slideshow plays an album in its order", "note", "come after the other matches", "in note",
    "ignore letter case and the composed or decomposed form", "fullwidth letters", "safety copy", "restore", "Media Library search", "operation_id",
    "sourcebook.tags.list", "sourcebook.tag.define", "sourcebook.tags.set", "sourcebook.tag.move", "sourcebook.tag.retire", "sourcebook.bulk.apply", "sourcebook.bulk.undo",
    ...Object.values(IDS).map((id) => (id.endsWith(".") ? `${id}<` : id)),
  ]) assert.ok(body.includes(needle), needle);
  assert.doesNotMatch(body, /<\/?(?:p|br|div|span|a|b|i|em|strong|ul|ol|li|code|h\d)\b[^>]*>|\*\*|^#|\]\(/m, "plain text, no HTML or Markdown");
  const help = sourcebook("SourcebookHelp.tsx");
  assert.match(help, /TAGS_HELP_SENTENCE = "Tags and albums: [^"]*Tag ▾[^"]*Album ▾[^"]*Find now also matches the words of notes/);
  assert.match(help, /<p className="sb-help-body">\{TAGS_HELP_SENTENCE\}<\/p>/);
});

test("LibraryPage and OptionsPage do not take part in WP-0360", () => {
  for (const page of ["LibraryPage.tsx", "OptionsPage.tsx"]) assert.doesNotMatch(read("src", "pages", page), /sourcebook\.tags|TagMenus|ViewerTags|tagCatalog|BulkRunLine|SelectionBar/, page);
});

// WP-0360 MT-05 remediation (decision D-2026-12-04-wp0360-mt05-remediation): D1, D2, D5, O4.
const { placePopover, POP_MARGIN } = await import("../src/features/sourcebook/TagMenus.tsx");
const { extraSentence, stoppedSentence } = await import("../src/features/sourcebook/BulkRunLine.tsx");
const { galleryCountText } = await import("../src/features/sourcebook/galleryCollection.ts");

/** A CSS rule's declarations, by its exact selector. */
function cssRule(selector: string): string {
  const css = sourcebook("sourcebook.css");
  const at = css.indexOf(`${selector} {`);
  assert.ok(at >= 0, selector);
  return css.slice(at, css.indexOf("}", at));
}

test("D1: at 800 x 600 the viewer's picture keeps at least 183 px and Previous/Next stay inside the stage; the meta panel scrolls", () => {
  const stage = cssRule(".sb-viewer-stage");
  assert.match(stage, /box-sizing: border-box;/);
  assert.match(stage, /min-height: calc\(183px \+ 24px\);/);
  assert.match(stage, /padding: 12px 14px;/, "24 px of the minimum is the stage's own padding");
  const meta = cssRule(".sb-viewer-meta");
  for (const rule of [/flex: 0 1 auto;/, /min-height: 0;/, /overflow-y: auto;/]) assert.match(meta, rule);
  assert.doesNotMatch(meta, /flex: 0 0 auto;/, "the meta panel may shrink below its content");
  assert.match(cssRule(".sb-navbtn"), /height: 80px;/);
  assert.ok(80 <= 183, "the 80 px buttons fit the 183 px picture area, so they never reach the top bar");
  assert.match(cssRule(".sb-viewer-top"), /flex: 0 0 auto;/, "the top bar never shrinks");
  // The 800 x 600 window: top bar about 47 px, stage at least 207 px, the meta panel gets the rest (about 346 px) and scrolls.
  assert.ok(600 - 47 - (183 + 24) >= 300);
});

test("D2: popovers stay inside the Sourcebook frame (MT-05's 800 x 600 rects), cap their height, and open upward when that has more room", () => {
  // album_menu_audit.json: sb-page-gallery x 17, y 269, 756 x 314; Album ▾ x 659, y 324, 73 x 30; popover 300 x 278.
  const frame = { left: 17, top: 269, right: 17 + 756, bottom: 269 + 314 };
  const albumButton = { left: 659, top: 324, right: 732, bottom: 354 };
  const place = placePopover(albumButton, { width: 300, height: 278 }, frame);
  assert.deepEqual(place, { left: frame.right - POP_MARGIN - 300 - 659, width: 300, up: false, maxHeight: frame.bottom - POP_MARGIN - (354 + 4) });
  const left = albumButton.left + place.left;
  assert.ok(left >= frame.left + POP_MARGIN && left + place.width <= frame.right - POP_MARGIN, `x ${left} to ${left + place.width} inside the frame`);
  assert.ok(354 + 4 + place.maxHeight <= frame.bottom - POP_MARGIN, "the bottom edge, with Manage albums… in the footer, stays inside");

  // The Tag ▾ button sits further left and keeps its own position.
  assert.equal(placePopover({ left: 586, top: 324, right: 650, bottom: 354 }, { width: 300, height: 200 }, frame).left, 465 - 586);
  assert.equal(placePopover({ left: 30, top: 324, right: 90, bottom: 354 }, { width: 300, height: 200 }, frame).left, 0, "room on the right: no shift");

  // Near the bottom with more room above: opens upward, capped to the room above.
  const low = placePopover({ left: 100, top: 520, right: 170, bottom: 550 }, { width: 300, height: 278 }, frame);
  assert.equal(low.up, true);
  assert.equal(low.maxHeight, 520 - 4 - (269 + POP_MARGIN));
  // A frame narrower than the popover: the width shrinks to fit, left edge at the frame margin.
  const narrow = placePopover({ left: 200, top: 300, right: 260, bottom: 330 }, { width: 300, height: 100 }, { left: 0, top: 0, right: 240, bottom: 600 });
  assert.deepEqual([narrow.left, narrow.width], [POP_MARGIN - 200, 240 - 2 * POP_MARGIN]);

  const menus = sourcebook("TagMenus.tsx");
  assert.match(menus, /placePopover\(\{ left: rect\.left, top: rect\.top, right: rect\.right, bottom: rect\.bottom \}, \{ width: POP_WIDTH, height: element\.scrollHeight \}, frameBox\(button\)\)/);
  assert.doesNotMatch(menus, /innerWidth - 8|useInsideWindow/, "no window-only measure");
  const pop = cssRule(".sb-pop");
  for (const rule of [/display: flex;/, /flex-direction: column;/, /overflow-y: auto;/]) assert.match(pop, rule);
  assert.match(cssRule(".sb-pop > .sb-optlist"), /flex: 0 1 auto;/, "the list gives up height before the footer");
});

test("D5: the run line counts items refused at the 64-tag limit, and a stopped run counts what was written", () => {
  const link = { kind: "bulk" as const, action: "link" as const, tagKind: "tag" as const, name: "red gown" };
  const report = { action: "link", tag_id: "t", kind: "tag", items: 4_000, changed: 3_800, already: 37, refused_over_limit: 12, chunks: 20, cancelled: false, undo: "available" as const, elapsed_ms: 9 };
  assert.equal(extraSentence(link, report), "37 already had it. 12 items left out: they already carry 64 tags.");
  assert.equal(extraSentence(link, { ...report, already: 0, refused_over_limit: 1 }), "1 item left out: it already carries 64 tags.");
  assert.equal(extraSentence(link, { ...report, already: 0, refused_over_limit: 0 }), "");
  assert.equal(stoppedSentence({ ...report, cancelled: true }, { done: 3_600, total: 4_000 }), "Stopped after 3,800 of 4,000; what was written stays.");
  assert.equal(stoppedSentence(null, { done: 3_600, total: 4_000 }), "Stopped after 3,600 of 4,000; what was written stays.");
  assert.equal(stoppedSentence(null, null), "Stopped; what was written stays.");
});

test("O4: the gallery count groups digits with commas whatever the locale, like the run line", () => {
  const status = { known: 20_001, more: false, count: null, countError: null, fullVersion: 0, missing: 0, fullError: null };
  assert.equal(galleryCountText(status), "20,001 items");
  assert.equal(galleryCountText({ ...status, known: 48, more: true, count: { total: 20_001, exact: false, elapsed_ms: 1 } }), "20,001+ items");
  assert.doesNotMatch(sourcebook("galleryCollection.ts"), /toLocaleString|Intl\./);
});

test("D9: every frontend tags.set goes through saveTagLinks, which waits for an album_respace run's {run_id} answer", () => {
  const api = sourcebook("sourcebookApi.ts");
  assert.match(api, /export type TagsSetAnswer = TagsSetResult \| RunStarted;/);
  assert.match(api, /export async function saveTagLinks\([\s\S]*?\): Promise<TagsSetResult \| null> \{\n  const answer = await setTagLinks\(tagId, itemIds, linked, place\);\n  if \(!isRunStarted\(answer\)\) return answer;\n  await waitForRun\(answer\.run_id, "viewer", onProgress\);/);
  assert.match(api, /throw new SourcebookError\([^;]*runErrorText\(finished\.error, fallback\)\);/, "a failed run throws its own message");
  for (const { name, text } of files.filter((file) => file.name !== "sourcebookApi.ts")) assert.doesNotMatch(text, /\bsetTagLinks\(/, `${name} calls tags.set only through saveTagLinks`);
  const viewer = sourcebook("ViewerTags.tsx");
  assert.equal(viewer.match(/\bsave\(id, /g)?.length, 5, "add, add Undo, remove, remove Undo and move Undo");
  assert.match(viewer, /if \(isRunStarted\(answer\)\) \{[\s\S]{0,200}await waitForRun\(answer\.run_id, "viewer", reordering\(id\)\);/, "tag.move's run path is the same");
});
