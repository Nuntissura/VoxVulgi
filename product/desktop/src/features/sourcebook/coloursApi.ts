import { groupDigits } from "./galleryModel";
import { RUN_POLL_MS, newOperationId, pollRun, sourcebookInvoke, sourcebookRequestId, type RunPoll } from "./sourcebookApi";
import { dayText, type SyncAnswer } from "./calendarApi";
import { serviceWord } from "./subjectCatalog";

/*
 * WP-0363 interface.commands (VV-0363-TD-028 to TD-034; decisions interface-answers, reasons): the answers of the new reads and
 * the colour fields of the changed calendar answers, their wrappers, and the one table of interface.labels, interface.reasons
 * and interface.source_words the window builds every colour sentence from. The backend sends codes and integers only. Every
 * field these types declare is a field of interface.commands (tests/wp0363Contract.test.ts). calendarApi.ts keeps its own types
 * (three annotations changed), so the new fields are read through these.
 */

export type DepthColour = "green" | "amber" | "grey";
export type DepthLabel = "no_source" | "before_start" | "not_started" | "partly" | "dug";
/** The depth object of a page row, event.get and sourcebook.depth.event; action and waiting stay null (packet 12). */
export type Depth = {
  label: DepthLabel; n: number; m: number; out_of_reach: number; since_day: number | null; a: number | null; b: number | null; as_of_day: number | null;
  action: null; waiting: null;
};
/** sourcebook.calendar.page rows and event.get: the colour fields (null for an upcoming event, one without a cell or a stale one). */
export type RowDepthFields = { colour: DepthColour | null; colour_reason: string | null; depth: Depth | null };
/** sourcebook.calendar.strip months. */
export type StripMonthDepth = { colour: DepthColour | null; out_of_reach: boolean };
/** sourcebook.calendar.page: the colour run that is running or waiting. */
export type PageDepth = { depth_run_id: string | null };
/** sourcebook.depth.event: one known source of the event. */
export type SourceCellAnswer = {
  source_key: string; service: string; label: string; profile_link: string; group: "reachable" | "out_of_reach"; state: "covered" | "starts_after" | "open" | null;
  reason: string; a: number | null; b: number | null; via_group: boolean;
};
export type EventDepthAnswer = {
  event_id: string; upcoming: boolean; colour: DepthColour | null; colour_reason: string | null; depth: Depth | null; as_of_ms: number | null;
  sources: SourceCellAnswer[]; more_sources: number; run_id: string | null;
};
/** sourcebook.depth.sources: a source's walk (the clean walk, else the last one). */
export type SourceWalk = {
  end: "true_end" | "reached_known" | "cut_off" | "blocked" | "empty_unconfirmed"; qualifies: boolean; reason: string; a: number | null; b: number | null;
  read_day: number | null; start_day: number | null; start_proven: boolean; later_reason: string | null; later_a: number | null; listed: number; downloaded: number;
  missing_dated: number; missing_undated: number; missing_unseen: number; undated: number; vanished: number; operator_deleted: number; stories: number;
  subscriptions: number; measured_at_ms: number;
};
export type SourceDepth = {
  source_key: string; service: string; label: string; profile_link: string; group: "reachable" | "out_of_reach"; via: "own" | "group"; group_subject_id: string | null;
  found: boolean; walk: SourceWalk | null;
};
export type SourceDepthsAnswer = {
  subject_id: string; sources: SourceDepth[]; counts: { reachable: number; out_of_reach: number; read_to_end: number }; run_id: string | null; elapsed_ms: number;
};
export type OutOfReachSource = { source_key: string; service: string; profile_link: string; label: string; linked: boolean; linked_to: number };
export type OutOfReachAnswer = { sources: OutOfReachSource[]; total: number; linked_total: number; elapsed_ms: number };
/** sourcebook.depth.check: at most one of them; neither measures every active subject. */
export type DepthCheckInput = { subject_id?: string; event_id?: string };
/** The colour run's report (sourcebook.run.status result). */
export type ColourReport = {
  passes: number; subjects: number; sources: number; subscriptions: number; members_read: number; receipts_read: number; events: number; cells_written: number;
  cells_unchanged: number; walks_written: number; green: number; amber: number; grey: number; chunks: number; busy_waits: number; max_hold_ms: number;
  store_requests: number; evidence_ms: number; read_ms: number; elapsed_ms: number; put_back: number; cancelled: boolean;
};

