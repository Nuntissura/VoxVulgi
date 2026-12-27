import { groupDigits, type GalleryItem } from "./galleryModel";
import {
  RUN_POLL_MS,
  SourcebookError,
  newOperationId,
  pollRun,
  runErrorCode,
  runErrorText,
  sourcebookInvoke,
  sourcebookRequestId,
  sourcebookWrite,
  type RunProgress,
  type RunStarted,
  type RunStatus,
  type SourcebookErrorCode,
} from "./sourcebookApi";

/*
 * WP-0362 interface.commands (VV-0362-TD-012 to TD-046): every calendar command with its exact input and answer. Every field
 * these types declare is a field of interface.commands, or of interface.kernel for When and DayBounds (tests/
 * wp0362Contract.test.ts checks each one against the contract; MT-04's host test checks the answers carry them).
 */

/** voxvulgi_kernel::when (interface.kernel): the notes vault's time shape. */
export type Precision = "year" | "month" | "date" | "minute" | "second" | "approximate" | "range" | "not-published";
export type When = { value: string; precision: Precision; timezone: string | null; basis: string | null; confidence: string | null };
export type WhenPair = { start: When; end: When | null };
export type DayBounds = { earliest: number; latest: number };

export type ConfirmState = "confirmed" | "unconfirmed";
export type EventOrigin = "quick" | "job" | "vault" | "agent";
export type EventSubject = { subject_id: string; name: string; listed: boolean };
export type EventTile = { item_id: string; kind: string; duration_ms: number | null };
/** sourcebook.calendar.page rows (EventRowAnswer). colour and colour_reason stay null until packet 7 (WP-0363). */
export type EventRowAnswer = {
  source_count?: number;
  can_confirm?: boolean; timeline_state?: "planned" | "proposed" | "verified" | null;
  career_phase?: string | null; evidence_url?: string | null; published_on?: string | null;
  event_id: string; name: string; other_names: string[]; kind: string; day_text: string; earliest_day: number; latest_day: number; precision: Precision;
  start_ms: number | null; offset_min: number | null; zone: string | null; venue: string | null; city: string | null; confirm_state: ConfirmState; origin: EventOrigin;
  label_basis: string | null; folded: boolean; vault_status: string | null; status_word: string | null; passed_unproven: boolean; subjects: EventSubject[];
  pictures: number; videos: number; hidden: number; by_date: number; by_date_named: number; placed_by_you: number; tiles: EventTile[]; attachments: number;
  upcoming: boolean; colour: "green" | "amber" | "grey" | null; colour_reason: string | null; rev: number;
};
export type PageCursor = { phase: "coming" | "past"; sort_day: number; event_id: string };
export type CalendarPageInput = { subject_id: string | null; show_all: boolean; today: number; cursor?: PageCursor | null; around_day?: number; limit?: number };
export type HeldBack = { unconfirmed_job: number; from_notes: number; folded_clusters: number; no_pictures: number };
export type ImportLine = { import_id: string; label: string; events: number; unconfirmed: number; authority_unconfirmed: number; state: string };
export type NotesBrief = { folder_set: boolean; state: string; changed: boolean };
export type CalendarPageAnswer = { rows: EventRowAnswer[]; next: PageCursor | null; held_back: HeldBack; imports: ImportLine[]; notes: NotesBrief; plan: string; elapsed_ms: number };

export type StripMonth = { month: number; events: number; pictures: number; size: number; upcoming: boolean; colour: "green" | "amber" | "grey" | null };
export type StripYear = { year: number; months: StripMonth[] };
export type StripAnswer = { years: StripYear[]; more_years: boolean };

export type RawRows = { source_label: string; rows: string[]; truncated: boolean };
export type EventAttachment = { attachment_id: string; kind: "link" | "picture"; link: string | null; scrape_id: string | null; type: string | null; size: number | null; state: string; added_at_ms: number };
/** sourcebook.calendar.event.get: the row answer plus these; `attachments` is the list here, the count on a page row. */
export type EventGetAnswer = Omit<EventRowAnswer, "attachments"> & {
  when: WhenPair; raw: RawRows; attachments: EventAttachment[]; editable: boolean; import_id: string | null; merged_into: string | null; state: string; field_edited_by_operator: boolean;
};

