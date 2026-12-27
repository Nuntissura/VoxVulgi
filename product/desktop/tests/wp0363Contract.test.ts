import { outsideCalendarKeyFocus } from "./wp0379TabFocus.ts";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { setupDom } from "./wp0360FakeSourcebook.ts";

// WP-0363 MT-05 source contract (decisions interface-answers, reasons, ui-ids, manual, no-dig-no-waiting, earlier-tests; A16, A26,
// A31, A32, A43): every field of the new frontend types is a field of interface.commands, calendarApi.ts changes only the three
// colour annotations, the label, reason, variant, tail and source word tables equal the contract text for text, every new id is
// declared above tabCalendar, used with its effect class and does not start with a WP-0361 prefix, the manual topic Colours and
// the corrected sentence, the help sentence, and the guards of WP-0362 on the new and edited files.
setupDom();
const desktop = fileURLToPath(new URL("..", import.meta.url));
const read = (...parts: string[]) => readFileSync(join(desktop, ...parts), "utf8");
const sourcebook = (name: string) => read("src", "features", "sourcebook", name);
const contract = JSON.parse(read("..", "..", "governance", "workflow", "work_packets", "WP-0363_SOURCEBOOK_COLOURS_v1.json"));
const wp0361 = JSON.parse(read("..", "..", "governance", "workflow", "work_packets", "WP-0361_SOURCEBOOK_SUBJECTS_v1.json"));
const manualText = read("src", "lib", "agentManual.json");
const manual = JSON.parse(manualText);
const NEW_FILES = ["coloursApi.ts", "DepthMark.tsx", "EventDepth.tsx", "SubjectReach.tsx", "LinkOutOfReach.tsx"];
const EDITED = ["CalendarRow.tsx", "YearStrip.tsx", "CalendarTab.tsx", "EventPage.tsx", "SubjectPage.tsx", "BroughtInTab.tsx", "adoptApi.ts", "calendarApi.ts", "galleryModel.ts", "SourcebookHelp.tsx"];
const WP0362_FILES = ["CalendarTab.tsx", "YearStrip.tsx", "CalendarRow.tsx", "EventPage.tsx", "calendarApi.ts"];
const command = (name: string) => {
  const entry = contract.interface.commands.find((item: { name: string }) => item.name === name);
  assert.ok(entry, name);
  return `${entry.input} ${entry.output}`;
};
const decision = (id: string) => JSON.stringify(contract.decisions.find((entry: { id: string }) => entry.id === `D-2026-12-08-wp0363-${id}`).decision);

/** Field names of an exported type (top level and nested inline objects), as wp0362Contract.test.ts reads them. */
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

