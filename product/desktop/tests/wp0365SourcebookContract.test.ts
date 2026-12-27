import { outsideTabKeyFocus } from "./wp0379TabFocus.ts";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { AGENT_ACTION_ID_PATTERN, SB_IDS, idFor } from "../src/features/sourcebook/galleryModel.ts";
import * as words from "../src/features/sourcebook/adoptApi.ts";

// WP-0365 MT-05 source contract (A26 to A29; VV-0365-POLICY-036, 037, 042; TD-034, TD-039 to TD-041, TD-048; interface.commands
// and interface.frontend of governance/workflow/work_packets/WP-0365_SOURCEBOOK_JOB0007_STILLS_v1.json; decision
// interface-answers): every field the UI reads is an answer field of the interface, every frontend id exists on its control,
// the fixed sentences are the mock-up's word for word, the manual topic and the help sentence.
const desktop = fileURLToPath(new URL("..", import.meta.url));
const read = (...parts: string[]) => readFileSync(join(desktop, ...parts), "utf8");
const sourcebook = (name: string) => read("src", "features", "sourcebook", name);
const contract = JSON.parse(read("..", "..", "governance", "workflow", "work_packets", "WP-0365_SOURCEBOOK_JOB0007_STILLS_v1.json"));
const design = read("..", "..", "governance", "spec", "TECHNICAL_DESIGN.md");
const mockup = read("..", "..", "governance", "mockups", "WP-0365", "brought_in.html");
const NEW_FILES = ["BroughtInTab.tsx", "NoEventYetShelf.tsx", "adoptApi.ts", "ViewerBroughtIn.tsx"];
const EDITED = ["SourcebookPage.tsx", "Viewer.tsx", "galleryModel.ts", "sourcebookApi.ts", "SourcebookHelp.tsx", "sourcebook.css"];
const files = [...NEW_FILES, ...EDITED].map((name) => ({ name, text: sourcebook(name) }));
const manual = JSON.parse(read("src", "lib", "agentManual.json"));
const td048 = design.slice(design.indexOf("[VV-0365-TD-048]"), design.indexOf("\n", design.indexOf("[VV-0365-TD-048]")));
const command = (name: string) => {
  const entry = contract.interface.commands.find((item: { name: string }) => item.name === name);
  assert.ok(entry, name);
  return `${entry.input} ${entry.output} ${entry.report ?? ""}`;
};
const decision = (id: string) => JSON.stringify(contract.decisions.find((entry: { id: string }) => entry.id === id).decision);
const decode = (html: string) => html.replace(/<[^>]+>/g, " ").replace(/&rsquo;/g, "’").replace(/&hellip;/g, "…").replace(/&middot;/g, "·").replace(/&gt;/g, ">").replace(/&lt;/g, "<").replace(/&times;/g, "×").replace(/&amp;/g, "&").replace(/\s+/g, " ").trim();
const mockTexts = (pattern: RegExp) => [...mockup.matchAll(pattern)].map((match) => decode(match[1]));

