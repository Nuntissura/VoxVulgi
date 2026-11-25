import { classifyFailure, type FailureState } from "./failureStates";

export type ActivityJob = {
  id: string; target_title: string | null; job_type: string; status: string;
  progress: number; error: string | null; params_json: string; track: string;
  // WP-0321 S6: downloads reopen the same row on retry, so this stays null there; use
  // attempt_no > 1 to detect a retried download. Other job types still populate it.
  retry_replacement_job_id?: string | null;
  attempt_no?: number;
  finished_at_ms?: number | null;
  auto_retry_not_before_ms?: number | null;
  auto_retry_class?: string | null;
  wait_reason?: string | null;
};
export type LiveActivity = {
  updated_at_ms: number; phase: string; title: string | null;
  transfer_updated_at_ms?: number;
  downloaded_bytes: number | null; total_bytes: number | null;
  speed: number | null; eta: number | null; lines: string[];
};
export type ArchiveQuality = { state: string; width: number; height: number; fps: number | null;
  subtitles: { language: string; kind: string }[]; english_available: boolean; original_available: boolean | null };
export type ActivityRow = { job: ActivityJob; live: LiveActivity | null; quality?: ArchiveQuality | null };

/** "Stop" belongs to subscriptions; this ends one job. */
export function cancelJobLabel(jobType: string): string {
  if (jobType.startsWith("download_")) return "Cancel download";
  return /_subscription_refresh_v1$|_discovery_v1$/.test(jobType) ? "Cancel check" : "Cancel job";
}

type MediaOutcome =
  | { kind: "scheduled"; notBeforeMs: number; attempt: number; limit: number; reason: string }
  | { kind: "stopped"; outcome: "exhausted" | "unverified"; reason: string }
  | { kind: "image_partial"; failed: number; saved: number; reason: string };

export type DownloadFailureJob = Pick<ActivityJob, "error" | "job_type" | "status" | "finished_at_ms"> & { track?: string | null };
type DownloadFailurePresentation =
  | { kind: "partial"; status: string; summary: string; reason: string }
  | { kind: "failure"; failure: FailureState; reason: string; retryText: string | null };

export function isYoutubeDownloadTrack(track: string | null | undefined): boolean {
  return track === "youtube_single" || track === "youtube_recurring";
}

export function isMediaDownloadJob(job: Pick<DownloadFailureJob, "job_type">): boolean {
  return job.job_type === "download_direct_url" || job.job_type === "download_image_batch";
}

export function parseMediaOutcome(error: string): MediaOutcome | null {
  const scheduled = /^\[media-retry:([1-9]\d{0,15}):([12]):(2)\] (\S[\s\S]*)$/.exec(error);
  if (scheduled) {
    const notBeforeMs = Number(scheduled[1]);
    if (Number.isSafeInteger(notBeforeMs) && Number.isFinite(new Date(notBeforeMs).getTime())) {
      return { kind: "scheduled", notBeforeMs, attempt: Number(scheduled[2]), limit: Number(scheduled[3]), reason: scheduled[4] };
    }
  }
  const stopped = /^\[media-retry-stopped:(exhausted|unverified)\] (\S[\s\S]*)$/.exec(error);
  if (stopped && (stopped[1] === "exhausted" || stopped[1] === "unverified")) {
    return { kind: "stopped", outcome: stopped[1], reason: stopped[2] };
  }
  const partial = /^\[media-image-partial:([1-9]\d{0,15}):(0|[1-9]\d{0,15})\] (\S[\s\S]*)$/.exec(error);
  if (partial) {
    const failed = Number(partial[1]);
    const saved = Number(partial[2]);
    if (Number.isSafeInteger(failed) && Number.isSafeInteger(saved)) {
      return { kind: "image_partial", failed, saved, reason: partial[3] };
    }
  }
  return null;
}

function classifyDownloadFailure(reason: string, track: string | null | undefined): FailureState {
  const failure = classifyFailure(reason);
  const knownFailure = { ...failure, appWillDo: undefined, requirement: failure.yourFix ?? "" };
  const neutral = (label: string, whatHappened: string): FailureState => ({
    ...knownFailure, label, whatHappened, yourFix: undefined, requirement: "",
  });

  if (/youtube_po_provider_unavailable|localhost PO provider/i.test(reason)) {
    return neutral("YouTube download helper unavailable", "VoxVulgi could not reach its local YouTube download helper.");
  }
  if (isYoutubeDownloadTrack(track) && /youtube.*cooldown|adaptive_youtube_cooldown/i.test(reason)) {
    return neutral("YouTube cooldown", "YouTube requests were paused by VoxVulgi's download protection.");
  }
  if (/invalid (?:media )?(?:url|link)|unsupported url|wrong (?:url|link)/i.test(reason)) {
    return neutral("Link could not be resolved", "VoxVulgi could not identify the requested media from this link.");
  }
  if (/video (?:was |has been )?deleted|video (?:was |has been )?removed|video unavailable/i.test(reason)) {
    return neutral("Video unavailable", "The source reported that the requested video was unavailable.");
  }
  switch (failure.kind) {
    case "app_busy":
      return neutral(failure.label, "VoxVulgi's database could not complete the operation.");
    case "youtube_not_responding":
      return neutral("Connection problem", "The download timed out or the connection was interrupted.");
    case "youtube_blocked":
      return isYoutubeDownloadTrack(track) ? knownFailure : neutral("Request limited by the source", "The source limited requests or required an access check.");
    case "youtube_helper":
      return neutral("Download tool problem", "A tool required to download or save this item failed to start or complete its work.");
    case "sign_in_rejected":
      if (isYoutubeDownloadTrack(track) && /cookies? (?:were|was) rejected|auth is blocked|login required/i.test(reason)) {
        return knownFailure;
      }
      return neutral("Access denied by the source", "The source did not grant access to the requested media.");
    case "source_gone":
      return neutral("Source could not be found", "The source reported that the requested link or resource could not be found.");
    case "wrong_link":
      return neutral("Link could not be read", "The source link points to a page VoxVulgi could not read as media.");
    case "internal":
      return neutral("Download could not be completed", "VoxVulgi did not get a usable output from this attempt.");
    default:
      return knownFailure;
  }
}