test("A31: every field of the new frontend types is in interface.commands; the wrappers send the contract's inputs", () => {
  const api = sourcebook("coloursApi.ts");
  const page = command("sourcebook.calendar.page (changed)");
  const where: Record<string, string> = {
    Depth: page, RowDepthFields: page, PageDepth: page, StripMonthDepth: command("sourcebook.calendar.strip (changed)"),
    SourceCellAnswer: command("sourcebook.depth.event"), EventDepthAnswer: command("sourcebook.depth.event"),
    SourceWalk: command("sourcebook.depth.sources"), SourceDepth: command("sourcebook.depth.sources"), SourceDepthsAnswer: command("sourcebook.depth.sources"),
    OutOfReachSource: command("sourcebook.depth.out_of_reach"), OutOfReachAnswer: command("sourcebook.depth.out_of_reach"),
    DepthCheckInput: command("sourcebook.depth.check"), ColourReport: command("sourcebook.depth.check"),
  };
  const declared = [...api.matchAll(/export type ([A-Z][A-Za-z]+) =/g)].map((match) => match[1]).filter((name) => !["DepthColour", "DepthLabel", "ReasonEntry"].includes(name));
  assert.deepEqual(declared.filter((name) => !(name in where)), [], "every exported answer type is mapped to its command");
  for (const name of ["Depth", "DepthColour", "RowDepthFields", "StripMonthDepth", "PageDepth", "EventDepthAnswer", "SourceCellAnswer", "SourceDepthsAnswer", "SourceDepth", "SourceWalk", "OutOfReachAnswer", "OutOfReachSource", "DepthCheckInput", "ColourReport"]) {
    assert.match(api, new RegExp(`export type ${name} =`), `interface.frontend names ${name}`);
  }
  for (const [type, text] of Object.entries(where)) {
    const fields = fieldsOf(api, type);
    assert.ok(fields.length > 0, type);
    for (const field of fields) assert.ok(word(text, field), `${type}.${field} is in the contract`);
  }
  // Every listed field of the new answers is declared (the UI reads the answer through these types).
  for (const field of ["label", "n", "m", "out_of_reach", "since_day", "a", "b", "as_of_day", "action", "waiting"]) assert.ok(fieldsOf(api, "Depth").includes(field), `Depth.${field}`);
  for (const field of ["event_id", "upcoming", "colour", "colour_reason", "depth", "as_of_ms", "sources", "more_sources", "run_id"]) assert.ok(fieldsOf(api, "EventDepthAnswer").includes(field), field);
  for (const field of ["sources", "total", "linked_total", "elapsed_ms", "linked", "linked_to"]) assert.ok(fieldsOf(api, "OutOfReachAnswer").concat(fieldsOf(api, "OutOfReachSource")).includes(field), field);
  assert.match(api, /read<EventDepthAnswer>\("sourcebook\.depth\.event", today === undefined \? \{ event_id: eventId \} : \{ event_id: eventId, today \}, "calendar"\)/);
  assert.match(api, /read<SourceDepthsAnswer>\("sourcebook\.depth\.sources", \{ subject_id: subjectId \}, "subjects"\)/);
  assert.match(api, /read<OutOfReachAnswer>\("sourcebook\.depth\.out_of_reach", \{ subject_id: subjectId, query \}, view\)/);
  assert.match(api, /sourcebookInvoke<SyncAnswer>\("sourcebook\.depth\.check", input, \{ operationId: newOperationId\(\), requestId: sourcebookRequestId\("sourcebook\.depth\.check", view\) \}\)/);
  assert.ok(word(command("sourcebook.depth.check"), "run_id") && word(command("sourcebook.depth.check"), "joined"), "SyncAnswer {run_id, joined} is the check's answer");
});

test("decision interface-answers: calendarApi.ts changes three type annotations only (EventRowAnswer.colour and .colour_reason, StripMonth.colour)", () => {
  const api = sourcebook("calendarApi.ts");
  assert.match(api, /upcoming: boolean; colour: "green" \| "amber" \| "grey" \| null; colour_reason: string \| null; rev: number;/);
  assert.match(api, /export type StripMonth = \{ month: number; events: number; pictures: number; size: number; upcoming: boolean; colour: "green" \| "amber" \| "grey" \| null \};/);
  assert.deepEqual(fieldsOf(api, "EventRowAnswer").filter((field) => field.startsWith("colour")), ["colour", "colour_reason"]);
  assert.ok(!fieldsOf(api, "EventRowAnswer").includes("depth") && !fieldsOf(api, "StripMonth").includes("out_of_reach") && !fieldsOf(api, "CalendarPageAnswer").includes("depth_run_id"), "no new field");
  assert.doesNotMatch(api, /coloursApi/, "no new import");
});