export type TokenRole = "who" | "date" | "time" | "zone" | "city" | "venue" | "kind" | "name";
export type ParseToken = { start: number; end: number; role: TokenRole; text: string };
export type ParseWho = { subject_id: string; name: string };
export type ParseWhat = { name: string; kind: string };
export type ParseWhen = { start: When; end: When | null; bounds: DayBounds; start_ms: number | null; offset_min: number | null; zone: string | null; text: string };
export type ParseWhere = { venue: string | null; city: string | null };
export type ParseInput = { line: string; today: number; local_zone: string; local_offset_min: number; subject_id: string | null; dropped_spans: Array<[number, number]> };
export type ParseAnswer = { tokens: ParseToken[]; who: ParseWho[]; what: ParseWhat; when: ParseWhen | null; where: ParseWhere; problems: string[]; can_save: boolean };

export type UnplacedBasis = "uploaded" | "title" | "downloaded";
export type NearestEvent = { event_id: string; name: string; day_text: string; confirm_state: ConfirmState };
export type UnplacedGroup = { day: number; basis: UnplacedBasis; items: number; nearest: NearestEvent[] };
export type UnplacedDaysAnswer = { groups: UnplacedGroup[]; over_limit: boolean };
export type UnplacedPageInput = { subject_id: string; day: number; basis: UnplacedBasis; cursor?: unknown; limit?: number };
/** Rows as sourcebook.gallery.page answers them; `next` is passed back unread. */
export type UnplacedPageAnswer = { rows: GalleryItem[]; next: unknown };
export type NearestAnswer = { days: Record<string, NearestEvent[]> };

export type ImportJob = { label: string; task_id: string; folder_read: string };
export type ImportFile = { name: string; rows: number; unreadable_lines: number; sha256: string };
export type ImportRegistry = { rows: number; authority: number; caption: number; unlabelled: number; day: number; month: number; first_day: number; last_day: number; new: number; unchanged: number; changed: number };
export type ImportIndex = { rows: number; folded_by_date: number; folded_by_label: number; kept_not_events: number };
export type ImportSubject = { subject_id: string | null; name: string | null };
export type ImportSamples = { unreadable: number[]; kept_not_events: string[] };
/** The report of a calendar_import_preview run (sourcebook.run.status `report`: {report: ImportReport}). */
export type ImportReport = {
  report_hash: string; job: ImportJob; files: ImportFile[]; registry: ImportRegistry; index: ImportIndex; subject: ImportSubject; samples: ImportSamples; elapsed_ms: number;
};
export type ImportStartInput = { preview_run_id: string; report_hash: string; subject_id: string | null };
export type ImportStarted = { run_id: string; import_id: string };
export type ImportWritten = { events: number; origins: number; subject_links: number };
export type ImportResult = { written: ImportWritten; unchanged: number; changed_kept_edits: number; chunks: number; max_hold_ms: number };

export type EventDefineInput = {
  event_id: string | null; name: string; other_names: string[]; kind: string; when: WhenPair; local_offset_min?: number; zone: string | null; venue: string | null;
  city: string | null; subject_ids: string[]; expected_rev?: number;
};
export type EventDefineAnswer = { event_id: string; rev: number; created: boolean; sync_run_ids: string[] };
export type EventConfirmInput = { event_ids: string[]; confirmed: boolean } | { import_id: string; label_basis: "authority"; confirmed: boolean };
/** changed and unchanged are null on the import_id path (a run; its report carries changed). */
export type EventConfirmAnswer = { changed: number | null; unchanged: number | null; run_id: string | null; sync_run_ids: string[] };

export type PlacementAction = "place" | "confirm" | "confirm_named" | "reject" | "remove";
export type BatchDay = { batch_id: string; lane: string; day: number };
export type BookDay = { subject_id: string; day: number; basis: UnplacedBasis };
export type PlacementSetInput = { event_id: string; action: PlacementAction; item_ids?: string[]; batch_day?: BatchDay; book_day?: BookDay; confirm_event?: boolean };
export type PlacementSetAnswer = { changed: number; unchanged: number; event_confirmed: boolean; run_id: string | null };
export type SyncAnswer = { run_id: string; joined: boolean };
export type SyncResult = { added: number; withdrawn: number; unchanged: number; items_dated: number; items_undated: number; chunks: number; max_hold_ms: number };

export type UnconfirmedDay = { day: number; event_id: string; name: string; pictures: number };
export type AttachPreview = {
  preview_hash: string; days_one_event: number; pictures_to_place: number; days_unconfirmed_only: UnconfirmedDay[]; days_no_event: number; pictures_no_event: number;
  pictures_no_day: number; already_placed: number;
};
export type AttachResult = { placed: number; unchanged: number; chunks: number; max_hold_ms: number };

