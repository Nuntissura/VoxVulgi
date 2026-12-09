import { invoke } from "@tauri-apps/api/core";
import { groupDigits } from "./galleryModel";
import { newOperationId, sourcebookInvoke, sourcebookRequestId, type RunStarted } from "./sourcebookApi";

/*
 * WP-0365 interface.commands (VV-0365-TD-010, TD-011, TD-034) with VV-0365-TD-048: the five bring-in commands with their
 * exact shapes. Every field these types declare is an answer field of interface.commands or of VV-0365-TD-048
 * (tests/wp0365SourcebookContract.test.ts checks each one against the contract and the design).
 */

export type AdoptLane = "kept" | "rejects" | "small";
export type ShelfLane = "kept" | "small" | "rejects" | "visible";
export type DayBasis = "event_date" | "event_date_token" | "label" | "event_id" | "seed" | "file_name";

export type AdoptJob = { label: string; task_id: string; format: string; folder_read: string; used_child: boolean };
export type AdoptFolderRow = { lane: AdoptLane; folder: string; files: number; pictures: number; bytes: number; not_pictures: number; subfolders_not_read: number };
/** `unreadable_lines` is a count, or the line numbers themselves (the interface names the field only). */
export type AdoptListStats = { rows: number; unreadable_lines: number | number[]; sha256: string };
export type AdoptRosterStats = { accounts: number };
export type AdoptLists = { media_items: AdoptListStats; sub1080: AdoptListStats | null; roster: AdoptRosterStats | null };
export type AdoptPictures = {
  total: number; distinct: number; listed_equal: number; listed_other_hash: number; not_listed: number; same_picture_twice: number;
  known: number; removed_before: number; in_store: number; to_register: number; rejects_hidden: number; small: number;
};
export type AdoptListedMissing = { kept: number; rejects: number; small: number };
/** Decision D-2026-12-05-wp0365-mt05-points (3): the new pictures this run brings in by primary lane; their sum is to_register. */
export type AdoptLaneCounts = { kept: number; rejects: number; small: number };
export type AdoptDates = { event_date: number; event_date_token: number; label: number; event_id: number; seed: number; file_name: number; undated: number };
export type AdoptBytes = { total: number; to_link: number; to_copy: number };
/** Decision mt05-points (3): every sample name carries its list row (line and list, when a row names it) and its folder's lane. */
export type AdoptSample = { name: string; line: number | null; list: "media_items" | "sub1080" | null; lane: AdoptLane | null };
export type AdoptSamples = { listed_other_hash: AdoptSample[]; not_listed: AdoptSample[]; listed_missing: AdoptSample[]; not_pictures: AdoptSample[] };
export type AdoptAccount = { handle: string; kind: string };
/** The preview's report (sourcebook.adopt.preview; VV-0365-TD-010 with TD-048's data_folder_disk and changed_since_brought_in). */
export type AdoptReport = {
  report_hash: string; listing_digest: string; job: AdoptJob; same_disk: boolean; data_folder_disk: string; folders: AdoptFolderRow[]; lists: AdoptLists;
  pictures: AdoptPictures; to_register_by_lane: AdoptLaneCounts; changed_since_brought_in: number; listed_missing: AdoptListedMissing; dates: AdoptDates; bytes: AdoptBytes; estimate_ms: number;
  library_pictures_without_scrape_id: number; samples: AdoptSamples; accounts: AdoptAccount[]; elapsed_ms: number;
};
/** sourcebook.run.status `report` of an adopt_preview run: {report: Report}. */
export type AdoptPreviewResult = { report: AdoptReport };
/** run.status `progress` of adopt_preview and adopt runs (VV-0365-TD-048). */
export type AdoptProgress = { phase: string; done: number; total: number; per_item_ms: number | null };

