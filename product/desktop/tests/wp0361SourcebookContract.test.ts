import { outsideTabKeyFocus } from "./wp0379TabFocus.ts";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { AGENT_ACTION_ID_PATTERN, SB_IDS } from "../src/features/sourcebook/galleryModel.ts";
import { createGalleryCollection, galleryRequest, keysetPlan, type GalleryCall } from "../src/features/sourcebook/galleryCollection.ts";
import { facialInput } from "../src/features/sourcebook/FacialFolderBar.tsx";
import { bookSentence } from "../src/features/sourcebook/BulkRunLine.tsx";
import { bookReason, viewerDateFact } from "../src/features/sourcebook/ViewerWho.tsx";
import { DELETE_QUESTION, NAMES_HINT } from "../src/features/sourcebook/SubjectPage.tsx";
import { duplicateQuestion, tileWhoText, updatedText } from "../src/features/sourcebook/subjectCatalog.ts";
import type { GalleryItem } from "../src/features/sourcebook/galleryModel.ts";

// WP-0361 MT-05 source contract (A14, A27 to A29; VV-0361-TD-033, TD-036 to TD-039, TD-047; interface.frontend and
// interface.commands of governance/workflow/work_packets/WP-0361_SOURCEBOOK_SUBJECTS_v1.json).
const desktop = fileURLToPath(new URL("..", import.meta.url));
const read = (...parts: string[]) => readFileSync(join(desktop, ...parts), "utf8");
const sourcebook = (name: string) => read("src", "features", "sourcebook", name);
const contract = JSON.parse(read("..", "..", "governance", "workflow", "work_packets", "WP-0361_SOURCEBOOK_SUBJECTS_v1.json"));
const design = read("..", "..", "governance", "spec", "TECHNICAL_DESIGN.md");
const NEW_FILES = ["SubjectsTab.tsx", "SubjectPage.tsx", "LinkSubscriptions.tsx", "SubjectMenu.tsx", "ViewerWho.tsx", "subjectCatalog.ts"];
const EDITED = ["SourcebookPage.tsx", "Gallery.tsx", "Viewer.tsx", "GalleryTile.tsx", "galleryModel.ts", "galleryCollection.ts", "sourcebookApi.ts", "SelectionBar.tsx", "BulkRunLine.tsx", "NoteEditor.tsx", "FacialFolderBar.tsx", "SourcebookHelp.tsx", "sourcebook.css"];
const files = [...NEW_FILES, ...EDITED].map((name) => ({ name, text: sourcebook(name) }));
const manual = JSON.parse(read("src", "lib", "agentManual.json"));
const commandOutput = (name: string) => {
  const entry = contract.interface.commands.find((command: { name: string }) => command.name === name);
  assert.ok(entry, name);
  return `${entry.output} ${entry.input}`;
};
const decision = (id: string) => JSON.stringify(contract.decisions.find((entry: { id: string }) => entry.id === id).decision);

