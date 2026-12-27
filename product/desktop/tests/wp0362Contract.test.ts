import { outsideTabKeyFocus } from "./wp0379TabFocus.ts";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import test, { afterEach, beforeEach, type TestContext } from "node:test";
import { fileURLToPath } from "node:url";
import { createElement } from "react";
import { installTauri, setupDom, type Fake } from "./wp0360FakeSourcebook.ts";
import { BRUSSELS, createCalendarFake, hex } from "./wp0362FakeCalendar.ts";

// WP-0362 MT-05 source contract (A35, A36, A39; decisions interface-answers, ui-ids, manual, s0-gaps 1, 9, 12; VV-0362-TD-046, TD-047,
// TD-049): every field the UI reads is a field of interface.commands (or of interface.kernel and interface.calendar.parse for the
// When shape and ParseAnswer); every calendar command is wrapped and every {run_id} answer polled; every id of decision ui-ids exists
// with its effect class (writes reversible_state_change, inputs read_only with an input kind), every control has a unique id on its
// screen; the manual topic "Calendar" covers every Calendar id and keeps its place and size; the new files keep the guards.
const desktop = fileURLToPath(new URL("..", import.meta.url));
const read = (...parts: string[]) => readFileSync(join(desktop, ...parts), "utf8");
const sourcebook = (name: string) => read("src", "features", "sourcebook", name).replace(/\r\n/g, "\n");
const contract = JSON.parse(read("..", "..", "governance", "workflow", "work_packets", "WP-0362_SOURCEBOOK_CALENDAR_v1.json"));
const NEW_FILES = ["CalendarRangeView.tsx", "CalendarTab.tsx", "QuickAddLine.tsx", "YearStrip.tsx", "CalendarRow.tsx", "EventPage.tsx", "EventAttachments.tsx", "UnplacedShelf.tsx", "CalendarImport.tsx", "NotesFolderLine.tsx", "ViewerEvents.tsx", "calendarApi.ts"];
const EDITED = ["SourcebookPage.tsx", "NoEventYetShelf.tsx", "BroughtInTab.tsx", "Viewer.tsx", "Gallery.tsx", "galleryModel.ts", "sourcebookApi.ts", "SourcebookHelp.tsx"];
const manual = JSON.parse(read("src", "lib", "agentManual.json"));
const commandText = (name: string) => {
  const entry = contract.interface.commands.find((item: { name: string }) => item.name === name);
  assert.ok(entry, name);
  return `${entry.input} ${entry.output}`;
};
const decision = (id: string) => JSON.stringify(contract.decisions.find((entry: { id: string }) => entry.id === id).decision);

/** Field names of an exported type (top level and nested inline objects). */
function fieldsOf(source: string, name: string): string[] {
  const start = source.indexOf(`export type ${name} =`);
  assert.ok(start >= 0, name);
  let depth = 0;
  let end = source.indexOf("=", start) + 1;
  for (; end < source.length; end += 1) {
    const char = source[end];
    if (char === "{" || char === "<" || char === "(") depth += 1;
    else if (char === "}" || char === ">" || char === ")") depth -= 1;
    else if (char === ";" && depth === 0) break;
  }
  return [...new Set([...source.slice(source.indexOf("=", start) + 1, end).matchAll(/([a-z_][a-z0-9_]*)\??:/g)].map((match) => match[1]))];
}
const word = (text: string, field: string) => new RegExp(`(^|[^a-z0-9_])${field}([^a-z0-9_]|$)`).test(text);