export type AdoptStartInput = { preview_run_id: string; report_hash: string; copy_allowed: boolean; include_unlisted: boolean; book_subject_id: string | null };
export type AdoptStarted = { run_id: string; batch_id: string };
export type AdoptFailure = { name: string; reason: string };
/** run.status `report` of an adopt run (sourcebook.adopt.start). */
export type AdoptRunReport = {
  pictures: number; registered: number; linked: number; copied: number; known: number; removed_skipped: number; changed: number; failed: AdoptFailure[];
  failed_total: number; captures_written: number; hidden_set: number; accounts_defined: number; book_added: number; chunks: number; max_hold_ms: number;
  cancelled: boolean; elapsed_ms: number;
};

export type AdoptBatchState = "running" | "stopped" | "done";
export type AdoptBatchCounts = { kept: number; rejects_hidden: number; small: number; known_before: number; total: number };
/**
 * sourcebook.adopt.batches entries, with TD-048's failed and planned, decision mt05-points' root_display (the task folder shown) and
 * decision wp0362-mt06-defects' book_subject_id (the bring-in's book subject, or null; Attach to events… defaults to it).
 */
export type AdoptBatch = {
  batch_id: string; label: string; format: string; root_display: string; state: AdoptBatchState; run_id: string | null; counts: AdoptBatchCounts; accounts: AdoptAccount[];
  started_at_ms: number; finished_at_ms: number | null; failed: number; planned: number; book_subject_id: string | null;
};
export type AdoptBatchesAnswer = { batches: AdoptBatch[] };

export type ShelfCursor = { claim_day: number; item_id: string };
export type ShelfPageInput = { batch_id: string; lane: ShelfLane; day: number | null; cursor: ShelfCursor | null; limit: number };
export type ShelfRow = { item_id: string; scrape_id: string; claim_day: number; claim_day_basis: DayBasis | null; lane: AdoptLane; hidden: boolean };
export type ShelfPageAnswer = { rows: ShelfRow[]; next_cursor: ShelfCursor | null; plan: string; elapsed_ms: number };
export type ShelfDay = { day: number; count: number };
export type ShelfDaysAnswer = { days: ShelfDay[]; undated: number; total: number; elapsed_ms: number };

/** Rows per sourcebook.adopt.page call (the command takes 1 to 400). */
export const SHELF_PAGE_LIMIT = 200;
export const SHELF_DAY_LIMIT = 400;
/** TD-010: estimate_ms is the pictures to register times 1,200 ms. */
export const ESTIMATE_MS_PER_PICTURE = 1_200;

const VIEW = "brought_in";
const read = <T>(command: string, input: unknown) => sourcebookInvoke<T>(command, input, { requestId: sourcebookRequestId(command, VIEW) });

/** Check: a background run that writes nothing; it answers {run_id} and its report arrives through sourcebook.run.status. */
export const previewAdopt = (jobRoot: string) => read<RunStarted>("sourcebook.adopt.preview", { job_root: jobRoot, include_unlisted: false });
/** The operator's approval of one exact report: a fresh operation id, which is also the run id (no BUSY retry, as every run start). */
export const startAdopt = (input: AdoptStartInput) =>
  sourcebookInvoke<AdoptStarted>("sourcebook.adopt.start", input, { operationId: newOperationId(), requestId: sourcebookRequestId("sourcebook.adopt.start", VIEW) });
export const readAdoptBatches = () => read<AdoptBatchesAnswer>("sourcebook.adopt.batches", {});
export const readShelfPage = (input: ShelfPageInput) => read<ShelfPageAnswer>("sourcebook.adopt.page", input);
export const readShelfDays = (batchId: string, lane: ShelfLane) => read<ShelfDaysAnswer>("sourcebook.adopt.days", { batch_id: batchId, lane });

/** The report of a finished adopt_preview run: run.status `report` is {report: Report}; a bare Report is taken as well. */
export function previewReportOf(result: unknown): AdoptReport | null {
  if (!result || typeof result !== "object") return null;
  const nested = (result as { report?: unknown }).report;
  if (nested && typeof nested === "object" && typeof (nested as { report_hash?: unknown }).report_hash === "string") return nested as AdoptReport;
  return typeof (result as { report_hash?: unknown }).report_hash === "string" ? result as AdoptReport : null;
}