export type NotesFile = { size: number; modified_ms: number; lines: number; unreadable: number };
export type NotesUnmatched = { vault_id: string; label: string };
export type NotesStatus = {
  folder: string | null; state: "not_set" | "ok" | "unavailable" | "refused"; reason: string | null; files: { event_log: NotesFile | null; planned_log: NotesFile | null } | null;
  events: number; planned: number; not_dated: number; gone: number; unmatched: NotesUnmatched[]; read_at_ms: number | null;
};
export type NotesRefreshAnswer = { run_id: string | null; unchanged: boolean };
export type NotesMatchAnswer = { changed: boolean; events_updated: number };

export type AttachmentPartAnswer = { received_bytes: number };
export type AttachmentAddInput = { event_id: string; link: string } | { event_id: string; upload_id: string; sha256: string; size: number };
export type AttachmentAddAnswer = { attachment_id: string; kind: "link" | "picture"; scrape_id: string | null; type: string | null; size: number | null; reused_file: boolean };
export type AttachmentSetAnswer = { changed: boolean };
export type AttachmentReadAnswer = { data_base64: string; size: number; type: string; eof: boolean };
export type UndoAnswer = { written: number; skipped_changed_since: number };

/** sourcebook.gallery.page rows gain `sb_event` (VV-0362-TD-034); the answer gains filter_label for an event no longer listed. */
export type GalleryEventMark = { event_id: string; name: string; day_text: string; city: string | null; state: string };
/** sourcebook.item.get gains `events` (at most 4). */
export type ItemEvent = {
  event_id: string; name: string; kind: string; day_text: string; earliest_day: number; time_text: string | null; venue: string | null; city: string | null;
  state: "confirmed" | "by_date" | string; how: string; basis_text: string | null;
};

/* Start values (interface.calendar.constants and VV-0362-POLICY-051). */
export const MAX_LINE_CHARS = 200;
export const MAX_LINK_CHARS = 2_048;
export const MAX_PICTURE_BYTES = 10_485_760;
export const PART_BYTES = 65_536;
export const MAX_PARTS = 160;
export const MAX_ATTACHMENTS = 20;
export const MAX_PLACE_IDS = 2_000;
export const MAX_OTHER_NAMES = 16;
export const PAGE_DEFAULT = 50;
export const PARSE_DELAY_MS = 150;
export const DEFAULT_ZONE = "Asia/Seoul";
export const PICTURE_TYPES = ["image/png", "image/jpeg", "image/webp", "image/gif"] as const;
export const KINDS = [
  "fansign", "music_show", "concert", "festival", "fan_meeting", "airport", "broadcast", "award_show", "live", "release", "social_post", "press", "birthday", "school",
  "sports", "pictures", "brand_event", "other",
] as const;

const VIEW = "calendar";
const read = <T>(command: string, input: unknown, view = VIEW) => sourcebookInvoke<T>(command, input, { requestId: sourcebookRequestId(command, view) });
/** A write that starts a run: one new operation id, which is also the run id (no BUSY retry, as every run start). */
const start = <T = RunStarted>(command: string, input: unknown, view = VIEW) =>
  sourcebookInvoke<T>(command, input, { operationId: newOperationId(), requestId: sourcebookRequestId(command, view) });
const write = <T>(command: string, input: unknown, view = VIEW) => sourcebookWrite<T>(command, input, view);

export const readCalendarPage = (input: CalendarPageInput) => read<CalendarPageAnswer>("sourcebook.calendar.page", input);
export type CalendarGrid = {
  focus: string;
  cells: { day: string | null; tab_stop: boolean; selected: boolean }[];
};
export const readCalendarGrid = (focus: string, selected?: string, key?: string, shift?: boolean, view: RangeView = "year") =>
  read<CalendarGrid>("sourcebook.calendar.grid", { view, focus, selected, key, shift });