test("every answer and input field the calendar UI declares is in interface.commands (or the kernel's When and the parse answer)", () => {
  const api = sourcebook("calendarApi.ts");
  const c = (name: string) => commandText(`sourcebook.calendar.${name}`);
  const kernel = contract.interface.kernel as string;
  const parse = contract.interface.calendar.parse as string;
  const timeline = ["can_confirm", "timeline_state", "career_phase", "evidence_url", "published_on"];
  const reads = read("..", "crates", "voxvulgi_calendar", "src", "reads.rs");
  const row = reads.split("fn row_answer(")[1].split(/\r?\n}/)[0];
  const fields = fieldsOf(api, "EventRowAnswer");
  assert.ok(fields.includes("source_count"));
  assert.match(reads, /row\["source_count"\] = json!\(sources/);
  assert.match(reads, /answer\["source_count"\] = json!\(sources/);
  for (const key of timeline) {
    assert.ok(fields.includes(key), key);
    assert.ok(row.includes(`"${key}":`), `WP-0376 calendar row returns ${key}`);
  }
  const io = (file: string) => read("..", "crates", "voxvulgi_calendar_io", "src", file);
  const grid = io("grid.rs");
  assert.match(io("commands.rs"), /"sourcebook.calendar.grid", Effect::Read/);
  assert.match(api, /read<CalendarRange>\("sourcebook.calendar.grid"/);
  assert.match(api, /read<CalendarGrid>\("sourcebook.calendar.grid"/);
  const where: Record<string, string> = {
    CalendarGrid: grid, CalendarRange: [grid, io("range.rs"), io("timeline.rs")].join(" "),
    When: kernel, DayBounds: kernel, WhenPair: c("event.get"),
    EventSubject: c("page"), EventTile: c("page"), EventRowAnswer: [c("page"), ...timeline, "source_count"].join(" "), PageCursor: c("page"), CalendarPageInput: c("page"), HeldBack: c("page"), ImportLine: c("page"), NotesBrief: c("page"), CalendarPageAnswer: c("page"),
    StripMonth: c("strip"), StripYear: c("strip"), StripAnswer: c("strip"),
    RawRows: c("event.get"), EventAttachment: c("event.get"), EventGetAnswer: c("event.get"),
    ParseToken: parse, ParseWho: parse, ParseWhat: parse, ParseWhen: parse, ParseWhere: parse, ParseAnswer: parse, ParseInput: c("parse"),
    NearestEvent: c("unplaced.days"), UnplacedGroup: c("unplaced.days"), UnplacedDaysAnswer: c("unplaced.days"), UnplacedPageInput: c("unplaced.page"), UnplacedPageAnswer: c("unplaced.page"), NearestAnswer: c("nearest"),
    ImportJob: c("import.preview"), ImportFile: c("import.preview"), ImportRegistry: c("import.preview"), ImportIndex: c("import.preview"), ImportSubject: c("import.preview"), ImportSamples: c("import.preview"), ImportReport: c("import.preview"),
    ImportStartInput: c("import.start"), ImportStarted: c("import.start"), ImportWritten: c("import.start"), ImportResult: c("import.start"),
    EventDefineInput: c("event.define"), EventDefineAnswer: c("event.define"), EventConfirmInput: c("event.confirm"), EventConfirmAnswer: c("event.confirm"),
    BatchDay: c("placement.set"), BookDay: c("placement.set"), PlacementSetInput: c("placement.set"), PlacementSetAnswer: c("placement.set"),
    SyncAnswer: c("sync"), SyncResult: c("sync"), UnconfirmedDay: c("attach_batch.preview"), AttachPreview: c("attach_batch.preview"), AttachResult: c("attach_batch.start"),
    NotesFile: c("notes.status"), NotesUnmatched: c("notes.status"), NotesStatus: c("notes.status"), NotesRefreshAnswer: c("notes.refresh"), NotesMatchAnswer: c("notes.match"),
    AttachmentPartAnswer: c("attachment.part"), AttachmentAddInput: c("attachment.add"), AttachmentAddAnswer: c("attachment.add"), AttachmentSetAnswer: c("attachment.set"),
    AttachmentReadAnswer: c("attachment.read"), UndoAnswer: c("undo"),
    GalleryEventMark: commandText("sourcebook.gallery.page (extended)"), ItemEvent: commandText("sourcebook.item.get (extended)"),
  };
  const declared = [...api.matchAll(/export type ([A-Z][A-Za-z]+) =/g)].map((match) => match[1]).filter((name) => !["Precision", "ConfirmState", "EventOrigin", "TokenRole", "UnplacedBasis", "PlacementAction", "CalendarClock", "WhenLines", "RangeView"].includes(name));
  assert.deepEqual(declared.filter((name) => !(name in where)), [], "every exported answer type is mapped to its command");
  for (const [type, text] of Object.entries(where)) {
    const fields = fieldsOf(api, type);
    assert.ok(fields.length > 0, type);
    for (const field of fields) assert.ok(word(text, field), `${type}.${field} is in the contract`);
  }
  // The UI reads the gallery page's filter_label and sb_event, and item.get's events, beyond the earlier packets' answers.
  assert.ok(word(commandText("sourcebook.gallery.page (extended)"), "filter_label") && sourcebook("Gallery.tsx").includes("filter_label"));
  assert.match(sourcebook("sourcebookApi.ts"), /events\?: ItemEvent\[\];/);
  assert.match(sourcebook("galleryModel.ts"), /sb_event\?: GalleryEventMark \| null;/);
  assert.deepEqual(fieldsOf(api, "EventRowAnswer").filter((field) => field.startsWith("colour")), ["colour", "colour_reason"], "packet 7's fields stay (null)");
});

test("every sourcebook.calendar command is wrapped; reads as reads, writes with an operation id, run starts with a fresh one; every {run_id} answer is followed", () => {
  const api = sourcebook("calendarApi.ts");
  const names = contract.interface.commands.map((entry: { name: string }) => entry.name).filter((name: string) => name.startsWith("sourcebook.calendar."));
  assert.equal(names.length, 26, "11 reads and 15 writes (interface.command_counts)");
  for (const name of names) assert.ok(api.includes(`"${name}"`), name);
  const reads = contract.interface.commands.filter((entry: { name: string; effect: string }) => entry.name.startsWith("sourcebook.calendar.") && entry.effect.startsWith("read")).map((entry: { name: string }) => entry.name);
  for (const name of reads) assert.match(api, new RegExp(`read<[^>]+>\\("${name.replace(/\./g, "\\.")}"`), `${name} is a read`);
  const runs = contract.interface.commands.filter((entry: { name: string; effect: string }) => entry.effect === "write (run)").map((entry: { name: string }) => entry.name);
  for (const name of runs) assert.match(api, new RegExp(`start(<[^>]+>)?\\("${name.replace(/\./g, "\\.")}"`), `${name} starts a run with a fresh operation id`);
  for (const name of names.filter((entry: string) => !reads.includes(entry) && !runs.includes(entry))) assert.match(api, new RegExp(`write<[^>]+>\\("${name.replace(/\./g, "\\.")}"`), `${name} is a write`);
  assert.match(api, /const start = <T = RunStarted>\(command: string, input: unknown, view = VIEW\) =>\n\s+sourcebookInvoke<T>\(command, input, \{ operationId: newOperationId\(\), requestId: sourcebookRequestId\(command, view\) \}\);/);
  // Each caller of a run follows it to its end (pollRun or awaitRun on the run id).
  const all = NEW_FILES.concat(EDITED).map(sourcebook).join("\n");
  for (const starter of ["previewImport", "startImport", "startImportRetire", "startEventRetire", "startSync", "startAttachBatch", "startNotesRefresh"]) assert.ok(all.includes(`${starter}(`), starter);
  assert.match(sourcebook("CalendarImport.tsx"), /const \{ run_id: started \} = await previewImport\(folder, subject \|\| null\);/);
  assert.match(sourcebook("CalendarImport.tsx"), /const poll = pollRun<unknown>\(runId, \{/, "the check's {run_id} is polled");
  assert.match(sourcebook("CalendarImport.tsx"), /const poll = pollRun<ImportResult>\(runId, \{/);
  assert.match(sourcebook("CalendarImport.tsx"), /const \{ run_id: runId \} = await startImportRetire\(line\.import_id, false\);\n\s+await awaitRun\(runId\);/);
  assert.match(sourcebook("EventPage.tsx"), /const \{ run_id: runId \} = await startEventRetire\(event\.event_id, into \? into\.event_id : null\);\n\s+await awaitRun\(runId\);/);
  assert.match(sourcebook("UnplacedShelf.tsx"), /const started = await startSync\(subjectId\);\n\s+const done = await awaitRun<SyncResult>\(started\.run_id\);/);
  assert.match(sourcebook("BroughtInTab.tsx"), /const \{ run_id: runId \} = await startAttachBatch\(batch\.batch_id, subject, value\.preview_hash\);\n\s+const done = await awaitRun<AttachResult>\(runId/);
  assert.match(sourcebook("NotesFolderLine.tsx"), /const answer = await startNotesRefresh\(false\);\n\s+if \(answer\.run_id\) await awaitRun\(answer\.run_id\);/);
  // Picture parts go through the command registry, at most 65,536 raw bytes each (the descriptor's limit stays under the bridge's).
  assert.match(api, /export const PART_BYTES = 65_536;/);
  assert.match(sourcebook("EventAttachments.tsx"), /await putAttachmentPart\(uploadId, index, total, toBase64\(bytes\.subarray\(index \* PART_BYTES, \(index \+ 1\) \* PART_BYTES\)\)\);/);
});

/** Ids of decision ui-ids with their contract effect ("write", "input" or read). */
function decisionIds(): Array<{ id: string; effect: "write" | "input" | "read" }> {
  const text = decision("D-2026-12-05-wp0362-ui-ids").replace(/^"|"$/g, "");
  const list = text.slice(text.indexOf(":") + 1, text.indexOf(". Destructive"));
  return list.split(/,\s*/).map((part) => {
    const match = /(sb-[a-z0-9<>_-]+)(?: \((write|input|read_only)\))?/.exec(part.trim());
    assert.ok(match, part);
    return { id: match[1], effect: match[2] === "write" ? "write" : match[2] === "input" ? "input" : "read" };
  });
}
const PREFIX = (id: string) => id.replace(/<[^>]+>.*$/, "");
const calendarIds = () => {
  const model = sourcebook("galleryModel.ts");
  const block = model.slice(model.indexOf('  tabCalendar: "sb-tab-calendar",'), model.indexOf("} as const;", model.indexOf("  tabCalendar")));
  return [...block.matchAll(/^\s+(\w+): "([^"]+)",/gm)].map((match) => ({ key: match[1], id: match[2] }));
};

test("every id of decision ui-ids is in SB_IDS, used, and on its control with the effect class of decision s0-gaps (1)", async () => {
  const { SB_IDS, AGENT_ACTION_ID_PATTERN } = await import("../src/features/sourcebook/galleryModel.ts");
  const values = Object.entries(SB_IDS as Record<string, string>);
  const all = NEW_FILES.concat(EDITED).map(sourcebook).join("\n");
  const ids = decisionIds();
  assert.equal(ids.length, 51);
  for (const { id, effect } of ids) {
    const prefix = PREFIX(id);
    const entry = values.find(([, value]) => value === prefix);
    assert.ok(entry, `${id} (${prefix}) is declared`);
    assert.match(`${prefix}${prefix.endsWith("-") || prefix.endsWith(".") ? "a1" : ""}`, AGENT_ACTION_ID_PATTERN, id);
    const uses = [...all.matchAll(new RegExp(`data-agent-action-id=\\{(?:idFor\\(|nthId\\()?SB_IDS\\.${entry[0]}\\b[^}]*\\}[^>]*?data-agent-effect-class="([a-z_]+)"([^>]*?data-agent-input-kind="([a-z]+)")?`, "g"))];
    const viaVariable = all.includes(`SB_IDS.${entry[0]}`);
    assert.ok(uses.length || viaVariable, `${id} is used`);
    for (const use of uses) {
      if (effect === "write") assert.equal(use[1], "reversible_state_change", `${id} writes`);
      else assert.equal(use[1], "read_only", `${id} reads`);
      if (effect === "input") assert.ok(use[3] === "text" || use[3] === "select", `${id} declares its input kind`);
    }
  }
  // The tab button takes its id through SourcebookPage's read-only tab buttons; the import start only on an isolated profile.
  assert.match(sourcebook("SourcebookPage.tsx"), /tabButton\("calendar", "Calendar", SB_IDS\.tabCalendar\)/);
  assert.match(sourcebook("CalendarImport.tsx"), /const startAgent = isolated \? \{ "data-agent-action-id": SB_IDS\.calImportStart, "data-agent-effect-class": "reversible_state_change" \} : \{\};/);
  // Every calendar id this microtask added (decision s0-gaps 9) is used and follows the pattern sb-<area>-<control>[-<key>].
  for (const { key, id } of calendarIds()) {
    assert.match(id, /^sb-[a-z]+(-[a-z0-9_]+)*[-.]?$/, id);
    assert.ok(all.includes(`SB_IDS.${key}`), `${id} is used`);
  }
  assert.equal(new Set(Object.values(SB_IDS)).size, Object.values(SB_IDS).length, "no two keys share an id");
});

test("the manual topic Calendar: right after Subjects and their books, at most 400 words, plain text, every Calendar id in it or in the tab's help; Bringing in an old job points to the calendar", async () => {
  const titles: string[] = manual.topics.map((topic: { title: string }) => topic.title);
  assert.equal(titles.indexOf("Calendar"), titles.indexOf("Subjects and their books") + 1);
  assert.equal(titles.indexOf("Bringing in an old job"), titles.indexOf("Calendar") + 1);
  assert.equal(titles.at(-1), "Safety copy and Facial folder");
  const body: string = manual.topics.find((topic: { title: string }) => topic.title === "Calendar").body;
  assert.ok(body.split(/\s+/).length <= 400, `${body.split(/\s+/).length} words`);
  assert.doesNotMatch(body, /\n|<\/?(?:p|br|div|span|a|b|i|em|strong|ul|li|code)\b|\*\*|\]\(/);
  const { CALENDAR_HELP_SENTENCE } = await import("../src/features/sourcebook/SourcebookHelp.tsx");
  const both = `${body} ${CALENDAR_HELP_SENTENCE}`;
  for (const { id } of calendarIds()) assert.ok(both.includes(id.endsWith("-") || id.endsWith(".") ? `${id}<` : id), `${id} is in the topic or the help`);
  for (const { id } of decisionIds()) assert.ok(both.includes(id), `${id} (decision ui-ids) is in the topic`);
  for (const needle of [
    "karina 14 dec mma seoul", "summer fansign tomorrow 19:00 @ Yes24 Live Hall", "써머 팬사인회 261219 영통", "Who, What, When, Where", "Show all", "read and never written", "Keep the timeline in VoxVulgi",
    "Coming up, Moved, Cancelled, Happened, Unclear", "a passed date proves nothing", "Confirm the N from the authority list", "By date", "Yes, this event", "Not this event",
    "578 of Summer's 2,629 items", "No event yet", "Attach to events…", "Paste a link or a picture; text is not read.", "Undo (Ctrl+Z)", "nothing deletes a picture",
    "No date found. Add one, for example 14 dec.", "Two dates found: 14 Dec and 15 Dec. For a span write 14-15 dec.", "31 Nov is not a day.", "Add what it is, for example fansign.",
    "The event list changed since the check; check again.", "Calendar changes need normal mode.",
  ]) assert.ok(body.includes(needle), needle);
  const bringing: string = manual.topics.find((topic: { title: string }) => topic.title === "Bringing in an old job").body;
  assert.ok(bringing.includes("Attach to events… on the batch line places the pictures by their date from the old list on confirmed events (Options > User manual > Calendar)"));
  assert.ok(!bringing.includes("placing a day on a confirmed event comes with the calendar"), "the sentence that said everything stays No event yet is updated");
  assert.match(read("src", "lib", "agentManual.json"), /\r\n/, "the manual keeps its CRLF line ends");
  const help = sourcebook("SourcebookHelp.tsx");
  assert.match(help, /\{calendar \? <><p className="sb-help-body" data-testid="sb-cal-help-body">\{CALENDAR_HELP_SENTENCE\}<\/p>/);
  assert.ok(CALENDAR_HELP_SENTENCE.includes("578 of Summer's 2,629 downloaded items"), "the help says why only uploads place by date, with the numbers");
});

test("guards: no card, no innerHTML, no automatic focus or scroll moves, no confirm dialog, no clipboard read, no locale formatter; Intl only for the window's zone; the three pages untouched", () => {
  for (const name of NEW_FILES.concat(EDITED)) {
    const text = sourcebook(name);
    assert.doesNotMatch(text, /\bcard\b|className="[^"]*card/, `${name}: no card UI`);
    assert.doesNotMatch(text, /dangerouslySetInnerHTML|innerHTML/, name);
    let guarded = outsideTabKeyFocus(name, text);
    if (name === "YearStrip.tsx") {
      guarded = guarded.replace("if (!expanded && restore) opener.current?.focus();", "")
        .replace("if (requested && button && (active === document.body || button.closest('[role=grid]')?.contains(active))) button.focus();", "");
    }
    if (name === "CalendarRangeView.tsx") assert.match(text, /const moveFocus = useRef\(false\)/);
    assert.doesNotMatch(guarded, /\.focus\(|scrollIntoView|\.scrollTo\(|autoFocus/, name);
    assert.doesNotMatch(text, /window\.confirm|[^A-Za-z]confirm\(/, name);
    assert.doesNotMatch(text, /navigator\.clipboard\.read|clipboard-read/, `${name}: no clipboard read`);
    assert.doesNotMatch(text, /\.toLocale(?:String|TimeString|DateString)\s*\(|NumberFormat|Intl\.(?:Number|Relative|List|Plural|Collator)/, name);
    if (NEW_FILES.includes(name)) assert.doesNotMatch(text, /fetch\(|XMLHttpRequest|openUrl|plugin-opener/, `${name}: the calendar fetches nothing and opens no link`);
  }
  for (const name of NEW_FILES.filter((file) => file !== "calendarApi.ts")) assert.doesNotMatch(sourcebook(name), /\bIntl\b/, `${name}: Intl only in calendarApi's clock`);
  for (const name of EDITED) assert.doesNotMatch(sourcebook(name), /Intl\.[A-Z]/, `${name}: no Intl call`);
  assert.deepEqual(sourcebook("calendarApi.ts").match(/\bIntl\.[A-Za-z]+/g), ["Intl.DateTimeFormat"], "one Intl call: the window's zone name, inside the clock");
  assert.match(sourcebook("calendarApi.ts"), /zone: \(\) => \{\n\s+try \{\n\s+return Intl\.DateTimeFormat\(\)\.resolvedOptions\(\)\.timeZone \|\| "UTC";/);
  assert.doesNotMatch(sourcebook("calendarApi.ts"), /new Intl|^const .*Intl/m, "no formatter built when the module loads");
  for (const page of ["App.tsx", join("pages", "LibraryPage.tsx"), join("pages", "OptionsPage.tsx")]) assert.doesNotMatch(read("src", page), /CalendarTab|calendarApi|sourcebook\.calendar/, page);
  // Old-job and notes labels are React text: the raw rows render in <pre> as text.
  assert.match(sourcebook("EventPage.tsx"), /<pre key=\{index\} className="sb-rawrow" data-testid="sb-event-raw-row">\{row\}<\/pre>/);
});

// Rendered: every control carries an id and an effect class (inputs their kind), and no id repeats on one screen.
const dom = setupDom();
const fake = createCalendarFake();
installTauri(dom, fake as unknown as Fake);
Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: class { observe() {} unobserve() {} disconnect() {} } });
const { cleanup, fireEvent, render, waitFor, within } = await import("@testing-library/react");
const { hydrateUiPreferences } = await import("../src/lib/persist.ts");
await hydrateUiPreferences();
const { SourcebookPage } = await import("../src/features/sourcebook/SourcebookPage.tsx");
const { resetCalendarSession } = await import("../src/features/sourcebook/CalendarTab.tsx");
const { setCalendarClock } = await import("../src/features/sourcebook/calendarApi.ts");
setCalendarClock(BRUSSELS);
let summer = "";
beforeEach(() => {
  fake.reset();
  resetCalendarSession();
  summer = fake.subject("person", ["Summer"]);
  fake.seedCalendar(summer);
  fake.cal.notes.unmatched = [{ vault_id: "a", label: "odd-youth-maika" }, { vault_id: "b", label: "odd-youth-kanie" }];
  fake.cal.unplaced.groups = [{ day: 20251130, basis: "title", items: 2, nearest: [{ event_id: hex("MMA red carpet"), name: "MMA red carpet", day_text: "Sun 30 Nov 2025", confirm_state: "confirmed" }] },
    { day: 20251130, basis: "downloaded", items: 1, nearest: [{ event_id: hex("MMA red carpet"), name: "MMA red carpet", day_text: "Sun 30 Nov 2025", confirm_state: "confirmed" }] }];
  fake.cal.unplaced.pages.set("20251130.title", [fake.items[60].id, fake.items[61].id]);
  fake.cal.unplaced.pages.set("20251130.downloaded", [fake.items[62].id]);
});
afterEach(() => cleanup());

/** Controls without a declared action (Browse… opens the native picker and the hidden file input the native dialog: neither has an id). */
function undeclared(root: ParentNode) {
  return [...root.querySelectorAll("button, input, select, textarea, summary")].filter((element) => {
    if (element.textContent === "Browse…" || (element as HTMLInputElement).type === "file") return false;
    if (element.closest(".sb-viewer")) return false;
    if (element.tagName === "SUMMARY" && !element.closest(".sb-cal")) return false;
    return !element.getAttribute("data-agent-action-id") || !element.getAttribute("data-agent-effect-class") ||
      (["INPUT", "TEXTAREA", "SELECT"].includes(element.tagName) && (element as HTMLInputElement).type !== "checkbox" && (element as HTMLInputElement).type !== "range" && !element.getAttribute("data-agent-input-kind"));
  }).map((element) => element.outerHTML.slice(0, 120));
}
function duplicates(root: Document) {
  const ids = [...root.querySelectorAll("[data-agent-action-id]")].map((element) => element.getAttribute("data-agent-action-id"));
  return ids.filter((id, index) => ids.indexOf(id) !== index);
}
async function screens(t: TestContext) {
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 600);
  t.mock.getter(dom.window.Element.prototype, "clientWidth", () => 800);
  t.mock.method(console, "log", () => undefined);
  const ui = render(createElement(SourcebookPage, { visible: true }));
  fireEvent.click(ui.getByRole("tab", { name: "Calendar" }));
  await waitFor(() => assert.ok(ui.getAllByTestId("sb-cal-row").length > 0));
  return ui;
}

test("rendered screens: every Calendar control declares its action, effect and input kind, and no id repeats on a screen", async (t) => {
  const ui = await screens(t);
  const byId = (id: string) => ui.container.querySelector<HTMLElement>(`[data-agent-action-id="${id}"]`)!;
  await waitFor(() => assert.ok(byId("sb-cal-notes-folder")));
  const check = (label: string) => {
    assert.deepEqual(undeclared(ui.container), [], `${label}: undeclared controls`);
    assert.deepEqual(duplicates(dom.window.document), [], `${label}: repeated ids`);
  };
  fireEvent.click(byId("sb-cal-show-all"));
  await waitFor(() => assert.ok(ui.getByTestId("sb-cal-held")));
  check("filtered view");
  fireEvent.click(byId("sb-cal-show-all"));
  await waitFor(() => assert.ok(ui.getAllByTestId("sb-cal-notes-unmatched").length === 2));
  fireEvent.click(byId("sb-cal-folded-2025"));
  check("Show all with the folded clusters open");
  fireEvent.change(ui.getByRole("textbox", { name: "Add an event" }), { target: { value: "no date" } });
  fireEvent.click(byId("sb-cal-notes-folder"));
  check("Show all with the notes form");
  fireEvent.click(byId(`sb-cal-row-${hex("MMA red carpet")}`));
  await waitFor(() => assert.ok(ui.getByTestId("sb-event-head")));
  await waitFor(() => assert.ok(ui.getByTestId("sb-event-tiles").querySelector(".sb-tile")));
  fireEvent.click(byId("sb-event-attach"));
  fireEvent.click(byId("sb-event-delete"));
  check("event page with Attach… and the Delete question");
  fireEvent.click(byId("sb-event-delete-cancel"));
  fireEvent.click(byId("sb-event-merge"));
  await waitFor(() => assert.ok(ui.getByTestId("sb-event-merge-picker").querySelector(".sb-opt")));
  fireEvent.click(byId("sb-event-old-rows"));
  check("event page with Merge into… and the old rows");
  fireEvent.click(byId("sb-event-back"));
  await waitFor(() => assert.ok(ui.getByTestId("sb-cal-list")));
  fireEvent.change(ui.getByLabelText("Who:"), { target: { value: summer } });
  fireEvent.click(byId("sb-cal-switch-unplaced"));
  await waitFor(() => assert.ok(ui.getByTestId("sb-cal-unplaced").querySelector(".sb-tile")));
  check("No event yet");
  fireEvent.click(byId("sb-cal-switch-events"));
  fireEvent.click(byId("sb-cal-import-open"));
  check("the import flow");
  assert.equal(within(ui.getByTestId("sb-cal-import")).getByRole("button", { name: "Browse…" }).getAttribute("data-agent-action-id"), null, "the native picker has no agent id (as WP-0365's)");
});
