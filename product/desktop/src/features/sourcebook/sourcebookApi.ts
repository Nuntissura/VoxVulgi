import { invoke } from "@tauri-apps/api/core";
import type { ItemEvent } from "./calendarApi";
import type { GalleryRequest } from "./galleryCollection";

/** WP-0359 interface.window_commands.sourcebook_invoke: one window command runs every Sourcebook registry command. */
export type SourcebookErrorCode =
  | "INVALID_INPUT" | "NOT_FOUND" | "REV_CONFLICT" | "BUSY" | "CANCELLED" | "JOURNAL_UNAVAILABLE" | "JOURNAL_FAILED"
  | "STORE_SLOW" | "STORE_CONFLICT" | "STORE_REFUSED" | "STORE_UNAVAILABLE" | "NOT_READY" | "NOT_PERMITTED"
  | "OPERATION_REUSED" | "TOO_LARGE" | "TOO_MANY" | "UNKNOWN";

export class SourcebookError extends Error {
  readonly code: SourcebookErrorCode;
  readonly retryAfterMs: number | null;
  constructor(code: SourcebookErrorCode, message: string, retryAfterMs: number | null = null) {
    super(message);
    this.name = "SourcebookError";
    this.code = code;
    this.retryAfterMs = retryAfterMs;
  }
}

/** Errors arrive as {code, message, retry_after_ms?}; anything else (a missing command, a panic) keeps its text. */
export function toSourcebookError(error: unknown): SourcebookError {
  if (error instanceof SourcebookError) return error;
  if (error && typeof error === "object" && typeof (error as { code?: unknown }).code === "string") {
    const value = error as { code: string; message?: unknown; retry_after_ms?: unknown };
    const retry = typeof value.retry_after_ms === "number" && Number.isFinite(value.retry_after_ms) ? value.retry_after_ms : null;
    return new SourcebookError(value.code as SourcebookErrorCode, typeof value.message === "string" && value.message ? value.message : value.code, retry);
  }
  return new SourcebookError("UNKNOWN", error instanceof Error ? error.message : String(error));
}

export type SourcebookCallOptions = { operationId?: string; requestId?: string; spanId?: string };

let requestSequence = 0;

/** Request ids `sb-<command>-<view>-<seq>-<ms>` so the InvokeTimer rows name the view. */
export function sourcebookRequestId(command: string, view = "none"): string {
  requestSequence += 1;
  return `sb-${command}-${view}-${requestSequence}-${Date.now()}`;
}

export const newOperationId = (): string => crypto.randomUUID();

export async function sourcebookInvoke<T>(command: string, input: unknown, options: SourcebookCallOptions = {}): Promise<T> {
  try {
    return await invoke<T>("sourcebook_invoke", {
      command,
      input,
      operationId: options.operationId ?? null,
      requestId: options.requestId ?? sourcebookRequestId(command),
      spanId: options.spanId ?? null,
    });
  } catch (error) {
    throw toSourcebookError(error);
  }
}

const BUSY_TRIES = 4;
const BUSY_DEFAULT_WAIT_MS = 250;
const wait = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

/**
 * A write with one operation id. BUSY means the save gate refused it before anything was written, so the
 * same operation id is sent again after retry_after_ms (at most 3 retries); the store answers a repeated id
 * with the stored outcome, so a retry never saves twice.
 */
export async function sourcebookWrite<T>(command: string, input: unknown, view = "viewer"): Promise<T> {
  const operationId = newOperationId();
  for (let attempt = 1; ; attempt += 1) {
    try {
      return await sourcebookInvoke<T>(command, input, { operationId, requestId: sourcebookRequestId(command, view) });
    } catch (error) {
      const failure = toSourcebookError(error);
      if (failure.code !== "BUSY" || attempt >= BUSY_TRIES) throw failure;
      await wait(failure.retryAfterMs ?? BUSY_DEFAULT_WAIT_MS);
    }
  }
}