export type RangeView = "month" | "year";
export type CalendarRange = {
  focus: string;
  cells: Array<CalendarGrid["cells"][number] & { count: number }>;
  total: number; period_total: number; partial_count: number;
  rows: {
    event_id: string; name: string; kind: string; day_text: string; zone: string | null; time_text: string | null;
    timeline_state: string; published_on: string | null; media_count: number; subject_ids: string[]; group_only: boolean;
  }[];
  next_cursor: string | null;
};
export function readCalendarRange(view: RangeView, focus: string, who: string, selected?: string, cursor?: string) {
  const scope = who === "combined" || who === "unassigned" ? who : "subject";
  return read<CalendarRange>("sourcebook.calendar.grid", {
    view, focus, scope, subject_id: scope === "subject" ? who : undefined, selected, cursor, limit: 25,
  });
}
export const readStrip = (subjectId: string | null, showAll: boolean, today: number) => read<StripAnswer>("sourcebook.calendar.strip", { subject_id: subjectId, show_all: showAll, today });
export const readEvent = (eventId: string) => read<EventGetAnswer>("sourcebook.calendar.event.get", { event_id: eventId });
export const parseLine = (input: ParseInput) => read<ParseAnswer>("sourcebook.calendar.parse", input);
export const readUnplacedDays = (subjectId: string) => read<UnplacedDaysAnswer>("sourcebook.calendar.unplaced.days", { subject_id: subjectId });
export const readUnplacedPage = (input: UnplacedPageInput) => read<UnplacedPageAnswer>("sourcebook.calendar.unplaced.page", input);
export const readNearest = (subjectId: string | null, days: number[], view = VIEW) => read<NearestAnswer>("sourcebook.calendar.nearest", { subject_id: subjectId, days }, view);
/** Check: a read run that writes nothing; it answers {run_id} and its report arrives through sourcebook.run.status. */
export const previewImport = (jobRoot: string, subjectId: string | null) => read<RunStarted>("sourcebook.calendar.import.preview", { job_root: jobRoot, subject_id: subjectId });
export const startImport = (input: ImportStartInput) => start<ImportStarted>("sourcebook.calendar.import.start", input);
export const startImportRetire = (importId: string, active: boolean) => start("sourcebook.calendar.import.retire", { import_id: importId, active });
export const defineEvent = (input: EventDefineInput) => write<EventDefineAnswer>("sourcebook.calendar.event.define", input);
export const confirmEvents = (input: EventConfirmInput) => write<EventConfirmAnswer>("sourcebook.calendar.event.confirm", input);
export const startEventRetire = (eventId: string, intoEventId: string | null) => start("sourcebook.calendar.event.retire", { event_id: eventId, into_event_id: intoEventId });
export const setPlacement = (input: PlacementSetInput, view = VIEW) => write<PlacementSetAnswer>("sourcebook.calendar.placement.set", input, view);
export const startSync = (subjectId: string) => start<SyncAnswer>("sourcebook.calendar.sync", { subject_id: subjectId });
export const previewAttachBatch = (batchId: string, subjectId: string) => read<AttachPreview>("sourcebook.calendar.attach_batch.preview", { batch_id: batchId, subject_id: subjectId }, "brought_in");
export const startAttachBatch = (batchId: string, subjectId: string, previewHash: string) =>
  start("sourcebook.calendar.attach_batch.start", { batch_id: batchId, subject_id: subjectId, preview_hash: previewHash }, "brought_in");
export const readNotesStatus = () => read<NotesStatus>("sourcebook.calendar.notes.status", {});
export const setNotesFolder = (folder: string | null) => write<NotesStatus>("sourcebook.calendar.notes.set", { folder });
export const startNotesRefresh = (force = false) => start<NotesRefreshAnswer>("sourcebook.calendar.notes.refresh", { force });
export const matchNotes = (vaultId: string, subjectId: string | null) => write<NotesMatchAnswer>("sourcebook.calendar.notes.match", { vault_id: vaultId, subject_id: subjectId });
export const putAttachmentPart = (uploadId: string, index: number, total: number, dataBase64: string) =>
  write<AttachmentPartAnswer>("sourcebook.calendar.attachment.part", { upload_id: uploadId, index, total, data_base64: dataBase64 });
export const addAttachment = (input: AttachmentAddInput) => write<AttachmentAddAnswer>("sourcebook.calendar.attachment.add", input);
export const setAttachment = (attachmentId: string, state: "active" | "removed") => write<AttachmentSetAnswer>("sourcebook.calendar.attachment.set", { attachment_id: attachmentId, state });
export const readAttachment = (attachmentId: string, offset: number, length: number) =>
  read<AttachmentReadAnswer>("sourcebook.calendar.attachment.read", { attachment_id: attachmentId, offset, length });
export const undoRun = (runId: string, view = VIEW) => write<UndoAnswer>("sourcebook.calendar.undo", { run_id: runId }, view);

/**
 * Follows a run a calendar command answered with {run_id} (sourcebook.run.status every RUN_POLL_MS) until it ends; a failed or
 * cancelled run throws with the run's own message and code.
 */