const read = <T>(command: string, input: unknown, view: string) => sourcebookInvoke<T>(command, input, { requestId: sourcebookRequestId(command, view) });
export const readEventDepth = (eventId: string, today?: number) =>
  read<EventDepthAnswer>("sourcebook.depth.event", today === undefined ? { event_id: eventId } : { event_id: eventId, today }, "calendar");
export const readSourceDepths = (subjectId: string) => read<SourceDepthsAnswer>("sourcebook.depth.sources", { subject_id: subjectId }, "subjects");
export const readOutOfReach = (subjectId: string | null, query: string | null, view = "subjects") =>
  read<OutOfReachAnswer>("sourcebook.depth.out_of_reach", { subject_id: subjectId, query }, view);
/** A write that starts (or joins) the colour run: one new operation id, no BUSY retry (as every run start). */
export const startDepthCheck = (input: DepthCheckInput, view = "calendar") =>
  sourcebookInvoke<SyncAnswer>("sourcebook.depth.check", input, { operationId: newOperationId(), requestId: sourcebookRequestId("sourcebook.depth.check", view) });
/** Follows a colour run with the existing run polling until it ends; `finished` is the last status (null when stopped). */
export const followColourRun = (runId: string, intervalMs = RUN_POLL_MS, view = "calendar"): RunPoll<ColourReport> =>
  pollRun<ColourReport>(runId, { onUpdate: () => undefined }, { intervalMs, view });

/* Words (interface.labels, interface.reasons, interface.reason_notes, interface.source_words), word for word. */

export const LABELS: Record<DepthLabel, string> = {
  no_source: "No source VoxVulgi can read yet",
  before_start: "Before her archives start ({day})",
  not_started: "Not started",
  partly: "Partly",
  dug: "Dug: {n} of {m} known sources",
};
/** The glyph of each label (interface.glyphs.shapes): span.sb-dg.sb-dg-<glyph>. */
export const GLYPHS: Record<DepthLabel, string> = { dug: "dug", partly: "partly", not_started: "notstarted", no_source: "nosource", before_start: "before" };