export type SourcebookNote = { text: string; rev: number; updated_at_ms: number };
/** WP-0360: a linked tag or album of an item (sourcebook.item.get `links`, linked only). */
export type ItemLink = { tag_id: string; kind: TagKind; pos: string | null; rev: number };
/** WP-0361: item.get adds the item's book rows (`books`) and the sources of those rows (`sources`). WP-0365: `brought_in`. WP-0362: `events`. */
export type SourcebookItemState = { item_id: string; note: SourcebookNote | null; hidden_everywhere: boolean; item_rev: number; links?: ItemLink[]; events?: ItemEvent[]; brought_in?: ItemBroughtIn[]; books?: BookRow[]; sources?: ItemSource[] };
/** WP-0365 (decision claims): the source facts of one old list row, as the claims keep them. */
export type OldListSource = {
  direct_url?: string; source_url?: string; source_status_url?: string; source_page_title?: string; source_family?: string; source_account?: string;
  event_date?: string; event_date_token?: string; event_label?: string; event_id?: string; event_type?: string; seed_id?: string; target_subject?: string;
};
/** One old list row naming the picture (item.get brought_in `claims`); only the fields the row had are present. */
export type OldListRow = {
  ledger: "media_items" | "sub1080" | string; line: number; item_id?: string; sub1080_item_id?: string; canonical_filename?: string; original_filename?: string;
  current_lane?: string; review_status?: string; gate_result?: string; width?: number; height?: number; short_side?: number; sha256?: string; accepted_at?: string;
  source?: OldListSource; truncated?: boolean;
};
/** item.get `brought_in`: the item's captures, at most 4 (VV-0365-TD-034, TD-048 claims_dropped). */
export type ItemBroughtIn = {
  batch_id: string; label: string; lane: "kept" | "rejects" | "small"; lanes: Array<"kept" | "rejects" | "small">; claim_day: number; claim_day_basis: string | null;
  claims: OldListRow[]; claims_dropped?: number;
};
export type NoteSetResult = { item_id: string; rev: number; saved_at_ms: number; journal_seq: number };
export type HiddenSetResult = { changed: string[]; unchanged: string[]; journal_seqs: [number, number] | null; retries: number };

export const readSourcebookItem = (itemId: string) =>
  sourcebookInvoke<SourcebookItemState>("sourcebook.item.get", { item_id: itemId }, { requestId: sourcebookRequestId("sourcebook.item.get", "viewer") });
export const saveNote = (itemId: string, text: string, expectedRev: number) =>
  sourcebookWrite<NoteSetResult>("sourcebook.note.set", { item_id: itemId, text, expected_rev: expectedRev });
export const setHiddenEverywhere = (itemIds: string[], hidden: boolean) =>
  sourcebookWrite<HiddenSetResult>("sourcebook.item.hidden.set", { item_ids: itemIds, hidden });

/** WP-0359 interface.host.api DataDirStatus (Options > Diagnostics > Sourcebook safety copy). */
export type SourcebookDataDirStatus = {
  current_dir: string;
  default_dir: string;
  using_default: boolean;
  exists: boolean;
  mirror_dir: string;
  same_volume: boolean;
  last_seq: number;
  saves_enabled: boolean;
  reason: string | null;
};

export function dataDirSavesText(status: SourcebookDataDirStatus): string {
  return status.saves_enabled ? "Saving notes and hide is on" : `Saving notes and hide is off: ${status.reason ?? "the safety copy is not available"}`;
}

export const SAME_VOLUME_TEXT = "The safety copy and its mirror are on the same disk, so one disk failure can lose both; move the folder to another disk to keep them apart.";

/* WP-0364 interface.commands: restore, Facial folder, upkeep and runs (VV-0364-TD-028, TD-034). */

export type SafetyCopyBinding = "bound" | "adopted" | "foreign" | "unavailable";
export type JournalUpkeep = { removed_last_run_ms: number | null; hash_last_run_ms: number | null; pictures_hashed: number; pictures_total: number };
/** sourcebook.journal.status: the WP-0359 fields (absent while the safety copy is unavailable) plus the WP-0364 binding and upkeep. */
export type JournalStatusAnswer = {
  primary_dir?: string;
  mirror_dir?: string;
  same_volume?: boolean;
  last_seq?: number;
  saves_enabled: boolean;
  reason: string | null;
  data_dir?: SourcebookDataDirStatus | null;
  binding?: SafetyCopyBinding;
  store_id?: string | null;
  upkeep?: JournalUpkeep | null;
};
export type JournalMismatch = { kind: string; item_id: string; field: string; journal_after: unknown; row_value: unknown };
export type JournalVerifyAnswer = { lines: number; chain_ok: boolean; folded_fields: number; rows_checked: number; equal: boolean; mismatches: JournalMismatch[] };