export async function awaitRun<R = unknown>(runId: string, onProgress?: (progress: RunProgress | null) => void, intervalMs = RUN_POLL_MS, view = VIEW): Promise<RunStatus<R>> {
  const seen: { error: SourcebookError | null } = { error: null };
  const finished = await pollRun<R>(runId, {
    onUpdate: (status) => { if (status.state === "running") onProgress?.(status.progress); },
    onError: (error) => { seen.error = error; },
  }, { intervalMs, view }).finished;
  if (!finished) throw seen.error ?? new SourcebookError("UNKNOWN", "The run could not be read.");
  if (finished.state === "done") return finished;
  const fallback = finished.state === "cancelled" ? "Stopped; nothing more was saved." : "It did not finish; try again.";
  throw new SourcebookError((runErrorCode(finished.error) ?? (finished.state === "cancelled" ? "CANCELLED" : "UNKNOWN")) as SourcebookErrorCode, runErrorText(finished.error, fallback));
}

/** "Open event" (the viewer): a request the Sourcebook page and the Calendar tab follow; `seq` rises with each request. */
let openRequest: { seq: number; eventId: string | null; media?: boolean } = { seq: 0, eventId: null };
const openListeners = new Set<() => void>();
export function requestOpenEvent(eventId: string, media = false) {
  openRequest = { seq: openRequest.seq + 1, eventId, media };
  for (const listener of [...openListeners]) listener();
}
export const subscribeOpenEvent = (listener: () => void) => { openListeners.add(listener); return () => { openListeners.delete(listener); }; };
export const openEventRequest = () => openRequest;

/** The report of a finished calendar_import_preview run: run.status `report` is {report: ImportReport}; a bare report is taken as well. */
export function importReportOf(result: unknown): ImportReport | null {
  if (!result || typeof result !== "object") return null;
  const nested = (result as { report?: unknown }).report;
  if (nested && typeof nested === "object" && typeof (nested as { report_hash?: unknown }).report_hash === "string") return nested as ImportReport;
  return typeof (result as { report_hash?: unknown }).report_hash === "string" ? result as ImportReport : null;
}

/*
 * The clock (VV-0362-TD-047): the operator's zone and offsets come from the window through Intl and Date, never from a constant,
 * and tests inject their own. Nothing here builds a locale formatter: day and time words are written out (groupDigits rule).
 */
export type CalendarClock = { now: () => number; zone: () => string; offsetAt: (ms: number) => number };
export const systemClock: CalendarClock = {
  now: () => Date.now(),
  zone: () => {
    try {
      return Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";
    } catch {
      return "UTC";
    }
  },
  offsetAt: (ms) => -new Date(ms).getTimezoneOffset(),
};
let currentClock: CalendarClock = systemClock;
export const calendarClock = (): CalendarClock => currentClock;
/** Tests set a fixed clock (null restores the system clock). */
export function setCalendarClock(next: CalendarClock | null) {
  currentClock = next ?? systemClock;
}

/** Zones without daylight saving the backend also knows (VV-0362-TD-007); Seoul is the default zone. */
export const FIXED_OFFSETS: Record<string, number> = {
  "Asia/Seoul": 540, KST: 540, "Asia/Tokyo": 540, JST: 540, "Asia/Taipei": 480, "Asia/Shanghai": 480, "Asia/Bangkok": 420, UTC: 0,
};
const ZONE_WORDS: Record<string, string> = { "Asia/Seoul": "Seoul", KST: "Seoul", "Asia/Tokyo": "Tokyo", JST: "Tokyo", "Asia/Taipei": "Taipei", "Asia/Shanghai": "Shanghai", "Asia/Bangkok": "Bangkok", UTC: "UTC" };
/** "Seoul" for Asia/Seoul; the last part of any other zone name. */
export function zoneWord(zone: string | null | undefined): string {
  const value = (zone ?? "").trim() || DEFAULT_ZONE;
  return ZONE_WORDS[value] ?? (value.split("/").pop() ?? value).replace(/_/g, " ");
}

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const WEEKDAYS = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const pad = (value: number) => String(value).padStart(2, "0");
const parts = (day: number) => ({ year: Math.floor(day / 10_000), month: Math.floor(day / 100) % 100, date: day % 100 });
const utcOf = (day: number) => { const p = parts(day); return Date.UTC(p.year, p.month - 1, p.date); };