test("new and edited Sourcebook files: no card class, no innerHTML, no automatic focus or scroll moves, no confirm dialogs, no backend events or Media Library page, no locale formatters", () => {
  for (const { name, text } of files) {
    assert.doesNotMatch(text, /\bcard\b|className="[^"]*card|className=\{`[^`]*card/, `${name} must not use card UI`);
    assert.doesNotMatch(text, /dangerouslySetInnerHTML|innerHTML/, name);
    assert.doesNotMatch(text, /library_collection_snapshot|library_query_rows|libraryCollection/, name);
    assert.doesNotMatch(outsideTabKeyFocus(name, text), /\.focus\(|scrollIntoView|\.scrollTo\(|autoFocus/, name);
    assert.doesNotMatch(text, /window\.confirm|confirm\(/, name);
    assert.doesNotMatch(text, /@tauri-apps\/api\/event|LibraryPage/, name);
    assert.doesNotMatch(text, /\.toLocale(?:String|TimeString|DateString)\s*\(|Intl\.[A-Z]/, `${name} groups digits with groupDigits`);
  }
  for (const name of NEW_FILES) assert.doesNotMatch(sourcebook(name), /\bIntl\b/, name);
  // Old links are text: the viewer block has no anchor and opens nothing (VV-0365-POLICY-028, 030).
  assert.doesNotMatch(sourcebook("ViewerBroughtIn.tsx"), /<a\b|openUrl|plugin-opener|openPath/);
  for (const page of ["App.tsx", join("pages", "LibraryPage.tsx"), join("pages", "OptionsPage.tsx")]) assert.doesNotMatch(read("src", page), /BroughtInTab|NoEventYetShelf|adoptApi|ViewerBroughtIn|sourcebook\.adopt/, page);
});

/** Field names of an exported type (top level and nested inline objects). */
function fieldsOf(source: string, name: string): string[] {
  const start = source.indexOf(`export type ${name} =`);
  assert.ok(start >= 0, name);
  let depth = 0;
  let end = source.indexOf("=", start) + 1;
  for (; end < source.length; end += 1) {
    const char = source[end];
    if (char === "{") depth += 1;
    else if (char === "}") depth -= 1;
    else if (char === ";" && depth === 0) break;
  }
  return [...new Set([...source.slice(source.indexOf("=", start) + 1, end).matchAll(/([a-z_][a-z0-9_]*)\??:/g)].map((match) => match[1]))];
}

test("every answer field the UI reads is in interface.commands, VV-0365-TD-048 or decision claims (decision interface-answers)", () => {
  const api = sourcebook("adoptApi.ts");
  // Decision D-2026-12-05-wp0365-mt05-points (3): to_register_by_lane, the samples' list and lane, and batches' root_display.
  const points = decision("D-2026-12-05-wp0365-mt05-points");
  const report = `${command("sourcebook.adopt.preview")} ${td048} ${points}`;
  const start = command("sourcebook.adopt.start");
  // WP-0362 decision D-2026-12-05-wp0362-mt06-defects (D4): batches gain book_subject_id.
  const calendar = JSON.parse(read("..", "..", "governance", "workflow", "work_packets", "WP-0362_SOURCEBOOK_CALENDAR_v1.json"));
  const mt06 = JSON.stringify(calendar.decisions.find((entry: { id: string }) => entry.id === "D-2026-12-05-wp0362-mt06-defects").decision);
  assert.match(mt06, /sourcebook\.adopt\.batches gains book_subject_id/);
  const batches = `${command("sourcebook.adopt.batches")} ${td048} ${points} ${mt06}`;
  const where: Record<string, string> = {
    AdoptJob: report, AdoptFolderRow: report, AdoptListStats: report, AdoptRosterStats: report, AdoptLists: report, AdoptPictures: report, AdoptListedMissing: report,
    AdoptDates: report, AdoptBytes: report, AdoptLaneCounts: points, AdoptSample: report, AdoptSamples: report, AdoptAccount: report, AdoptReport: report, AdoptPreviewResult: report,
    AdoptProgress: td048, AdoptStartInput: start, AdoptStarted: start, AdoptFailure: start, AdoptRunReport: start,
    AdoptBatchCounts: batches, AdoptBatch: batches, AdoptBatchesAnswer: batches,
    ShelfCursor: command("sourcebook.adopt.page"), ShelfPageInput: command("sourcebook.adopt.page"), ShelfRow: command("sourcebook.adopt.page"), ShelfPageAnswer: command("sourcebook.adopt.page"),
    ShelfDay: command("sourcebook.adopt.days"), ShelfDaysAnswer: command("sourcebook.adopt.days"),
  };
  const word = (text: string, field: string) => new RegExp(`(^|[^a-z0-9_])${field}([^a-z0-9_]|$)`).test(text);
  for (const [type, text] of Object.entries(where)) {
    const fields = fieldsOf(api, type);
    assert.ok(fields.length > 0, type);
    for (const field of fields) assert.ok(word(text, field), `${type}.${field} is in the contract`);
  }
  // TD-048's additions are the only fields beyond interface.commands.
  for (const field of ["data_folder_disk", "changed_since_brought_in"]) assert.ok(!word(command("sourcebook.adopt.preview"), field) && word(td048, field), field);
  for (const field of ["failed", "planned"]) assert.ok(word(td048, field), field);
  for (const field of ["phase", "done", "total", "per_item_ms"]) assert.ok(word(td048, field), field);
  for (const field of ["root_display", "to_register_by_lane", "list", "lane"]) assert.ok(word(points, field), field);
  assert.deepEqual(fieldsOf(api, "AdoptSample"), ["name", "line", "list", "lane"]);
  assert.deepEqual(fieldsOf(api, "AdoptLaneCounts"), ["kept", "rejects", "small"]);
  // item.get's brought_in (sourcebookApi.ts) and the old list rows of decision claims.
  const types = sourcebook("sourcebookApi.ts");
  const itemGet = `${command("sourcebook.item.get (changed)")} ${td048}`;
  for (const field of fieldsOf(types, "ItemBroughtIn")) assert.ok(word(itemGet, field), `ItemBroughtIn.${field}`);
  assert.ok(word(command("sourcebook.item.get (changed)"), "brought_in"));
  const claims = decision("D-2026-12-05-wp0365-claims");
  for (const type of ["OldListRow", "OldListSource"]) for (const field of fieldsOf(types, type)) assert.ok(word(claims, field), `${type}.${field}`);
  assert.match(types, /export type SourcebookItemState = \{[^\n]*brought_in\?: ItemBroughtIn\[\];[^\n]*books\?: BookRow\[\]; sources\?: ItemSource\[\] \};/);
});

test("adoptApi wraps the five commands with their exact inputs; reads as reads; the start with a fresh operation id; every {run_id} answer is polled", () => {
  const api = sourcebook("adoptApi.ts");
  assert.match(api, /read<RunStarted>\("sourcebook\.adopt\.preview", \{ job_root: jobRoot, include_unlisted: false \}\)/);
  assert.match(api, /sourcebookInvoke<AdoptStarted>\("sourcebook\.adopt\.start", input, \{ operationId: newOperationId\(\), requestId: sourcebookRequestId\("sourcebook\.adopt\.start", VIEW\) \}\)/);
  assert.match(api, /read<AdoptBatchesAnswer>\("sourcebook\.adopt\.batches", \{\}\)/);
  assert.match(api, /read<ShelfPageAnswer>\("sourcebook\.adopt\.page", input\)/);
  assert.match(api, /read<ShelfDaysAnswer>\("sourcebook\.adopt\.days", \{ batch_id: batchId, lane \}\)/);
  for (const name of contract.interface.commands.map((entry: { name: string }) => entry.name).filter((name: string) => name.startsWith("sourcebook.adopt."))) assert.ok(api.includes(`"${name}"`), name);
  const tab = sourcebook("BroughtInTab.tsx");
  assert.match(tab, /const \{ run_id: started \} = await previewAdopt\(folder\);/);
  assert.match(tab, /const poll = pollRun<unknown>\(runId, \{/, "the check's {run_id} is polled");
  assert.match(tab, /const poll = pollRun<AdoptRunReport>\(runId, \{/, "the bring-in's {run_id, batch_id} is polled");
  assert.match(tab, /await cancelRun\(flow\.runId, "brought_in"\);/);
  assert.match(tab, /await cancelRun\(run\.runId, "brought_in"\);/);
  assert.match(sourcebook("NoEventYetShelf.tsx"), /sourcebookInvoke<GalleryRowsAnswer>\("sourcebook\.gallery\.rows", \{ item_ids: ids, query: null, subject_id: null, source_key: null \}/, "the existing rows command for the tiles");
});

/** Every id of interface.frontend and VV-0365-TD-048, per-record ids as prefixes ending in "." or "-"; the two TD-048 replaces are left out. */
function contractIds(): string[] {
  const text = `${contract.interface.frontend} ${td048}`;
  const ids = [...text.matchAll(/`?(sb-[a-z0-9-]+?(?:\.[a-z0-9-]+)*)(\.<[a-z_]+>|-<[a-zA-Z_]+>)?(?=[`,\s.;)]|$)/g)]
    .map((match) => (match[2] ? `${match[1]}${match[2][0]}` : match[1]));
  // Decision D-2026-12-05-wp0365-mt05-points (4): Browse… opens the native folder picker and carries no agent id.
  return [...new Set(ids)].filter((id) => !["sb-adopt-batch-", "sb-adopt-check-again", "sb-shelf-day-0", "sb-adopt-browse"].includes(id));
}

test("every interface.frontend id with TD-048's is in SB_IDS, follows the action id pattern, sits on its control with its effect class", () => {
  const ids = contractIds();
  assert.deepEqual([...ids].sort(), [
    "sb-adopt-accounts", "sb-adopt-batch-check.", "sb-adopt-batch.", "sb-adopt-book", "sb-adopt-cancel", "sb-adopt-check", "sb-adopt-copy", "sb-adopt-folder",
    "sb-adopt-open", "sb-adopt-show-names.", "sb-adopt-start", "sb-adopt-stop", "sb-adopt-unlisted", "sb-help-brought-in", "sb-shelf-day-", "sb-shelf-lane-", "sb-shelf-select-day-",
    "sb-tab-brought-in", "sb-viewer-brought-in", "sb-viewer-brought-in-copy.", "sb-viewer-old-list",
  ]);
  const declared = Object.entries(SB_IDS as Record<string, string>);
  const all = files.map((file) => file.text).join("\n");
  const sample = (id: string) => (id.endsWith(".") ? `${id}${"a1".repeat(32)}` : id.endsWith("-") ? `${id}20260404` : id);
  for (const id of ids) {
    const entry = declared.find(([, value]) => value === id);
    assert.ok(entry, `${id} is declared in SB_IDS`);
    assert.match(sample(id), AGENT_ACTION_ID_PATTERN, id);
    assert.ok(all.includes(`SB_IDS.${entry[0]}`), `${id} is used`);
  }
  assert.equal(idFor(SB_IDS.shelfDay, "0"), "sb-shelf-day-0", "TD-048: the No date group");
  assert.ok(!Object.values(SB_IDS).includes("sb-adopt-browse" as never), "decision mt05-points (4): no id for the native folder picker");
  assert.match(sourcebook("BroughtInTab.tsx"), /<button type="button" disabled=\{checking\} onClick=\{onBrowse\}>Browse…<\/button>/);
  assert.equal(idFor(SB_IDS.adoptBatch, "a1".repeat(32)).length <= 128, true);
  // Effect classes: the start writes (reversible_state_change, TD-048, and only on an isolated headless profile); every other new control is read_only.
  const effects = new Map<string, Set<string>>();
  for (const name of NEW_FILES.concat(["SourcebookPage.tsx"])) {
    for (const match of sourcebook(name).matchAll(/data-agent-action-id=\{(?:idFor\()?SB_IDS\.(\w+)[^}]*\}[^>]*?data-agent-effect-class="([a-z_]+)"/g)) {
      if (!effects.has(match[1])) effects.set(match[1], new Set());
      effects.get(match[1])!.add(match[2]);
    }
  }
  for (const [key] of declared.filter(([, value]) => ids.includes(value))) {
    // The start is checked below; the tab and help buttons take their id through SourcebookPage's own read_only buttons and
    // the Copy buttons through a local id (both checked below).
    if (["adoptStart", "tabBroughtIn", "helpBroughtIn", "viewerBroughtInCopy"].includes(key)) continue;
    assert.deepEqual([...(effects.get(key) ?? [])], ["read_only"], `${key} is read_only`);
  }
  assert.match(sourcebook("BroughtInTab.tsx"), /const startAgent = isolated \? \{ "data-agent-action-id": SB_IDS\.adoptStart, "data-agent-effect-class": "reversible_state_change" \} : \{\};/);
  assert.match(sourcebook("BroughtInTab.tsx"), /data-testid="sb-adopt-start" \{\.\.\.startAgent\}/);
  const page = sourcebook("SourcebookPage.tsx");
  assert.match(page, /role="tab" aria-selected=\{tab === which\} id=\{id\} aria-controls="sb-panel"\s+tabIndex=\{[^}]+\}\s+data-agent-action-id=\{id\} data-agent-effect-class="read_only"/);
  assert.match(page, /tab === "brought_in" \? SB_IDS\.helpBroughtIn : SB_IDS\.help;/);
  assert.match(page, /data-agent-action-id=\{helpId\} data-agent-effect-class="read_only"/);
  assert.match(page, /data-agent-action-id=\{SB_IDS\.tabBroughtIn\}\s+data-agent-effect-class="read_only" onClick=\{\(\) => setTab\("brought_in"\)\}>Import<\/button>/);
  const block = sourcebook("ViewerBroughtIn.tsx");
  assert.match(block, /const id = idFor\(SB_IDS\.viewerBroughtInCopy, `\$\{field\.key\}\.\$\{copyNumber\}`\);/);
  assert.match(block, /data-agent-action-id=\{id\} data-agent-effect-class="read_only"/);
});

test("the isolated --agent-headless profile is read from what the backend already exposes: agent_bridge_port and GET /agent/capabilities", () => {
  const api = sourcebook("adoptApi.ts");
  assert.match(api, /port: \(\) => invoke<number \| null>\("agent_bridge_port"\)/);
  assert.match(api, /`http:\/\/127\.0\.0\.1:\$\{port\}\/agent\/capabilities`/);
  assert.equal(words.ISOLATED_HEADLESS_PROFILE, "surrealdb_normal_start_copy");
  const mode = read("src-tauri", "src", "surreal_desktop_mode.rs");
  assert.match(mode, /Self::NormalCopy => "surrealdb_normal_start_copy"/, "the profile kind of the copy start");
  assert.match(mode, /SurrealDB copy startup requires --agent-headless and an explicit isolated profile/, "which only --agent-headless starts");
  const bridge = read("src-tauri", "src", "surreal_desktop_bridge.rs");
  assert.match(bridge, /"profile": PROFILE_KIND\.get\(\)/);
  assert.match(bridge, /"agent_headless": headless/);
  assert.match(read("src-tauri", "src", "lib.rs"), /fn agent_bridge_port\(\) -> Option<u16>/);
});

test("the fixed wording of VV-0365-POLICY-042 g is the final mock-up's, word for word", () => {
  assert.deepEqual([...new Set(mockTexts(/<p class="flowhint">([\s\S]*?)<\/p>/g))], [words.FOLDER_HINT]);
  assert.deepEqual([...new Set(mockTexts(/<span class="say-ok">(Nothing new:[\s\S]*?)<\/span>/g))], [words.nothingNewText(5303)]);
  assert.deepEqual([...new Set(mockTexts(/<p class="acchint">([\s\S]*?)<\/p>/g))], [words.ACCOUNTS_HINT]);
  assert.deepEqual([...new Set(mockTexts(/<div class="warnline" role="status"><span>([\s\S]*?)<\/span>/g))], [words.otherDiskText("D:", "C:")]);
  assert.ok(mockTexts(/<label class="switch"><input type="checkbox"[^>]*sb-adopt-copy[^>]*>([\s\S]*?)<\/label>/g).includes(words.copyTickText(3_520_000_000, "C:")));
  assert.ok(mockTexts(/<span class="claimed">([\s\S]*?)<\/span>/g).includes(`Date from the old list: 4 Apr 2026 ${words.basisPhrase("seed")}`));
  const basis = mockTexts(/<span class="k">Date from the old list<\/span>([\s\S]*?)<\/div>/g)[0];
  assert.equal(basis, `${Object.values(words.BASIS_WORDS).map((word, index) => `${word} ${["655", "0", "12", "1,402", "2,404", "188"][index]}`).join(" · ")} · no date 640`);
  const labels = [...new Set(mockTexts(/<dt>([^<]+)<\/dt>/g))];
  for (const label of ["Old page", "Picture link", "Old title", "Old file name", "Source family", "Account"]) assert.ok(labels.includes(label), label);
  assert.ok(mockup.includes("media items list, line 1,204") && mockup.includes("small pictures list, line 88"));
  assert.ok(mockup.includes(words.OLD_LIST_NOTE));
  // The other drawn sentences the frontend reproduces.
  assert.ok(mockup.includes(words.checkingText({ phase: "hash", done: 1240, total: 5303, per_item_ms: null }).replace("…", "&hellip;")));
  assert.ok(decode(mockup).includes(words.bringingText({ phase: "chunk", done: 2140, total: 5303, per_item_ms: 1100 })));
  assert.ok(decode(mockup).includes(words.batchCountsText({ failed: 0, counts: { kept: 4105, rejects_hidden: 543, small: 655, known_before: 0, total: 5303 } })));
  assert.ok(decode(mockup).includes(words.batchStateText({ state: "stopped", run_id: null, planned: 5303, counts: { kept: 2140, rejects_hidden: 0, small: 0, known_before: 0, total: 2140 } })));
  assert.ok(decode(mockup).includes(`${words.broughtInText({ captures_written: 5303, hidden_set: 543 })} task_cwb_isrc_0007_…`));
  assert.ok(decode(mockup).includes(`${words.accountsText(21)} ${words.OUT_OF_REACH}`));
  assert.ok(decode(mockup).includes("Sat 4 Apr 2026 · 37 pictures · date from the old list"));
  assert.ok(decode(mockup).includes("No date · 512"));
  // The mock-up's scrape-id button and the done line's Check again are superseded by VV-0365-POLICY-042 (b, d).
  assert.doesNotMatch(sourcebook("BroughtInTab.tsx"), /Give pictures a scrape id/);
});

test("the manual has one plain-text topic 'Bringing in an old job' right after 'Subjects and their books'; Safety copy stays last; the help names the tab", () => {
  const titles: string[] = manual.topics.map((topic: { title: string }) => topic.title);
  assert.equal(titles.filter((title) => title === "Bringing in an old job").length, 1);
  assert.equal(titles.indexOf("Calendar"), titles.indexOf("Subjects and their books") + 1); // WP-0362 (decision s0-gaps 12)
  assert.equal(titles.indexOf("Bringing in an old job"), titles.indexOf("Calendar") + 1);
  assert.equal(titles.at(-1), "Safety copy and Facial folder");
  const body: string = manual.topics.find((topic: { title: string }) => topic.title === "Bringing in an old job").body;
  for (const needle of [
    "Check writes nothing", "your press is the approval of that exact report", "hard link", "Nothing under the job is created, written, renamed or moved", "adds no library item, no store file and no picture record",
    "Show names", "at most 200 names", "Copy instead (3.52 GB onto C:)", words.otherDiskText("D:", "C:"), "the button stays off until it is ticked", "25 GB",
    "Also bring in N files no list names", "Your rejects arrive hidden", "Hide everywhere set", "Show again", "Old facts are claims", "Date from the old list: 4 Apr 2026 (from the seed name)",
    "never as a confirmed date", "Out of reach", "Accounts named in the old job: 21 (out of reach in this version)", "No event yet", "There are no events yet",
    "No Undo for a bring-in", "VoxVulgi deletes nothing", "Editing a job picture in place edits the library picture too", "does not move pictures brought in earlier",
    "The real bring-in of job 0007 is your own action at the next stop", words.nothingNewText(5303), "Bringing in 2,140 of 5,303 · 1.1 s each · about 58 min left",
    "Brought in 4,760 pictures and 543 of your rejects (hidden)", "Stopped at 2,140 of 5,303", "Check again and continue", "Select this day", "Sat 4 Apr 2026 · 37 pictures · date from the old list", "No date · 512",
    "The folder changed since the check; check again.", "Bringing in needs normal mode; preview works in Safe Mode.", "The operator starts a bring-in from the window.",
    "Hard links are not possible between these folders; check again and tick Copy instead.", "50,000", "Run now on the Upkeep line", "operation_id", "/agent/capabilities",
    "progress {phase, done, total, per_item_ms}", "isolated --agent-headless profile", "brought_in",
    ...contract.interface.commands.map((entry: { name: string }) => entry.name.replace(" (changed)", "")),
    ...contractIds().map((id) => (id.endsWith(".") || id.endsWith("-") ? `${id}<` : id)),
    "sb-shelf-day-0", "Browse… opens the native folder picker and carries no agent id",
  ]) assert.ok(body.includes(needle), needle);
  assert.ok(!body.includes("sb-adopt-browse"), "decision mt05-points (4)");
  assert.doesNotMatch(body, /<\/?(?:p|br|div|span|a|b|i|em|strong|ul|ol|li|code|h\d)\b[^>]*>|\*\*|^#|\]\(/m, "plain text, no HTML or Markdown");
  assert.doesNotMatch(body, /\n/, "one paragraph like the other Sourcebook topics");
  assert.doesNotMatch(body.replace(/sourcebook\.adopt\.[a-z]+|sb-adopt-[a-z_.<>-]+/g, ""), /\badopt(ed|ion|s)?\b/i, "the prose says brought in, never adopted (command names and ids aside)");
  const help = sourcebook("SourcebookHelp.tsx");
  assert.match(help, /BROUGHT_IN_HELP_SENTENCE = "Import opens Brought in[^"]*Options > User manual > Bringing in an old job tells more\."/);
  assert.match(help, /<p className="sb-help-body">\{BROUGHT_IN_HELP_SENTENCE\}<\/p>/);
  assert.match(read("src", "lib", "agentManual.json"), /\r\n/, "the manual keeps its CRLF line ends");
});

test("SourcebookPage: Brought in comes after Gallery and Subjects; the page opens on Tasks; it mounts the viewer for the shelf; the settle lines are unchanged", () => {
  const page = sourcebook("SourcebookPage.tsx");
  assert.match(page, /useState<SourcebookTab>\("tasks"\)/);
  const order = ['tabButton("gallery", "Gallery", SB_IDS.tab)', 'tabButton("subjects", "Subjects", SB_IDS.tabSubjects)', 'tabButton("sources", "Sources", SB_IDS.tabSources)', 'data-agent-action-id={SB_IDS.tabBroughtIn}'].map((needle) => page.indexOf(needle));
  assert.ok(order.every((at, index) => at > 0 && (index === 0 || at > order[index - 1])), `tab order ${order}`);
  assert.match(page, /renderViewer=\{\(shelf, scope\) => \(viewerHost \? createPortal\(<Viewer gallery=\{shelf\} scope=\{scope\} \/>, viewerHost\) : null\)\}/);
  assert.match(page, /setSourcebookSurface\(\{ visible, tab \}\);\n\s+return \(\) => setSourcebookSurface\(\{ visible: false, tab \}\);/);
  assert.match(page, /tab === "brought_in" \? SB_IDS\.helpBroughtIn/);
  const model = sourcebook("galleryModel.ts");
  assert.match(model, /sourcebookSurface\.visible && sourcebookSurface\.tab !== "gallery" && !\(sourcebookSurface\.tab === "brought_in" && sourcebookSurface\.shelf\)/);
  assert.match(sourcebook("NoEventYetShelf.tsx"), /setSourcebookShelf\(true\);\n\s+return \(\) => \{ mounted\.current = false; setSourcebookShelf\(false\); \};/);
  const viewer = sourcebook("Viewer.tsx");
  const about = viewer.slice(viewer.indexOf('<div className="sb-viewer-about">'), viewer.indexOf('<div className="sb-viewer-actions">'));
  assert.ok(about.indexOf("<ViewerWhoRows who={who} />") < about.indexOf("<ViewerBroughtIn itemId={item.id} />") && about.indexOf("<ViewerBroughtIn") < about.indexOf('data-testid="sb-viewer-facts"'));
});