export type PathPrefix = { from: string; to: string };
export type RestoreInput = { source_dir: string; pictures_dir: string | null; path_prefixes: PathPrefix[]; allow_partial: boolean };
export type RestoreDamage = { segment: string; line_in_segment: number; seq: number; reason: string };
export type RestoreSource = {
  segments: number; bytes: number; lines: number; last_good_seq: number; head_sha: string;
  damage: RestoreDamage | null; torn_tail: boolean; bound_store_id: string | null; lines_per_kind: Record<string, number>;
};
export type RestoreKindCounts = { in_copy: number; restored: number; already: number; kept: number; not_matched: number };
export type SourceIdentity = { item_id: string; hash: string | null; service: string | null; media_id: string | null; media_path: string | null };
export type RestoreReport = {
  dry_run: boolean;
  source: RestoreSource;
  per_kind: Record<string, RestoreKindCounts>;
  mapped_by: Record<string, number>;
  ambiguous: number;
  ladder_disagreements: number;
  collided: number;
  needs_hashing: number;
  hashed: number;
  registered: number;
  file_missing: number;
  hash_mismatch: number;
  removed_not_registered: number;
  busy_chunks: number;
  last_seq_used: number;
  unmatched_sample: SourceIdentity[];
  elapsed_ms: number;
  /** WP-0361 (interface.restore): how subjects were found (keys id, name, created, ambiguous), book rows of unknown items, lines of unknown kinds. */
  subjects_mapped_by?: Record<string, number>;
  book_items_not_found?: number;
  unknown_kind_lines?: number;
};

export type FacialView = "all" | "pictures" | "favourites";
/** WP-0360 decision facial: the view's tag and album filters go with it; WP-0361 adds the Subject and source filters. */
export type FacialInput = { view: FacialView; query: string | null; favourite_ids: string[]; tag_ids: string[]; album_id: string | null; subject_id: string | null; source_key: string | null };
export type FacialPreviewAnswer = { pictures: number; videos_left_out: number; need_hashing: number; over_limit: boolean; folder_id: string | null; elapsed_ms: number };
export type FacialReport = {
  folder_id: string; folder_path: string; pictures: number; placed_now: number; already: number; linked: number; copied: number;
  conflicts: number; removed_since: number; same_picture_twice: number; videos_left_out: number; unreadable: number; bytes_copied: number;
};

export type RunState = "running" | "done" | "failed" | "cancelled";
/** A failed run's error: the SbError shape every command answers with (decision D-2026-12-03-wp0364-d1-d2-f3). */
export type RunError = { code: SourcebookErrorCode | string; message: string };
export type RunProgress = { phase?: string; done: number; total: number };
export type RunStatus<R = unknown> = {
  run_id: string;
  kind: string;
  state: RunState;
  phase: string | null;
  progress: RunProgress | null;
  started_at_ms: number;
  ended_at_ms: number | null;
  report: R | null;
  error: RunError | null;
};

/** The plain sentence of a run error; never "[object Object]" whatever the backend sent. */
export function runErrorText(error: unknown, fallback: string): string {
  if (typeof error === "string") return error.trim() || fallback;
  if (error && typeof error === "object") {
    const { message, code } = error as { message?: unknown; code?: unknown };
    if (typeof message === "string" && message.trim()) return message;
    if (typeof code === "string" && code.trim()) return code;
  }
  return fallback;
}

/** The error code of a run error, for data-error-code (agents); undefined when there is none. */
export function runErrorCode(error: unknown): string | undefined {
  if (error && typeof error === "object" && typeof (error as { code?: unknown }).code === "string") return (error as { code: string }).code;
  return undefined;
}
export type RunStarted = { run_id: string };
export type RunCancelAnswer = { cancelled: boolean; state: RunState | string };

/** Facial takes at most this many pictures (its identity_dedup cap; decision facial-input). */
export const FACIAL_MAX_PICTURES = 20_000;
/** pollRun reads the run every RUN_POLL_MS while the panel that started it is mounted. */
export const RUN_POLL_MS = 500;
/** Consecutive failed reads after which pollRun stops and reports the error. */
const RUN_POLL_FAILURES = 10;