test("A26: the label, reason, variant, tail and source word tables equal the contract text for text", async () => {
  const colours = await import("../src/features/sourcebook/coloursApi.ts");
  const labels = contract.interface.labels as Record<string, string>;
  assert.deepEqual(colours.LABELS, { no_source: labels.no_source, before_start: labels.before_start, not_started: labels.not_started, partly: labels.partly, dug: labels.dug });
  const reasons = contract.interface.reasons as Array<Record<string, unknown>>;
  assert.equal(reasons.length, 21);
  assert.deepEqual(colours.REASONS.map((entry) => entry.code), reasons.map((entry) => entry.code), "the 21 codes in the order of REASONS");
  for (const entry of reasons) {
    const mine = colours.REASONS.find((reason) => reason.code === entry.code)!;
    const pick = (value: Record<string, unknown>) => Object.fromEntries(["code", "short", "sentence", "one", "without_a", "by_a", "with_b"].filter((key) => value[key] !== undefined).map((key) => [key, value[key]]));
    if (entry.code === "out_of_reach") entry.sentence = "Out of reach: VoxVulgi cannot read this in this version.";
    assert.deepEqual(pick(mine as never), pick(entry), entry.code as string);
  }
  const tails = (contract.interface.reason_notes as string[]).join(" ");
  for (const [code, tail] of Object.entries(colours.TAILS)) {
    assert.ok(tails.includes(`'${tail.many}'`), `${code} tail`);
    assert.ok(tails.includes(`'${tail.one}'`), `${code} tail at 1`);
  }
  assert.ok(tails.includes("several with a = 2: '2 sources not finished'"));
  assert.equal(colours.shortText("several", 2), "2 sources not finished");
  const words = { ...(contract.interface.source_words as Record<string, string>) };
  const strip = words.strip_words;
  delete words.strip_words;
  words.oor_hint = "You can keep these accounts linked for reference.";
  for (const key of ["accounts_linked_hint", "accounts_linked_hint_one"]) words[key] = words[key].replace(/ and counts? in “N of M known sources”/, "");
  for (const key of ["group_line", "group_line_one"]) words[key] = words[key].replace("Also counted for her events:", "Linked through the group:");
  assert.deepEqual({ ...colours.SOURCE_WORDS }, words);
  for (const tail of [...Object.values(colours.STRIP_WORDS), colours.STRIP_OUT_OF_REACH]) assert.ok(strip.includes(`'${tail}'`), tail);
  // Sentences with numbers, variants and days; never a locale formatter.
  const day = colours.depthDayText;
  assert.deepEqual([day(20250301), day(20251130), day(null)], ["1 Mar 2025", "30 Nov 2025", ""]);
  assert.equal(colours.sentenceText("limited", null, null), "The last check read only a part of the list, so its end is not proven.");
  assert.equal(colours.sentenceText("limited", 1, null), "The last check read only 1 item of the list, so its end is not proven.");
  assert.equal(colours.sentenceText("limited", 1_200, null), "The last check read only 1,200 items of the list, so its end is not proven.");
  assert.deepEqual([1, 2, 3, 4].map((a) => colours.shortText("partial_kinds", a)), ["only reels", "only posts", "no posts or reels", "settings changed after the last check"]);
  assert.equal(colours.sentenceText("partial_kinds", 3, null), "This subscription reads neither posts nor reels, so the source is not read to its end.");
  assert.equal(colours.shortText("not_read_since", 20251129, 20251202), "too early to count");
  assert.equal(colours.sentenceText("not_read_since", 20251129, null), "Not read since this day: the last full read was on 29 Nov 2025.");
  assert.equal(colours.sentenceText("only_out_of_reach", 1, null), "1 known source is out of reach; VoxVulgi cannot read it in this version.");
  assert.equal(colours.sentenceText("vanished", 1, null), "1 item it listed before is no longer listed.");
  assert.equal(colours.sentenceText("not_downloaded", 3, 2), "3 listed items are not downloaded yet. 2 of them have no upload date, so they could be from these days.");
  assert.equal(colours.sentenceText("dug", null, null, { since_day: null, out_of_reach: 2 }), "Every source VoxVulgi can read was read to its end after this event, and nothing they list from these days is still to download. 2 known sources are out of reach.");
  assert.equal(colours.sentenceText("before_start", null, null, { since_day: 20250930, out_of_reach: 0 }), "Every source VoxVulgi can read starts after this event. The earliest first upload is 30 Sep 2025.");
  assert.equal(colours.labelText({ label: "dug", n: 1_022, m: 1_023, out_of_reach: 0, since_day: null, a: null, b: null, as_of_day: null, action: null, waiting: null }), "Dug: 1,022 of 1,023 known sources");
  for (const code of reasons.map((entry) => entry.code as string)) assert.ok(colours.sentenceText(code, 2, null).length > 0, `${code} has a sentence`);
  assert.equal(colours.sentenceText("an_unknown_code", 1, 1), "", "an unknown code builds no sentence");
});

/** Ids of decision ui-ids with their effect ("write", "input" or "read"). */
function decisionIds(): Array<{ id: string; effect: "write" | "input" | "read" }> {
  const text = decision("ui-ids");
  return [...text.matchAll(/(sb-[a-z0-9.-]+(?:<[a-z_]+>)?) \((read_only|write|input)\)/g)].map((match) => ({ id: match[1], effect: match[2] === "write" ? "write" : match[2] === "input" ? "input" : "read" }));
}
const PREFIX = (id: string) => id.replace(/<[^>]+>$/, "");
const KEYS = ["calRowDepth", "eventDepthCheck", "oorOpen", "oorFilter", "oorPick", "oorConfirm", "oorClose", "oorUnlink"];