/** The progress of an adopt run from run.status; null while there is none. */
export function adoptProgressOf(progress: unknown): AdoptProgress | null {
  if (!progress || typeof progress !== "object") return null;
  const value = progress as Partial<AdoptProgress>;
  const done = Number(value.done ?? 0);
  const total = Number(value.total ?? 0);
  const perItem = value.per_item_ms == null ? null : Number(value.per_item_ms);
  return { phase: typeof value.phase === "string" ? value.phase : "", done: Number.isFinite(done) ? done : 0, total: Number.isFinite(total) ? total : 0, per_item_ms: perItem !== null && Number.isFinite(perItem) && perItem > 0 ? perItem : null };
}

/*
 * VV-0365-TD-048: the start button carries its agent action id only on an isolated --agent-headless profile. The window
 * learns the profile from what the backend already exposes: the bridge port (window command agent_bridge_port, read by
 * the freeze detector too) and GET /agent/capabilities on it (no token; profile and agent_headless).
 */
export const ISOLATED_HEADLESS_PROFILE = "surrealdb_normal_start_copy";
export type BridgeProbe = {
  port: () => Promise<number | null>;
  fetch: (url: string, init: { signal: AbortSignal }) => Promise<{ ok: boolean; json: () => Promise<unknown> }>;
};
const defaultProbe: BridgeProbe = {
  port: () => invoke<number | null>("agent_bridge_port"),
  fetch: (url, init) => window.fetch(url, init),
};

/** True on an isolated --agent-headless profile, false elsewhere; null while the bridge is not up yet (ask again later). */
export async function readIsolatedHeadless(probe: BridgeProbe = defaultProbe, timeoutMs = 3_000): Promise<boolean | null> {
  let port: number | null;
  try {
    port = await probe.port();
  } catch {
    return false;
  }
  if (typeof port !== "number" || !Number.isInteger(port) || port <= 0) return null;
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), timeoutMs);
  try {
    const response = await probe.fetch(`http://127.0.0.1:${port}/agent/capabilities`, { signal: controller.signal });
    if (!response || !response.ok) return false;
    const body = await response.json() as { profile?: unknown; agent_headless?: unknown } | null;
    return body?.profile === ISOLATED_HEADLESS_PROFILE && body?.agent_headless === true;
  } catch {
    return null;
  } finally {
    clearTimeout(timer);
  }
}

/* Words (plan Appendix A and the contract; the sentences VV-0365-POLICY-042 g fixes are the mock-up's, word for word). */

export const LANE_WORDS: Record<AdoptLane, string> = { kept: "Kept", rejects: "Your rejects", small: "Small" };
export const BASIS_WORDS: Record<DayBasis, string> = {
  event_date: "event date", event_date_token: "event date token", label: "event label", event_id: "event id", seed: "seed name", file_name: "file name",
};
/** "(from the seed name)": where a claimed day came from. */
export const basisPhrase = (basis: string | null | undefined): string => (basis && basis in BASIS_WORDS ? `(from the ${BASIS_WORDS[basis as DayBasis]})` : "");
export const LEDGER_WORDS: Record<string, string> = { media_items: "media items", sub1080: "small pictures" };
/** "media items line 412" for a sample a list row names; "line 412" when the list is not given; "" without a row. */
export function sampleRowText(sample: Pick<AdoptSample, "line" | "list">): string {
  if (sample.line == null) return "";
  return `${sample.list && LEDGER_WORDS[sample.list] ? `${LEDGER_WORDS[sample.list]} ` : ""}line ${groupDigits(sample.line)}`;
}
/** "(kept)", "(your rejects)", "(small)": the folder of a sample no row names. */
export const sampleLaneText = (lane: AdoptLane | null | undefined) => (lane && lane in { kept: 1, rejects: 1, small: 1 } ? `(${LANE_WORDS[lane].toLowerCase()})` : "");
export const FOLDER_HINT = "Choose the old job’s task folder (the one holding intake and logs) or the folder above it. Check reads its lists and three folders and writes nothing.";
export const ACCOUNTS_HINT = "Sources of service X from the old job’s roster: linked to no subject, never read. VoxVulgi makes no request to X in this version.";
/**
 * WP-0363 (decision out-of-reach; interface.source_words accounts_linked_hint): in place of ACCOUNTS_HINT once accounts are linked
 * to a subject; ACCOUNTS_HINT stays the wording while none is linked or when the count cannot be read.
 */
