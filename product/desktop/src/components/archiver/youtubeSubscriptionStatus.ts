export type YoutubeSubscriptionOverview = {
  library_counts: Record<string, number> | null;
  checks_queued: number;
  checks_running: number;
  downloads_queued: number;
  downloads_running: number;
  queued_check_ids: string[];
};

export type YoutubeSubscriptionStatus =
  | "deleted" | "stopped" | "unavailable" | "downloading" | "checking"
  | "waiting" | "attention" | "retrying" | "up_to_date" | "last_checked"
  | "never_checked" | "unknown";

export const youtubeSubscriptionStatusLabels: Record<YoutubeSubscriptionStatus, string> = {
  deleted: "Deleted",
  stopped: "Stopped",
  unavailable: "Unavailable",
  downloading: "Download running",
  checking: "Checking",
  waiting: "Waiting",
  attention: "Needs attention",
  retrying: "Retrying",
  up_to_date: "Up to date",
  last_checked: "Last checked",
  never_checked: "Never checked",
  unknown: "Status unavailable",
};

type SourceState = {
  source_status: "normal" | "unavailable" | "deleted";
  active: boolean;
  stopped_at_ms?: number | null;
  last_checked_at_ms?: number | null;
  last_new_found?: number | null;
  last_refresh_queued?: number | null;
  last_error_at_ms: number | null;
  next_allowed_refresh_at_ms: number | null;
  refresh_interval_minutes: number;
};

type Activity = { running: number; queued: number; isRefreshing: boolean };

export function youtubeSubscriptionStatus(
  source: SourceState,
  activity: Activity,
  checkQueued: boolean,
  failureOwner: "you" | "app" | undefined,
  workConfirmed: boolean,
  summaryConfirmed: boolean,
  now: number,
): YoutubeSubscriptionStatus {
  if (source.source_status === "deleted") return "deleted";
  if (activity.running > 0) return "downloading";
  if (activity.isRefreshing) return "checking";
  if (source.stopped_at_ms || !source.active) return "stopped";
  if (source.source_status === "unavailable") return "unavailable";
  if (failureOwner === "you") return "attention";
  if (failureOwner === "app" || (source.next_allowed_refresh_at_ms ?? 0) > now) return "retrying";
  if (checkQueued || activity.queued > 0) return "waiting";
  const checkedAt = source.last_checked_at_ms;
  if (checkedAt) {
    if (workConfirmed && summaryConfirmed && !source.last_error_at_ms
      && source.last_new_found === 0 && source.last_refresh_queued === 0
      && now - checkedAt < source.refresh_interval_minutes * 60_000) return "up_to_date";
    return "last_checked";
  }
  return summaryConfirmed && workConfirmed ? "never_checked" : "unknown";
}

export function isYoutubeSubscriptionOverview(value: YoutubeSubscriptionOverview): boolean {
  const validCount = (count: number) => Number.isSafeInteger(count) && count >= 0;
  return !!value && validCount(value.checks_queued) && validCount(value.checks_running)
    && validCount(value.downloads_queued) && validCount(value.downloads_running)
    && Array.isArray(value.queued_check_ids) && value.queued_check_ids.every((id) => typeof id === "string")
    && (value.library_counts === null || (!!value.library_counts && typeof value.library_counts === "object"
      && !Array.isArray(value.library_counts) && Object.values(value.library_counts).every(validCount)));
}