export function downloadFailurePresentation(job: DownloadFailureJob): DownloadFailurePresentation | null {
  if (!isMediaDownloadJob(job)) return null;
  const rawError = job.error?.trim() ?? "";
  const retry = parseMediaOutcome(rawError);
  if (retry?.kind === "image_partial" && job.status === "succeeded" && job.job_type === "download_image_batch") {
    return {
      kind: "partial",
      status: "Completed with image failures",
      summary: `${retry.failed} image${retry.failed === 1 ? "" : "s"} failed · ${retry.saved} saved`,
      reason: retry.reason,
    };
  }
  const terminal = job.status === "failed" || job.status === "canceled";
  const activeRetry = retry?.kind === "scheduled" && (job.status === "queued" || job.status === "running");
  if (!rawError || (!terminal && !activeRetry)) return null;

  const reason = retry?.reason ?? rawError;
  let retryText: string | null = null;
  if (activeRetry) {
    const attempt = `${retry.attempt} of ${retry.limit}`;
    retryText = job.status === "running" && job.job_type !== "download_image_batch"
      ? `Automatic retry ${attempt} in progress`
      : `Automatic retry ${attempt} scheduled. Eligible after ${new Date(retry.notBeforeMs).toLocaleString()}.`;
  } else if (job.status === "failed" && retry?.kind === "stopped") {
    retryText = retry.outcome === "exhausted"
      ? "Quick automatic retries used up"
      : "Quick automatic retries stopped · Original media could not be verified";
  }
  return { kind: "failure", failure: classifyDownloadFailure(reason, job.track), reason, retryText };
}
export function activityTitle({ job, live }: ActivityRow): string {
  if (live?.title) return live.title;
  if (job.target_title) return job.target_title;
  try {
    const p = JSON.parse(job.params_json);
    if (typeof p.title === "string" && p.title.trim()) return p.title;
    if (typeof p.url === "string") {
      const url = new URL(p.url);
      // Never display embedded authentication or signed query parameters as the title fallback.
      const videoId = /(^|\.)youtube\.com$/i.test(url.hostname) ? url.searchParams.get("v") : null;
      return `${url.hostname}${url.pathname}${videoId ? ` · ${videoId}` : ""}`;
    }
  } catch { /* Missing metadata remains explicit. */ }
  return job.job_type.includes("subscription") ? "Checking a subscription" : "Title not available yet";
}
export function transferPercent(live: LiveActivity | null): number | null {
  if (live?.phase !== "downloading" || live.total_bytes == null || live.downloaded_bytes == null || live.total_bytes <= 0) return null;
  return Math.min(100, Math.max(0, 100 * live.downloaded_bytes / live.total_bytes));
}
export function activityStage({ job, live }: ActivityRow): string {
  if (job.status === "queued") return "Waiting to start";
  if (job.status === "succeeded") {
    const outcome = downloadFailurePresentation(job);
    return outcome?.kind === "partial" ? outcome.status : "Finished";
  }
  if (job.status === "failed") return "Failed";
  if (job.status === "canceled") return "Stopped";
  if (live?.phase === "downloading") return "Downloading";
  if (live?.phase === "processing") return "Preparing the saved media";
  if (live?.phase === "waiting") return "Waiting before the next request";
  if (live?.phase === "indexing") return "Indexing available media";
  if (live?.phase === "resolving_dates") return "Checking publication dates before downloading";
  if (live?.phase === "preflight") return "Checking saved and deleted media";
  if (live?.phase === "ready") return "Index ready · adding downloads";
  if (live?.phase === "held") return "Some indexed media needs attention";
  if (job.job_type.includes("subscription")) return "Checking for new media";
  if (job.job_type === "download_image_batch") return "Collecting images";
  return live ? "Preparing download" : "Running · live detail unavailable";
}

export function activityPhaseMessage({ job, live }: ActivityRow): string | null {
  if (job.status !== "running" || !live || !["indexing", "resolving_dates", "preflight", "ready", "held"].includes(live.phase)) return null;
  const last = live.lines[live.lines.length - 1];
  return last ? last.replace(/^\d+  /, "") : null;
}
export function formatBytes(value: number): string {
  const units = ["B", "KB", "MB", "GB"];
  let index = 0;
  while (value >= 1024 && index < units.length - 1) { value /= 1024; index++; }
  return `${value.toFixed(index > 0 ? 1 : 0)} ${units[index]}`;
}