const read = <T>(command: string, input: unknown, view: string) => sourcebookInvoke<T>(command, input, { requestId: sourcebookRequestId(command, view) });
/** A write that starts a run: one new operation id, which is also the run id (no BUSY retry: BUSY names the running run). */
const start = (command: string, input: unknown, view: string) =>
  sourcebookInvoke<RunStarted>(command, input, { operationId: newOperationId(), requestId: sourcebookRequestId(command, view) });

export const readJournalStatus = () => read<JournalStatusAnswer>("sourcebook.journal.status", {}, "options");
export const verifyJournal = () => read<JournalVerifyAnswer>("sourcebook.journal.verify", {}, "options");
export const previewRestore = (input: RestoreInput) => read<RunStarted>("sourcebook.restore.preview", input, "options");
export const startRestore = (input: RestoreInput) => start("sourcebook.restore.run", input, "options");
export const previewFacial = (input: FacialInput) => read<FacialPreviewAnswer>("sourcebook.facial.preview", input, "gallery");
export const makeFacialFolder = (input: FacialInput, verify = false) => start("sourcebook.facial.make", { ...input, verify }, "gallery");
export const startRemovedCheck = () => start("sourcebook.removed.check", {}, "options");
export const startPictureHashing = (maxFiles?: number) => start("sourcebook.pictures.hash", maxFiles === undefined ? {} : { max_files: maxFiles }, "options");
export const readRun = <R = unknown>(runId: string, view = "none") => read<RunStatus<R>>("sourcebook.run.status", { run_id: runId }, view);
export const readRuns = (view = "none") => read<{ runs: RunStatus[] }>("sourcebook.run.status", { run_id: null }, view);
export const cancelRun = (runId: string, view = "none") => read<RunCancelAnswer>("sourcebook.run.cancel", { run_id: runId }, view);

/** The window command of decision start-new; served only while the safety copy is foreign or unavailable. */
export async function startNewSafetyCopy(path: string): Promise<SourcebookDataDirStatus> {
  try {
    return await invoke<SourcebookDataDirStatus>("sourcebook_data_dir_start_new", { path, createIfMissing: true });
  } catch (error) {
    throw new Error(error instanceof Error ? error.message : String(error));
  }
}

export const isTerminalRun = (state: string): boolean => state !== "running";

export type RunPoll<R> = { stop: () => void; finished: Promise<RunStatus<R> | null> };

/**
 * Reads sourcebook.run.status for one run every `intervalMs` until it reaches a terminal state, the caller
 * stops it (on unmount) or RUN_POLL_FAILURES reads in a row fail; `finished` resolves with the last status
 * (null when stopped or failed). NOT_FOUND (the run table was lost with a restart) stops at once.
 */
export function pollRun<R = unknown>(
  runId: string,
  handlers: { onUpdate: (status: RunStatus<R>) => void; onError?: (error: SourcebookError) => void },
  options: { intervalMs?: number; view?: string } = {},
): RunPoll<R> {
  const intervalMs = options.intervalMs ?? RUN_POLL_MS;
  let stopped = false;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let failures = 0;
  let settle!: (value: RunStatus<R> | null) => void;
  const finished = new Promise<RunStatus<R> | null>((resolve) => { settle = resolve; });
  const tick = async () => {
    timer = null;
    if (stopped) return;
    try {
      const status = await readRun<R>(runId, options.view);
      if (stopped) return;
      failures = 0;
      handlers.onUpdate(status);
      if (isTerminalRun(status.state)) { stopped = true; settle(status); return; }
    } catch (error) {
      if (stopped) return;
      const failure = toSourcebookError(error);
      failures += 1;
      if (failure.code === "NOT_FOUND" || failures >= RUN_POLL_FAILURES) {
        stopped = true;
        handlers.onError?.(failure);
        settle(null);
        return;
      }
    }
    timer = setTimeout(() => void tick(), intervalMs);
  };
  void tick();
  return {
    stop: () => {
      if (stopped) return;
      stopped = true;
      if (timer !== null) clearTimeout(timer);
      settle(null);
    },
    finished,
  };
}

/* WP-0360 interface.commands: tags, albums, bulk runs and their Undo (VV-0360-TD-020 to TD-022, TD-026). */