export const accountsLinkedHint = (n: number) => (n === 1
  ? "Sources of service X from the old job’s roster: never read; VoxVulgi makes no request to X in this version. 1 is linked to a subject and counts in “N of M known sources”."
  : `Sources of service X from the old job’s roster: never read; VoxVulgi makes no request to X in this version. ${groupDigits(n)} are linked to a subject and count in “N of M known sources”.`);
export const OLD_LIST_NOTE = "Links are text; VoxVulgi never opens them.";
export const OUT_OF_REACH = "(out of reach in this version)";
export const nothingNewText = (pictures: number) => `Nothing new: all ${groupDigits(pictures)} pictures of this job are already in VoxVulgi; bringing it in again adds nothing.`;
export const otherDiskText = (jobDisk: string, dataDisk: string) =>
  `Not on one disk (job ${jobDisk}, data folder ${dataDisk}): no hard links. Move the data folder to ${jobDisk} in Options > Diagnostics and check again, or`;
export const copyTickText = (bytes: number, dataDisk: string) => `Copy instead (${bytesText(bytes)} onto ${dataDisk})`;

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const WEEKDAYS = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

/** A claimed day YYYYMMDD as "4 Apr 2026" (with the weekday, "Sat 4 Apr 2026"); "" for 0 or a day that does not exist. */
export function claimDayText(day: number | null | undefined, weekday = false): string {
  const value = Number(day ?? 0);
  if (!Number.isInteger(value) || value <= 0) return "";
  const year = Math.floor(value / 10_000);
  const month = Math.floor(value / 100) % 100;
  const date = value % 100;
  const utc = new Date(Date.UTC(year, month - 1, date));
  if (month < 1 || month > 12 || utc.getUTCFullYear() !== year || utc.getUTCMonth() !== month - 1 || utc.getUTCDate() !== date) return "";
  return `${weekday ? `${WEEKDAYS[utc.getUTCDay()]} ` : ""}${date} ${MONTHS[month - 1]} ${year}`;
}

/** "3.52 GB", "540 MB", "12 KB", "512 bytes", "0": decimal units as the plan counts the job (3.52 GB). */
export function bytesText(bytes: number | null | undefined): string {
  const value = Math.max(0, Number(bytes ?? 0) || 0);
  if (value === 0) return "0";
  if (value >= 1e9) return `${(value / 1e9).toFixed(2)} GB`;
  if (value >= 1e6) return `${groupDigits(Math.round(value / 1e6))} MB`;
  if (value >= 1e3) return `${groupDigits(Math.round(value / 1e3))} KB`;
  return `${groupDigits(value)} ${value === 1 ? "byte" : "bytes"}`;
}

/** "1 h 46 min", "58 min", "under a minute". */
export function minutesText(ms: number | null | undefined): string {
  const value = Math.max(0, Number(ms ?? 0) || 0);
  const minutes = Math.round(value / 60_000);
  if (minutes < 1) return "under a minute";
  if (minutes < 60) return `${minutes} min`;
  return `${Math.floor(minutes / 60)} h ${minutes % 60} min`;
}