export type ReasonEntry = {
  code: string; short: string; sentence: string; one?: string; without_a?: string;
  by_a?: Record<string, { short: string; sentence: string }>; with_b?: { short: string; sentence: string };
};
/** The 21 codes in the order of voxvulgi_annotations::depth::REASONS. */
export const REASONS: readonly ReasonEntry[] = [
  { code: "no_subject", short: "", sentence: "This event has no subject, so no source is known for it." },
  { code: "no_source", short: "", sentence: "No source is linked to this event's subjects yet. Link a subscription on a subject's page." },
  { code: "only_out_of_reach", short: "", sentence: "{a} known sources are out of reach; VoxVulgi cannot read them in this version.", one: "1 known source is out of reach; VoxVulgi cannot read it in this version." },
  { code: "before_start", short: "", sentence: "Every source VoxVulgi can read starts after this event. The earliest first upload is {day}." },
  { code: "dug", short: "", sentence: "Every source VoxVulgi can read was read to its end after this event, and nothing they list from these days is still to download." },
  { code: "several", short: "{a} sources not finished", sentence: "{a} sources are not finished for this event; the list says why." },
  { code: "never_checked", short: "never checked", sentence: "Your archiver has not finished a check of this source yet." },
  { code: "failed", short: "last check failed", sentence: "The last check failed on {a:day}. VoxVulgi waits for a check that ends well." },
  {
    code: "limited", short: "last check was limited", sentence: "The last check read only {a} items of the list, so its end is not proven.",
    one: "The last check read only 1 item of the list, so its end is not proven.", without_a: "The last check read only a part of the list, so its end is not proven.",
  },
  { code: "not_measured", short: "last check not measured", sentence: "The last check could not be measured; VoxVulgi will try again with the next check." },
  { code: "empty_listing", short: "last check listed nothing", sentence: "The last check listed nothing; an empty list is not taken as proof." },
  { code: "vanished", short: "{a} no longer listed", sentence: "{a} items it listed before are no longer listed.", one: "1 item it listed before is no longer listed." },
  { code: "image_pages", short: "page limit", sentence: "An Image Archive source reads a set number of pages, so its end is not proven." },
  {
    code: "partial_kinds", short: "only reels", sentence: "This subscription reads only reels, so the source is not read to its end.",
    by_a: {
      1: { short: "only reels", sentence: "This subscription reads only reels, so the source is not read to its end." },
      2: { short: "only posts", sentence: "This subscription reads only posts, so the source is not read to its end." },
      3: { short: "no posts or reels", sentence: "This subscription reads neither posts nor reels, so the source is not read to its end." },
      4: { short: "settings changed after the last check", sentence: "The subscription's settings changed after its last check, so the source counts as read to its end only after the next check." },
    },
  },
  { code: "subscription_gone", short: "subscription not found", sentence: "Not found in your subscriptions." },
  {
    code: "not_read_since", short: "not read since this day", sentence: "Not read since this day: the last full read was on {a:day}.",
    with_b: { short: "too early to count", sentence: "Read on {a:day}; uploads for these days can still appear until {b:day}, so it counts after a full read later than that." },
  },
  { code: "not_downloaded", short: "{a} not downloaded yet", sentence: "{a} listed items are not downloaded yet.", one: "1 listed item is not downloaded yet." },
  { code: "read_past", short: "", sentence: "Read to its end on {a:day}; nothing it lists from these days is still to download." },
  { code: "read_past_then_failed", short: "", sentence: "Read to its end on {a:day}; a later check failed on {b:day}." },
  { code: "starts_later", short: "", sentence: "Its first upload is {a:day}, after this event." },
  { code: "out_of_reach", short: "", sentence: "Out of reach: VoxVulgi cannot read this in this version. It never makes anything green." },
];
const REASON_BY_CODE = new Map(REASONS.map((entry) => [entry.code, entry]));
/** Tails added after a sentence (interface.reason_notes): `many` with the count, `one` at 1. */
export const TAILS: Record<"not_downloaded" | "read_past" | "dug", { many: string; one: string }> = {
  not_downloaded: { many: " {b} of them have no upload date, so they could be from these days.", one: " 1 of them has no upload date, so it could be from these days." },
  read_past: { many: " {b} of its items have no upload date.", one: " 1 of its items has no upload date." },
  dug: { many: " {out_of_reach} known sources are out of reach.", one: " 1 known source is out of reach." },
};

export const SOURCE_WORDS = {
  state_covered: "Read past this day",
  state_starts_after: "Starts after this event",
  state_open: "Not finished",
  state_open_short: "Not finished: {short}",
  state_out_of_reach: "Out of reach",
  section_title: "How far VoxVulgi dug",
  as_of: "as of {day and time}",
  check_again: "Check again",
  upcoming: "Coming up: nothing to dig yet.",
  not_measured_yet: "Not measured yet.",
  more_sources: "and {n} more sources",
  more_sources_one: "and 1 more source",
  safe_mode: "Calendar changes need normal mode.",
  read_to_end: "Read to its end · last full read {day}",
  read_tail_start: " · first upload {day}",
  read_tail_undated: " · {n} without upload date",
  read_tail_later: " · a later check did not count: {short of later_reason}",
  not_read_to_end: "Not read to its end. {sentence of the reason}",
  oor_line: "Out of reach: {n} (known, but VoxVulgi cannot read them in this version)",
  oor_line_one: "Out of reach: 1 (known, but VoxVulgi cannot read it in this version)",
  oor_hint: "They count in “N of M known sources” and never make anything green.",
  oor_open: "Link accounts from an old job…",
  oor_title: "Accounts from your old jobs",
  oor_filter: "Filter accounts",
  oor_confirm: "Link {n}",
  oor_close: "Close",
  oor_empty: "No accounts yet. Bringing in an old job lists the accounts it named.",
  oor_already: "Linked already",
  oor_linked: "Linked {n} accounts as out of reach.",
  oor_linked_one: "Linked 1 account as out of reach.",
  oor_undo_busy: "The books are still being updated; press Undo again in a moment.",
  oor_unlink: "Unlink",
  oor_refused: "Only accounts named in a brought-in old job can be linked as out of reach.",
  accounts_linked_hint: "Sources of service X from the old job’s roster: never read; VoxVulgi makes no request to X in this version. {n} are linked to a subject and count in “N of M known sources”.",
  accounts_linked_hint_one: "Sources of service X from the old job’s roster: never read; VoxVulgi makes no request to X in this version. 1 is linked to a subject and counts in “N of M known sources”.",
  group_line: "Also counted for her events: {n} sources of {group names}.",
  group_line_one: "Also counted for her events: 1 source of {group names}.",
} as const;
/** The year strip's month name tails (interface.source_words.strip_words). */
export const STRIP_WORDS: Record<DepthColour, string> = { green: ", Dug", amber: ", Partly", grey: ", Not started, before her archives start or no source VoxVulgi can read yet" };
export const STRIP_OUT_OF_REACH = ", something out of reach";