/** The YYYYMMDD day of an instant at an offset east of UTC in minutes. */
export function dayOf(ms: number, offsetMin: number): number {
  const date = new Date(ms + offsetMin * 60_000);
  return date.getUTCFullYear() * 10_000 + (date.getUTCMonth() + 1) * 100 + date.getUTCDate();
}
export function addDays(day: number, days: number): number {
  return dayOf(utcOf(day) + days * 86_400_000, 0);
}
export const isRealDay = (day: number) => Number.isInteger(day) && day > 0 && dayOf(utcOf(day), 0) === day;
export const todayOf = (clock: CalendarClock = currentClock) => { const now = clock.now(); return dayOf(now, clock.offsetAt(now)); };
/** "HH:MM" of an instant at an offset. */
export function clockText(ms: number, offsetMin: number): string {
  const date = new Date(ms + offsetMin * 60_000);
  return `${pad(date.getUTCHours())}:${pad(date.getUTCMinutes())}`;
}
/** "Sun 30 Nov 2025"; without the year with `year` false; without the weekday with `weekday` false. */
export function dayText(day: number, options: { weekday?: boolean; year?: boolean } = {}): string {
  if (!isRealDay(day)) return "";
  const p = parts(day);
  const weekday = options.weekday ?? true ? `${WEEKDAYS[new Date(utcOf(day)).getUTCDay()]} ` : "";
  return `${weekday}${p.date} ${MONTHS[p.month - 1]}${options.year ?? true ? ` ${p.year}` : ""}`;
}
/** The year of a YYYYMMDD day. */
export const groupedYear = (day: number) => Math.floor(day / 10_000);
export const monthText = (day: number) => `${MONTHS[parts(day).month - 1]} ${parts(day).year}`;

/** Past pages walk backwards. Leave this month unanchored to include events already under way. */
export function monthAnchor(first: number, today: number): number | undefined {
  if (first > today) return first;
  const { year, month } = parts(first);
  const last = dayOf(Date.UTC(year, month, 0), 0);
  return last < today ? last : undefined;
}
/** "2025-11-30" for a field. */
export const isoDay = (day: number) => (isRealDay(day) ? `${parts(day).year}-${pad(parts(day).month)}-${pad(parts(day).date)}` : "");
/** "2025-11-30", "2025.11.30" or "2025/11/30" as YYYYMMDD; null when it is not a day. */
export function dayFromText(text: string): number | null {
  const match = /^\s*(\d{4})[-./](\d{1,2})[-./](\d{1,2})\s*$/.exec(text);
  if (!match) return null;
  const day = Number(match[1]) * 10_000 + Number(match[2]) * 100 + Number(match[3]);
  return isRealDay(day) ? day : null;
}

/** "Today", "Tomorrow", or the day with its weekday (the year only when it is not this year or the day has passed). */
export function relativeDay(day: number, today: number): string {
  if (day === today) return "Today";
  if (day === addDays(today, 1)) return "Tomorrow";
  return dayText(day, { year: Math.floor(day / 10_000) !== Math.floor(today / 10_000) || day < today });
}
const lowerRelative = (day: number, today: number) => {
  if (day === today) return "today";
  if (day === addDays(today, 1)) return "tomorrow";
  if (day === addDays(today, -1)) return "yesterday";
  return dayText(day, { year: false });
};

/** "14-15 Dec", "14 Dec - 2 Jan", with the year when it is not this year. */
export function spanText(earliest: number, latest: number, today: number): string {
  const a = parts(earliest);
  const b = parts(latest);
  const year = a.year !== Math.floor(today / 10_000) || b.year !== a.year;
  if (a.year === b.year && a.month === b.month) return `${a.date}-${b.date} ${MONTHS[a.month - 1]}${year ? ` ${a.year}` : ""}`;
  return `${dayText(earliest, { weekday: false, year })} - ${dayText(latest, { weekday: false, year })}`;
}

export type WhenLines = { day: string; small: string };
type Timed = Pick<EventRowAnswer, "precision" | "earliest_day" | "latest_day" | "start_ms" | "offset_min" | "zone">;
const hasTime = (row: Pick<Timed, "precision" | "start_ms">) => (row.precision === "minute" || row.precision === "second") && typeof row.start_ms === "number";
const eventOffset = (row: Pick<Timed, "offset_min" | "zone">) => row.offset_min ?? FIXED_OFFSETS[row.zone ?? DEFAULT_ZONE] ?? FIXED_OFFSETS[DEFAULT_ZONE];

/**
 * A row's day column and the line under it (VV-0362-POLICY-006): "Tomorrow" over "Seoul 19:00 (11:00 your time)", "Tomorrow"
 * over "in Seoul, today 23:00 your time" when the days differ, "Dec 2024" over "month", "14-15 Dec" over "Seoul time".
 */