export type TagKind = "tag" | "album";
/** sourcebook.tags.list rows: Sourcebook tags only; `count` is available linked items (VV-0360-TD-037). */
export type TagEntry = { tag_id: string; kind: TagKind; name: string; state: string; merged_into: string | null; rev: number; count: number | null };
export type TagsListAnswer = { tags: TagEntry[]; elapsed_ms: number };
export type TagDefineAnswer = { tag_id: string; kind: TagKind; name: string; rev: number; created: boolean };
/** Where linked album members go: the end (default), after an item, or an exact order key (Undo). */
export type TagPlace = "end" | { after: string | null } | { pos: string };
export type TagsSetResult = { changed: string[]; unchanged: string[]; journal_seqs: [number, number] | null; retries: number };
/** D9 (decision d9-followup): on an album tags.set may start an album_respace run first and answer its run id. */
export type TagsSetAnswer = TagsSetResult | RunStarted;
export type TagMoveTo = "start" | "end" | { after: string } | { before: string };
export type TagMoveAnswer = { item_id: string; pos: string; previous_pos: string | null; rev: number } | RunStarted;
export type BulkAction = "link" | "unlink";
export type BulkTarget = { item_ids: string[] } | { view: GalleryRequest };
export type BulkReport = {
  action: string; tag_id: string; kind: TagKind | string; items: number; changed: number; already: number; refused_over_limit: number;
  chunks: number; cancelled: boolean; undo: "available" | "not_available"; elapsed_ms: number;
};
export type Change = { tag_id: string; item_id: string; field: "linked" | "tag_pos" | "tag_state" | string; before: unknown; after: unknown };

/** Picked items per selection and items per view run or retire (decision bulk-runs; start values). */
export const MAX_SELECTION = 2_000;
export const MAX_VIEW_ITEMS = 20_000;
/** Ids per sourcebook.tags.set and sourcebook.item.hidden.set call. */
export const TAG_CHUNK_ITEMS = 200;
export const MAX_TAG_FILTERS = 4;
export const VIEW_OVER_TEXT = "This view has more than 20,000 items; narrow it with Find, a tag or a kind";
export const UNDO_AFTER_RESTART_TEXT = "Undo is not available after a restart";

export const listTags = (kind: TagKind | null = null, includeRetired = false, withCounts = true) =>
  read<TagsListAnswer>("sourcebook.tags.list", { kind, include_retired: includeRetired, with_counts: withCounts }, "gallery");
/** Create (tag_id null, expected_rev 0) or rename (tag_id and its rev); a create of a held name answers the existing tag. */
export const defineTag = (input: { tag_id: string | null; kind: TagKind; name: string; expected_rev: number }) =>
  sourcebookWrite<TagDefineAnswer>("sourcebook.tag.define", input.tag_id === null ? input : { tag_id: input.tag_id, name: input.name, expected_rev: input.expected_rev }, "gallery");
export const setTagLinks = (tagId: string, itemIds: string[], linked: boolean, place?: TagPlace) =>
  sourcebookWrite<TagsSetAnswer>("sourcebook.tags.set", place === undefined ? { tag_id: tagId, item_ids: itemIds, linked } : { tag_id: tagId, item_ids: itemIds, linked, place }, "viewer");
/** True for the {run_id} answer of a single save that started a run first (tags.set, tag.move on an album). */
export const isRunStarted = (answer: unknown): answer is RunStarted =>
  Boolean(answer && typeof answer === "object" && typeof (answer as { run_id?: unknown }).run_id === "string");

/**
 * Waits for a run a single save started first (album_respace, VV-0360-TD-009, decision d9-followup), reporting its
 * progress; a failed or cancelled run throws with the run's own message and code.
 */
export async function waitForRun<R = unknown>(runId: string, view: string, onProgress?: (progress: RunProgress | null) => void, intervalMs = RUN_POLL_MS): Promise<RunStatus<R>> {
  const seen: { error: SourcebookError | null } = { error: null };
  const finished = await pollRun<R>(runId, {
    onUpdate: (status) => { if (status.state === "running") onProgress?.(status.progress); },
    onError: (error) => { seen.error = error; },
  }, { intervalMs, view }).finished;
  if (!finished) throw seen.error ?? new SourcebookError("UNKNOWN", "The run could not be read.");
  if (finished.state === "done") return finished;
  const fallback = finished.state === "cancelled" ? "The album reorder was stopped; nothing more was saved." : "The album could not be reordered; try again.";
  throw new SourcebookError((runErrorCode(finished.error) ?? (finished.state === "cancelled" ? "CANCELLED" : "UNKNOWN")) as SourcebookErrorCode, runErrorText(finished.error, fallback));
}

