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
  restore: "Not tried again by itself: use Restore and redownload.",
};

/** The sentence under a queued or failed job; null when there is nothing to tell. */
export function jobWaitText(job: WaitingJob, now = Date.now()): string | null {
  if (job.status === "queued") {
    return job.wait_reason ? QUEUED[job.wait_reason] ?? "Waiting for its subscription." : null;
  }
  if (job.status !== "failed") return null;
  const next = job.auto_retry_not_before_ms;
  if (next) {
    return next > now ? `Next automatic try: ${new Date(next).toLocaleString()}.` : "The next automatic try is due.";
  }
  const ended = job.auto_retry_class?.startsWith("ended:") ? job.auto_retry_class.slice("ended:".length) : null;
  return ended ? ENDED[ended] ?? "Not tried again by itself." : null;
}