/** "1 Mar 2025" of a YYYYMMDD day, without a locale formatter; "" for a missing day. */
export const depthDayText = (day: number | null | undefined) => (typeof day === "number" ? dayText(day, { weekday: false }) : "");

function fill(text: string, values: { a?: number | null; b?: number | null; day?: number | null; n?: number; m?: number; out_of_reach?: number }): string {
  return text
    .replace("{a:day}", depthDayText(values.a))
    .replace("{b:day}", depthDayText(values.b))
    .replace("{day}", depthDayText(values.day))
    .replace("{a}", groupDigits(values.a))
    .replace("{b}", groupDigits(values.b))
    .replace("{n}", groupDigits(values.n))
    .replace("{m}", groupDigits(values.m))
    .replace("{out_of_reach}", groupDigits(values.out_of_reach));
}

/** The visible words of a mark: "Dug: 22 of 23 known sources", "Before her archives start (30 Sep 2025)". */
export const labelText = (depth: Depth) => fill(LABELS[depth.label] ?? "", { n: depth.n, m: depth.m, day: depth.since_day });

/** The full sentence of a reason code with its numbers, its variant and its tail; "" for a code the table does not know. */
export function sentenceText(code: string | null | undefined, a: number | null, b: number | null, depth: Pick<Depth, "since_day" | "out_of_reach"> | null = null): string {
  const entry = code ? REASON_BY_CODE.get(code) : undefined;
  if (!entry) return "";
  let text = entry.sentence;
  if (entry.by_a) text = entry.by_a[String(a)]?.sentence ?? entry.sentence;
  else if (entry.with_b && b !== null) text = entry.with_b.sentence;
  else if (entry.without_a && a === null) text = entry.without_a;
  else if (entry.one && a === 1) text = entry.one;
  let tail = "";
  const tails = TAILS[entry.code as keyof typeof TAILS];
  if ((entry.code === "not_downloaded" || entry.code === "read_past") && b !== null && b > 0) tail = b === 1 ? tails.one : tails.many;
  const outOfReach = depth?.out_of_reach ?? 0;
  if (entry.code === "dug" && outOfReach > 0) tail = outOfReach === 1 ? tails.one : tails.many;
  return fill(text + tail, { a, b, day: depth?.since_day ?? null, out_of_reach: outOfReach });
}

/** The short form of a reason ("last check failed", "2 sources not finished", "too early to count"); "" when it has none. */
export function shortText(code: string | null | undefined, a: number | null, b: number | null = null): string {
  const entry = code ? REASON_BY_CODE.get(code) : undefined;
  if (!entry) return "";
  if (entry.by_a) return entry.by_a[String(a)]?.short ?? entry.short;
  if (entry.with_b && b !== null) return entry.with_b.short;
  return fill(entry.short, { a, b });
}

/** A mark's title and accessible name: "{label}. {sentence}" and " As of {day}." when known; it begins with the visible words. */
export function markTitle(depth: Depth, reason: string | null): string {
  const sentence = sentenceText(reason, depth.a, depth.b, depth);
  return `${labelText(depth)}.${sentence ? ` ${sentence}` : ""}${depth.as_of_day ? ` As of ${depthDayText(depth.as_of_day)}.` : ""}`;
}