/** sourcebook.tags.set that also waits for the album_respace run it may start first; null when that run saved it. */
export async function saveTagLinks(tagId: string, itemIds: string[], linked: boolean, place?: TagPlace, onProgress?: (progress: RunProgress | null) => void): Promise<TagsSetResult | null> {
  const answer = await setTagLinks(tagId, itemIds, linked, place);
  if (!isRunStarted(answer)) return answer;
  await waitForRun(answer.run_id, "viewer", onProgress);
  return null;
}
export const moveInAlbum = (albumId: string, itemId: string, to: TagMoveTo, expectedRev: number) =>
  sourcebookWrite<TagMoveAnswer>("sourcebook.tag.move", { tag_id: albumId, item_id: itemId, to, expected_rev: expectedRev }, "viewer");
export const startTagRetire = (tagId: string, intoTagId: string | null) => start("sourcebook.tag.retire", { tag_id: tagId, into_tag_id: intoTagId }, "gallery");
export const startBulk = (action: BulkAction, tagId: string, target: BulkTarget) => start("sourcebook.bulk.apply", { action, tag_id: tagId, target }, "gallery");
export const startBulkUndo = (runId: string) => start("sourcebook.bulk.undo", { run_id: runId }, "gallery");

/*
 * WP-0361 interface.commands: subjects, their sources and books (VV-0361-TD-033). Every field these types declare is
 * an answer field of interface.commands (tests/wp0361SourcebookContract.test.ts checks them against the contract).
 */

export type SubjectKind = "person" | "group" | "brand" | "other";
export const SUBJECT_KINDS: readonly SubjectKind[] = ["person", "group", "brand", "other"];
export type SubjectName = { name: string; match: boolean; fold?: string };
/** A group or member of a subject: its id, or (shape not pinned by the contract) an entry carrying subject_id. */
export type SubjectRef = string | { subject_id: string; name?: string; kind?: SubjectKind };
/** sourcebook.subjects.list rows (voxvulgi_subjects::reads SubjectEntry); `sources` a count or the source keys, `items` the book count. */
export type SubjectEntry = {
  subject_id: string; kind: SubjectKind; name: string; names: SubjectName[]; begin_date: string | null; state: string; merged_into: string | null;
  groups: SubjectRef[]; members: SubjectRef[]; sources: number | string[]; items: number | null; rev: number;
};
export type SubjectsListAnswer = { subjects: SubjectEntry[]; elapsed_ms: number };
export type SubjectSubscription = { subscription_id: string; title: string; active: boolean; last_checked_at_ms: number | null };
/** One source of subject.get: Linked or "Not found in your subscriptions" (`found` false). */
export type SubjectSource = {
  source_key: string; service: string; profile_link: string; label: string; linked: boolean; found: boolean;
  subscriptions: SubjectSubscription[]; items: number; not_downloaded: number; synced_at_ms: number | null;
};
export type BookSummary = { in_book: number; hidden_in_book: number; undated: number; last_sync_at_ms: number | null; sync_run_id: string | null };
export type SubjectGetAnswer = {
  subject: SubjectEntry; groups: SubjectRef[]; members: SubjectRef[]; note: { text: string; rev: number } | null; sources: SubjectSource[]; book: BookSummary;
};
/** sourcebook.subscriptions.list: one entry per profile link; `twice` when two subscriptions share it. */
export type SourceEntry = {
  source_key: string; service: string; profile_link: string; label: string;
  subscriptions: Array<{ subscription_id: string; title: string; source_url: string; active: boolean }>; twice: boolean; linked_to: string[];
};
export type SubscriptionsListAnswer = { sources: SourceEntry[]; total: number; elapsed_ms: number };
export type SubscriptionService = "youtube" | "instagram" | "tiktok" | "image";
export type SubjectDefineInput = {
  subject_id: string | null; kind: SubjectKind; names: Array<{ name: string; match: boolean }>; begin_date: string | null; expected_rev: number; confirm_duplicate: boolean;
};
/**
 * A define answers the saved subject, or the active subjects of the kind holding that display name (`similar`). A names
 * change of a group member starts her book's update and answers its sync_run_id (MT-04, relayed by the lead).
 */
