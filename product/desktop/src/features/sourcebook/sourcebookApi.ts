import { invoke } from "@tauri-apps/api/core";

/** WP-0359 interface.window_commands.sourcebook_invoke: one window command runs every Sourcebook registry command. */
export type SourcebookErrorCode =
  | "INVALID_INPUT" | "NOT_FOUND" | "REV_CONFLICT" | "BUSY" | "CANCELLED" | "JOURNAL_UNAVAILABLE" | "JOURNAL_FAILED"
  | "STORE_SLOW" | "STORE_CONFLICT" | "STORE_REFUSED" | "STORE_UNAVAILABLE" | "NOT_READY" | "NOT_PERMITTED"
  | "OPERATION_REUSED" | "TOO_LARGE" | "UNKNOWN";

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
export type SourcebookItemState = { item_id: string; note: SourcebookNote | null; hidden_everywhere: boolean; item_rev: number };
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
};

export type FacialView = "all" | "pictures" | "favourites";
export type FacialInput = { view: FacialView; query: string | null; favourite_ids: string[] };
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