export const picturesText = (count: number) => `${groupDigits(count)} ${count === 1 ? "picture" : "pictures"}`;
export const filesNoListText = (count: number) => `${groupDigits(count)} ${count === 1 ? "file" : "files"} no list names`;
export const unlistedTickText = (count: number) => `Also bring in ${filesNoListText(count)}`;
export const startButtonText = (count: number) => `Bring in ${picturesText(count)}`;

/** VV-0365-POLICY-042 (a): N is what this run brings in: the pictures to register, and with the tick the files no list names. */
export const startCount = (report: AdoptReport, unlisted: boolean) => Math.max(0, report.pictures.to_register) + (unlisted ? Math.max(0, report.pictures.not_listed) : 0);

/** The drive of a path ("D:" from "D:\\Projects\\..."), else its first part. */
export function diskOf(path: string): string {
  const value = path.replace(/^\\\\\?\\/, "");
  const drive = /^([A-Za-z]:)/.exec(value);
  if (drive) return drive[1].toUpperCase();
  return value.split(/[\\/]/).find(Boolean) ?? value;
}
/** data_folder_disk without a trailing separator ("C:\\" reads "C:"). */
export const diskText = (disk: string | null | undefined) => (disk ?? "").replace(/[\\/]+$/, "") || "its disk";

/** "Checking 1,240 of 5,303 pictures…" (VV-0365-POLICY-005). */
export function checkingText(progress: AdoptProgress | null): string {
  if (!progress || progress.total <= 0) return "Checking pictures…";
  return `Checking ${groupDigits(Math.min(progress.done, progress.total))} of ${groupDigits(progress.total)} pictures…`;
}

/** "Bringing in 2,140 of 5,303 · 1.1 s each · about 58 min left" (VV-0365-POLICY-020), the measured rate when there is one. */
export function bringingText(progress: AdoptProgress | null): string {
  if (!progress || progress.total <= 0) return "Bringing in…";
  const done = Math.min(progress.done, progress.total);
  const parts = [`Bringing in ${groupDigits(done)} of ${groupDigits(progress.total)}`];
  if (progress.per_item_ms) {
    parts.push(`${(progress.per_item_ms / 1000).toFixed(1)} s each`);
    parts.push(`about ${minutesText((progress.total - done) * progress.per_item_ms)} left`);
  }
  return parts.join(" · ");
}

/** "Brought in 4,760 pictures and 543 of your rejects (hidden) from" (VV-0365-POLICY-022); the label follows. */
export function broughtInText(report: Pick<AdoptRunReport, "captures_written" | "hidden_set"> | null): string {
  const hidden = Math.max(0, report?.hidden_set ?? 0);
  const visible = Math.max(0, (report?.captures_written ?? 0) - hidden);
  return `Brought in ${picturesText(visible)} and ${groupDigits(hidden)} of your rejects (hidden) from`;
}

/** "kept 4,105 · your rejects hidden 543 · small 655 · known before 0 · failed 0" (VV-0365-POLICY-024). */
export const batchCountsText = (batch: Pick<AdoptBatch, "counts" | "failed">) =>
  `kept ${groupDigits(batch.counts.kept)} · your rejects hidden ${groupDigits(batch.counts.rejects_hidden)} · small ${groupDigits(batch.counts.small)} · known before ${groupDigits(batch.counts.known_before)} · failed ${groupDigits(batch.failed)}`;

/** A batch whose state is running with no live run shows Stopped (crash or close; decision batch). */
export function batchStopped(batch: Pick<AdoptBatch, "state" | "run_id">): boolean {
  return batch.state === "stopped" || (batch.state === "running" && !batch.run_id);
}
export function batchStateText(batch: Pick<AdoptBatch, "state" | "run_id" | "counts" | "planned">): string {
  if (batchStopped(batch)) return `Stopped at ${groupDigits(batch.counts.total)} of ${groupDigits(batch.planned)}`;
  return batch.state === "running" ? "Running" : "Done";
}
export const accountsText = (count: number) => `Accounts named in the old job: ${groupDigits(count)}`;
