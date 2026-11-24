import type { DisplayJobTrack } from "./archiverRuntime";

export const SINGLE_VIDEO_SUMMARY_ID = "__single_videos_no_subscription__";

export function jobsSearchScope(track: DisplayJobTrack | "all", sourceId: string | null) {
  return sourceId === SINGLE_VIDEO_SUMMARY_ID
    ? { track: "youtube_single" as const, subscriptionId: null }
    : { track, subscriptionId: sourceId };
}
