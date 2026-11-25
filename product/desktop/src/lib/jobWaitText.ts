// What a queued or failed job waits for, in plain words (WP-0354 K4, K5). The engine's codes are
// never shown.

export type WaitingJob = {
  status: string;
  auto_retry_not_before_ms?: number | null;
  auto_retry_class?: string | null;
  wait_reason?: string | null;
};

const QUEUED: Record<string, string> = {
  subscription_stopped: "Waiting: its subscription is stopped. It runs when you restart the subscription.",
  subscription_paused: "Waiting: its subscription is paused. It runs when the subscription is active again.",
  subscription_deleted: "Waiting: its subscription is marked deleted. It runs when the subscription is set back to normal.",
};

const ENDED: Record<string, string> = {
  removed: "Not tried again: you removed this video.",
  library_record: "Not tried again by itself: the library already has a record of this video.",
  source_check: "Tried again with the next check of its source, unless you stopped that source.",
  source_gone: "Not tried again: its source is no longer saved.",
};

// Why a download of the earlier database cannot run as it is stored. The engine has the same
// sentences (`surreal_desktop_migrated_retry.rs`).
const REASONS: Record<string, string> = {
  invalid_parameters: "its saved settings cannot be read",
  missing_url: "no address is saved with it",
  unsupported_url: "its saved address is not a video, post or page this version downloads",
  missing_exact_identity: "its saved address does not match the video it belongs to",
  explicit_output: "its saved folder cannot be used",
  job_authentication: "its own saved sign-in cannot be used by this version",
  recurring_download: "it belongs to a subscription but is not stored with one",
  refresh_parent_invalid: "the check that found it is not recorded",
  unsupported_job: "this version does not run this kind of job",
  invalid_attempt: "its attempt number cannot be read",
  removed: "you removed this video",
  library_record: "the library already has a record of this video",
  other_job: "another job downloads this video",
};

/** The sentence under a queued or failed job; null when there is nothing to tell. */
export function jobWaitText(job: WaitingJob, now = Date.now()): string | null {
  if (job.status === "queued") {
    if (job.wait_reason?.startsWith("migrated_")) {
      const reason = REASONS[job.wait_reason.slice("migrated_".length)] ?? "its saved settings cannot be used";
      return `Cannot start: ${reason}. Cancel it to add it again.`;
    }
    return job.wait_reason ? QUEUED[job.wait_reason] ?? "Waiting for its subscription." : null;
  }
  if (job.status !== "failed") return null;
  const next = job.auto_retry_not_before_ms;
  if (next) {
    const needs = job.wait_reason === "sign_in_needed" ? "Needs a YouTube sign-in: connect YouTube in Options. " : "";
    return needs + (next > now ? `Next automatic try: ${new Date(next).toLocaleString()}.` : "The next automatic try is due.");
  }
  const ended = job.auto_retry_class?.startsWith("ended:") ? job.auto_retry_class.slice("ended:".length) : null;
  if (!ended) return null;
  return ENDED[ended] ?? (REASONS[ended] ? `Not tried again: ${REASONS[ended]}.` : "Not tried again by itself.");
}