test("new and edited Sourcebook files: no card class, no innerHTML, no automatic focus or scroll moves, no confirm dialogs, no backend events or Media Library page; no locale formatters", () => {
  for (const { name, text } of files) {
    assert.doesNotMatch(text, /\bcard\b|className="[^"]*card|className=\{`[^`]*card/, `${name} must not use card UI`);
    assert.doesNotMatch(text, /dangerouslySetInnerHTML|innerHTML/, name);
    assert.doesNotMatch(text, /library_collection_snapshot|library_query_rows|libraryCollection/, name);
    assert.doesNotMatch(outsideTabKeyFocus(name, text), /\.focus\(|scrollIntoView|\.scrollTo\(|autoFocus/, name);
    assert.doesNotMatch(text, /window\.confirm|confirm\(/, name);
    assert.doesNotMatch(text, /@tauri-apps\/api\/event|LibraryPage/, name);
    assert.doesNotMatch(text, /\.toLocale(?:String|TimeString|DateString)\s*\(|Intl\.[A-Z]/, `${name} formats numbers and dates without a locale formatter`);
  }
  for (const name of NEW_FILES) assert.doesNotMatch(sourcebook(name), /\bIntl\b/, name);
  for (const page of ["LibraryPage.tsx", "OptionsPage.tsx"]) assert.doesNotMatch(read("src", "pages", page), /SubjectsTab|SubjectPage|SubjectMenu|ViewerWho|subjectCatalog|LinkSubscriptions|sourcebook\.subject/, page);
  assert.doesNotMatch(read("src", "App.tsx"), /SubjectsTab|SubjectPage|SubjectMenu|ViewerWho|subjectCatalog|LinkSubscriptions/);
});

/** Every id of interface.frontend.ids and VV-0361-TD-047, per-record ids as prefixes ending in ".". */
function contractIds(): string[] {
  const td047 = design.slice(design.indexOf("[VV-0361-TD-047]"), design.indexOf("\n", design.indexOf("[VV-0361-TD-047]")));
  const text = `${contract.interface.frontend.ids} ${td047}`;
  const ids = [...text.matchAll(/`?(sb-[a-z0-9-]+(?:\.[a-z0-9-]+)*)(\.<[a-z_]+>)?`?/g)].map((match) => (match[2] ? `${match[1]}.` : match[1]));
  return [...new Set(ids)].filter((id) => !["sb-help-gallery"].includes(id));
}

test("every interface.frontend id (and VV-0361-TD-047's) is in SB_IDS, follows the action id pattern and is used by a Sourcebook file", () => {
  const ids = contractIds();
  assert.ok(ids.length >= 60, `found ${ids.length} ids`);
  const declared = Object.entries(SB_IDS as Record<string, string>);
  const all = files.map((file) => file.text).join("\n");
  for (const id of ids) {
    const entry = declared.find(([, value]) => value === id);
    assert.ok(entry, `${id} is declared in SB_IDS`);
    assert.match(id.endsWith(".") ? `${id}00000000-0000-4000-8000-000000000001` : id, AGENT_ACTION_ID_PATTERN, id);
    assert.ok(all.includes(`SB_IDS.${entry[0]}`), `${id} is used`);
  }
  for (const prefix of ["sb-subjects-row.", "sb-subject-name-remove.", "sb-subject-name-up.", "sb-subject-name-match.", "sb-subject-name-input.", "sb-subject-group-remove.", "sb-subject-member-remove.", "sb-subject-unlink.", "sb-subject-source-view.", "sb-link-service.", "sb-link-pick.", "sb-gallery-filter-subject.", "sb-viewer-book-remove.", "sb-viewer-source-view.", "sb-subject-delete-cancel.", "sb-subject-merge-cancel.", "sb-subject-merge-target."]) {
    assert.ok(ids.includes(prefix), `${prefix} is a per-record prefix of the contract`);
  }
  // This microtask's own ids beyond the contract: the subject note's buttons (the contract names only the field).
  const extra = declared.map(([, value]) => value).filter((value) => /^sb-(subject|subjects|link|book|selection-book|viewer-book|viewer-source|gallery-filter-s|gallery-subject|help-subjects|tab-subjects)/.test(value) && !ids.includes(value));
  assert.deepEqual(extra.sort(), ["sb-subject-note-reload", "sb-subject-note-save", "sb-subject-note-undo"]);
});

test("the gallery request, its page, count and rows calls and the Facial input carry subject_id and source_key; book and source views continue only from the server cursor", async () => {
  assert.deepEqual(galleryRequest("pictures", "", [], { subjectId: "s1", sourceKey: "k1" }), { view: "pictures", query: null, favourite_ids: [], tag_ids: [], album_id: null, subject_id: "s1", source_key: "k1" });
  assert.equal(keysetPlan(galleryRequest("all", "", [])), true);
  assert.equal(keysetPlan(galleryRequest("all", "", [], { subjectId: "s1" })), false, "a book pages by (book_when_ms, item_id), which a lean row does not carry");
  assert.equal(keysetPlan(galleryRequest("all", "", [], { sourceKey: "k1" })), false);
  assert.deepEqual(facialInput(galleryRequest("all", "", [], { subjectId: "s1" })), { view: "all", query: null, favourite_ids: [], tag_ids: [], album_id: null, subject_id: "s1", source_key: null });
  assert.deepEqual(facialInput(galleryRequest("pictures", "x", [], { sourceKey: "k1" })), { view: "pictures", query: "x", favourite_ids: [], tag_ids: [], album_id: null, subject_id: null, source_key: "k1" });

  const rows = Array.from({ length: 130 }, (_, index) => ({ id: `item-${index}`, created_at_ms: 1_000 + (index % 3), media_path: `D:\\${index}.jpg`, sb_full: false }) as unknown as GalleryItem);
  const pages: Array<Record<string, unknown>> = [];
  const other: Array<{ command: string; input: Record<string, unknown> }> = [];
  const call: GalleryCall = async <T,>(command: string, input: Record<string, unknown>) => {
    if (command !== "sourcebook.gallery.page") { other.push({ command, input }); return (command === "sourcebook.gallery.count" ? { total: rows.length, exact: true, elapsed_ms: 1 } : { rows: [], missing: [], elapsed_ms: 1 }) as T; }
    pages.push(input);
    const cursor = input.cursor as { item_id: string; book_when_ms?: number } | null;
    if (cursor) assert.equal(typeof cursor.book_when_ms, "number", "a book page continues from the server's own cursor, passed back unread");
    const start = cursor ? rows.findIndex((row) => row.id === cursor.item_id) + 1 : 0;
    const out = rows.slice(start, start + Math.min(Number(input.limit), 40));
    const last = out.at(-1);
    return { rows: out, next_cursor: start + out.length < rows.length && last ? { created_at_ms: last.created_at_ms, item_id: last.id, book_when_ms: 7 } : null, plan: "book_when", chunks: 1, scanned: out.length, elapsed_ms: 1 } as T;
  };
  const collection = createGalleryCollection(galleryRequest("all", "", [], { subjectId: "s1", sourceKey: null }), call);
  const first = await collection.loadPage(0, 48);
  const second = await collection.loadPage(48, 48);
  assert.deepEqual([...first.items, ...second.items].map((row) => row.id), rows.slice(0, 96).map((row) => row.id), "no gap, no repeat");
  assert.ok(pages.every((input) => input.subject_id === "s1" && input.source_key === null));
  collection.requestFull(["item-1"]);
  await new Promise((resolve) => setTimeout(resolve, 0));
  const rowsCall = other.find((entry) => entry.command === "sourcebook.gallery.rows");
  assert.deepEqual(rowsCall?.input, { item_ids: ["item-1"], query: null, subject_id: "s1", source_key: null }, "rows carry the filter for their sb_book marks");
});

/** Field names of an exported type in sourcebookApi.ts (top level and nested). */
function fieldsOf(api: string, name: string): string[] {
  const start = api.indexOf(`export type ${name} =`);
  assert.ok(start >= 0, name);
  // The declaration ends at the first ";" outside braces.
  let depth = 0;
  let end = api.indexOf("=", start) + 1;
  for (; end < api.length; end += 1) {
    const char = api[end];
    if (char === "{") depth += 1;
    else if (char === "}") depth -= 1;
    else if (char === ";" && depth === 0) break;
  }
  const body = api.slice(api.indexOf("=", start) + 1, end);
  return [...new Set([...body.matchAll(/([a-z_]+)\??:/g)].map((match) => match[1]))];
}

test("every answer field the UI reads is an answer field of interface.commands (the WP-0360 D9 lesson)", () => {
  const api = sourcebook("sourcebookApi.ts");
  const reads = contract.interface.subjects.reads as string;
  const names = contract.interface.subjects.names as string;
  const rowsText = contract.interface.subjects.rows as string;
  const gallery = commandOutput("sourcebook.gallery.page / .count / .rows, sourcebook.facial.preview / .make");
  const where: Record<string, string> = {
    SubjectEntry: reads, SubjectRef: reads, SubjectName: names,
    SubjectsListAnswer: commandOutput("sourcebook.subjects.list"),
    SubjectSubscription: commandOutput("sourcebook.subject.get"), SubjectSource: commandOutput("sourcebook.subject.get"),
    BookSummary: commandOutput("sourcebook.subject.get"), SubjectGetAnswer: commandOutput("sourcebook.subject.get"),
    SourceEntry: commandOutput("sourcebook.subscriptions.list"), SubscriptionsListAnswer: commandOutput("sourcebook.subscriptions.list"),
    SubjectDefineAnswer: commandOutput("sourcebook.subject.define"), MemberSetAnswer: commandOutput("sourcebook.member.set"),
    SourceLinkAnswer: commandOutput("sourcebook.source.link"), BookSetAnswer: commandOutput("sourcebook.book.set"),
    BookRow: commandOutput("sourcebook.item.get"), ItemSource: commandOutput("sourcebook.item.get"), BookBasis: rowsText,
    RowBook: decision("D-2026-12-04-wp0361-gallery-filters"), SyncReport: decision("D-2026-12-04-wp0361-sync"),
  };
  const word = (text: string, field: string) => new RegExp(`(^|[^a-z_])(r#)?${field}([^a-z_]|$)`).test(text);
  // Fields MT-04 implemented beyond interface.commands, relayed by the lead on 2026-12-04 ("check your UI against them"):
  // define and a book's first gallery.page answer the update they started. Listed here so the lead can add them to the interface.
  const RELAYED: Record<string, string[]> = { BookRow: ["added_by", "added_verified"], SubjectDefineAnswer: ["sync_run_id"], GalleryPageAnswer: ["sync_run_id"] };
  for (const [type, text] of Object.entries(where)) {
    const fields = fieldsOf(api, type);
    assert.ok(fields.length > 0, type);
    for (const field of fields) assert.ok(word(text, field) || RELAYED[type]?.includes(field), `${type}.${field} is in the contract`);
  }
  assert.match(sourcebook("galleryCollection.ts"), /export type GalleryPageAnswer = \{[^\n]*; sync_run_id\?: string \| null \};/);
  assert.match(sourcebook("galleryCollection.ts"), /if \(from === null && request\.subject_id && typeof answer\.sync_run_id === "string" && answer\.sync_run_id\) syncRunId = answer\.sync_run_id;/);
  assert.match(sourcebook("Gallery.tsx"), /useEffect\(\(\) => \{ if \(pageSync && gallery\.subjectId\) trackRef\.current\(pageSync, "gallery"\); \}, \[pageSync, gallery\.subjectId\]\);/);
  assert.match(sourcebook("SubjectPage.tsx"), /book\.track\(saved\.sync_run_id\);/);
  // Subject notes answer like item notes (sourcebook.note.set output unchanged): only rev is read.
  assert.deepEqual(fieldsOf(api, "SubjectNoteSetResult"), ["rev"]);
  assert.ok(fieldsOf(api, "NoteSetResult").includes("rev"));
  // item.get adds books and sources; rows add sb_who, sb_who_more and sb_book.
  assert.match(api, /export type SourcebookItemState = \{[^\n]*books\?: BookRow\[\]; sources\?: ItemSource\[\] \};/);
  for (const field of ["books", "sources"]) assert.ok(word(commandOutput("sourcebook.item.get"), field), field);
  assert.match(sourcebook("galleryModel.ts"), /sb_who\?: string\[\]; sb_who_more\?: number; sb_book\?: RowBook \| null;/);
  for (const field of ["sb_who", "sb_who_more", "sb_book", "book_when_ms"]) assert.ok(word(gallery, field), field);
  // Run starts answer {run_id}; member.set and source.link answer sync_run_id, which the UI polls.
  for (const command of ["sourcebook.subject.retire", "sourcebook.book.sync", "sourcebook.bulk.apply"]) assert.match(commandOutput(command), /\{run_id\}/, command);
  const page = sourcebook("SubjectPage.tsx");
  assert.match(page, /const result = await setMember\(groupId, personId, linked\);\n\s+if \(result\.sync_run_id\) \(personId === subjectId \? book : other\)\.track\(result\.sync_run_id\);/);
  assert.match(page, /const result = await linkSources\([^\n]*\);\n\s+book\.track\(result\.sync_run_id\);/);
  assert.match(page, /const \{ run_id: runId \} = await startBookSync\(subjectId\);\n\s+book\.track\(runId\);/);
  assert.match(page, /const \{ run_id: runId \} = await startSubjectRetire\(subjectId, into\);/);
  assert.match(sourcebook("SubjectMenu.tsx"), /pollRun<SyncReport>\(runId,/);
});

test("sourcebookApi wraps every WP-0361 command: reads as reads, single saves through sourcebookWrite, runs with a fresh operation id", () => {
  const api = sourcebook("sourcebookApi.ts");
  for (const name of ["sourcebook.subjects.list", "sourcebook.subject.get", "sourcebook.subscriptions.list"]) assert.match(api, new RegExp(`read<[A-Za-z]+>\\("${name.replace(/\./g, "\\.")}"`), name);
  for (const name of ["sourcebook.subject.define", "sourcebook.member.set", "sourcebook.source.link", "sourcebook.book.set", "sourcebook.note.set"]) assert.match(api, new RegExp(`sourcebookWrite<[A-Za-z]+>\\("${name.replace(/\./g, "\\.")}"`), name);
  for (const name of ["sourcebook.subject.retire", "sourcebook.book.sync", "sourcebook.bulk.apply"]) assert.match(api, new RegExp(`start\\("${name.replace(/\./g, "\\.")}"`), name);
  assert.match(api, /start\("sourcebook\.bulk\.apply", \{ action, subject_id: subjectId, target \}, "gallery"\)/);
  assert.match(api, /sourcebookWrite<SubjectNoteSetResult>\("sourcebook\.note\.set", \{ subject_id: subjectId, text, expected_rev: expectedRev \}/);
  for (const name of contract.interface.commands.map((command: { name: string }) => command.name).filter((name: string) => !name.includes("/"))) {
    if (["sourcebook.note.set", "sourcebook.item.get", "sourcebook.bulk.apply"].includes(name)) continue;
    assert.ok(api.includes(`"${name}"`), `${name} has a wrapper`);
  }
});

test("the fixed sentences of VV-0361-POLICY-045 word for word", () => {
  assert.equal(bookSentence("book_add", "Hana (ODD YOUTH)", 2, 1), "Added 2 items to the book of Hana (ODD YOUTH); 1 was in it already.");
  assert.equal(bookSentence("book_add", "Summer", 1, 3), "Added 1 item to the book of Summer; 3 were in it already.");
  assert.equal(bookSentence("book_remove_added", "Summer", 4, 0), "Removed 4 items from the book of Summer.");
  assert.equal(bookSentence("book_hide", "Summer", 1, 0), "Hidden 1 item in the book of Summer.");
  assert.equal(bookSentence("book_show", "Summer", 1_204, 0), "Shown 1,204 items in the book of Summer again.");
  assert.equal(DELETE_QUESTION("Summer"), "Delete Summer? Its book goes; its items stay in the library and in other books.");
  assert.match(NAMES_HINT, /“Use this name to find titles”/);
  assert.match(sourcebook("SubjectPage.tsx"), /<span>Use this name to find titles<\/span>/);
  const basis = (sources: string[], groups: string[], added: boolean) => ({ basis: { sources, group_sources: groups, added }, hidden_in_book: false });
  assert.equal(bookReason(basis(["k"], [], false)), "from its own source");
  assert.equal(bookReason(basis([], ["k"], false)), "from a group source, named in the title");
  assert.equal(bookReason(basis([], [], true)), "added by you");
  assert.equal(bookReason({ ...basis([], [], true), added_by: "agent-1", added_verified: true }), "added by agent agent-1");
  const day = (ms: number) => { const date = new Date(ms); return `${date.getDate()} ${["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][date.getMonth()]} ${date.getFullYear()}`; };
  const created = new Date(2026, 11, 4, 9).getTime();
  const upload = new Date(2025, 10, 30, 9).getTime();
  const row = (subject: string, uploadAt: number | null) => ({ subject_id: subject, in_book: true, basis: { sources: ["k"], group_sources: [], added: false }, hidden_in_book: false, when_ms: uploadAt ?? created, when_basis: uploadAt ? "upload" : "download", upload_at_ms: uploadAt, rev: 1 });
  assert.deepEqual(viewerDateFact(created, [row("a", upload)], null), { label: "Uploaded", value: day(upload) });
  assert.deepEqual(viewerDateFact(created, [row("a", null)], "a"), { label: "Downloaded", value: `${day(created)} (upload date unknown)` });
  assert.equal(viewerDateFact(created, [], null), null, "an item in no book keeps the Downloaded row");
  const state = { subjects: [
    { subject_id: "g", kind: "group" as const, name: "ODD YOUTH", names: [], begin_date: null, state: "active", merged_into: null, groups: [], members: ["p"], sources: 0, items: 0, rev: 1 },
    { subject_id: "p", kind: "person" as const, name: "Summer", names: [], begin_date: null, state: "active", merged_into: null, groups: ["g"], members: [], sources: 0, items: 0, rev: 1 },
  ], loaded: true, error: null, version: 1 };
  assert.equal(duplicateQuestion(state, "person", [state.subjects[1]]), "A person named Summer exists (ODD YOUTH). Make another?");
  assert.deepEqual(tileWhoText(state, ["p", "g"], 2), { chips: ["Summer", "ODD YOUTH"], extra: 2, label: "Who: Summer, ODD YOUTH and 2 more" });
  assert.equal(updatedText(Date.now() - 2 * 60_000), "Updated 2 min ago");
  assert.match(sourcebook("SubjectMenu.tsx"), /`Updating this book…\$\{update\.added \? ` \$\{groupDigits\(update\.added\)\} new` : ""\}`/);
  assert.match(sourcebook("SubjectPage.tsx"), /`Linked \$\{plural\(result\.changed\.length, "source", "sources"\)\}\./);
  assert.match(sourcebook("SubjectMenu.tsx"), /One subject at a time\. A book lists newest upload first\./);
  assert.match(sourcebook("LinkSubscriptions.tsx"), /Linking starts no download and changes no subscription\./);
  assert.match(sourcebook("SubjectPage.tsx"), /"Not found in your subscriptions"/);
  assert.match(sourcebook("subjectCatalog.ts"), /BEGIN_WORDS: Record<SubjectKind, string> = \{ person: "Born", group: "Formed", brand: "Formed", other: "Since" \}/);
});

test("the manual has one plain-text 'Subjects and their books' topic right after 'Tags and albums' with decision manual's content; Safety copy stays last; the help names Subjects and the Subject filter", () => {
  const titles: string[] = manual.topics.map((topic: { title: string }) => topic.title);
  assert.equal(titles.filter((title) => title === "Subjects and their books").length, 1);
  assert.equal(titles.indexOf("Subjects and their books"), titles.indexOf("Tags and albums") + 1);
  assert.equal(titles.indexOf("Tags and albums"), titles.indexOf("Notes and hide") + 1);
  assert.equal(titles.at(-1), "Safety copy and Facial folder");
  const body: string = manual.topics.find((topic: { title: string }) => topic.title === "Subjects and their books").body;
  for (const needle of [
    "a person, a group, a brand or other", "Use this name to find titles", "whole word", "Hangul", "써머가", "summertime", "Members", "only a person can be a member, and only of a group",
    "YouTube, Instagram, TikTok and Image Archive subscriptions", "nothing is downloaded, refreshed, changed or deleted", "the archiver keeps fetching as before", "subscribed twice", "its items count once",
    "a group's items only when", "its title names her", "you added it", "VoxVulgi keeps no video descriptions, so only titles count", "Instagram stories are not told apart",
    "Hide from this book versus Hide everywhere", "Show in this book again", "Uploaded 4 Dec 2026", "Downloaded 4 Dec 2026 (upload date unknown)", "Update now", "Updating this book…",
    "Not found in your subscriptions", "Unlink", "Rename, merge, delete and Undo", "Merge into…", "Delete Summer? Its book goes; its items stay in the library and in other books.",
    "Undo is offered in this session only", "Undo is not available after a restart", "safety copy", "restore", "no age is computed", "nothing is filtered by age",
    "Subject ▾", "before Tag ▾", "Subject: Summer (ODD YOUTH) ×", "Everything from this source", "Source: ODD_YOUTH shorts ×", "Send to Facial…",
    "Added 2 items to the book of Hana (ODD YOUTH); 1 was in it already.", "operation_id", "sync_run_id", "/agent/capabilities",
    ...contract.interface.commands.map((command: { name: string }) => command.name).filter((name: string) => !name.includes("/")),
    ...contractIds().map((id) => (id.endsWith(".") ? `${id}<` : id)),
  ]) assert.ok(body.includes(needle), needle);
  assert.doesNotMatch(body, /<\/?(?:p|br|div|span|a|b|i|em|strong|ul|ol|li|code|h\d)\b[^>]*>|\*\*|^#|\]\(/m, "plain text, no HTML or Markdown");
  assert.doesNotMatch(body, /\n/, "one paragraph like the other Sourcebook topics");
  const help = sourcebook("SourcebookHelp.tsx");
  assert.match(help, /SUBJECTS_HELP_SENTENCE = "Subjects: the Subjects tab [^"]*Subject ▾ in the gallery shows one subject's book[^"]*Options > User manual > Subjects and their books tells more\."/);
  assert.match(help, /<p className="sb-help-body">\{SUBJECTS_HELP_SENTENCE\}<\/p>/);
  assert.equal(JSON.stringify(manual).includes("Subjects and their books"), true);
});

test("the Subjects tab comes after Gallery and the page opens on Tasks; Subject ▾ sits before Tag ▾ in the toolbar; the filter line keeps the WP-0360 layout", () => {
  const page = sourcebook("SourcebookPage.tsx");
  assert.match(page, /useState<SourcebookTab>\("tasks"\)/);
  assert.ok(page.indexOf('tabButton("gallery", "Gallery", SB_IDS.tab)') < page.indexOf('tabButton("subjects", "Subjects", SB_IDS.tabSubjects)'));
  const gallery = sourcebook("Gallery.tsx");
  const strip = gallery.slice(gallery.indexOf('<div className="sb-strip">'), gallery.indexOf("</div>\n    <FacialFolderBar"));
  const order = ['aria-label="Find"', "<SubjectMenu ", '<TagMenu kind="tag"', '<TagMenu kind="album"', "SB_IDS.select"].map((needle) => strip.indexOf(needle));
  assert.ok(order.every((at, index) => at > 0 && (index === 0 || at > order[index - 1])), `toolbar order ${order}`);
  assert.match(gallery, /import \{ FilterLine, SubjectMenu, useBookOpen, useBookUpdate \} from "\.\/SubjectMenu";/);
  assert.match(gallery, /useBookOpen\(gallery\.subjectId, book\);/);
  assert.match(sourcebook("SubjectMenu.tsx"), /readSubject\(subjectId, "gallery"\)\n\s+\.then\(\(answer\) => \{ if \(live\) track\.current\(answer\.book\?\.sync_run_id \?\? null, "gallery"\); \}\)/);
  assert.doesNotMatch(files.map((file) => file.text).join("\n"), /startBookSync\([^)]*\)[^\n]*useEffect|useEffect\([^\n]*startBookSync/, "no book.sync starts by itself when a book opens");
});