export function whenLines(row: Timed, clock: CalendarClock = currentClock): WhenLines {
  const today = todayOf(clock);
  const word = zoneWord(row.zone);
  if (hasTime(row)) {
    const at = row.start_ms as number;
    const offset = eventOffset(row);
    const local = clock.offsetAt(at);
    const eventDay = dayOf(at, offset);
    const localDay = dayOf(at, local);
    const day = relativeDay(eventDay, today);
    if (offset === local) return { day, small: `${word} ${clockText(at, offset)}` };
    if (eventDay === localDay) return { day, small: `${word} ${clockText(at, offset)} (${clockText(at, local)} your time)` };
    return { day, small: `in ${word}, ${lowerRelative(localDay, today)} ${clockText(at, local)} your time` };
  }
  switch (row.precision) {
    case "year": return { day: String(Math.floor(row.earliest_day / 10_000)), small: "year" };
    case "month": return { day: monthText(row.earliest_day), small: "month" };
    case "range": return { day: spanText(row.earliest_day, row.latest_day, today), small: `${word} time` };
    case "approximate": return { day: `about ${dayText(addDays(row.earliest_day, 3), { year: true })}`, small: `${word} time` };
    default: return { day: relativeDay(row.earliest_day, today), small: `${word} time` };
  }
}

/** The quick-add chip: "Sun 6 Dec 2026 19:00 Seoul (11:00 your time)"; "Mon 14 Dec 2026" for a day; "Dec 2026"; "14-15 Dec 2026". */
export function whenChipText(when: ParseWhen, clock: CalendarClock = currentClock): string {
  const precision: Precision = when.end && when.bounds.latest !== when.bounds.earliest ? "range" : when.start.precision;
  const row = { precision, earliest_day: when.bounds.earliest, latest_day: when.bounds.latest, start_ms: when.start_ms, offset_min: when.offset_min, zone: when.zone };
  if (hasTime(row)) {
    const at = when.start_ms as number;
    const offset = eventOffset(row);
    const local = clock.offsetAt(at);
    const eventDay = dayOf(at, offset);
    const head = `${dayText(eventDay)} ${clockText(at, offset)} ${zoneWord(when.zone)}`;
    if (offset === local) return head;
    const localDay = dayOf(at, local);
    return `${head} (${localDay === eventDay ? "" : `${dayText(localDay, { year: false })} `}${clockText(at, local)} your time)`;
  }
  if (precision === "month") return monthText(when.bounds.earliest);
  if (precision === "year") return String(Math.floor(when.bounds.earliest / 10_000));
  if (precision === "range") return spanText(when.bounds.earliest, when.bounds.latest, 0);
  return dayText(when.bounds.earliest) || when.text;
}

/** The top line: "Today: Sat 5 Dec · Seoul: Sun 6 Dec 02:10". */
export function todayLine(clock: CalendarClock = currentClock): { today: string; seoul: string } {
  const now = clock.now();
  const local = clock.offsetAt(now);
  const seoul = FIXED_OFFSETS[DEFAULT_ZONE];
  return { today: dayText(dayOf(now, local), { year: false }), seoul: `${dayText(dayOf(now, seoul), { year: false })} ${clockText(now, seoul)}` };
}

/** "18:02" for a time the backend read something (the window's own zone). */
export const localClockText = (ms: number, clock: CalendarClock = currentClock) => clockText(ms, clock.offsetAt(ms));
/** "5 Dec 2026" for an instant in the window's zone. */
export const localDayText = (ms: number, clock: CalendarClock = currentClock) => dayText(dayOf(ms, clock.offsetAt(ms)), { weekday: false });

/* Words (contract, mock-up governance/mockups/WP-0362/calendar.html; where the contract gives no wording the mock-up's). */