/** The State words of a source on the event page. */
export function sourceStateText(source: Pick<SourceCellAnswer, "group" | "state" | "reason" | "a" | "b">): string {
  if (source.group === "out_of_reach") return SOURCE_WORDS.state_out_of_reach;
  if (source.state === "covered") return SOURCE_WORDS.state_covered;
  if (source.state === "starts_after") return SOURCE_WORDS.state_starts_after;
  const short = shortText(source.reason, source.a, source.b);
  return short ? SOURCE_WORDS.state_open_short.replace("{short}", short) : SOURCE_WORDS.state_open;
}

/** A readable source's line under "Linked" on the subject page. */
export function readLineText(walk: SourceWalk | null): string {
  if (!walk) return SOURCE_WORDS.not_measured_yet;
  if (!walk.qualifies) return SOURCE_WORDS.not_read_to_end.replace("{sentence of the reason}", sentenceText(walk.reason, walk.a, walk.b));
  let text = SOURCE_WORDS.read_to_end.replace("{day}", depthDayText(walk.read_day));
  if (walk.start_proven && walk.start_day) text += SOURCE_WORDS.read_tail_start.replace("{day}", depthDayText(walk.start_day));
  if (walk.undated > 0) text += SOURCE_WORDS.read_tail_undated.replace("{n}", groupDigits(walk.undated));
  const later = walk.later_reason ? shortText(walk.later_reason, walk.later_a) : "";
  if (later) text += SOURCE_WORDS.read_tail_later.replace("{short of later_reason}", later);
  return text;
}

/** The month name's tail on the year strip; "" for a month without a colour (it keeps today's name). */
export function monthDepthWords(month: Partial<StripMonthDepth> | undefined): string {
  if (!month?.colour || !STRIP_WORDS[month.colour]) return "";
  return `${STRIP_WORDS[month.colour]}${month.out_of_reach ? STRIP_OUT_OF_REACH : ""}`;
}

export const asOfText = (dayAndTime: string) => SOURCE_WORDS.as_of.replace("{day and time}", dayAndTime);
export const moreSourcesText = (n: number) => (n === 1 ? SOURCE_WORDS.more_sources_one : SOURCE_WORDS.more_sources.replace("{n}", groupDigits(n)));
export const outOfReachLine = (n: number) => (n === 1 ? SOURCE_WORDS.oor_line_one : SOURCE_WORDS.oor_line.replace("{n}", groupDigits(n)));
export const linkedOutOfReachText = (n: number) => (n === 1 ? SOURCE_WORDS.oor_linked_one : SOURCE_WORDS.oor_linked.replace("{n}", groupDigits(n)));
export const linkPicksText = (n: number) => SOURCE_WORDS.oor_confirm.replace("{n}", groupDigits(n));
export const groupLineText = (n: number, groups: string) => (n === 1 ? SOURCE_WORDS.group_line_one : SOURCE_WORDS.group_line.replace("{n}", groupDigits(n))).replace("{group names}", groups);

/** The services VoxVulgi reads (VV-0361-POLICY-009); any other service is out of reach in this version. */
export const READABLE_SERVICES = ["youtube", "instagram", "tiktok", "image"] as const;
/** Out of reach when the depth read says so, or when the service is none VoxVulgi reads (right also when that read fails). */
export const isOutOfReach = (source: { service: string }, group?: SourceDepth["group"] | null) =>
  group === "out_of_reach" || !(READABLE_SERVICES as readonly string[]).includes(source.service);
/** "YouTube", "Instagram", "X". */
export const depthServiceWord = (service: string) => (service === "x" ? "X" : serviceWord(service));
/** An out-of-reach account's handle: its label, else its profile link without the service prefix ("x:@fansite_a" -> "@fansite_a"). */
export const handleOf = (source: { label: string; profile_link: string; service: string }) =>
  source.label.trim() || (source.profile_link.startsWith(`${source.service}:`) ? source.profile_link.slice(source.service.length + 1) : source.profile_link);