export type SubjectDefineAnswer = { subject_id: string; rev: number; created: boolean; sync_run_id?: string | null } | { similar: SubjectEntry[] };
export type MemberSetAnswer = { changed: boolean; rev: number; sync_run_id: string | null };
export type SourceLinkAnswer = { changed: string[]; unchanged: string[]; sync_run_id: string | null };
export type BookAction = "add" | "remove_added" | "hide" | "show";
export type BookSetAnswer = { changed: string[]; unchanged: string[]; still_from_source: string[]; journal_seqs: [number, number] | null; retries: number };
export type BookBasis = { sources: string[]; group_sources: string[]; added: boolean };
/** One book holding an item (item.get `books`). */
export type BookRow = {
  added_by?: string | null; added_verified?: boolean | null;
  subject_id: string; in_book: boolean; basis: BookBasis; hidden_in_book: boolean; when_ms: number; when_basis: "upload" | "download" | string; upload_at_ms: number | null; rev: number;
};
export type ItemSource = { source_key: string; label: string; service: string };
/** A gallery row's book facts while a Subject filter is on (rows `sb_book`). */
export type RowBook = { when_ms: number; when_basis: "upload" | "download" | string; upload_at_ms: number | null; hidden_in_book: boolean; basis: BookBasis };
/** The report of a book_sync run (decision sync). */
export type SyncReport = {
  subjects: number; sources: number; subscriptions: number; members_read: number; in_library: number; not_downloaded: number; added_to_book: number;
  left_book: number; changed: number; unchanged: number; refused_over_limit: number; chunks: number; cancelled: boolean; elapsed_ms: number;
};
export type BulkBookAction = "book_add" | "book_remove_added" | "book_hide" | "book_show";
export type SubjectNoteSetResult = { rev: number };

/** Start values of decision subject-model and sources-and-links (VV-0361-POLICY-042). */
export const MAX_NAMES = 32;
export const MAX_LINK_PICKS = 64;
export const BOOK_SET_ITEMS = 200;

export const listSubjects = (includeRetired = false, withCounts = true, query: string | null = null) =>
  read<SubjectsListAnswer>("sourcebook.subjects.list", { include_retired: includeRetired, with_counts: withCounts, query }, "subjects");
export const readSubject = (subjectId: string, view = "subjects") => read<SubjectGetAnswer>("sourcebook.subject.get", { subject_id: subjectId }, view);
export const listSubscriptions = (service: SubscriptionService | null, query: string | null, subjectId: string | null) =>
  read<SubscriptionsListAnswer>("sourcebook.subscriptions.list", { service, query, subject_id: subjectId }, "subjects");
export const defineSubject = (input: SubjectDefineInput) => sourcebookWrite<SubjectDefineAnswer>("sourcebook.subject.define", input, "subjects");
export const isSimilarAnswer = (answer: SubjectDefineAnswer): answer is { similar: SubjectEntry[] } => Array.isArray((answer as { similar?: unknown }).similar);
export const startSubjectRetire = (subjectId: string, intoSubjectId: string | null) =>
  start("sourcebook.subject.retire", { subject_id: subjectId, into_subject_id: intoSubjectId }, "subjects");
export const setMember = (groupId: string, personId: string, linked: boolean) =>
  sourcebookWrite<MemberSetAnswer>("sourcebook.member.set", { group_id: groupId, person_id: personId, linked }, "subjects");
export const linkSources = (subjectId: string, profileLinks: Array<{ service: string; profile_link: string }>, linked: boolean) =>
  sourcebookWrite<SourceLinkAnswer>("sourcebook.source.link", { subject_id: subjectId, profile_links: profileLinks, linked }, "subjects");
export const startBookSync = (subjectId: string | null, view = "subjects") => start("sourcebook.book.sync", { subject_id: subjectId }, view);
export const setBook = (subjectId: string, itemIds: string[], action: BookAction) =>
  sourcebookWrite<BookSetAnswer>("sourcebook.book.set", { subject_id: subjectId, item_ids: itemIds, action }, "viewer");
export const startBookBulk = (action: BulkBookAction, subjectId: string, target: BulkTarget) =>
  start("sourcebook.bulk.apply", { action, subject_id: subjectId, target }, "gallery");
export const saveSubjectNote = (subjectId: string, text: string, expectedRev: number) =>
  sourcebookWrite<SubjectNoteSetResult>("sourcebook.note.set", { subject_id: subjectId, text, expected_rev: expectedRev }, "subjects");