export const kindWord = (kind: string) => kind.replace(/_/g, " ");
export const countText = (count: number, one: string, many: string) => `${groupDigits(count)} ${count === 1 ? one : many}`;
export const picturesWord = (count: number) => countText(count, "picture", "pictures");
export const videosWord = (count: number) => countText(count, "video", "videos");
export const itemsWord = (count: number) => countText(count, "item", "items");
/** "KSPO Dome, Seoul"; the city alone when the venue is the city. */
export function placeText(venue: string | null | undefined, city: string | null | undefined): string {
  const a = (venue ?? "").trim();
  const b = (city ?? "").trim();
  if (!a) return b;
  if (!b || a.toLowerCase() === b.toLowerCase()) return a;
  return `${a}, ${b}`;
}
export const timelineLabels = { planned: "Planned", proposed: "Proposed", verified: "Verified" };
export const PASSED_UNPROVEN = "Coming up (date passed, not confirmed as happened)";
export const GONE_FROM_NOTES = "No longer in your notes";
/** The state words of a row (VV-0362-POLICY-006, 026): unconfirmed from the old job, from the notes, or plain Unconfirmed. */
export function stateWords(row: Pick<EventRowAnswer, "origin" | "confirm_state" | "status_word" | "vault_status" | "passed_unproven" | "timeline_state">): { text: string; tone: "amber" | "notes" | "grey" | "" } {
  if (row.origin === "vault") {
    const word = row.passed_unproven ? PASSED_UNPROVEN : row.status_word;
    if (!word || word.startsWith("No longer")) return { text: word || GONE_FROM_NOTES, tone: "grey" };
    return { text: `From your notes: ${word}`, tone: "notes" };
  }
  if (row.timeline_state) return { text: timelineLabels[row.timeline_state], tone: row.timeline_state === "verified" ? "" : "amber" };
  if (row.confirm_state === "confirmed") return { text: "", tone: "" };
  return { text: row.origin === "job" ? "Unconfirmed, from your old job" : "Unconfirmed", tone: "amber" };
}
export const NO_DATE_SENTENCE = "No date found. Add one, for example 14 dec.";
export const ADD_HINT = "Type who, what, when and where; VoxVulgi shows what it read before you save.";
export const PASTE_REFUSED = "Paste a link or a picture; text is not read.";
export const SAFE_MODE_SENTENCE = "Calendar changes need normal mode.";
export const deleteQuestion = (name: string) => `Delete ${name}? Its pictures stay in VoxVulgi and come back with Undo.`;
export const confirmAuthorityText = (count: number) => `Confirm the ${groupDigits(count)} from the authority list`;
export const placeButtonText = (count: number, name: string, confirmed: boolean) =>
  `${confirmed ? "Place" : "Confirm and place"} ${groupDigits(count)} on ${name}`;
export const UNPLACED_BASIS_WORDS: Record<UnplacedBasis, string> = { uploaded: "uploaded", title: "date in the title", downloaded: "downloaded, upload date unknown" };
export const NOTES_FOLDER_HINT = "Choose the timeline project folder of your notes, the one holding timeline-maintenance.yaml. VoxVulgi reads it and never writes there.";
export const IMPORT_HINT = "Choose the old job’s task folder (the one holding assistant_workspace and logs) or the folder above it. Check reads its event list and event index and writes nothing.";
export const NO_EVENT_ROOM = "no event from 7 days before to 2 days after";

/** True when the text is exactly one http or https link of at most 2,048 characters (VV-0362-POLICY-037). */
export function isOneLink(text: string): boolean {
  const value = text.trim();
  if (!value || value.length > MAX_LINK_CHARS || /\s/.test(value)) return false;
  if (!/^https?:\/\/[^/\s]/i.test(value)) return false;
  try {
    const url = new URL(value);
    return url.protocol === "http:" || url.protocol === "https:";
  } catch {
    return false;
  }
}

/** Base64 of a byte slice, in steps small enough for String.fromCharCode. */
export function toBase64(bytes: Uint8Array): string {
  let text = "";
  for (let at = 0; at < bytes.length; at += 8_192) text += String.fromCharCode(...bytes.subarray(at, at + 8_192));
  return btoa(text);
}
export function fromBase64(text: string): Uint8Array {
  const binary = atob(text);
  const bytes = new Uint8Array(binary.length);
  for (let at = 0; at < binary.length; at += 1) bytes[at] = binary.charCodeAt(at);
  return bytes;
}
export async function sha256Hex(bytes: Uint8Array): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", bytes);
  return [...new Uint8Array(digest)].map((byte) => byte.toString(16).padStart(2, "0")).join("");
}

/** "1.2 MB", "640 KB", "512 bytes". */
export function sizeText(bytes: number | null | undefined): string {
  const value = Math.max(0, Number(bytes ?? 0) || 0);
  if (value >= 1e6) return `${(value / 1e6).toFixed(1)} MB`;
  if (value >= 1e3) return `${groupDigits(Math.round(value / 1e3))} KB`;
  return `${groupDigits(value)} ${value === 1 ? "byte" : "bytes"}`;
}