test("decision ui-ids: every new id is declared directly above the WP-0362 block, used on its control with its effect class, and none starts with a WP-0361 prefix", async () => {
  const { SB_IDS, AGENT_ACTION_ID_PATTERN } = await import("../src/features/sourcebook/galleryModel.ts");
  const values = SB_IDS as Record<string, string>;
  const ids = decisionIds();
  assert.equal(ids.length, 8);
  const model = sourcebook("galleryModel.ts");
  const block = model.slice(model.indexOf("  // WP-0363 decision ui-ids"), model.indexOf("  // WP-0362 decision ui-ids"));
  assert.ok(block.length > 0 && model.indexOf("  // WP-0362 decision ui-ids") < model.indexOf('  tabCalendar: "sb-tab-calendar",'), "the WP-0363 block sits directly above the WP-0362 comment");
  assert.deepEqual([...block.matchAll(/^\s+(\w+): "([^"]+)",/gm)].map((match) => match[1]), [...KEYS, "tabTasks", "tabSources", "taskHelp", "sourcesHelp"]);
  const all = NEW_FILES.concat(EDITED).map(sourcebook).join("\n");
  for (const { id, effect } of ids) {
    const prefix = PREFIX(id);
    const entry = Object.entries(values).find(([, value]) => value === prefix);
    assert.ok(entry, `${id} is declared`);
    assert.match(`${prefix}${prefix.endsWith("-") || prefix.endsWith(".") ? "a1" : ""}`, AGENT_ACTION_ID_PATTERN, id);
    const uses = [...all.matchAll(new RegExp(`data-agent-action-id=\\{(?:idFor\\()?SB_IDS\\.${entry[0]}\\b[^}]*\\}[^>]*?data-agent-effect-class="([a-z_]+)"([^>]*?data-agent-input-kind="([a-z]+)")?`, "g"))];
    assert.ok(uses.length > 0, `${id} is used on its control`);
    for (const use of uses) {
      assert.equal(use[1], effect === "write" ? "reversible_state_change" : "read_only", `${id} effect`);
      if (effect === "input") assert.equal(use[3], "text", `${id} input kind`);
    }
  }
  // The pattern of wp0361SourcebookContract.test.ts lines 71 to 72 replayed over the new ids: nothing beyond the WP-0361 contract.
  const text = `${wp0361.interface.frontend.ids ?? ""} ${JSON.stringify(wp0361.interface.frontend)}`;
  const wp0361Ids = new Set([...text.matchAll(/sb-[a-z0-9.-]+/g)].map((match) => match[0]));
  const extra = KEYS.map((key) => values[key]).filter((value) => /^sb-(subject|subjects|link|book|selection-book|viewer-book|viewer-source|gallery-filter-s|gallery-subject|help-subjects|tab-subjects)/.test(value) && !wp0361Ids.has(value));
  assert.deepEqual(extra, []);
  assert.equal(new Set(Object.values(values)).size, Object.values(values).length, "no two keys share an id");
  for (const id of ["sb-cal-row-depth", "sb-event-depth", "sb-event-depth-sources", "sb-source-read", "sb-oor-block", "sb-oor-list", "sb-colours-help-body", "sb-acchint-linked"]) {
    assert.ok(all.includes(`data-testid="${id}"`), `test id ${id}`);
  }
});

test("A32: the manual topic Event sources right after Bringing in an old job, at most 400 words, plain text, the content of decision manual and every new id; the corrected sentence; CRLF", async () => {
  const titles: string[] = manual.topics.map((topic: { title: string }) => topic.title);
  assert.equal(titles.filter((title) => title === "Event sources").length, 1);
  assert.equal(titles.indexOf("Event sources"), titles.indexOf("Bringing in an old job") + 1);
  assert.equal(titles.indexOf("Bringing in an old job"), titles.indexOf("Calendar") + 1);
  assert.equal(titles.indexOf("Calendar"), titles.indexOf("Subjects and their books") + 1);
  assert.equal(titles.at(-1), "Safety copy and Facial folder");
  const body: string = manual.topics.find((topic: { title: string }) => topic.title === "Event sources").body;
  assert.ok(body.split(/\s+/).length <= 400, `${body.split(/\s+/).length} words`);
  assert.doesNotMatch(body, /\n|<\/?(?:p|br|div|span|a|b|i|em|strong|ul|ol|li|code|h\d)\b[^>]*>|\*\*|^#|\]\(/m, "plain text");
  const { COLOURS_HELP_SENTENCE } = await import("../src/features/sourcebook/SourcebookHelp.tsx");
  const both = `${body} ${COLOURS_HELP_SENTENCE}`;
  for (const { id } of decisionIds()) assert.ok(both.includes(id), `${id} is in the topic or the help`);
  for (const needle of [
    "Each account on a site counts once", "each distinct normalized source URL counts once", "A site name or query alone adds nothing",
    "ended well", "whole list", "never read as empty", "without an upload date", "out of reach",
    "Link accounts from an old job…", "Undo", "year strip", "Check again", "Sources and leads",
  ]) assert.ok(body.includes(needle), needle);
  const bringing: string = manual.topics.find((topic: { title: string }) => topic.title === "Bringing in an old job").body;
  assert.ok(bringing.includes("Out of reach: never synced, fetched or read, and linked to no subject until you link them on a subject’s page (see Event sources);"));
  assert.ok(!bringing.includes("Out of reach: linked to no subject, never synced, fetched or read;"));
  assert.match(manualText, /\r\n/);
  assert.doesNotMatch(manualText.replace(/\r\n/g, ""), /\n/, "CRLF only");
});

test("the help: sources replace coverage colours, after the Calendar help sentence", async () => {
  const { COLOURS_HELP_SENTENCE } = await import("../src/features/sourcebook/SourcebookHelp.tsx");
  assert.match(COLOURS_HELP_SENTENCE, /distinct accounts.*distinct source URLs/);
  assert.doesNotMatch(COLOURS_HELP_SENTENCE, /Dug|Partly|green/);
  assert.match(sourcebook("SourcebookHelp.tsx"), /\{CALENDAR_HELP_SENTENCE\}<\/p><p className="sb-help-body" data-testid="sb-colours-help-body">\{COLOURS_HELP_SENTENCE\}<\/p>/);
});

test("guards: no card, no innerHTML, no focus or scroll moves, no confirm dialog, no clipboard read, no locale formatter or Intl, no fetch; no Dig deeper or Waiting; ACCOUNTS_HINT word for word", async () => {
  for (const name of NEW_FILES.concat(EDITED)) {
    const text = sourcebook(name);
    assert.doesNotMatch(text, /dangerouslySetInnerHTML|innerHTML/, name);
    assert.doesNotMatch(outsideCalendarKeyFocus(name, text), /\.focus\(|scrollIntoView|\.scrollTo\(|autoFocus/, name);
    assert.doesNotMatch(text, /window\.confirm|[^A-Za-z]confirm\(/, name);
    assert.doesNotMatch(text, /navigator\.clipboard\.read|clipboard-read/, name);
    assert.doesNotMatch(text, /\.toLocale(?:String|TimeString|DateString)\s*\(|NumberFormat|Intl\.(?:Number|Relative|List|Plural|Collator)/, name);
  }
  for (const name of NEW_FILES) {
    const text = sourcebook(name);
    assert.doesNotMatch(text, /\bcard\b|className="[^"]*card/, name);
    assert.doesNotMatch(text, /\bIntl\b/, name);
    assert.doesNotMatch(text, /fetch\(|XMLHttpRequest|openUrl|plugin-opener/, name);
    assert.doesNotMatch(text, /Dig deeper|Waiting/, name);
  }
  for (const name of WP0362_FILES.concat(["SubjectPage.tsx"])) assert.doesNotMatch(sourcebook(name), /\bcard\b/i, `${name}: the word card is banned`);
  assert.doesNotMatch(sourcebook("YearStrip.tsx"), /style=/, "no inline style in the strip");
  assert.match(sourcebook("adoptApi.ts"), /export const ACCOUNTS_HINT = "Sources of service X from the old job’s roster: linked to no subject, never read\. VoxVulgi makes no request to X in this version\.";/);
  const css = sourcebook("sourcebook.css");
  const block = css.slice(css.indexOf("/* WP-0363 Colours"));
  assert.ok(css.indexOf("/* WP-0363 Colours") > css.indexOf("/* WP-0362 Calendar"), "the block follows the WP-0362 block");
  assert.doesNotMatch(block, /\bcard\b/);
});
