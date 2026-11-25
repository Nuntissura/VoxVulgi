import { DownloadActivity } from "../components/DownloadActivity";
import { ArchiverLaneTabs } from "../components/archiver/ArchiverLaneTabs";
import { SubscriptionEntry } from "../components/archiver/SubscriptionEntry";
import { SubscriptionTools } from "../components/archiver/SubscriptionTools";
import { SubscriptionBrowser } from "../components/archiver/SubscriptionBrowser";
import { SubscriptionStatusScreen } from "../components/archiver/SubscriptionStatusScreen";
import youtubeLogo from "../assets/youtube-logo.png";
import { MediaLibraryResultStatus, MediaLibraryTools } from "../components/archiver/MediaLibraryTools";
import { VirtualCollection } from "../components/VirtualCollection";
import { useCollectionColumns } from "../lib/useCollectionColumns";
import { usePagedRows } from "../lib/usePagedRows";
import { createLibraryCollection, libraryCollectionReader, type LibraryGroupingItem } from "../lib/libraryCollection";
import { ImageSubscriptions } from "../components/archiver/ImageSubscriptions";
import { SubscriptionStopButton } from "../components/archiver/SubscriptionStopButton";
import { SubscriptionWaitLine } from "../components/archiver/SubscriptionWaitLine";
import { SubscriptionMedia } from "../components/archiver/SubscriptionMedia";
import { MediaDestination } from "../components/archiver/MediaDestination";
import { SubscriptionIndexStatus } from "../components/archiver/SubscriptionIndexStatus";
import { SinglesBatchResults } from "../components/archiver/SinglesBatchResults";
import { FileDeletionResults, type LibraryFileDeleteReceipt } from "../components/archiver/FileDeletionResults";
import { ThumbnailPreview } from "../components/archiver/ThumbnailPreview";
import { mediaLibraryMatchLabel, MediaLibraryRow } from "../components/archiver/MediaLibraryRow";
import { MediaLibraryInspector } from "../components/archiver/MediaLibraryInspector";
import { MediaLibraryItemActivity } from "../components/archiver/MediaLibraryItemActivity";
import { isLibraryAvailability, MediaLibrarySavedViews, type LibraryAvailability, type MediaLibraryView } from "../components/archiver/MediaLibrarySavedViews";
import type { LibraryItem } from "../components/archiver/libraryTypes";
import {
  type CSSProperties,
  type Dispatch,
  type SetStateAction,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { invoke } from "@tauri-apps/api/core";
import { confirm, open, save } from "@tauri-apps/plugin-dialog";
import { openUrl } from "@tauri-apps/plugin-opener";
import { copyPathToClipboard, openPathBestEffort, revealPath } from "../lib/pathOpener";
import { safeLocalStorageGet, safeLocalStorageSet } from "../lib/persist";
import { diagnosticsTrace } from "../lib/diagnosticsTrace";
import {
  inferArchiverMediaKind,
  isCanonicalYoutubeSingleVideoItem,
  jobTrackLabel,
} from "../lib/archiverRuntime";
import {
  featureRootStatus,
  refreshSharedDownloadDirStatus,
  useSharedDownloadDirStatus,
} from "../lib/sharedDownloadDir";
import { fileName, joinPath, parentPath } from "../lib/pathUtils";
// WP-0264/WP-0322: shared failure-state classifier (subscription panel + Jobs use the same rules).
import { classifyFailure, historyReadRetryDelay, type FailureState } from "../lib/failureStates";
import { FailureExplainer, type FailureActionHandlers } from "../components/FailureExplainer";
import { youtubeGateText, type YoutubeGateSnapshot } from "../lib/youtubeGateText";
import { shouldOfferSelectedDownloadStart, selectedDownloadStartMessage } from "../lib/selectedDownloadStart";
import { usePollingLoop } from "../lib/activity";
import { isProjectionRequestCurrent } from "../lib/projectionFreshness";
import { loadSubscriptionSummaryProjection, retainUnchangedProjection } from "../lib/subscriptionMediaProjection";
import { reconcileSinglesBatchResults, unfinishedSinglesBatchResults, type SinglesBatchInputResult } from "../lib/singlesBatchResults";
import {
  titleProvenanceLabel,
  type CanonicalTitleProjection,
} from "../lib/providerMetadata";



type DownloadLineageBackfillState = {
  complete: boolean;
  has_more: boolean;
  cursor_job_rowid: number;
  remaining_candidates: number;
};

// WP-0270: preserve engine routing in the immediate enqueue receipt instead
// of reconstructing a track from the submitted URL.
type EnqueuedJobReceipt = {
  id: string;
  track?: string | null;
};

type SinglesEnqueuedJob = EnqueuedJobReceipt & { attempt_no: number; params_json: string };

function summarizeEnqueuedTracks(jobs: EnqueuedJobReceipt[]): string {
  const counts = new Map<string, number>();
  for (const job of jobs) {
    const label = jobTrackLabel(job.track);
    counts.set(label, (counts.get(label) ?? 0) + 1);
  }
  return Array.from(counts.entries())
    .map(([label, count]) => `${label} ×${count}`)
    .join(" · ");
}

type YoutubeSingleHistoryPage = {
  canonical_total: number;
  filtered_total: number;
  unclassified_total: number | null;
  items: LibraryItem[];
  backfill: DownloadLineageBackfillState;
};



type LiveSingleJob = CanonicalTitleProjection & {
  id: string;
  batch_id: string | null;
  status: "queued" | "running";
  progress: number;
  params_json: string;
  created_at_ms: number;
  started_at_ms: number | null;
  track: string;
};

type JobsTrackActivityPage = {
  jobs: LiveSingleJob[];
  queued: number;
  running: number;
  active_total: number;
  limit: number;
  offset: number;
  has_more: boolean;
  generated_at_ms: number;
};

type DownloadPreflightRow = {
  input_index: number;
  url: string;
  status: "ready" | "active" | "present" | "missing" | "operator_deleted" | "playlist_excluded" | "storage_unreachable" | "storage_slow" | "invalid" | "duplicate_input";
  service: string | null;
  media_id: string | null;
  library_item_id: string | null;
  library_title: string | null;
  media_path: string | null;
  active_job_id: string | null;
  failed_url: string | null;
  last_error: string | null;
  observation_state: string | null;
  observation_observed_at_ms: number | null;
  observation_source: string | null;
  observation_duration_ms: number | null;
  observation_age_ms: number | null;
  observation_refresh_in_ms: number | null;
};

function liveSingleSourceUrl(job: LiveSingleJob): string {
  try {
    const value = JSON.parse(job.params_json) as { url?: unknown };
    return typeof value.url === "string" ? value.url : "";
  } catch {
    return "";
  }
}



type ManualDeletedRedownloadReceipt = {
  requested: number;
  queued: number;
  failed: number;
  batch_id: string;
};

const DEFAULT_BROWSER_COOKIE_SOURCE = "firefox";
const browserCookieSourceOptions = [
  { value: "", label: "Choose browser" },
  { value: "firefox", label: "Firefox (default)" },
  { value: "chrome", label: "Chrome" },
  { value: "edge", label: "Edge" },
  { value: "opera", label: "Opera" },
];

function isOperatorDeletedItem(item: LibraryItem): boolean {
  return item.file_status === "operator_deleted" || item.file_status === "delete_pending";
}

function formatDuration(ms: number | null): string {
  if (ms === null) return "-";
  const totalSeconds = Math.max(0, Math.round(ms / 1000));
  const seconds = totalSeconds % 60;
  const minutes = Math.floor(totalSeconds / 60) % 60;
  const hours = Math.floor(totalSeconds / 3600);
  const parts = [hours, minutes, seconds].map((v) => String(v).padStart(2, "0"));
  return hours > 0 ? parts.join(":") : parts.slice(1).join(":");
}

function inferMediaKind(item: LibraryItem): "video" | "image" | "audio" | "other" {
  return inferArchiverMediaKind(item);
}

function isInstagramLibraryItem(item: LibraryItem): boolean {
  const haystack = `${item.source_type} ${item.source_uri} ${item.media_path} ${item.title}`
    .toLowerCase()
    .trim();
  return haystack.includes("instagram") || haystack.includes("cdninstagram");
}

type LibraryContainerMeta = {
  providerLabel: string;
  containerKind: "subscription" | "playlist" | "folder" | "single_file";
  containerKindLabel: string;
  containerLabel: string;
  groupKey: string;
  groupLabel: string;
};

function inferProviderLabel(item: LibraryGroupingItem): string {
  if (item.canonical_service === "youtube") return "YouTube";
  if (item.canonical_service === "instagram") return "Instagram";
  if (item.canonical_service === "pinterest") return "Pinterest";
  const sourceUri = (item.source_uri ?? "").toLowerCase();
  const sourceType = (item.source_type ?? "").toLowerCase();
  const mediaPath = (item.media_path ?? "").toLowerCase();
  if (sourceUri.includes("youtube.com") || sourceUri.includes("youtu.be") || sourceType.includes("youtube")) {
    return "YouTube";
  }
  if (sourceUri.includes("instagram.com") || sourceType.includes("instagram") || mediaPath.includes("\\instagram\\") || mediaPath.includes("/instagram/")) {
    return "Instagram";
  }
  if (sourceUri.includes("tiktok.com") || sourceType.includes("tiktok") || mediaPath.includes("\\tiktok\\") || mediaPath.includes("/tiktok/")) {
    return "TikTok";
  }
  if (sourceUri.includes("pinterest.") || sourceType.includes("pinterest")) {
    return "Pinterest";
  }
  if (sourceType.includes("import") || sourceType.includes("local")) {
    return "Local import";
  }
  return sourceType || "Local file";
}

function inferSubscriptionProvider(url: string | null | undefined): "youtube" | "instagram" | "tiktok" | "other" {
  if (!url) return "other";
  const u = url.toLowerCase();
  if (u.includes("youtube.com") || u.includes("youtu.be")) return "youtube";
  if (u.includes("instagram.com") || u.includes("instagr.am")) return "instagram";
  if (u.includes("tiktok.com")) return "tiktok";
  return "other";
}

function inferSubscriptionType(url: string): "Channel" | "Shorts" | "Playlist" | "Profile" | "Reels" | "URL" {
  const lower = url.toLowerCase();
  if (lower.includes("instagram.com") || lower.includes("instagr.am")) {
    if (/\/reels?\b/.test(lower)) return "Reels";
    return "Profile";
  }
  if (lower.includes("tiktok.com")) {
    if (/\/video\b/.test(lower)) return "URL";
    return "Profile";
  }
  if (/\/shorts\b/.test(lower) || /\/@[^/]+\/shorts/.test(lower)) return "Shorts";
  if (/[?&]list=/.test(lower)) return "Playlist";
  if (/\/@/.test(lower) || /\/(?:channel|c|user)\//.test(lower)) return "Channel";
  return "URL";
}

function describeRecurringTarget(
  outputDirOverride: string | null,
  defaultRoot: string,
  folderMap: string,
) {
  const pinned = (outputDirOverride ?? "").trim();
  if (pinned) {
    const normalizedDefault = (defaultRoot ?? "").trim().toLowerCase();
    const looksExternalPinned =
      !normalizedDefault || !pinned.toLowerCase().startsWith(normalizedDefault);
    return {
      mode: looksExternalPinned ? "Pinned NAS target" : "Pinned custom target",
      path: pinned,
    };
  }
  return {
    mode: "Managed under current root",
    path: joinPath(defaultRoot, folderMap || ""),
  };
}

// WP-0255: small presentation helpers for the subscription manager (master-detail).
function formatTimeAgo(ms: number | null | undefined): string {
  if (!ms) return "never";
  const diff = Date.now() - ms;
  if (diff < 60_000) return "just now";
  const min = Math.floor(diff / 60_000);
  if (min < 60) return `${min}m ago`;
  const hr = Math.floor(min / 60);
  if (hr < 24) return `${hr}h ago`;
  const days = Math.floor(hr / 24);
  return `${days}d ago`;
}

// Storage stays in minutes; the UI reads/edits in hours (operator: uploads aren't that frequent).
function formatRefreshIntervalHours(minutes: number): string {
  const hours = minutes / 60;
  if (hours >= 24 && hours % 24 === 0) {
    const days = hours / 24;
    return `${days} day${days > 1 ? "s" : ""}`;
  }
  if (Number.isInteger(hours)) return `every ${hours}h`;
  return `every ${hours.toFixed(1)}h`;
}
// pane and Jobs showed nothing. Truthful states:
//   - "checking"    -> being refreshed/enumerated (activeRefreshSubIds or the activity "checking"
//                      phase). Refresh only, NOT downloading.
//   - "downloading" -> a download job is actually RUNNING for this subscription (running > 0).
//   - "waiting"     -> videos are queued for this subscription but none are running yet.
//   - "error"       -> failing refreshes / in backoff.
//   - "idle"        -> nothing in flight.
type SubscriptionRunState =
  | "deleted"
  | "stopped"
  | "unavailable"
  | "checking"
  | "downloading"
  | "waiting"
  | "error"
  | "idle";

// Resolved, truthful per-subscription activity used to drive the pill and the live counts.
type ResolvedSubscriptionActivity = {
  isRefreshing: boolean;
  running: number;
  queued: number;
  checking: boolean;
};

function subscriptionRunState(
  sub: {
    source_status: YoutubeSubscriptionSourceStatus;
    consecutive_failures: number;
    next_allowed_refresh_at_ms: number | null;
    stopped_at_ms?: number | null;
  },
  activity: ResolvedSubscriptionActivity,
): SubscriptionRunState {
  if (sub.source_status === "deleted") return "deleted";
  // Downloading ONLY when a download job is actually running for this subscription.
  if (activity.running > 0) return "downloading";
  // Checking ONLY while enumerating/refreshing — never for queued-but-not-running downloads.
  if (activity.isRefreshing || activity.checking) return "checking";
  // Stopped by the operator: what is still running was shown above, the rest waits.
  if (sub.stopped_at_ms) return "stopped";
  // Queued with nothing running yet reads as "Waiting", not "Downloading".
  if (activity.queued > 0) return "waiting";
  if (sub.source_status === "unavailable") return "unavailable";
  if (
    sub.consecutive_failures > 0 ||
    (sub.next_allowed_refresh_at_ms != null && sub.next_allowed_refresh_at_ms > Date.now())
  ) {
    return "error";
  }
  return "idle";
}

// Presentation for the run-state pill + progress bar. App.css only ships idle/downloading/error
// palettes; the two new truthful states (checking, waiting) reuse an existing class and layer a
// distinct inline color so no CSS edit is required (this file is the only edit surface this run).
function subscriptionRunPresentation(state: SubscriptionRunState): {
  label: string;
  pillClassName: string;
  pillStyle?: CSSProperties;
  barClassName: string;
  barStyle?: CSSProperties;
} {
  switch (state) {
    case "deleted":
      return {
        label: "Deleted",
        pillClassName: "sub-pill-error",
        pillStyle: { background: "rgba(71, 85, 105, 0.18)", color: "#334155" },
        barClassName: "sub-bar-fill-error",
        barStyle: { background: "#64748b" },
      };
    case "stopped":
      return {
        label: "Stopped",
        pillClassName: "sub-pill-idle",
        pillStyle: { background: "rgba(71, 85, 105, 0.18)", color: "#334155" },
        barClassName: "sub-bar-fill-idle",
        barStyle: { background: "#64748b" },
      };
    case "unavailable":
      return {
        label: "Unavailable",
        pillClassName: "sub-pill-error",
        pillStyle: { background: "rgba(214, 158, 46, 0.18)", color: "#8a6d1a" },
        barClassName: "sub-bar-fill-error",
        barStyle: { background: "#d69e2e" },
      };
    case "downloading":
      return {
        label: "Downloading",
        pillClassName: "sub-pill-downloading",
        barClassName: "sub-bar-fill-downloading",
      };
    case "checking":
      return {
        label: "Checking",
        pillClassName: "sub-pill-idle",
        pillStyle: { background: "rgba(47, 158, 87, 0.16)", color: "#1f7a43" },
        barClassName: "sub-bar-fill-idle",
        barStyle: { background: "#2f9e57" },
      };
    case "waiting":
      return {
        label: "Waiting",
        pillClassName: "sub-pill-idle",
        pillStyle: { background: "rgba(214, 158, 46, 0.18)", color: "#8a6d1a" },
        barClassName: "sub-bar-fill-idle",
        barStyle: { background: "#d69e2e" },
      };
    case "error":
      return {
        label: "Needs attention",
        pillClassName: "sub-pill-error",
        barClassName: "sub-bar-fill-error",
      };
    default:
      return {
        label: "Idle",
        pillClassName: "sub-pill-idle",
        barClassName: "sub-bar-fill-idle",
      };
  }
}

// Resolve the truthful activity for one subscription from all available signals.
// `subscription_download_activity` (a dedicated read-only command that may not be registered this
// run) is authoritative for running/queued download counts; the older youtube_subscriptions_activity
// feed is the fallback when the dedicated command returned nothing for this subscription.
function resolveSubscriptionActivity(
  subId: string,
  isRefreshing: boolean,
  downloadActivity: Record<string, SubscriptionDownloadActivityRow>,
  activity: Record<string, SubscriptionActivityRow>,
): ResolvedSubscriptionActivity {
  const dl = downloadActivity[subId];
  const act = activity[subId];
  const running = dl ? dl.running : act ? act.running : 0;
  const queued = dl ? dl.queued : act ? act.queued : 0;
  const checking = act ? act.phase === "checking" : false;
  return { isRefreshing, running, queued, checking };
}

// WP-0264: compact form of a classifyFailure label for the tight status strip
// (e.g. "Channel/handle not found" -> "handle not found"). Keeps the aggregate
// line short; the full label + requirement still shows on each sub's chip.
function compactFailureLabel(label: string): string {
  switch (label) {
    case "App was busy":
      return "app busy";
    case "YouTube is blocking requests":
      return "youtube blocked";
    case "YouTube sign-in was rejected":
      return "sign-in rejected";
    case "YouTube download helper problem":
      return "helper problem";
    case "YouTube stopped responding":
      return "not responding";
    case "Wrong link for this source":
      return "wrong link";
    case "Source is gone":
      return "source gone";
    case "Members-only or private":
      return "members-only";
    case "Stalled":
      return "stalled";
    case "Could not save the file":
      return "storage";
    case "Instagram checkpoint":
      return "IG checkpoint";
    case "App-internal problem":
      return "internal";
    case "Unrecognized error":
      return "unrecognized";
    case "Unclassified":
      return "unclassified";
    case "Unavailable":
      return "unavailable";
    default:
      return label.toLowerCase();
  }
}

// WP: single source of truth for "which attention bucket a failing subscription falls in".
// A subscription needs attention when it has consecutive failures. The bucket label matches
// the aggregate status-strip breakdown so clicking a category filters to exactly those subs.
// Returns null when the subscription is healthy (no attention needed).
function subscriptionAttentionBucket(sub: {
  source_status: YoutubeSubscriptionSourceStatus;
  consecutive_failures: number;
  last_error_message?: string | null;
}): string | null {
  if (sub.source_status === "deleted") return null;
  if (sub.source_status === "unavailable") return "Source is gone";
  if (sub.consecutive_failures <= 0) return null;
  const state = classifyFailure(sub.last_error_message, { consecutiveFailures: sub.consecutive_failures });
  return state.kind === "ok" ? "Unclassified" : state.label;
}

// WP-0322: the failure state to show for a failing subscription. Classifies the stored error
// into a plain state + required fix + wired actions. A failing sub with NO stored error (older
// data / never persisted) still gets an actionable "Unclassified" state instead of rendering
// nothing, so the operator can always see WHICH subs need attention and HOW to fix them.
// Returns null for healthy subscriptions.
function subscriptionAttentionChip(sub: {
  source_status: YoutubeSubscriptionSourceStatus;
  consecutive_failures: number;
  last_error_message?: string | null;
}): FailureState | null {
  if (sub.source_status === "deleted") return null;
  if (sub.source_status === "unavailable") {
    return {
      kind: "source_gone",
      label: "Source is gone",
      whatHappened:
        "This subscription URL returned HTTP 404. This does not prove its hosting channel was deleted; the URL may be renamed, private, restricted, temporarily unavailable, or undisclosed.",
      whoActs: "you",
      yourFix: "Decide whether to keep it as an archive (stop checking) or mark it deleted. Downloaded videos are kept either way.",
      actions: ["keep_as_archive", "mark_deleted"],
      tone: "warn",
      requirement:
        "This subscription URL returned HTTP 404. This does not prove its hosting channel was deleted; the URL may be renamed, private, restricted, temporarily unavailable, or undisclosed.",
    };
  }
  if (sub.consecutive_failures <= 0) return null;
  const state = classifyFailure(sub.last_error_message, { consecutiveFailures: sub.consecutive_failures });
  if (state.kind === "ok") {
    return {
      kind: "unknown",
      label: "Unclassified",
      whatHappened: "No error detail was stored for the last failure.",
      whoActs: "you",
      yourFix: "Click Retry now to re-check this subscription.",
      actions: ["retry_now"],
      tone: "error",
      requirement: "No error detail stored yet — click Retry now to re-check this subscription.",
    };
  }
  return state;
}

// WP-0322: a failing subscription says who acts instead of a generic "Needs attention".
function whoActsPillPresentation(whoActs: "you" | "app" | null | undefined): { label: string; pillStyle: CSSProperties } {
  return whoActs === "app"
    ? { label: "App retrying", pillStyle: { background: "rgba(71, 85, 105, 0.14)", color: "#334155" } }
    : { label: "Your action needed", pillStyle: { background: "rgba(185, 28, 28, 0.12)", color: "#991b1b" } };
}

function relativeContainerParts(mediaPath: string, downloadRoot: string): string[] {
  const sourceParent = parentPath(mediaPath);
  if (!sourceParent) return [];
  const normalizedRoot = (downloadRoot ?? "").trim().replace(/[\\/]+$/, "");
  if (!normalizedRoot) {
    return sourceParent.split(/[\\/]+/).filter(Boolean);
  }
  const normalizedRootLower = normalizedRoot.toLowerCase();
  const normalizedParent = sourceParent.toLowerCase();
  if (normalizedParent.startsWith(normalizedRootLower)) {
    const relative = sourceParent.slice(normalizedRoot.length).replace(/^[\\/]+/, "");
    return relative.split(/[\\/]+/).filter(Boolean);
  }
  return sourceParent.split(/[\\/]+/).filter(Boolean);
}

function deriveLibraryContainerMeta(item: LibraryGroupingItem, downloadRoot: string): LibraryContainerMeta {
  const sourceUri = (item.source_uri ?? "").trim().toLowerCase();
  const relativeParts = relativeContainerParts(item.media_path, downloadRoot);
  const lowerParts = relativeParts.map((part) => part.toLowerCase());
  const providerLabel = inferProviderLabel(item);

  let containerKind: LibraryContainerMeta["containerKind"] = "single_file";
  let containerKindLabel = "Single file";
  let containerLabel = fileName(item.media_path) || item.title || "Uncategorized";

  const subscriptionsIndex = lowerParts.findIndex((part) => part === "subscriptions");
  const playlistsIndex = lowerParts.findIndex((part) => part === "playlists");
  const videoIndex = lowerParts.findIndex((part) => part === "video");
  const instagramIndex = lowerParts.findIndex((part) => part === "instagram");
  const imagesIndex = lowerParts.findIndex((part) => part === "images");

  if (
    sourceUri.includes("list=") ||
    sourceUri.includes("/playlist") ||
    playlistsIndex >= 0
  ) {
    containerKind = "playlist";
    containerKindLabel = "Playlist";
    const fromPath = playlistsIndex >= 0 ? relativeParts.slice(playlistsIndex + 1) : relativeParts;
    containerLabel = fromPath.slice(0, 2).join(" / ") || item.title || "Playlist";
  } else if (
    subscriptionsIndex >= 0 ||
    /youtube\.com\/(@|channel\/|c\/|user\/)/.test(sourceUri) ||
    /instagram\.com\/[^/?#]+\/?$/.test(sourceUri)
  ) {
    containerKind = "subscription";
    containerKindLabel = "Subscription";
    const fromPath = subscriptionsIndex >= 0 ? relativeParts.slice(subscriptionsIndex + 1) : relativeParts;
    containerLabel = fromPath.slice(0, 2).join(" / ") || item.title || "Subscription";
  } else if (relativeParts.length > 1) {
    containerKind = "folder";
    containerKindLabel = "Folder";
    const offset = videoIndex >= 0 ? videoIndex + 1 : instagramIndex >= 0 ? instagramIndex + 1 : imagesIndex >= 0 ? imagesIndex + 1 : 0;
    containerLabel =
      relativeParts.slice(offset, Math.min(relativeParts.length, offset + 3)).join(" / ") ||
      relativeParts.slice(Math.max(0, relativeParts.length - 2)).join(" / ");
  }

  const normalizedLabel = containerLabel || "Uncategorized";
  return {
    providerLabel,
    containerKind,
    containerKindLabel,
    containerLabel: normalizedLabel,
    groupKey: `${containerKind}:${normalizedLabel}`,
    groupLabel: `${containerKindLabel}: ${normalizedLabel}`,
  };
}

type LibraryPageProps = {
  mode?: LibraryPageMode;
  visible?: boolean;
  onOpenOptions?: () => void;
  onOpenLocalization?: (itemId: string) => void;
};

function publicMediaSourceUrl(source: string): URL | undefined {
  try {
    const url = new URL(source);
    if ((url.protocol === "https:" || url.protocol === "http:") && !url.username && !url.password) return url;
  } catch { return undefined; }
}

function mediaLibraryDateBoundary(value: string, nextDay = false): number | null {
  if (!value) return null;
  const date = new Date(`${value}T00:00:00`);
  if (!Number.isFinite(date.getTime())) return null;
  if (nextDay) date.setDate(date.getDate() + 1);
  return date.getTime();
}

export type LibraryPageMode =
  | "all"
  | "video_ingest"
  | "instagram_archive"
  | "tiktok_archive"
  | "image_archive"
  | "media_library";

type FfmpegToolsStatus = {
  installed: boolean;
  ffmpeg_path: string;
  ffprobe_path: string;
  ffmpeg_version: string | null;
  ffprobe_version: string | null;
};

type BatchOnImportRules = {
  auto_asr: boolean;
  auto_translate: boolean;
  auto_separate: boolean;
  auto_diarize: boolean;
  auto_dub_preview: boolean;
};

type YoutubeSubscriptionSourceStatus = "normal" | "unavailable" | "deleted";

type YoutubeSubscriptionRow = {
  id: string;
  title: string;
  source_url: string;
  folder_map: string;
  output_dir_override: string | null;
  library_id: string | null;
  use_browser_cookies: boolean;
  browser_cookie_source: string | null;
  auth_session_configured: boolean;
  active: boolean;
  source_status: YoutubeSubscriptionSourceStatus;
  source_status_changed_at_ms: number | null;
  source_status_change_source: string | null;
  preset_id: string | null;
  group_ids: string[];
  refresh_interval_minutes: number;
  last_queued_at_ms: number | null;
  last_error_at_ms: number | null;
  attention_reason?: string | null;
  stopped_at_ms?: number | null;
  consecutive_failures: number;
  next_allowed_refresh_at_ms: number | null;
  created_at_ms: number;
  updated_at_ms: number;
  // WP-0255: honest per-subscription progress (schema v18; written on refresh completion).
  last_checked_at_ms?: number | null;
  upstream_total?: number | null;
  last_new_found?: number | null;
  last_refresh_queued?: number | null;
  // WP-0264: latest raw refresh error, stored on the sub so the panel can classify the
  // failure state without a per-poll job join. Cleared (NULL) on a successful refresh.
  // Declared optional so tsc is happy before the engine (schema v21) ships the field.
  last_error_message?: string | null;
  // WP-0322: next scheduled refresh/backoff time, for "Next automatic try HH:MM".
  // Optional — may be absent on older builds; falls back to next_allowed_refresh_at_ms.
  next_check_at_ms?: number | null;
};

type YoutubeSubscriptionStatusChangeReceipt = {
  subscription: YoutubeSubscriptionRow;
  canceled_refresh_jobs: number;
};

// WP-0261: live per-subscription activity (from the youtube_subscriptions_activity command).
type SubscriptionActivityRow = {
  subscription_id: string;
  refresh_job_id: string | null;
  phase: "checking" | "downloading" | "idle";
  queued: number;
  running: number;
  succeeded: number;
  failed: number;
  current_title: string | null;
  current_progress: number | null;
};

// WP: dedicated read-only per-subscription download activity — authoritative counts of how many
// download jobs are actually RUNNING vs merely QUEUED for a subscription. Used to keep the run-state
// pill honest ("Downloading" only when running > 0, "Waiting" when queued but not running). Sourced
// from the `subscription_download_activity` command; guarded, since the command may not be
// registered this run (then the activity feed above is the fallback).
type SubscriptionDownloadActivityRow = {
  subscription_id: string;
  running: number;
  queued: number;
};

type YoutubeSubscriptionUpsert = {
  id: string | null;
  title: string;
  source_url: string;
  folder_map: string | null;
  output_dir_override: string | null;
  library_id: string | null;
  use_browser_cookies: boolean;
  browser_cookie_source: string | null;
  auth_session_input?: string | null;
  clear_auth_session?: boolean;
  active: boolean;
  preset_id: string | null;
  group_ids: string[];
  refresh_interval_minutes: number | null;
};

type YoutubeSubscriptionOutputPreview = {
  path: string;
  exists: boolean;
  uses_output_override: boolean;
};

type YoutubeSubscriptionSubscribeResult =
  | { disposition: "created"; subscription: YoutubeSubscriptionRow }
  | { disposition: "already_known"; subscription: YoutubeSubscriptionRow };

type YoutubeSubscriptionGroupRow = {
  id: string;
  name: string;
  created_at_ms: number;
  updated_at_ms: number;
};

type YoutubeSubscriptionGroupUpsert = {
  id: string | null;
  name: string;
};

type VideoLibraryRow = {
  id: string;
  name: string;
  root_path: string;
  exists: boolean;
  active: boolean;
  selected: boolean;
  kind: string;
  created_at_ms: number;
  updated_at_ms: number;
};

type VideoLibraryUpsert = {
  id: string | null;
  name: string;
  root_path: string;
  set_active: boolean;
};

type VideoLibraryBundleSummary = {
  path: string;
  libraries: number;
  youtube_subscriptions: number;
  library_items: number;
};

type VideoLibraryMetadataTransferSummary = {
  source_library_id: string;
  target_library_id: string;
  mode: string;
  items_matched: number;
  items_copied: number;
  items_moved: number;
  subscriptions_moved: number;
};

type YoutubeSubscriptionArchiveSeedSummary = {
  scanned_dir: string;
  archive_files_updated: number;
  inferred_ids: number;
  appended_ids: number;
  skipped_existing_ids: number;
};

type InstagramSubscriptionRow = {
  id: string;
  title: string;
  source_url: string;
  canonical_profile_id: string | null;
  folder_map: string;
  output_dir_override: string | null;
  use_browser_cookies: boolean;
  browser_cookie_source: string | null;
  auth_session_configured: boolean;
  active: boolean;
  refresh_interval_minutes: number;
  max_items_per_refresh: number;
  include_posts: boolean;
  include_reels: boolean;
  include_stories: boolean;
  last_attempt_at_ms: number | null;
  last_success_at_ms: number | null;
  last_error_at_ms: number | null;
  last_error: string | null;
  consecutive_failures: number;
  next_allowed_refresh_at_ms: number | null;
  provider_name: string;
  provider_version: string | null;
  capability_epoch: number;
  last_failure_class: string | null;
  last_failure_message_hash: string | null;
  hold_reason: string | null;
  attention_reason?: string | null;
  stopped_at_ms?: number | null;
  consecutive_successes: number;
  last_canonical_discovery_count: number;
  cursor_json: string | null;
  last_queued_at_ms: number | null;
  created_at_ms: number;
  updated_at_ms: number;
};

type InstagramSubscriptionUpsert = {
  id: string | null;
  title: string;
  source_url: string;
  folder_map: string | null;
  output_dir_override: string | null;
  use_browser_cookies: boolean;
  browser_cookie_source: string | null;
  auth_session_input?: string | null;
  clear_auth_session?: boolean;
  active: boolean;
  refresh_interval_minutes: number | null;
  max_items_per_refresh: number | null;
  include_posts: boolean;
  include_reels: boolean;
  include_stories: boolean;
};

type TiktokSubscriptionRow = {
  id: string;
  title: string;
  source_url: string;
  folder_map: string;
  output_dir_override: string | null;
  use_browser_cookies: boolean;
  browser_cookie_source: string | null;
  active: boolean;
  refresh_interval_minutes: number;
  max_items_per_refresh: number;
  last_queued_at_ms: number | null;
  last_success_at_ms: number | null;
  last_error: string | null;
  consecutive_failures: number;
  provider_name: string;
  provider_version: string | null;
  capability_epoch: number;
  last_failure_class: string | null;
  last_failure_message_hash: string | null;
  hold_reason: string | null;
  attention_reason?: string | null;
  stopped_at_ms?: number | null;
  consecutive_successes: number;
  last_canonical_discovery_count: number;
  next_allowed_refresh_at_ms: number | null;
  cursor_json: string | null;
};

type TiktokSubscriptionUpsert = {
  id: string | null;
  title: string;
  source_url: string;
  folder_map: string | null;
  output_dir_override: string | null;
  use_browser_cookies: boolean;
  browser_cookie_source: string | null;
  active: boolean;
  refresh_interval_minutes: number | null;
  max_items_per_refresh: number | null;
};

type DownloadPreset = {
  id: string;
  title: string;
  path_template: string;
  filename_template: string;
  format_preference: string | null;
  quality_preference: string | null;
  subtitle_mode: string | null;
  yt_dlp_concurrent_fragments: number;
  yt_dlp_limit_rate: string | null;
  yt_dlp_throttled_rate: string | null;
  yt_dlp_file_access_retries: number;
  yt_dlp_retries: number;
  yt_dlp_fragment_retries: number;
  yt_dlp_sleep_interval: number;
  yt_dlp_sleep_requests: number;
};

type DownloadPresetsConfig = {
  default_preset_id: string | null;
  presets: DownloadPreset[];
};

type YoutubeSubscriptionsExportSummary = {
  out_path: string;
  count: number;
};

type YoutubeSubscriptionsImportSummary = {
  total_in_file: number;
  inserted: number;
  updated: number;
};

const DEFAULT_PRESET_YT_DLP_CONCURRENT_FRAGMENTS = 4;
const DEFAULT_PRESET_YT_DLP_THROTTLED_RATE = "100K";
const DEFAULT_PRESET_YT_DLP_FILE_ACCESS_RETRIES = 10;
const DEFAULT_PRESET_YT_DLP_RETRIES = 3;
const DEFAULT_PRESET_YT_DLP_FRAGMENT_RETRIES = 3;
const DEFAULT_PRESET_YT_DLP_SLEEP_INTERVAL = 0;
const DEFAULT_PRESET_YT_DLP_SLEEP_REQUESTS = 0;

export function LibraryPage({ mode = "all", visible = true, onOpenOptions, onOpenLocalization }: LibraryPageProps) {
  const maxBatchUrls = 1500;
  const maxInstagramBatchUrls = 1500;
  const maxImageBatchUrls = 1500;
  const libraryPageSize = 200;
  const galleryColumns = useCollectionColumns(290);
  const instagramColumns = useCollectionColumns(240);
  const shellRequestRevision = useRef(0);
  const [pendingShellItems, setPendingShellItems] = useState<Set<string>>(new Set());
  const singleActivityPageSize = 100;
  const libraryViewportHeight = "min(72vh, 960px)";
  const ACTIVE_REFRESH_IDS_DEFER_MS = 5_000;
  const minSubscriptionRefreshIntervalMinutes = 5;
  const maxSubscriptionRefreshIntervalMinutes = 10080;
  const showVideoIngest = mode === "all" || mode === "video_ingest";
  const showInstagramArchive = mode === "all" || mode === "instagram_archive";
  const showTiktokArchive = mode === "all" || mode === "tiktok_archive";
  const showImageArchive = mode === "all" || mode === "image_archive";
  const showMediaLibrary = mode === "all" || mode === "media_library";
  const showImportControls = showMediaLibrary;
  const refreshEpochRef = useRef(0);
  const projectionGenerationRef = useRef({ summary: 0, archive: 0, activity: 0, download: 0, active: 0, loadMore: 0, preflight: 0, youtubeSingleActivity: 0, youtubeSingleBackfill: 0 });
  const recurringViewRef = useRef(false);
  const subscriptionSummaryFlight = useRef<Promise<void> | null>(null);
  const title =
    mode === "video_ingest"
      ? "Video Archiver"
      : mode === "instagram_archive"
        ? "Instagram Archiver"
        : mode === "tiktok_archive"
          ? "TikTok Archiver"
        : mode === "image_archive"
          ? "Image Archive"
          : mode === "media_library"
            ? "Media Library"
            : "Library";
  const [items, setItems] = useState<LibraryItem[]>([]);
  const [selectingAllMatches, setSelectingAllMatches] = useState(false);
  const [libraryResultsLoading, setLibraryResultsLoading] = useState(showMediaLibrary || showInstagramArchive || showTiktokArchive);
  const [mediaLibraryFilteredTotal, setMediaLibraryFilteredTotal] = useState(0);
  const [youtubeSingleHistoryPage, setYoutubeSingleHistoryPage] =
    useState<YoutubeSingleHistoryPage | null>(null);
  const [youtubeSingleUnclassifiedTotal, setYoutubeSingleUnclassifiedTotal] =
    useState<number | null>(null);
  const [youtubeSingleUnclassifiedError, setYoutubeSingleUnclassifiedError] =
    useState<string | null>(null);
  const [youtubeSingleActivityPage, setYoutubeSingleActivityPage] =
    useState<JobsTrackActivityPage | null>(null);
  const youtubeSingleActivityOffset = 0;
  const previousYoutubeSingleActiveTotal = useRef<number | null>(null);
  const youtubeSingleHistoryRefreshPending = useRef(false);
  const [, setYoutubeLineageBackfillBusy] = useState(false);
  const [youtubeLineageBackfillError, setYoutubeLineageBackfillError] = useState<string | null>(null);
  const [youtubeLineageReadFailures, setYoutubeLineageReadFailures] = useState(0);
  // WP-0320: shared YouTube start-gate snapshot for the Video Archiver activity strip.
  const [youtubeGate, setYoutubeGate] = useState<YoutubeGateSnapshot | null>(null);
  const [youtubeGateBusy, setYoutubeGateBusy] = useState(false);
  const [youtubeGateMessage, setYoutubeGateMessage] = useState<string | null>(null);
  const [selectedStartPrompt, setSelectedStartPrompt] = useState<{ count: number; reason: string } | null>(null);
  const selectedStartResolve = useRef<((mode: "only" | "continue_all" | null) => void) | null>(null);
  useEffect(() => () => { selectedStartResolve.current?.(null); selectedStartResolve.current = null; }, []);
  useEffect(() => {
    if (!visible) {
      selectedStartResolve.current?.(null);
      selectedStartResolve.current = null;
      setSelectedStartPrompt(null);
    }
  }, [visible]);
  const [videoLibraries, setVideoLibraries] = useState<VideoLibraryRow[]>([]);
  const [videoLibraryName, setVideoLibraryName] = useState("");
  const [videoLibraryRoot, setVideoLibraryRoot] = useState("");
  const [videoLibraryTransferTargetId, setVideoLibraryTransferTargetId] = useState("");
  const [subscriptions, setSubscriptions] = useState<YoutubeSubscriptionRow[]>([]);
  const subscriptionBrowserDetailsRef = useRef<HTMLDivElement>(null);
  // WP-0321: a failed list read (database busy at startup) must never render as "0
  // subscriptions"; keep the last good list, say so, and retry a few times.
  const [subscriptionsListState, setSubscriptionsListState] = useState<"loading" | "ready" | "failed">("loading");
  const [subscriptionSummaryError, setSubscriptionSummaryError] = useState<string | null>(null);
  const [subscriptionSummaryReady, setSubscriptionSummaryReady] = useState(false);
  const subscriptionsListRetries = useRef(0);
  // Points at the latest `refresh` so the retry timer never calls a stale closure.
  const refreshRef = useRef<(() => Promise<void>) | null>(null);
  const [instagramSubscriptions, setInstagramSubscriptions] = useState<InstagramSubscriptionRow[]>(
    [],
  );
  const [instagramSubscriptionsListState, setInstagramSubscriptionsListState] = useState<"loading" | "ready" | "failed">("loading");
  const [tiktokSubscriptions, setTiktokSubscriptions] = useState<TiktokSubscriptionRow[]>([]);
  const [tiktokSubscriptionsListState, setTiktokSubscriptionsListState] = useState<"loading" | "ready" | "failed">("loading");
  const youtubeSubscriptionsKnown = subscriptionsListState === "ready" || subscriptions.length > 0;
  const instagramSubscriptionsKnown = instagramSubscriptionsListState === "ready" || instagramSubscriptions.length > 0;
  const [subscriptionGroups, setSubscriptionGroups] = useState<YoutubeSubscriptionGroupRow[]>([]);
  const [archiveStats, setArchiveStats] = useState<Record<string, number>>({});
  // WP-0261: live "what's being processed" per subscription (keyed by subscription_id).
  const [subActivity, setSubActivity] = useState<Record<string, SubscriptionActivityRow>>({});
  // WP: authoritative per-subscription download activity (running vs queued), keyed by subscription_id.
  const [subDownloadActivity, setSubDownloadActivity] = useState<
    Record<string, SubscriptionDownloadActivityRow>
  >({});
  const [activeRefreshSubIds, setActiveRefreshSubIds] = useState<Set<string>>(new Set());
  const [subscriptionProjectionState, setSubscriptionProjectionState] = useState<
    Record<"archive" | "activity" | "download" | "active", "loading" | "ready" | "stale" | "error">
  >({ archive: "loading", activity: "loading", download: "loading", active: "loading" });
  const [socialVideosOpen, setSocialVideosOpen] = useState<string | null>(null);
  const markSubscriptionProjectionFailure = useCallback((key: "archive" | "activity" | "download" | "active") => {
    setSubscriptionProjectionState((current) => ({
      ...current,
      [key]: current[key] === "ready" || current[key] === "stale" ? "stale" : "error",
    }));
  }, []);
  const [advancedMode, setAdvancedMode] = useState(() => {
    return safeLocalStorageGet("voxvulgi.v1.library.advanced_mode") === "1";
  });
  const [videoArchiverTab, setVideoArchiverTab] = useState<
    "youtube_single" | "youtube_recurring" | "website"
  >(() => {
    const raw = safeLocalStorageGet("voxvulgi.v1.library.video_archiver_tab");
    if (raw === "youtube_recurring" || raw === "website") return raw;
    return "youtube_single";
  });
  useEffect(() => {
    selectedStartResolve.current?.(null);
    selectedStartResolve.current = null;
    setSelectedStartPrompt(null);
  }, [mode, videoArchiverTab]);
  const [downloadPresets, setDownloadPresets] = useState<DownloadPresetsConfig | null>(null);
  const [batchRules, setBatchRules] = useState<BatchOnImportRules | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [asrLang, setAsrLang] = useState<"auto" | "ja" | "ko">(() => {
    const raw = safeLocalStorageGet("voxvulgi.v1.settings.asr_lang");
    if (raw === "ja" || raw === "ko") return raw;
    return "auto";
  });
  const [urlBatchText, setUrlBatchText] = useState("");
  const [batchStage, setBatchStage] = useState<string | null>(null);
  const [batchResults, setBatchResults] = useState<{ id: number; rows: SinglesBatchInputResult[] } | null>(null);
  const batchResultId = useRef(0);
  const batchSubmitting = useRef(false);
  const [downloadPreflightRows, setDownloadPreflightRows] = useState<DownloadPreflightRow[]>([]);
  const [downloadPreflightExpanded, setDownloadPreflightExpanded] = useState(false);
  const [downloadPreflightPage, setDownloadPreflightPage] = useState(0);
  const downloadPreflightPageSize = 25;
  const lastDownloadPreflightPage = Math.max(0, Math.ceil(downloadPreflightRows.length / downloadPreflightPageSize) - 1);
  const visibleDownloadPreflightPage = Math.min(downloadPreflightPage, lastDownloadPreflightPage);
  const downloadPreflightOffset = visibleDownloadPreflightPage * downloadPreflightPageSize;
  const [replacementUrlByIdentity, setReplacementUrlByIdentity] = useState<Record<string, string>>({});
  const [urlBatchOutputDir, setUrlBatchOutputDir] = useState(() => {
    return safeLocalStorageGet("voxvulgi.v1.library.url_batch_output_dir") ?? "";
  });
  const [youtubeSingleHistorySearch, setYoutubeSingleHistorySearch] = useState(() => {
    return safeLocalStorageGet("voxvulgi.v1.library.youtube_single_history_search") ?? "";
  });
  const [youtubeSingleHistoryAppliedSearch, setYoutubeSingleHistoryAppliedSearch] = useState(
    () => safeLocalStorageGet("voxvulgi.v1.library.youtube_single_history_search") ?? "",
  );
  const [youtubeSingleHistoryDirection, setYoutubeSingleHistoryDirection] = useState<
    "desc" | "asc"
  >(() => {
    const raw = safeLocalStorageGet("voxvulgi.v1.library.youtube_single_history_direction");
    return raw === "asc" ? "asc" : "desc";
  });
  const [instagramBatchText, setInstagramBatchText] = useState("");
  const [instagramBatchAuthCookie, setInstagramBatchAuthCookie] = useState("");
  const [instagramBatchOutputDir, setInstagramBatchOutputDir] = useState(() => {
    return safeLocalStorageGet("voxvulgi.v1.library.instagram_batch_output_dir") ?? "";
  });
  const [instagramBatchUseBrowserCookies, setInstagramBatchUseBrowserCookies] = useState(() => {
    return safeLocalStorageGet("voxvulgi.v1.library.instagram_batch_use_browser_cookies") === "1";
  });
  const [instagramBatchBrowserCookieSource, setInstagramBatchBrowserCookieSource] = useState(() => {
    return (
      safeLocalStorageGet("voxvulgi.v1.library.instagram_batch_browser_cookie_source") ||
      DEFAULT_BROWSER_COOKIE_SOURCE
    );
  });
  const [instagramArchiverTab, setInstagramArchiverTab] = useState<
    "posts_single" | "subscriptions" | "gallery"
  >(() => {
    const raw = safeLocalStorageGet("voxvulgi.v1.library.instagram_archiver_tab");
    if (raw === "subscriptions" || raw === "gallery") return raw;
    return "posts_single";
  });
  const [instagramGalleryProfileFilter, setInstagramGalleryProfileFilter] = useState<string>(() => {
    return safeLocalStorageGet("voxvulgi.v1.library.instagram_gallery_profile_filter") ?? "";
  });
  const [instagramGalleryFavoritesOnly, setInstagramGalleryFavoritesOnly] = useState<boolean>(() => {
    return safeLocalStorageGet("voxvulgi.v1.library.instagram_gallery_favorites_only") === "1";
  });
  const [instagramGallerySearch, setInstagramGallerySearch] = useState<string>("");
  const [instagramSubscriptionEditId, setInstagramSubscriptionEditId] = useState<string | null>(
    null,
  );
  const [instagramSubscriptionTitle, setInstagramSubscriptionTitle] = useState("");
  const [instagramSubscriptionUrl, setInstagramSubscriptionUrl] = useState("");
  const [instagramSubscriptionFolderMap, setInstagramSubscriptionFolderMap] = useState(() => {
    return safeLocalStorageGet("voxvulgi.v1.library.instagram_subscription_folder_map") ?? "";
  });
  const [instagramSubscriptionOutputDirOverride, setInstagramSubscriptionOutputDirOverride] =
    useState(() => {
      return (
        safeLocalStorageGet(
          "voxvulgi.v1.library.instagram_subscription_output_dir_override",
        ) ?? ""
      );
    });
  const [instagramSubscriptionUseBrowserCookies, setInstagramSubscriptionUseBrowserCookies] =
    useState(() => {
      return (
        safeLocalStorageGet(
          "voxvulgi.v1.library.instagram_subscription_use_browser_cookies",
        ) === "1"
      );
    });
  const [instagramSubscriptionBrowserCookieSource, setInstagramSubscriptionBrowserCookieSource] =
    useState(() => {
      return (
        safeLocalStorageGet(
          "voxvulgi.v1.library.instagram_subscription_browser_cookie_source",
        ) || DEFAULT_BROWSER_COOKIE_SOURCE
      );
    });
  const [instagramSubscriptionActive, setInstagramSubscriptionActive] = useState(() => {
    const raw = safeLocalStorageGet("voxvulgi.v1.library.instagram_subscription_active");
    return raw === null ? true : raw === "1";
  });
  const [instagramSubscriptionRefreshIntervalMinutes, setInstagramSubscriptionRefreshIntervalMinutes] =
    useState(() => {
      const raw = safeLocalStorageGet(
        "voxvulgi.v1.library.instagram_subscription_refresh_interval_minutes",
      );
      const parsed = raw ? Number(raw) : NaN;
      if (Number.isFinite(parsed)) {
        return Math.max(
          minSubscriptionRefreshIntervalMinutes,
          Math.min(maxSubscriptionRefreshIntervalMinutes, Math.round(parsed)),
        );
      }
      return 180;
    });
  const [instagramSubscriptionMaxItems, setInstagramSubscriptionMaxItems] = useState(0);
  const [instagramSubscriptionIncludePosts, setInstagramSubscriptionIncludePosts] = useState(true);
  const [instagramSubscriptionIncludeReels, setInstagramSubscriptionIncludeReels] = useState(true);
  const [instagramSubscriptionIncludeStories, setInstagramSubscriptionIncludeStories] = useState(false);
  const [tiktokArchiverTab, setTiktokArchiverTab] = useState<"single" | "subscriptions">("single");
  const [tiktokBatchText, setTiktokBatchText] = useState("");
  const [tiktokBatchOutputDir, setTiktokBatchOutputDir] = useState("");
  const [tiktokBatchUseBrowserCookies, setTiktokBatchUseBrowserCookies] = useState(false);
  const [tiktokBatchBrowserCookieSource, setTiktokBatchBrowserCookieSource] = useState(DEFAULT_BROWSER_COOKIE_SOURCE);
  const [tiktokSubscriptionEditId, setTiktokSubscriptionEditId] = useState<string | null>(null);
  const [tiktokSubscriptionTitle, setTiktokSubscriptionTitle] = useState("");
  const [tiktokSubscriptionUrl, setTiktokSubscriptionUrl] = useState("");
  const [tiktokSubscriptionFolderMap, setTiktokSubscriptionFolderMap] = useState("");
  const [tiktokSubscriptionOutputDir, setTiktokSubscriptionOutputDir] = useState("");
  const [tiktokSubscriptionUseBrowserCookies, setTiktokSubscriptionUseBrowserCookies] = useState(false);
  const [tiktokSubscriptionBrowserCookieSource, setTiktokSubscriptionBrowserCookieSource] = useState(DEFAULT_BROWSER_COOKIE_SOURCE);
  const [tiktokSubscriptionActive, setTiktokSubscriptionActive] = useState(true);
  const [tiktokSubscriptionRefreshMinutes, setTiktokSubscriptionRefreshMinutes] = useState(180);
  const [tiktokSubscriptionMaxItems, setTiktokSubscriptionMaxItems] = useState(0);
  const [imageBatchUrlsText, setImageBatchUrlsText] = useState("");
  const [imageBatchMaxPages, setImageBatchMaxPages] = useState(() => {
    const raw = safeLocalStorageGet("voxvulgi.v1.library.image_batch_max_pages");
    const parsed = raw ? Number(raw) : NaN;
    if (Number.isFinite(parsed) && parsed >= 1) return parsed;
    return 1500;
  });
  const [imageBatchDelaySeconds, setImageBatchDelaySeconds] = useState(() => {
    const raw = safeLocalStorageGet("voxvulgi.v1.library.image_batch_delay_seconds");
    const parsed = raw ? Number(raw) : NaN;
    if (Number.isFinite(parsed) && parsed >= 0) return parsed;
    return 0.35;
  });
  const [imageBatchAllowCrossDomain, setImageBatchAllowCrossDomain] = useState(() => {
    return safeLocalStorageGet("voxvulgi.v1.library.image_batch_allow_cross_domain") === "1";
  });
  const [imageBatchFollowContentLinks, setImageBatchFollowContentLinks] = useState(() => {
    return safeLocalStorageGet("voxvulgi.v1.library.image_batch_follow_content_links") === "1";
  });
  const [imageBatchSkipKeywords, setImageBatchSkipKeywords] = useState(() => {
    return (
      safeLocalStorageGet("voxvulgi.v1.library.image_batch_skip_keywords") ??
      "avatar profile userpic gravatar"
    );
  });
  const [imageBatchOutputDir, setImageBatchOutputDir] = useState(() => {
    return safeLocalStorageGet("voxvulgi.v1.library.image_batch_output_dir") ?? "";
  });
  const [imageBatchAuthCookie, setImageBatchAuthCookie] = useState("");
  const [subscriptionEditId, setSubscriptionEditId] = useState<string | null>(null);
  const [subscriptionTitle, setSubscriptionTitle] = useState("");
  const [subscriptionUrl, setSubscriptionUrl] = useState("");
  const [subscriptionFolderMap, setSubscriptionFolderMap] = useState(() => {
    return safeLocalStorageGet("voxvulgi.v1.library.youtube_subscription_folder_map") ?? "";
  });
  const [subscriptionOutputDirOverride, setSubscriptionOutputDirOverride] = useState(() => {
    return (
      safeLocalStorageGet("voxvulgi.v1.library.youtube_subscription_output_dir_override") ?? ""
    );
  });
  const [subscriptionActive, setSubscriptionActive] = useState(() => {
    const raw = safeLocalStorageGet("voxvulgi.v1.library.youtube_subscription_active");
    return raw === null ? true : raw === "1";
  });
  const [subscriptionPresetId, setSubscriptionPresetId] = useState<string>("");
  const [subscriptionLibraryId, setSubscriptionLibraryId] = useState<string>("");
  const [subscriptionGroupIds, setSubscriptionGroupIds] = useState<string[]>([]);
  const [subscriptionGroupFilterId, setSubscriptionGroupFilterId] = useState<string>("");
  // WP-0254/WP-0255: reflects the recurring-lane Stop state for the Update-all/Stop buttons.
  const [recurringStopped, setRecurringStopped] = useState(false);
  const [subscriptionRefreshIntervalMinutes, setSubscriptionRefreshIntervalMinutes] = useState(() => {
    const raw = safeLocalStorageGet("voxvulgi.v1.library.youtube_subscription_refresh_interval_minutes");
    const parsed = raw ? Number(raw) : NaN;
    if (Number.isFinite(parsed)) {
      // WP-0255: the editor default is now 12h (720 min) because uploads aren't that frequent.
      // The old hardcoded default was 60 min; treat a persisted legacy 60 as "never chosen"
      // and upgrade it to the new 12h default. Per-subscription stored intervals are unaffected.
      const value = parsed === 60 ? 720 : Math.round(parsed);
      return Math.max(
        minSubscriptionRefreshIntervalMinutes,
        Math.min(maxSubscriptionRefreshIntervalMinutes, value),
      );
    }
    return 720;
  });
  const [urlBatchPresetId, setUrlBatchPresetId] = useState(() => {
    return safeLocalStorageGet("voxvulgi.v1.library.url_batch_preset_id") ?? "";
  });
  const [groupEditId, setGroupEditId] = useState<string | null>(null);
  const [groupName, setGroupName] = useState("");
  const [presetEditId, setPresetEditId] = useState<string | null>(null);
  const [presetTitle, setPresetTitle] = useState("");
  const [presetPathTemplate, setPresetPathTemplate] = useState("{channel}");
  const [presetFilenameTemplate, setPresetFilenameTemplate] = useState("{title}_{id}");
  const [presetFormatPreference, setPresetFormatPreference] = useState(
    "bv*+ba/b",
  );
  const [presetQualityPreference, setPresetQualityPreference] = useState("best");
  const [presetSubtitleMode, setPresetSubtitleMode] = useState("auto");
  const [mediaLibrarySearch, setMediaLibrarySearch] = useState(() => {
    return safeLocalStorageGet("voxvulgi.v1.library.media_search") ?? "";
  });
  const [imageArchiverLane, setImageArchiverLane] = useState<"single" | "subscriptions">(() => safeLocalStorageGet("voxvulgi.v1.library.image_archiver_lane") === "subscriptions" ? "subscriptions" : "single");
  useEffect(() => { safeLocalStorageSet("voxvulgi.v1.library.image_archiver_lane", imageArchiverLane); }, [imageArchiverLane]);
  const [pinterestBatchText, setPinterestBatchText] = useState(() => {
    return safeLocalStorageGet("voxvulgi.v1.library.pinterest_batch_text") ?? "";
  });
  const [pinterestBatchOutputDir, setPinterestBatchOutputDir] = useState(() => {
    return safeLocalStorageGet("voxvulgi.v1.library.pinterest_batch_output_dir") ?? "";
  });
  const [mediaLibraryTypeFilter, setMediaLibraryTypeFilter] = useState<
    "all" | "video" | "image" | "audio" | "favorites" | "other"
  >(() => {
    const raw = safeLocalStorageGet("voxvulgi.v1.library.media_type_filter");
    if (
      raw === "video" ||
      raw === "image" ||
      raw === "audio" ||
      raw === "favorites" ||
      raw === "other"
    )
      return raw;
    return "all";
  });
  const [mediaLibraryGroupMode, setMediaLibraryGroupMode] = useState<"flat" | "container">(() => {
    const raw = safeLocalStorageGet("voxvulgi.v1.library.media_group_mode");
    return raw === "container" ? raw : "flat";
  });
  const [mediaLibraryViewMode, setMediaLibraryViewMode] = useState<"list" | "cards">(() => {
    const raw = safeLocalStorageGet("voxvulgi.v1.library.media_view_mode");
    return raw === "cards" ? raw : "list";
  });
  const [mediaLibrarySourceFilter, setMediaLibrarySourceFilter] = useState<
    "all" | "youtube" | "instagram" | "tiktok" | "local"
  >(() => {
    const raw = safeLocalStorageGet("voxvulgi.v1.library.media_source_filter");
    if (raw === "youtube" || raw === "instagram" || raw === "tiktok" || raw === "local") return raw;
    return "all";
  });
  const [mediaFavorites, setMediaFavorites] = useState<Set<string>>(() => {
    try {
      const raw = safeLocalStorageGet("voxvulgi.v1.library.favorites");
      if (raw) {
        const parsed = JSON.parse(raw);
        if (Array.isArray(parsed)) return new Set(parsed);
      }
    } catch {}
    return new Set();
  });
  const [mediaLibraryFileStatus, setMediaLibraryFileStatus] = useState<
    "available" | "operator_deleted" | "all"
  >(() => {
    const raw = safeLocalStorageGet("voxvulgi.v1.library.media_file_status");
    if (raw === "operator_deleted" || raw === "all") return raw;
    return "available";
  });
  const [mediaLibrarySelectedIds, setMediaLibrarySelectedIds] = useState<Set<string>>(
    () => new Set(),
  );
  const [mediaLibraryInspected, setMediaLibraryInspected] = useState<{
    item: LibraryItem; provider: string; mediaKind: string;
  } | null>(null);
  const [showMediaLibrarySelectionTools, setShowMediaLibrarySelectionTools] = useState(false);
  const [fileActionReceipts, setFileActionReceipts] = useState<LibraryFileDeleteReceipt[]>([]);
  const [libraryFileDeleteMode, setLibraryFileDeleteMode] = useState<"trash" | "permanent">(
    "trash",
  );
  const [mediaLibrarySingleVideoOnly, setMediaLibrarySingleVideoOnly] = useState(() => {
    return safeLocalStorageGet("voxvulgi.v1.library.media_single_video_only") === "1";
  });
  const [mediaLibrarySortBy, setMediaLibrarySortBy] = useState<"date" | "title">(() => {
    const raw = safeLocalStorageGet("voxvulgi.v1.library.media_sort_by");
    return raw === "title" ? raw : "date";
  });
  const [mediaLibrarySortDirection, setMediaLibrarySortDirection] = useState<"desc" | "asc">(() => {
    const raw = safeLocalStorageGet("voxvulgi.v1.library.media_sort_direction");
    return raw === "asc" ? raw : "desc";
  });
  const [mediaLibrarySinglesPlacement, setMediaLibrarySinglesPlacement] = useState<
    "mixed" | "top" | "bottom"
  >(() => {
    const raw = safeLocalStorageGet("voxvulgi.v1.library.media_singles_placement");
    if (raw === "mixed" || raw === "bottom") return raw;
    return "top";
  });
  const [mediaLibraryAvailability, setMediaLibraryAvailability] = useState<LibraryAvailability>("all");
  const [mediaLibrarySubscriptionId, setMediaLibrarySubscriptionId] = useState("");
  const [mediaLibraryDateFrom, setMediaLibraryDateFrom] = useState("");
  const [mediaLibraryDateThrough, setMediaLibraryDateThrough] = useState("");
  const [mediaLibrarySubscriptionChoices, setMediaLibrarySubscriptionChoices] = useState<{ id: string; title: string }[]>([]);
  const [mediaLibrarySubscriptionStatus, setMediaLibrarySubscriptionStatus] = useState<"loading" | "ready" | "partial">("loading");
  useEffect(() => {
    if (!showMediaLibrary || !visible) return;
    let current = true;
    const providers = [
      ["youtube_subscriptions_list", "YouTube"],
      ["instagram_subscriptions_list", "Instagram"],
      ["tiktok_subscriptions_list", "TikTok"],
    ] as const;
    setMediaLibrarySubscriptionStatus("loading");
    void Promise.allSettled(providers.map(async ([command, provider]) => {
      const rows = await invoke<{ id: string; title: string }[]>(command);
      return rows.map((row) => ({ id: row.id, title: `${row.title || row.id} · ${provider}` }));
    })).then((groups) => {
      if (!current) return;
      const choices = groups.flatMap((group) => group.status === "fulfilled" ? group.value : []);
      setMediaLibrarySubscriptionChoices(choices.sort((a, b) => a.title.localeCompare(b.title)));
      setMediaLibrarySubscriptionStatus(groups.every((group) => group.status === "fulfilled") ? "ready" : "partial");
    });
    return () => { current = false; };
  }, [showMediaLibrary, visible]);
  const currentMediaLibraryView: MediaLibraryView = {
    search: mediaLibrarySearch, type: mediaLibraryTypeFilter, source: mediaLibrarySourceFilter,
    fileStatus: mediaLibraryFileStatus, group: mediaLibraryGroupMode, layout: mediaLibraryViewMode,
    sort: mediaLibrarySortBy, direction: mediaLibrarySortDirection, singles: mediaLibrarySinglesPlacement,
    singleVideoOnly: mediaLibrarySingleVideoOnly,
    availability: mediaLibraryAvailability, subscriptionId: mediaLibrarySubscriptionId,
    dateFrom: mediaLibraryDateFrom, dateThrough: mediaLibraryDateThrough,
  };
  useEffect(() => {
    setMediaLibraryInspected(null);
    setMediaLibrarySelectedIds(new Set());
  }, [mediaLibrarySearch, mediaLibrarySourceFilter, mediaLibraryFileStatus, mediaLibraryTypeFilter,
    mediaLibraryAvailability, mediaLibrarySubscriptionId, mediaLibraryDateFrom, mediaLibraryDateThrough, mediaLibrarySingleVideoOnly]);
  function applyMediaLibraryView(view: MediaLibraryView) {
    setMediaLibrarySearch(view.search);
    setMediaLibraryTypeFilter(view.type);
    setMediaLibrarySourceFilter(view.source);
    setMediaLibraryFileStatus(view.fileStatus);
    setMediaLibraryGroupMode(view.group);
    setMediaLibraryViewMode(view.layout);
    setMediaLibrarySortBy(view.sort);
    setMediaLibrarySortDirection(view.direction);
    setMediaLibrarySinglesPlacement(view.singles);
    setMediaLibrarySingleVideoOnly(view.singleVideoOnly);
    setMediaLibraryAvailability(view.availability);
    setMediaLibrarySubscriptionId(view.subscriptionId);
    setMediaLibraryDateFrom(view.dateFrom);
    setMediaLibraryDateThrough(view.dateThrough);
    setMediaLibrarySelectedIds(new Set());
    setMediaLibraryInspected(null);
  }
  function closeMediaLibraryInspector() {
    const id = mediaLibraryInspected?.item.id;
    setMediaLibraryInspected(null);
    if (!id) return;
    requestAnimationFrame(() => {
      const row = document.querySelector<HTMLButtonElement>(`[data-agent-action-id="${CSS.escape(`library.item.inspect.${id}`)}"]`);
      row?.focus({ preventScroll: true });
    });
  }
  const { status: downloadDir } = useSharedDownloadDirStatus();
  const parsedUrlCount = useMemo(
    () =>
      urlBatchText
        .split(/[\s,;]+/)
        .map((value) => value.trim())
        .filter(Boolean).length,
    [urlBatchText],
  );
  const parsedInstagramUrlCount = useMemo(
    () =>
      instagramBatchText
        .split(/[\s,;]+/)
        .map((value) => value.trim())
        .filter(Boolean).length,
    [instagramBatchText],
  );
  const parsedImageUrlCount = useMemo(
    () =>
      imageBatchUrlsText
        .split(/[\s,;]+/)
        .map((value) => value.trim())
        .filter(Boolean).length,
    [imageBatchUrlsText],
  );
  const parsedPinterestUrlCount = useMemo(
    () =>
      pinterestBatchText
        .split(/[\s,;]+/)
        .map((value) => value.trim())
        .filter(Boolean).length,
    [pinterestBatchText],
  );
  const groupNameById = useMemo(() => {
    const map = new Map<string, string>();
    for (const group of subscriptionGroups) {
      map.set(group.id, group.name);
    }
    return map;
  }, [subscriptionGroups]);
  const videoLibraryById = useMemo(() => {
    const map = new Map<string, VideoLibraryRow>();
    for (const library of videoLibraries) {
      map.set(library.id, library);
    }
    return map;
  }, [videoLibraries]);

  const [subscriptionProviderFilter, setSubscriptionProviderFilter] = useState<"all" | "youtube" | "instagram" | "tiktok">("all");
  const [subscriptionStatusFilter, setSubscriptionStatusFilter] = useState<"all" | "normal" | "needs_attention" | "unavailable" | "deleted" | "paused">("all");
  const [subscriptionSearch, setSubscriptionSearch] = useState<string>("");
  const [subscriptionSort, setSubscriptionSort] = useState<"title_asc" | "title_desc" | "last_checked" | "count_desc">("title_asc");
  const [subscriptionDetailTab, setSubscriptionDetailTab] = useState<"overview" | "media" | "activity" | "settings">("overview");

  const visibleSubscriptions = useMemo(() => {
    let list = subscriptions;
    if (subscriptionGroupFilterId) {
      list = list.filter((sub) => sub.group_ids.includes(subscriptionGroupFilterId));
    }
    if (subscriptionStatusFilter === "normal") {
      list = list.filter((sub) => sub.source_status === "normal" && sub.active);
    } else if (subscriptionStatusFilter === "needs_attention") {
      list = list.filter((sub) => subscriptionAttentionBucket(sub) != null);
    } else if (subscriptionStatusFilter === "unavailable") {
      list = list.filter((sub) => sub.source_status === "unavailable");
    } else if (subscriptionStatusFilter === "deleted") {
      list = list.filter((sub) => sub.source_status === "deleted");
    } else if (subscriptionStatusFilter === "paused") {
      list = list.filter((sub) => !sub.active && sub.source_status !== "deleted");
    }
    if (subscriptionSearch.trim()) {
      const q = subscriptionSearch.trim().toLowerCase();
      list = list.filter((sub) => sub.title.toLowerCase().includes(q) || sub.source_url.toLowerCase().includes(q));
    }
    if (subscriptionSort === "title_asc") {
      list = [...list].sort((a, b) => a.title.localeCompare(b.title));
    } else if (subscriptionSort === "title_desc") {
      list = [...list].sort((a, b) => b.title.localeCompare(a.title));
    } else if (subscriptionSort === "last_checked") {
      list = [...list].sort((a, b) => (b.last_checked_at_ms ?? 0) - (a.last_checked_at_ms ?? 0));
    } else if (subscriptionSort === "count_desc") {
      list = [...list].sort((a, b) => (archiveStats[b.id] ?? 0) - (archiveStats[a.id] ?? 0));
    }
    return list;
  }, [subscriptionGroupFilterId, subscriptionStatusFilter, subscriptionSearch, subscriptionSort, subscriptions, archiveStats]);

  const activeSubscriptionCount = useMemo(
    () =>
      visibleSubscriptions.filter(
        (sub) => sub.active && sub.source_status !== "deleted",
      ).length,
    [visibleSubscriptions],
  );
  // WP-0255: "Update all now" force-updates ALL active subs (the engine command has no group
  // scope), so its count must reflect the global active set, not the group-filtered view.
  const allActiveSubscriptionCount = useMemo(
    () =>
      subscriptions.filter(
        (sub) => sub.active && sub.source_status !== "deleted",
      ).length,
    [subscriptions],
  );
  // WP-0255: master-detail selection + all-subscriptions status overview strip.
  const [selectedSubscriptionId, setSelectedSubscriptionId] = useState<string | null>(null);
  const selectedSubscription = useMemo(
    () => visibleSubscriptions.find((sub) => sub.id === selectedSubscriptionId) ?? null,
    [visibleSubscriptions, selectedSubscriptionId],
  );
  // WP: "need attention" is now an ACTIONABLE filter, not a dead readout. null = show all,
  // "__all__" = show every failing sub, or a specific classifyFailure bucket label to narrow to
  // one failure kind. Clicking the status strip (or a category) sets this; the list re-renders to
  // only the matching subs, each with its failure chip + required fix.
  const [attentionFilter, setAttentionFilter] = useState<string | null>(null);
  // WP: hide the green "Checking for new videos…" activity list. Hidden by DEFAULT (operator found
  // it noisy) and persisted so the choice survives reloads.
  const [hideProcessingList, setHideProcessingList] = useState(() => {
    const raw = safeLocalStorageGet("voxvulgi.v1.library.hide_processing_list");
    return raw === null ? true : raw === "1";
  });
  const [subscriptionMediaRevision, setSubscriptionMediaRevision] = useState(0);
  const subscriptionOverview = useMemo(() => {
    let updating = 0;
    let errored = 0;
    let needsYourAction = 0;
    let appIsRetrying = 0;
    let lastSync: number | null = null;
    // WP-0264/WP-0322: per-kind breakdown of the failing subs, so the status strip reads
    // "3 sign-in · 16 handle not found · 24 busy" instead of a bare "45 need attention", and
    // splits into "Needs your action" (whoActs=you) vs "App is retrying" (whoActs=app).
    const kindCounts = new Map<string, number>();
    const kindWhoActs = new Map<string, "you" | "app">();
    for (const sub of visibleSubscriptions) {
      if (activeRefreshSubIds.has(sub.id)) updating += 1;
      // WP: bucket via the shared helper so the strip counts, the clickable categories, and the
      // per-row chip all agree on which subs need attention and how they are classified.
      const bucket = subscriptionAttentionBucket(sub);
      if (bucket) {
        errored += 1;
        kindCounts.set(bucket, (kindCounts.get(bucket) ?? 0) + 1);
        const chip = subscriptionAttentionChip(sub);
        kindWhoActs.set(bucket, chip?.whoActs === "app" ? "app" : "you");
        if (chip?.whoActs === "app") appIsRetrying += 1;
        else needsYourAction += 1;
      }
      const checked = sub.last_checked_at_ms ?? null;
      if (checked != null && (lastSync == null || checked > lastSync)) lastSync = checked;
    }
    const breakdown = Array.from(kindCounts.entries())
      .sort((a, b) => b[1] - a[1])
      .map(([label, count]) => ({ label, count, whoActs: kindWhoActs.get(label) ?? "you" }));
    return { total: visibleSubscriptions.length, updating, errored, needsYourAction, appIsRetrying, lastSync, breakdown };
  }, [visibleSubscriptions, activeRefreshSubIds]);
  // WP: the subscription list actually rendered. When an attention filter is active it narrows to
  // just the failing subs (optionally one failure bucket); otherwise it is the full group-filtered
  // set. Derived AFTER the overview so the strip counts always reflect the full set, not the filter.
  const displayedSubscriptions = useMemo(() => {
    if (!attentionFilter) return visibleSubscriptions;
    return visibleSubscriptions.filter((sub) => {
      const bucket = subscriptionAttentionBucket(sub);
      if (!bucket) return false;
      if (attentionFilter === "__all__") return true;
      // WP-0322: "__you__" / "__app__" filter by who-acts instead of one failure kind.
      if (attentionFilter === "__you__" || attentionFilter === "__app__") {
        const chip = subscriptionAttentionChip(sub);
        return attentionFilter === "__you__" ? chip?.whoActs !== "app" : chip?.whoActs === "app";
      }
      return bucket === attentionFilter;
    });
  }, [attentionFilter, visibleSubscriptions]);
  const renderedSubscriptions = displayedSubscriptions;
  const activeInstagramSubscriptionCount = useMemo(
    () => instagramSubscriptions.filter((sub) => sub.active).length,
    [instagramSubscriptions],
  );
  // WP-0263: master-detail selection + all-subscriptions status overview strip for Instagram,
  // mirroring the YouTube subscription manager. Instagram rows carry fewer fields (no
  // consecutive_failures / upstream_total / last_checked_at_ms), so the overview degrades to the
  // fields the Instagram store actually provides.
  const [selectedInstagramSubscriptionId, setSelectedInstagramSubscriptionId] = useState<
    string | null
  >(null);
  const selectedInstagramSubscription = useMemo(
    () => instagramSubscriptions.find((sub) => sub.id === selectedInstagramSubscriptionId) ?? null,
    [instagramSubscriptions, selectedInstagramSubscriptionId],
  );
  const instagramSubscriptionOverview = useMemo(() => {
    let lastSync: number | null = null;
    for (const sub of instagramSubscriptions) {
      const queued = sub.last_queued_at_ms ?? null;
      if (queued != null && (lastSync == null || queued > lastSync)) lastSync = queued;
    }
    return {
      total: instagramSubscriptions.length,
      active: activeInstagramSubscriptionCount,
      lastSync,
    };
  }, [instagramSubscriptions, activeInstagramSubscriptionCount]);
  const videoRootStatus = useMemo(() => featureRootStatus(downloadDir, "video"), [downloadDir]);
  const instagramRootStatus = useMemo(
    () => featureRootStatus(downloadDir, "instagram"),
    [downloadDir],
  );
  const imageRootStatus = useMemo(() => featureRootStatus(downloadDir, "images"), [downloadDir]);
  const effectiveDownloadRoot = useMemo(() => {
    const current = downloadDir?.current_dir?.trim() ?? "";
    if (current) return current;
    return downloadDir?.default_dir?.trim() ?? "";
  }, [downloadDir]);
  const defaultVideoDownloadsDir = useMemo(
    () => videoRootStatus?.current_dir?.trim() || videoRootStatus?.default_dir?.trim() || "",
    [videoRootStatus],
  );
  const activeVideoLibrary = useMemo(
    () => videoLibraries.find((library) => library.selected) ?? videoLibraries[0] ?? null,
    [videoLibraries],
  );
  const otherVideoLibraries = useMemo(
    () => videoLibraries.filter((library) => library.id !== activeVideoLibrary?.id),
    [activeVideoLibrary, videoLibraries],
  );
  const defaultSubscriptionDownloadsDir = useMemo(
    () => activeVideoLibrary?.root_path || defaultVideoDownloadsDir,
    [activeVideoLibrary, defaultVideoDownloadsDir],
  );
  const defaultInstagramDownloadsDir = useMemo(
    () =>
      instagramRootStatus?.current_dir?.trim() || instagramRootStatus?.default_dir?.trim() || "",
    [instagramRootStatus],
  );
  const defaultInstagramSubscriptionDownloadsDir = useMemo(
    () => joinPath(defaultInstagramDownloadsDir, "subscriptions"),
    [defaultInstagramDownloadsDir],
  );
  const defaultImageDownloadsDir = useMemo(
    () => imageRootStatus?.current_dir?.trim() || imageRootStatus?.default_dir?.trim() || "",
    [imageRootStatus],
  );

  // WP-0286: the engine has already applied every canonical predicate before pagination. This
  // loaded page must not be filtered or sorted again in React, or rows outside the page disappear.
  const filteredMediaItems = items;
  const youtubeSingleVideoItems = useMemo(
    () => items.filter(isCanonicalYoutubeSingleVideoItem),
    [items],
  );
  const mediaLibrarySelectedAvailableIds = useMemo(() => Array.from(mediaLibrarySelectedIds), [mediaLibrarySelectedIds]);
  const [restorableSelection, setRestorableSelection] = useState<{ selection: Set<string>; ids: string[] } | null>(null);
  const mediaLibrarySelectedDeletedIds = restorableSelection?.selection === mediaLibrarySelectedIds ? restorableSelection.ids : [];
  useEffect(() => {
    if (!mediaLibrarySelectedIds.size) return;
    let current = true;
    const timer = window.setTimeout(() => {
      void invoke<{ item_ids: string[] }>("library_selection_snapshot", { fileStatus: "operator_deleted", source: "youtube", favoriteItemIds: Array.from(mediaLibrarySelectedIds) }).then((snapshot) => {
        if (current) setRestorableSelection({ selection: mediaLibrarySelectedIds, ids: snapshot.item_ids });
      }).catch((error: unknown) => { if (current) setError(`Could not check the selected deleted videos: ${String(error)}`); });
    }, 100);
    return () => { current = false; window.clearTimeout(timer); };
  }, [mediaLibrarySelectedIds]);
  const recentInstagramItems = useMemo(
    () => items.filter((item) => isInstagramLibraryItem(item)).slice(0, 10),
    [items],
  );
  const usesCanonicalLibrary = showMediaLibrary || showInstagramArchive || showTiktokArchive;
  const canonicalRawQuery = (mode === "instagram_archive" ? instagramGallerySearch : mediaLibrarySearch).trim();
  const [settledCanonicalQuery, setSettledCanonicalQuery] = useState(canonicalRawQuery);
  const canonicalSearchPending = usesCanonicalLibrary && canonicalRawQuery !== settledCanonicalQuery;
  useEffect(() => {
    if (canonicalRawQuery === settledCanonicalQuery) return;
    const timer = window.setTimeout(() => setSettledCanonicalQuery(canonicalRawQuery), 250);
    return () => window.clearTimeout(timer);
  }, [canonicalRawQuery, settledCanonicalQuery]);
  const canonicalLibraryPredicates = useMemo(() => ({
    fileStatus: showMediaLibrary || showTiktokArchive ? mediaLibraryFileStatus : "available",
    query: settledCanonicalQuery || null,
    mediaType: (showMediaLibrary || showTiktokArchive) && mediaLibraryTypeFilter !== "favorites" ? mediaLibraryTypeFilter : "all",
    source: mode === "instagram_archive" ? "instagram" : mode === "tiktok_archive" ? "tiktok" : mediaLibrarySourceFilter,
    singleVideoOnly: showMediaLibrary && mediaLibrarySingleVideoOnly,
    sortBy: mediaLibrarySortBy,
    direction: mediaLibrarySortDirection,
    favoriteItemIds: ((showMediaLibrary || showTiktokArchive) && mediaLibraryTypeFilter === "favorites") || (mode === "instagram_archive" && instagramGalleryFavoritesOnly) ? Array.from(mediaFavorites) : null,
    sourceSubscriptionId: mode === "instagram_archive" ? instagramGalleryProfileFilter || null : showMediaLibrary ? mediaLibrarySubscriptionId || null : null,
    ...(showMediaLibrary ? {
      availability: mediaLibraryAvailability === "all" ? null : mediaLibraryAvailability,
      dateFromMs: mediaLibraryDateBoundary(mediaLibraryDateFrom),
      dateUntilMs: mediaLibraryDateBoundary(mediaLibraryDateThrough, true),
    } : {}),
  }), [showMediaLibrary, showTiktokArchive, mode, mediaLibraryFileStatus, settledCanonicalQuery,
    mediaLibraryTypeFilter, mediaLibrarySourceFilter, mediaLibrarySingleVideoOnly,
    mediaLibrarySortBy, mediaLibrarySortDirection, instagramGalleryFavoritesOnly,
    mediaFavorites, instagramGalleryProfileFilter, mediaLibrarySubscriptionId, mediaLibraryAvailability, mediaLibraryDateFrom, mediaLibraryDateThrough]);
  const singlesVisible = visible && showVideoIngest && videoArchiverTab === "youtube_single";
  const collectionPredicates = useMemo(() => usesCanonicalLibrary ? canonicalLibraryPredicates : {
    fileStatus: "available", query: youtubeSingleHistoryAppliedSearch || null, source: "youtube", singleVideoOnly: true,
    lineageWorkTrack: "youtube_single", lineageCreatedAtSort: true, direction: youtubeSingleHistoryDirection,
  }, [usesCanonicalLibrary, canonicalLibraryPredicates, youtubeSingleHistoryAppliedSearch, youtubeSingleHistoryDirection]);
  const groupingEnabled = (showMediaLibrary || showTiktokArchive) && mediaLibraryGroupMode !== "flat";
  const collectionKey = JSON.stringify([collectionPredicates, groupingEnabled, mediaLibrarySinglesPlacement, effectiveDownloadRoot]);
  const collection = useMemo(() => {
    const groupHeaders = new Map<string, { label: string; count: number }>();
    const reader = createLibraryCollection(libraryCollectionReader(collectionPredicates, groupingEnabled, showMediaLibrary), groupingEnabled ? (snapshot) => {
      const descriptors = new Map(snapshot.grouping_items.map((item) => [item.id, item]));
      const groups = new Map<string, { label: string; ids: string[] }>();
      for (const id of snapshot.item_ids) {
        const item = descriptors.get(id);
        if (!item) throw new Error("Library grouping changed. Reload the collection.");
        const meta = deriveLibraryContainerMeta(item, effectiveDownloadRoot);
        const group = groups.get(meta.groupKey) ?? { label: meta.groupLabel, ids: [] };
        group.ids.push(id); groups.set(meta.groupKey, group);
      }
      const sorted = [...groups].sort(([aKey, a], [bKey, b]) => {
        if (mediaLibrarySinglesPlacement !== "mixed") {
          const difference = Number(aKey.startsWith("single_file:")) - Number(bKey.startsWith("single_file:"));
          if (difference) return mediaLibrarySinglesPlacement === "top" ? -difference : difference;
        }
        return a.label.localeCompare(b.label);
      });
      groupHeaders.clear();
      for (const [, group] of sorted) groupHeaders.set(group.ids[0], { label: group.label, count: group.ids.length });
      return sorted.flatMap(([, group]) => group.ids);
    } : undefined);
    return { ...reader, groupHeaders };
  }, [collectionKey]);
  const collectionRows = usePagedRows<LibraryItem>({ queryKey: collectionKey, enabled: visible && (usesCanonicalLibrary || singlesVisible) && !canonicalSearchPending, pageSize: libraryPageSize, loadPage: collection.loadPage, retainPreviousOnQueryChange: showMediaLibrary });
  const collectionRef = useRef(collection);
  collectionRef.current = collection;
  const refreshCollection = useCallback(() => { collectionRef.current.invalidate(); collectionRows.refresh({ preserveRange: true }); }, [collectionRows.refresh]);
  useEffect(() => { setItems(collectionRows.loadedItems); setMediaLibraryFilteredTotal(collectionRows.total); }, [collectionRows.loadedItems, collectionRows.total]);
  const canonicalResultsPending = libraryResultsLoading || canonicalSearchPending || collectionRows.loading;
  const singleActivityRows = usePagedRows<LiveSingleJob>({ queryKey: "youtube-single-active", enabled: singlesVisible && !busy, pageSize: singleActivityPageSize, loadPage: async (offset, limit) => {
    const page = await invoke<JobsTrackActivityPage>("jobs_track_activity", { track: "youtube_single", offset, limit });
    return { items: page.jobs, total: page.active_total };
  } });
  const youtubeSingleActivityQueryKey = [
    visible,
    showVideoIngest,
    showMediaLibrary,
    showInstagramArchive,
    videoArchiverTab,
    youtubeSingleActivityOffset,
    youtubeSingleHistoryAppliedSearch,
    youtubeSingleHistoryDirection,
  ].join("|");
  const youtubeSingleActivityQueryKeyRef = useRef(youtubeSingleActivityQueryKey);
  youtubeSingleActivityQueryKeyRef.current = youtubeSingleActivityQueryKey;
  const libraryLoadMoreQueryKey = JSON.stringify([
    canonicalLibraryPredicates,
    canonicalRawQuery,
    visible,
    showVideoIngest,
    showMediaLibrary,
    showInstagramArchive,
    videoArchiverTab,
    mediaLibraryFileStatus,
    mediaLibrarySearch,
    mediaLibrarySingleVideoOnly,
    mediaLibrarySortBy,
    mediaLibrarySortDirection,
    mediaLibrarySourceFilter,
    mediaLibraryTypeFilter,
    youtubeSingleHistoryAppliedSearch,
    youtubeSingleHistoryDirection,
  ]);
  const libraryLoadMoreQueryKeyRef = useRef(libraryLoadMoreQueryKey);
  libraryLoadMoreQueryKeyRef.current = libraryLoadMoreQueryKey;
  const youtubeSingleBackfillQueryKey = JSON.stringify([
    visible,
    showVideoIngest,
    showMediaLibrary,
    showInstagramArchive,
    videoArchiverTab,
    libraryPageSize,
    youtubeSingleHistoryAppliedSearch,
    youtubeSingleHistoryDirection,
  ]);
  const youtubeSingleBackfillQueryKeyRef = useRef(youtubeSingleBackfillQueryKey);
  youtubeSingleBackfillQueryKeyRef.current = youtubeSingleBackfillQueryKey;

  recurringViewRef.current = visible && showVideoIngest && videoArchiverTab === "youtube_recurring";
  const refreshSubscriptionSummary = useCallback(async () => {
    if (!recurringViewRef.current) return;
    if (subscriptionSummaryFlight.current) return subscriptionSummaryFlight.current;
    const flight = (async () => {
    const generation = ++projectionGenerationRef.current.summary;
    const current = () => ({ generation: projectionGenerationRef.current.summary, queryKey: recurringViewRef.current ? "recurring" : "hidden" });
    const result = await loadSubscriptionSummaryProjection(
      { generation, queryKey: "recurring" }, current,
      async () => {
        const [rows, archive] = await Promise.all([
          invoke<YoutubeSubscriptionRow[]>("youtube_subscriptions_list"),
          invoke<Record<string, number>>("youtube_subscriptions_archive_stats"),
        ]);
        return { rows, archive };
      },
    );
    if (result.kind === "stale") return;
    if (result.kind === "failed") {
      setSubscriptionSummaryError(result.message);
      markSubscriptionProjectionFailure("archive");
      return;
    }
    setSubscriptions((previous) => retainUnchangedProjection(previous, result.value.rows));
    setArchiveStats((previous) => retainUnchangedProjection(previous, result.value.archive));
    setSubscriptionsListState("ready");
    setSubscriptionSummaryError(null);
    setSubscriptionSummaryReady(true);
    setSubscriptionProjectionState((state) => state.archive === "ready" ? state : ({ ...state, archive: "ready" }));
    })();
    subscriptionSummaryFlight.current = flight;
    try { await flight; } finally {
      if (subscriptionSummaryFlight.current === flight) subscriptionSummaryFlight.current = null;
    }
  }, [markSubscriptionProjectionFailure]);

  const refreshSubscriptionActivity = useCallback(async () => {
    if (!showVideoIngest || videoArchiverTab !== "youtube_recurring") { projectionGenerationRef.current.activity += 1; return; }
    const generation = ++projectionGenerationRef.current.activity;
    const rows = await invoke<SubscriptionActivityRow[]>(
      "youtube_subscriptions_activity",
    ).catch(() => null);
    if (generation !== projectionGenerationRef.current.activity) return;
    if (rows === null) { markSubscriptionProjectionFailure("activity"); return; }
    const map: Record<string, SubscriptionActivityRow> = {};
    for (const row of rows) map[row.subscription_id] = row;
    setSubActivity((previous) => retainUnchangedProjection(previous, map));
    setSubscriptionProjectionState((current) => current.activity === "ready" ? current : ({ ...current, activity: "ready" }));
  }, [markSubscriptionProjectionFailure, showVideoIngest, videoArchiverTab]);

  // WP: poll the dedicated read-only download-activity command. Guarded with .catch(() => []) so an
  // unregistered command degrades to "no live download rows" instead of throwing; the run-state
  // resolver then falls back to the youtube_subscriptions_activity feed.
  const refreshSubscriptionDownloadActivity = useCallback(async () => {
    if (!showVideoIngest || videoArchiverTab !== "youtube_recurring") { projectionGenerationRef.current.download += 1; return; }
    const generation = ++projectionGenerationRef.current.download;
    const requestId = `download-activity-${generation}-${Date.now()}`;
    const rows = await invoke<SubscriptionDownloadActivityRow[]>(
      "subscription_download_activity",
      { requestId, spanId: requestId },
    ).catch(() => null);
    void diagnosticsTrace("frontend_receive", { request_id: requestId, span_id: requestId, pane: "subscription_download_activity" });
    if (generation !== projectionGenerationRef.current.download) return;
    if (rows === null) { markSubscriptionProjectionFailure("download"); return; }
    const map: Record<string, SubscriptionDownloadActivityRow> = {};
    for (const row of rows) {
      if (!row || typeof row.subscription_id !== "string") continue;
      map[row.subscription_id] = {
        subscription_id: row.subscription_id,
        running: Number(row.running) || 0,
        queued: Number(row.queued) || 0,
      };
    }
    setSubDownloadActivity((previous) => retainUnchangedProjection(previous, map));
    setSubscriptionProjectionState((current) => current.download === "ready" ? current : ({ ...current, download: "ready" }));
    requestAnimationFrame(() => void diagnosticsTrace("frontend_render_commit", { request_id: requestId, span_id: requestId, pane: "subscription_download_activity" }));
  }, [markSubscriptionProjectionFailure, showVideoIngest, videoArchiverTab]);

  const refreshActiveRefreshIds = useCallback(async () => {
    if (!showVideoIngest || videoArchiverTab !== "youtube_recurring") { projectionGenerationRef.current.active += 1; return; }
    const generation = ++projectionGenerationRef.current.active;
    const nextActiveRefreshIds = await invoke<string[]>(
      "youtube_subscriptions_active_refresh_ids",
    ).catch(() => null);
    if (generation !== projectionGenerationRef.current.active) return;
    if (nextActiveRefreshIds === null) { markSubscriptionProjectionFailure("active"); return; }
    setActiveRefreshSubIds((previous) => previous.size === nextActiveRefreshIds.length && nextActiveRefreshIds.every((id) => previous.has(id)) ? previous : new Set(nextActiveRefreshIds));
    setSubscriptionProjectionState((current) => current.active === "ready" ? current : ({ ...current, active: "ready" }));
  }, [markSubscriptionProjectionFailure, showVideoIngest, videoArchiverTab]);

  const refreshYoutubeSingleActivity = useCallback(async (signal?: AbortSignal) => {
    if (!visible || !showVideoIngest || videoArchiverTab !== "youtube_single") {
      projectionGenerationRef.current.youtubeSingleActivity += 1;
      return;
    }
    const generation = ++projectionGenerationRef.current.youtubeSingleActivity;
    const queryKey = [
      visible,
      showVideoIngest,
      showMediaLibrary,
      showInstagramArchive,
      videoArchiverTab,
      youtubeSingleActivityOffset,
      youtubeSingleHistoryAppliedSearch,
      youtubeSingleHistoryDirection,
    ].join("|");
    const page = await invoke<JobsTrackActivityPage>("jobs_track_activity", {
      track: "youtube_single",
      limit: singleActivityPageSize,
      offset: youtubeSingleActivityOffset,
    });
    if (
      signal?.aborted ||
      generation !== projectionGenerationRef.current.youtubeSingleActivity ||
      queryKey !== youtubeSingleActivityQueryKeyRef.current
    ) return;
    singleActivityRows.refresh({ preserveRange: true });
    setYoutubeSingleActivityPage((current) => {
      if (
        current &&
        current.queued === page.queued &&
        current.running === page.running &&
        current.offset === page.offset &&
        current.jobs.length === page.jobs.length &&
        current.jobs.every((job, index) => {
          const next = page.jobs[index];
          return next && job.id === next.id && job.status === next.status && job.progress === next.progress &&
            job.target_title === next.target_title && job.started_at_ms === next.started_at_ms;
        })
      ) {
        return current;
      }
      return page;
    });

    const previousTotal = previousYoutubeSingleActiveTotal.current;
    previousYoutubeSingleActiveTotal.current = page.active_total;
    if (previousTotal != null && page.active_total < previousTotal) {
      youtubeSingleHistoryRefreshPending.current = true;
    }
    if (youtubeSingleHistoryRefreshPending.current) {
      const history = await invoke<YoutubeSingleHistoryPage>("library_youtube_single_history", {
        limit: libraryPageSize,
        offset: 0,
        query: youtubeSingleHistoryAppliedSearch || null,
        direction: youtubeSingleHistoryDirection,
      });
      if (
        signal?.aborted ||
        generation !== projectionGenerationRef.current.youtubeSingleActivity ||
        queryKey !== youtubeSingleActivityQueryKeyRef.current
      ) return;
      youtubeSingleHistoryRefreshPending.current = false;
      setYoutubeSingleHistoryPage(history);
      refreshCollection();
    }
  }, [
    libraryPageSize,
    showVideoIngest,
    showInstagramArchive,
    showMediaLibrary,
    singleActivityPageSize,
    videoArchiverTab,
    visible,
    youtubeSingleActivityOffset,
    youtubeSingleHistoryAppliedSearch,
    youtubeSingleHistoryDirection,
  ]);

  const refresh = useCallback(async () => {
    const refreshEpoch = ++refreshEpochRef.current;
    if (canonicalSearchPending) return;
    const queryKey = libraryLoadMoreQueryKeyRef.current;
    if (usesCanonicalLibrary) setLibraryResultsLoading(true);
    try {
    const summaryGeneration = ++projectionGenerationRef.current.summary;
    const requestId = `library-${refreshEpoch}-${Date.now()}`;
    void diagnosticsTrace("frontend_request_started", { request_id: requestId, span_id: requestId, pane: "library" });
    setError(null);
    const wantsYoutubeSingleHistory = showVideoIngest && videoArchiverTab === "youtube_single";
    const wantsVideo = showVideoIngest;
    const wantsSubscriptions = wantsVideo && videoArchiverTab === "youtube_recurring";
    const wantsInstagram = showInstagramArchive;
    const wantsTiktok = showTiktokArchive;
    const wantsBatchRules = showImportControls;
    const [
      nextItemsResult,
      nextRules,
      nextSubscriptions,
      nextGroups,
      nextPresets,
      nextVideoLibraries,
      nextInstagramSubscriptions,
      nextTiktokSubscriptions,
    ] = await Promise.all([
      wantsYoutubeSingleHistory && !showMediaLibrary && !showInstagramArchive
        ? invoke<YoutubeSingleHistoryPage>("library_youtube_single_history", {
            limit: libraryPageSize,
            offset: 0,
            query: youtubeSingleHistoryAppliedSearch || null,
            direction: youtubeSingleHistoryDirection,
          })
        : Promise.resolve(null),
      wantsBatchRules
        ? invoke<BatchOnImportRules>("config_batch_on_import_get").catch(() => null)
        : Promise.resolve(null),
      wantsSubscriptions
        ? invoke<YoutubeSubscriptionRow[]>("youtube_subscriptions_list").catch(() => null)
        : Promise.resolve(null),
      wantsSubscriptions
        ? invoke<YoutubeSubscriptionGroupRow[]>("youtube_subscription_groups_list").catch(() => null)
        : Promise.resolve(null),
      wantsVideo
        ? invoke<DownloadPresetsConfig>("download_presets_get").catch(() => null)
        : Promise.resolve(null),
      wantsVideo
        ? invoke<VideoLibraryRow[]>("video_libraries_list").catch(() => null)
        : Promise.resolve(null),
      wantsInstagram
        ? invoke<InstagramSubscriptionRow[]>("instagram_subscriptions_list").then((rows) => {
          if (refreshEpoch === refreshEpochRef.current) { setInstagramSubscriptions(rows); setInstagramSubscriptionsListState("ready"); }
          return rows;
        }).catch(() => { if (refreshEpoch === refreshEpochRef.current) setInstagramSubscriptionsListState("failed"); return null; })
        : Promise.resolve(null),
      wantsTiktok
        ? invoke<TiktokSubscriptionRow[]>("tiktok_subscriptions_list").then((rows) => {
          if (refreshEpoch === refreshEpochRef.current) { setTiktokSubscriptions(rows); setTiktokSubscriptionsListState("ready"); }
          return rows;
        }).catch(() => { if (refreshEpoch === refreshEpochRef.current) setTiktokSubscriptionsListState("failed"); return null; })
        : Promise.resolve(null),
    ]);
    void diagnosticsTrace("frontend_receive", { request_id: requestId, span_id: requestId, pane: "library" });
    if (refreshEpoch !== refreshEpochRef.current || queryKey !== libraryLoadMoreQueryKeyRef.current) { void diagnosticsTrace("frontend_request_stale", { request_id: requestId, span_id: requestId, pane: "library" }, "warn"); return; }
    const wantsYoutubeHistoryView =
      wantsYoutubeSingleHistory && !showMediaLibrary && !showInstagramArchive;
    const nextYoutubeHistoryPage = wantsYoutubeHistoryView
      ? (nextItemsResult as YoutubeSingleHistoryPage)
      : null;
    setYoutubeSingleHistoryPage(nextYoutubeHistoryPage);
    refreshCollection();
    if (nextRules) setBatchRules(nextRules);
    if (nextSubscriptions && summaryGeneration === projectionGenerationRef.current.summary) {
      setSubscriptions(nextSubscriptions);
      setSubscriptionsListState("ready");
      subscriptionsListRetries.current = 0;
    } else if (wantsSubscriptions && summaryGeneration === projectionGenerationRef.current.summary) {
      markSubscriptionProjectionFailure("activity");
      setSubscriptionsListState("failed");
      if (subscriptionsListRetries.current < 5) {
        subscriptionsListRetries.current += 1;
        window.setTimeout(() => {
          void refreshRef.current?.();
        }, 3_000);
      }
    }
    if (nextGroups) setSubscriptionGroups(nextGroups);
    if (nextVideoLibraries) setVideoLibraries(nextVideoLibraries);
    if (nextInstagramSubscriptions) setInstagramSubscriptions(nextInstagramSubscriptions);
    if (nextTiktokSubscriptions) setTiktokSubscriptions(nextTiktokSubscriptions);
    if (nextPresets) {
      setDownloadPresets(nextPresets);
      setUrlBatchPresetId((current) => current || nextPresets.default_preset_id || "");
    }
    if (nextVideoLibraries) {
      setSubscriptionLibraryId((current) => current || nextVideoLibraries.find((library) => library.selected)?.id || "");
    }
    if (wantsSubscriptions) {
      invoke<boolean>("youtube_subscriptions_recurring_paused")
        .then((paused) => setRecurringStopped(paused))
        .catch(() => {});
    }
    } finally {
      if (refreshEpoch === refreshEpochRef.current) setLibraryResultsLoading(false);
    }
  }, [
    usesCanonicalLibrary,
    canonicalSearchPending,
    canonicalLibraryPredicates,
    libraryPageSize,
    mediaLibraryFileStatus,
    mediaLibrarySingleVideoOnly,
    mediaLibrarySortBy,
    mediaLibrarySortDirection,
    mediaLibrarySourceFilter,
    mediaLibraryTypeFilter,
    showImportControls,
    showInstagramArchive,
    showTiktokArchive,
    showMediaLibrary,
    showVideoIngest,
    markSubscriptionProjectionFailure,
    videoArchiverTab,
    youtubeSingleHistoryAppliedSearch,
    youtubeSingleHistoryDirection,
  ]);
  useEffect(() => {
    refreshRef.current = refresh;
  }, [refresh]);

  const chooseInstagramOutputDir = useCallback(async () => {
    setError(null);
    setNotice(null);
    try {
      const selected = await open({
        multiple: false,
        directory: true,
        title: "Select Instagram output folder",
      });
      if (!selected || typeof selected !== "string") return;
      setInstagramBatchOutputDir(selected);
    } catch (e) {
      setError(String(e));
    }
  }, []);

  const chooseVideoOutputDir = useCallback(async () => {
    setError(null);
    setNotice(null);
    try {
      const selected = await open({
        multiple: false,
        directory: true,
        title: "Select video output folder",
      });
      if (!selected || typeof selected !== "string") return;
      setUrlBatchOutputDir(selected);
    } catch (e) {
      setError(String(e));
    }
  }, []);

  const chooseVideoLibraryRoot = useCallback(async () => {
    setError(null);
    setNotice(null);
    try {
      const selected = await open({
        multiple: false,
        directory: true,
        title: "Select video library root",
      });
      if (!selected || typeof selected !== "string") return;
      setVideoLibraryRoot(selected);
      if (!videoLibraryName.trim()) {
        setVideoLibraryName(fileName(selected) || "Video library");
      }
    } catch (e) {
      setError(String(e));
    }
  }, [videoLibraryName]);

  async function saveVideoLibrary() {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const payload: VideoLibraryUpsert = {
        id: null,
        name: videoLibraryName.trim(),
        root_path: videoLibraryRoot.trim(),
        set_active: true,
      };
      if (!payload.name) throw new Error("Video library name is required.");
      if (!payload.root_path) throw new Error("Video library root is required.");
      const saved = await invoke<VideoLibraryRow>("video_libraries_upsert", { library: payload });
      setVideoLibraryName("");
      setVideoLibraryRoot("");
      setNotice(`Active video library: ${saved.name}`);
      await refresh();
      await refreshSharedDownloadDirStatus();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function setActiveVideoLibrary(id: string) {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const saved = await invoke<VideoLibraryRow>("video_libraries_set_active", { id });
      setNotice(`Active video library: ${saved.name}`);
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function removeVideoLibrary(id: string) {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const rows = await invoke<VideoLibraryRow[]>("video_libraries_remove", { id });
      setVideoLibraries(rows);
      setNotice("Video library removed from VoxVulgi. Files were not deleted.");
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function exportVideoLibraryBundle() {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const out = await save({
        title: "Export video library bundle",
        defaultPath: "video_library_bundle.json",
        filters: [{ name: "JSON", extensions: ["json"] }],
      });
      if (!out || typeof out !== "string") return;
      const summary = await invoke<VideoLibraryBundleSummary>("video_library_bundle_export", {
        outPath: out,
      });
      setNotice(
        `Exported ${summary.libraries} libraries, ${summary.youtube_subscriptions} subscriptions, and ${summary.library_items} media metadata rows.`,
      );
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function importVideoLibraryBundle() {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const selected = await open({
        multiple: false,
        directory: false,
        title: "Import video library bundle",
        filters: [{ name: "JSON", extensions: ["json"] }],
      });
      if (!selected || typeof selected !== "string") return;
      const summary = await invoke<VideoLibraryBundleSummary>("video_library_bundle_import", {
        inPath: selected,
      });
      setNotice(
        `Imported ${summary.libraries} libraries, ${summary.youtube_subscriptions} subscriptions, and ${summary.library_items} media metadata rows.`,
      );
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function transferVideoLibraryMetadata(
    mode: "copy" | "move",
    includeItems: boolean,
    includeSubscriptions: boolean,
  ) {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      if (!activeVideoLibrary) throw new Error("Choose an active source library first.");
      const target = otherVideoLibraries.find(
        (library) => library.id === videoLibraryTransferTargetId,
      );
      if (!target) throw new Error("Choose a different target library first.");
      const ok = await confirm(
        `This will ${mode} VoxVulgi metadata from "${activeVideoLibrary.name}" to "${target.name}". Media files are not moved, copied, deleted, or overwritten.`,
        {
          title: mode === "copy" ? "Copy library metadata" : "Move library metadata",
          kind: mode === "copy" ? "info" : "warning",
          okLabel: mode === "copy" ? "Copy metadata" : "Move metadata",
          cancelLabel: "Cancel",
        },
      );
      if (!ok) return;
      const summary = await invoke<VideoLibraryMetadataTransferSummary>(
        "video_library_metadata_transfer",
        {
          request: {
            source_library_id: activeVideoLibrary.id,
            target_library_id: target.id,
            mode,
            include_items: includeItems,
            include_subscriptions: includeSubscriptions,
          },
        },
      );
      setNotice(
        `Library metadata ${mode} complete: ${summary.items_copied} copied, ${summary.items_moved} moved, ${summary.subscriptions_moved} subscriptions moved.`,
      );
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function ensureActiveVideoLibraryForUrlBatch(): Promise<boolean> {
    if (urlBatchOutputDir.trim()) return true;
    if (activeVideoLibrary?.exists) return true;
    const missingLabel = activeVideoLibrary
      ? `${activeVideoLibrary.name}\n${activeVideoLibrary.root_path}`
      : "No active video library is configured.";
    const ok = await confirm(
      `The active video library is unavailable:\n\n${missingLabel}\n\nSelect an available folder to create or reconnect a temporary active library. The missing NAS library stays registered so you can switch back when it is online.`,
      {
        title: "Active library unavailable",
        kind: "warning",
        okLabel: "Select library",
        cancelLabel: "Cancel queue",
      },
    );
    if (!ok) return false;
    const selected = await open({
      multiple: false,
      directory: true,
      title: "Select available video library root",
    });
    if (!selected || typeof selected !== "string") return false;
    const saved = await invoke<VideoLibraryRow>("video_libraries_upsert", {
      library: {
        id: null,
        name: fileName(selected) || "Temporary video library",
        root_path: selected,
        set_active: true,
      },
    });
    setNotice(`Active video library: ${saved.name}`);
    await refresh();
    return true;
  }

  const chooseImageOutputDir = useCallback(async () => {
    setError(null);
    setNotice(null);
    try {
      const selected = await open({
        multiple: false,
        directory: true,
        title: "Select image output folder",
      });
      if (!selected || typeof selected !== "string") return;
      setImageBatchOutputDir(selected);
    } catch (e) {
      setError(String(e));
    }
  }, []);

  const chooseSubscriptionOutputDir = useCallback(async () => {
    setError(null);
    setNotice(null);
    try {
      const selected = await open({
        multiple: false,
        directory: true,
        title: "Select subscription output folder",
      });
      if (!selected || typeof selected !== "string") return;
      setSubscriptionOutputDirOverride(selected);
    } catch (e) {
      setError(String(e));
    }
  }, []);

  const chooseInstagramSubscriptionOutputDir = useCallback(async () => {
    setError(null);
    setNotice(null);
    try {
      const selected = await open({
        multiple: false,
        directory: true,
        title: "Select Instagram subscription output folder",
      });
      if (!selected || typeof selected !== "string") return;
      setInstagramSubscriptionOutputDirOverride(selected);
    } catch (e) {
      setError(String(e));
    }
  }, []);

  const choosePinterestOutputDir = useCallback(async () => {
    setError(null);
    setNotice(null);
    try {
      const selected = await open({
        multiple: false,
        directory: true,
        title: "Select Pinterest output folder",
      });
      if (!selected || typeof selected !== "string") return;
      setPinterestBatchOutputDir(selected);
    } catch (e) {
      setError(String(e));
    }
  }, []);

  useEffect(() => {
    projectionGenerationRef.current.archive += 1;
    projectionGenerationRef.current.activity += 1;
    projectionGenerationRef.current.download += 1;
    projectionGenerationRef.current.active += 1;
    projectionGenerationRef.current.loadMore += 1;
    projectionGenerationRef.current.preflight += 1;
    projectionGenerationRef.current.youtubeSingleActivity += 1;
    if (!visible) { refreshEpochRef.current += 1; return; }
    if (usesCanonicalLibrary) setLibraryResultsLoading(true);
    const timer = window.setTimeout(() => {
      refresh().catch((e) => setError(String(e)));
      void refreshSharedDownloadDirStatus();
    }, showMediaLibrary ? 350 : 150);
    return () => {
      window.clearTimeout(timer);
      refreshEpochRef.current += 1;
    };
  }, [refresh, usesCanonicalLibrary, showMediaLibrary, showVideoIngest, videoArchiverTab, visible]);

  const refreshYoutubeGate = useCallback(async () => {
    try {
      const snapshot = await invoke<{ youtube_gate: YoutubeGateSnapshot }>("jobs_track_runtime_get");
      setYoutubeGate(snapshot.youtube_gate);
    } catch {
      // Keep the last known gate state on a transient read failure.
    }
  }, []);

  async function retryYoutubeGateNow() {
    setYoutubeGateBusy(true);
    setYoutubeGateMessage(null);
    try {
      const result = await invoke<{ next_eligible_probe_at_ms: number }>("youtube_controlled_probe");
      setYoutubeGateMessage(
        `One-video retry eligible at ${new Date(result.next_eligible_probe_at_ms).toLocaleString()}.`,
      );
      await refreshYoutubeGate();
    } catch (e) {
      setYoutubeGateMessage(`Error: ${String(e)}`);
    } finally {
      setYoutubeGateBusy(false);
    }
  }

  async function returnYoutubeGateToBaseline() {
    setYoutubeGateBusy(true);
    setYoutubeGateMessage(null);
    try {
      await Promise.all([
        invoke("youtube_protection_return_to_baseline", { operation: "download" }),
        invoke("youtube_protection_return_to_baseline", { operation: "enumeration" }),
      ]);
      setYoutubeGateMessage("Automatic protection returned to the saved baseline.");
      await refreshYoutubeGate();
    } catch (e) {
      setYoutubeGateMessage(`Error: ${String(e)}`);
    } finally {
      setYoutubeGateBusy(false);
    }
  }

  usePollingLoop(refreshYoutubeGate, {
    enabled: visible && showVideoIngest,
    intervalMs: 30_000,
  });

  usePollingLoop(
    refreshYoutubeSingleActivity,
    {
      enabled: visible && showVideoIngest && videoArchiverTab === "youtube_single" && !busy,
      intervalMs: 5_000,
    },
  );

  usePollingLoop(
    async (signal) => {
      const pending = downloadPreflightRows.filter((row) => row.status === "storage_slow" || row.status === "storage_unreachable");
      if (!pending.length) return;
      const generation = ++projectionGenerationRef.current.preflight;
      const requestId = `preflight-${generation}-${Date.now()}`;
      const rows = await invoke<DownloadPreflightRow[]>("library_download_preflight", {
        urls: pending.map((row) => row.url),
        requestId,
        spanId: requestId,
      });
      if (signal.aborted || generation !== projectionGenerationRef.current.preflight) return;
      const updates = new Map(rows.flatMap((row) => {
        const original = pending[row.input_index];
        return original ? [[original.input_index, { ...row, input_index: original.input_index }] as const] : [];
      }));
      setDownloadPreflightRows((current) => current
        .map((row) => updates.get(row.input_index) ?? row)
        .filter((row) => row.status !== "ready"));
    },
    {
      enabled:
        visible &&
        showVideoIngest &&
        videoArchiverTab === "youtube_single" &&
        !busy &&
        downloadPreflightRows.some((row) => row.status === "storage_slow" || row.status === "storage_unreachable"),
      intervalMs: 10_000,
      immediate: false,
    },
  );

  useEffect(() => {
    const historyVisible =
      visible &&
      showVideoIngest &&
      videoArchiverTab === "youtube_single" &&
      !showMediaLibrary &&
      !showInstagramArchive;
    if (!historyVisible || youtubeSingleUnclassifiedTotal != null) return;
    let canceled = false;
    setYoutubeSingleUnclassifiedError(null);
    invoke<number>("library_youtube_single_unclassified_total")
      .then((total) => {
        if (!canceled) setYoutubeSingleUnclassifiedTotal(total);
      })
      .catch((readError) => {
        if (!canceled) setYoutubeSingleUnclassifiedError(String(readError));
      });
    return () => {
      canceled = true;
    };
  }, [
    showInstagramArchive,
    showMediaLibrary,
    showVideoIngest,
    videoArchiverTab,
    visible,
    youtubeSingleUnclassifiedTotal,
  ]);

  function toggleSelectedId(
    setter: Dispatch<SetStateAction<Set<string>>>,
    itemId: string,
  ) {
    setter((current) => {
      const next = new Set(current);
      if (next.has(itemId)) next.delete(itemId);
      else next.add(itemId);
      return next;
    });
  }

  async function selectAllMatchingMedia() {
    if (selectingAllMatches || canonicalSearchPending || libraryResultsLoading) return;
    const queryKey = libraryLoadMoreQueryKey;
    setSelectingAllMatches(true);
    setError(null);
    try {
      const itemIds = await collection.selectAll();
      if (queryKey !== libraryLoadMoreQueryKeyRef.current) return;
      setMediaLibrarySelectedIds(new Set(itemIds));
      setNotice(`Selected all ${itemIds.length} matching items.`);
    } catch (e) {
      if (queryKey === libraryLoadMoreQueryKeyRef.current) setError(`Could not select matching media: ${String(e)}`);
    } finally {
      setSelectingAllMatches(false);
    }
  }

  async function deleteSelectedVideoFiles(
    itemIds: string[],
    surface: "subscription" | "media_library",
    // Network storage has no Recycle Bin: a permanent delete there is its own explicit request and
    // leaves the chosen delete method as it is.
    modeForThisRequest: "trash" | "permanent" = libraryFileDeleteMode,
  ) {
    if (!itemIds.length) return false;
    const permanent = modeForThisRequest === "permanent";
    const sharedFileWarning = surface === "subscription"
      ? " This removes the saved file across VoxVulgi, including from any other playlist that shares it. The upstream playlist is unchanged."
      : "";
    const accepted = await confirm(
      permanent
        ? `Permanently delete ${itemIds.length} selected media file${itemIds.length === 1 ? "" : "s"}? The files cannot be restored from the Recycle Bin. VoxVulgi keeps the metadata and blocks automatic redownload.${sharedFileWarning}`
        : `Move ${itemIds.length} selected media file${itemIds.length === 1 ? "" : "s"} to the OS Recycle Bin? They keep using storage until the Recycle Bin is emptied. VoxVulgi keeps the metadata and blocks automatic redownload.${sharedFileWarning}`,
      {
        title: permanent ? "Permanently delete selected media" : "Delete selected media",
        kind: "warning",
        okLabel: permanent ? "Delete permanently" : "Move to Recycle Bin",
        cancelLabel: "Cancel",
      },
    );
    if (!accepted) return false;
    setBusy(true);
    setError(null);
    setNotice(null);
    setFileActionReceipts([]);
    try {
      const totals = { deleted: 0, already_deleted: 0, failed: 0 };
      let processed = 0;
      let interruptedError: string | null = null;
      for (let offset = 0; offset < itemIds.length; offset += 500) {
        const batch = itemIds.slice(offset, offset + 500);
        setNotice(`Deleting selected media: ${processed} of ${itemIds.length} processed…`);
        try {
          const receipt = await invoke<LibraryFileDeleteReceipt>("library_file_delete", { itemIds: batch, mode: modeForThisRequest });
          setFileActionReceipts((previous) => [...previous, receipt]);
          totals.deleted += receipt.deleted;
          totals.already_deleted += receipt.already_deleted;
          totals.failed += receipt.failed;
          processed += receipt.requested;
        } catch (batchError) {
          interruptedError = `Stopped after ${processed} of ${itemIds.length} items: ${String(batchError)}. ${totals.deleted} deleted; selection kept for review.`;
          break;
        }
      }
      setNotice(`Media file action${interruptedError ? " stopped" : " complete"}: ${totals.deleted} deleted, ${totals.already_deleted} already deleted, ${totals.failed} failed. Metadata and source memberships were preserved.`);
      if (surface === "subscription") {
        setSubscriptionMediaRevision((value) => value + 1);
      } else {
        if (!interruptedError && totals.failed === 0) setMediaLibrarySelectedIds(new Set());
        if (mediaLibraryInspected && itemIds.includes(mediaLibraryInspected.item.id)) setMediaLibraryInspected(null);
        await refresh();
      }
      if (interruptedError) setError(interruptedError);
      return !interruptedError && totals.failed === 0;
    } catch (e) {
      setError(String(e));
      return false;
    } finally {
      setBusy(false);
    }
  }

  async function redownloadSelectedDeletedVideos(
    itemIds: string[],
    surface: "subscription" | "media_library",
  ) {
    if (!itemIds.length) return false;
    const accepted = await confirm(
      `Queue a replacement download for ${itemIds.length} selected deleted video${itemIds.length === 1 ? "" : "s"}? This is the only action that can override their deleted state. Retry-all, update-all, and redownload-all remain blocked.`,
      {
        title: "Redownload selected deleted videos",
        kind: "warning",
        okLabel: "Queue selected",
        cancelLabel: "Cancel",
      },
    );
    if (!accepted) return false;
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const totals = { queued: 0, failed: 0 };
      for (let offset = 0; offset < itemIds.length; offset += 500) {
        const receipt = await invoke<ManualDeletedRedownloadReceipt>("library_operator_deleted_redownload", { itemIds: itemIds.slice(offset, offset + 500), subscriptionId: surface === "subscription" ? selectedSubscription?.id ?? null : null });
        totals.queued += receipt.queued;
        totals.failed += receipt.failed;
      }
      setNotice(`Explicit replacement request: ${totals.queued} queued, ${totals.failed} failed. Deleted status remains until each replacement imports successfully.`);
      if (surface === "subscription") {
        setSubscriptionMediaRevision((value) => value + 1);
      } else {
        if (totals.failed === 0) setMediaLibrarySelectedIds(new Set());
        await refresh();
      }
      return totals.failed === 0;
    } catch (e) {
      setError(String(e));
      return false;
    } finally {
      setBusy(false);
    }
  }

  useEffect(() => {
    const backfill = youtubeSingleHistoryPage?.backfill;
    const generation = ++projectionGenerationRef.current.youtubeSingleBackfill;
    const queryKey = youtubeSingleBackfillQueryKey;
    const isSuperseded = () => !isProjectionRequestCurrent(
      { generation, queryKey },
      {
        generation: projectionGenerationRef.current.youtubeSingleBackfill,
        queryKey: youtubeSingleBackfillQueryKeyRef.current,
      },
    );
    const historyVisible =
      visible &&
      showVideoIngest &&
      videoArchiverTab === "youtube_single" &&
      !showMediaLibrary &&
      !showInstagramArchive;
    const retryDelay = historyReadRetryDelay(youtubeLineageBackfillError, youtubeLineageReadFailures);
    if (
      !historyVisible ||
      !backfill?.has_more ||
      (youtubeLineageBackfillError && retryDelay === null)
    ) {
      return;
    }

    let canceled = false;
    const timer = window.setTimeout(async () => {
      setYoutubeLineageBackfillBusy(true);
      try {
        // The engine runner owns bounded lineage recovery so classification continues when this
        // tab is closed. This effect only refreshes the canonical projection; keeping a second
        // frontend writer here caused avoidable SQLite contention and made migration progress
        // depend on the WebView lifecycle.
        const page = await invoke<YoutubeSingleHistoryPage>("library_youtube_single_history", {
          limit: libraryPageSize,
          offset: 0,
          query: youtubeSingleHistoryAppliedSearch || null,
          direction: youtubeSingleHistoryDirection,
        });
        if (canceled || isSuperseded()) return;
        setError((previous) => previous === youtubeLineageBackfillError ? null : previous);
        setYoutubeLineageBackfillError(null);
        setYoutubeLineageReadFailures(0);
        setYoutubeSingleHistoryPage(page);
        refreshCollection();

      } catch (e) {
        if (!canceled && !isSuperseded()) {
          const message = `Single-video history classification paused: ${String(e)}`;
          setYoutubeLineageBackfillError(message);
          setYoutubeLineageReadFailures((failures) => failures + 1);
          setError(message);
        }
      } finally {
        if (!canceled && !isSuperseded()) setYoutubeLineageBackfillBusy(false);
      }
    }, retryDelay ?? 1500);

    return () => {
      canceled = true;
      projectionGenerationRef.current.youtubeSingleBackfill += 1;
      window.clearTimeout(timer);
    };
  }, [
    libraryPageSize,
    showInstagramArchive,
    showMediaLibrary,
    showVideoIngest,
    videoArchiverTab,
    visible,
    youtubeLineageBackfillError,
    youtubeLineageReadFailures,
    youtubeSingleBackfillQueryKey,
    youtubeSingleHistoryAppliedSearch,
    youtubeSingleHistoryDirection,
    youtubeSingleHistoryPage?.backfill,
  ]);

  // Poll after each settled read, including hidden headless WebViews. Counts come from the
  // committed canonical archive projection, never the bounded media slice.
  usePollingLoop(async () => {
    await Promise.all([refreshSubscriptionSummary(), refreshActiveRefreshIds(),
      refreshSubscriptionActivity(), refreshSubscriptionDownloadActivity()]);
  }, { enabled: visible && showVideoIngest && videoArchiverTab === "youtube_recurring",
    intervalMs: ACTIVE_REFRESH_IDS_DEFER_MS, initialDelayMs: ACTIVE_REFRESH_IDS_DEFER_MS });

  useEffect(() => {
    void refreshSubscriptionSummary();
  }, [refreshSubscriptionSummary, selectedSubscription?.id, subscriptionDetailTab, visible, showVideoIngest, videoArchiverTab]);

  const selectedRefreshActive = selectedSubscriptionId !== null && activeRefreshSubIds.has(selectedSubscriptionId);
  const previousSelectedRefresh = useRef({ id: selectedSubscriptionId, active: selectedRefreshActive });
  useEffect(() => {
    const previous = previousSelectedRefresh.current;
    previousSelectedRefresh.current = { id: selectedSubscriptionId, active: selectedRefreshActive };
    if (previous.id === selectedSubscriptionId && previous.active && !selectedRefreshActive) {
      void refreshSubscriptionSummary();
    }
  }, [selectedRefreshActive, selectedSubscriptionId, refreshSubscriptionSummary]);

  useEffect(() => () => {
    for (const key of ["summary", "active", "activity", "download"] as const) projectionGenerationRef.current[key] += 1;
  }, [visible, showVideoIngest, videoArchiverTab]);

  useEffect(() => {
    if (!otherVideoLibraries.length) {
      if (videoLibraryTransferTargetId) setVideoLibraryTransferTargetId("");
      return;
    }
    if (!otherVideoLibraries.some((library) => library.id === videoLibraryTransferTargetId)) {
      setVideoLibraryTransferTargetId(otherVideoLibraries[0].id);
    }
  }, [otherVideoLibraries, videoLibraryTransferTargetId]);

  useEffect(() => {
    safeLocalStorageSet("voxvulgi.v1.settings.asr_lang", asrLang);
  }, [asrLang]);

  useEffect(() => {
    safeLocalStorageSet("voxvulgi.v1.library.advanced_mode", advancedMode ? "1" : "0");
  }, [advancedMode]);

  useEffect(() => {
    safeLocalStorageSet("voxvulgi.v1.library.video_archiver_tab", videoArchiverTab);
  }, [videoArchiverTab]);

  useEffect(() => {
    safeLocalStorageSet("voxvulgi.v1.library.url_batch_output_dir", urlBatchOutputDir);
  }, [urlBatchOutputDir]);

  useEffect(() => {
    safeLocalStorageSet("voxvulgi.v1.library.url_batch_preset_id", urlBatchPresetId);
  }, [urlBatchPresetId]);

  useEffect(() => {
    safeLocalStorageSet(
      "voxvulgi.v1.library.youtube_single_history_search",
      youtubeSingleHistorySearch,
    );
  }, [youtubeSingleHistorySearch]);

  useEffect(() => {
    const timer = window.setTimeout(
      () => setYoutubeSingleHistoryAppliedSearch(youtubeSingleHistorySearch.trim()),
      300,
    );
    return () => window.clearTimeout(timer);
  }, [youtubeSingleHistorySearch]);

  useEffect(() => {
    safeLocalStorageSet(
      "voxvulgi.v1.library.youtube_single_history_direction",
      youtubeSingleHistoryDirection,
    );
  }, [youtubeSingleHistoryDirection]);

  useEffect(() => {
    safeLocalStorageSet("voxvulgi.v1.library.instagram_batch_output_dir", instagramBatchOutputDir);
  }, [instagramBatchOutputDir]);

  useEffect(() => {
    safeLocalStorageSet(
      "voxvulgi.v1.library.instagram_batch_use_browser_cookies",
      instagramBatchUseBrowserCookies ? "1" : "0",
    );
  }, [instagramBatchUseBrowserCookies]);

  useEffect(() => {
    safeLocalStorageSet(
      "voxvulgi.v1.library.instagram_batch_browser_cookie_source",
      instagramBatchBrowserCookieSource,
    );
  }, [instagramBatchBrowserCookieSource]);

  useEffect(() => {
    safeLocalStorageSet(
      "voxvulgi.v1.library.instagram_subscription_folder_map",
      instagramSubscriptionFolderMap,
    );
  }, [instagramSubscriptionFolderMap]);

  useEffect(() => {
    safeLocalStorageSet(
      "voxvulgi.v1.library.instagram_subscription_output_dir_override",
      instagramSubscriptionOutputDirOverride,
    );
  }, [instagramSubscriptionOutputDirOverride]);

  useEffect(() => {
    safeLocalStorageSet(
      "voxvulgi.v1.library.instagram_subscription_use_browser_cookies",
      instagramSubscriptionUseBrowserCookies ? "1" : "0",
    );
  }, [instagramSubscriptionUseBrowserCookies]);

  useEffect(() => {
    safeLocalStorageSet(
      "voxvulgi.v1.library.instagram_subscription_browser_cookie_source",
      instagramSubscriptionBrowserCookieSource,
    );
  }, [instagramSubscriptionBrowserCookieSource]);

  useEffect(() => {
    safeLocalStorageSet(
      "voxvulgi.v1.library.instagram_subscription_active",
      instagramSubscriptionActive ? "1" : "0",
    );
  }, [instagramSubscriptionActive]);

  useEffect(() => {
    safeLocalStorageSet(
      "voxvulgi.v1.library.instagram_subscription_refresh_interval_minutes",
      String(instagramSubscriptionRefreshIntervalMinutes),
    );
  }, [instagramSubscriptionRefreshIntervalMinutes]);

  useEffect(() => {
    safeLocalStorageSet("voxvulgi.v1.library.image_batch_max_pages", String(imageBatchMaxPages));
  }, [imageBatchMaxPages]);

  useEffect(() => {
    safeLocalStorageSet(
      "voxvulgi.v1.library.image_batch_delay_seconds",
      String(imageBatchDelaySeconds),
    );
  }, [imageBatchDelaySeconds]);

  useEffect(() => {
    safeLocalStorageSet(
      "voxvulgi.v1.library.image_batch_allow_cross_domain",
      imageBatchAllowCrossDomain ? "1" : "0",
    );
  }, [imageBatchAllowCrossDomain]);

  useEffect(() => {
    safeLocalStorageSet(
      "voxvulgi.v1.library.image_batch_follow_content_links",
      imageBatchFollowContentLinks ? "1" : "0",
    );
  }, [imageBatchFollowContentLinks]);

  useEffect(() => {
    safeLocalStorageSet("voxvulgi.v1.library.image_batch_skip_keywords", imageBatchSkipKeywords);
  }, [imageBatchSkipKeywords]);

  useEffect(() => {
    safeLocalStorageSet("voxvulgi.v1.library.image_batch_output_dir", imageBatchOutputDir);
  }, [imageBatchOutputDir]);

  useEffect(() => {
    safeLocalStorageSet("voxvulgi.v1.library.pinterest_batch_text", pinterestBatchText);
  }, [pinterestBatchText]);

  useEffect(() => {
    safeLocalStorageSet(
      "voxvulgi.v1.library.pinterest_batch_output_dir",
      pinterestBatchOutputDir,
    );
  }, [pinterestBatchOutputDir]);

  useEffect(() => {
    safeLocalStorageSet(
      "voxvulgi.v1.library.youtube_subscription_folder_map",
      subscriptionFolderMap,
    );
  }, [subscriptionFolderMap]);

  useEffect(() => {
    safeLocalStorageSet(
      "voxvulgi.v1.library.youtube_subscription_output_dir_override",
      subscriptionOutputDirOverride,
    );
  }, [subscriptionOutputDirOverride]);

  useEffect(() => {
    safeLocalStorageSet(
      "voxvulgi.v1.library.youtube_subscription_active",
      subscriptionActive ? "1" : "0",
    );
  }, [subscriptionActive]);

  useEffect(() => {
    safeLocalStorageSet("voxvulgi.v1.library.instagram_archiver_tab", instagramArchiverTab);
  }, [instagramArchiverTab]);

  useEffect(() => {
    safeLocalStorageSet("voxvulgi.v1.library.instagram_gallery_profile_filter", instagramGalleryProfileFilter);
  }, [instagramGalleryProfileFilter]);

  useEffect(() => {
    safeLocalStorageSet("voxvulgi.v1.library.instagram_gallery_favorites_only", instagramGalleryFavoritesOnly ? "1" : "0");
  }, [instagramGalleryFavoritesOnly]);

  useEffect(() => {
    safeLocalStorageSet(
      "voxvulgi.v1.library.youtube_subscription_refresh_interval_minutes",
      String(subscriptionRefreshIntervalMinutes),
    );
  }, [subscriptionRefreshIntervalMinutes]);

  useEffect(() => {
    safeLocalStorageSet("voxvulgi.v1.library.media_type_filter", mediaLibraryTypeFilter);
  }, [mediaLibraryTypeFilter]);

  useEffect(() => {
    safeLocalStorageSet(
      "voxvulgi.v1.library.favorites",
      JSON.stringify(Array.from(mediaFavorites)),
    );
  }, [mediaFavorites]);

  useEffect(() => {
    safeLocalStorageSet("voxvulgi.v1.library.media_source_filter", mediaLibrarySourceFilter);
  }, [mediaLibrarySourceFilter]);

  useEffect(() => {
    safeLocalStorageSet("voxvulgi.v1.library.media_file_status", mediaLibraryFileStatus);
  }, [mediaLibraryFileStatus]);

  useEffect(() => {
    setMediaLibrarySelectedIds(new Set());
  }, [canonicalLibraryPredicates, canonicalRawQuery]);

  useEffect(() => {
    safeLocalStorageSet(
      "voxvulgi.v1.library.media_single_video_only",
      mediaLibrarySingleVideoOnly ? "1" : "0",
    );
  }, [mediaLibrarySingleVideoOnly]);

  useEffect(() => {
    safeLocalStorageSet("voxvulgi.v1.library.media_sort_by", mediaLibrarySortBy);
  }, [mediaLibrarySortBy]);

  useEffect(() => {
    safeLocalStorageSet("voxvulgi.v1.library.media_sort_direction", mediaLibrarySortDirection);
  }, [mediaLibrarySortDirection]);

  useEffect(() => {
    safeLocalStorageSet("voxvulgi.v1.library.media_group_mode", mediaLibraryGroupMode);
  }, [mediaLibraryGroupMode]);

  useEffect(() => {
    safeLocalStorageSet(
      "voxvulgi.v1.library.media_singles_placement",
      mediaLibrarySinglesPlacement,
    );
  }, [mediaLibrarySinglesPlacement]);

  useEffect(() => {
    safeLocalStorageSet("voxvulgi.v1.library.media_view_mode", mediaLibraryViewMode);
  }, [mediaLibraryViewMode]);

  // WP: persist the "hide activity list" toggle (hidden by default).
  useEffect(() => {
    safeLocalStorageSet(
      "voxvulgi.v1.library.hide_processing_list",
      hideProcessingList ? "1" : "0",
    );
  }, [hideProcessingList]);

  async function importFile() {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const ffmpeg = await invoke<FfmpegToolsStatus>("tools_ffmpeg_status");
      if (!ffmpeg.ffmpeg_version || !ffmpeg.ffprobe_version) {
        const ok = await confirm(
          "FFmpeg tools improve import (metadata + thumbnails) and are required for many audio/video jobs.\n\nInstall FFmpeg tools now? (Offline-full installers already include them; this ensures they are available.)\n\nIf you continue without installing, import will still work but some features may be unavailable until you install FFmpeg.",
          {
            title: "FFmpeg required",
            kind: "warning",
            okLabel: "Install FFmpeg tools",
            cancelLabel: "Import anyway",
          },
        );
        if (ok) {
          setNotice(
            "Installing FFmpeg tools. This may take a minute.",
          );
          await invoke<FfmpegToolsStatus>("tools_ffmpeg_install");
        } else {
          setNotice("Importing without FFmpeg metadata/thumbnail support.");
        }
      }

      const selected = await open({
        multiple: false,
        directory: false,
      });
      if (!selected || typeof selected !== "string") return;

      const queued = await invoke<EnqueuedJobReceipt>("jobs_enqueue_import_local", { path: selected });
      setNotice(`Queued ${jobTrackLabel(queued.track)} import job ${queued.id.slice(0, 8)}.`);
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function openMediaFile(item: LibraryItem) {
    if (pendingShellItems.has(item.id)) return;
    const revision = ++shellRequestRevision.current;
    setPendingShellItems((items) => new Set(items).add(item.id));
    setError(null);
    setNotice(`Opening ${item.title || item.media_path}… You can keep browsing.`);
    try {
      const opened = await openPathBestEffort(item.media_path);
      if (revision === shellRequestRevision.current) setNotice(`Open request sent: ${opened.path}`);
    } catch (e) {
      if (revision === shellRequestRevision.current) {
        const copied = await copyPathToClipboard(item.media_path);
        if (revision === shellRequestRevision.current) setError(`Open media file failed: ${String(e)}.${copied ? " Media path copied to clipboard." : ""}`);
      }
    } finally {
      setPendingShellItems((items) => { const next = new Set(items); next.delete(item.id); return next; });
    }
  }

  async function revealMediaFile(item: LibraryItem) {
    if (pendingShellItems.has(item.id)) return;
    const revision = ++shellRequestRevision.current;
    setPendingShellItems((items) => new Set(items).add(item.id));
    setError(null);
    setNotice(`Opening folder for ${item.title || item.media_path}… You can keep browsing.`);
    try {
      const revealed = await revealPath(item.media_path);
      if (revision === shellRequestRevision.current) setNotice(`Folder request sent: ${revealed}`);
    } catch (e) {
      if (revision === shellRequestRevision.current) {
        const copied = await copyPathToClipboard(item.media_path);
        if (revision === shellRequestRevision.current) setError(`Reveal media file failed: ${String(e)}.${copied ? " Media path copied to clipboard." : ""}`);
      }
    } finally {
      setPendingShellItems((items) => { const next = new Set(items); next.delete(item.id); return next; });
    }
  }

  function preflightIdentityKey(row: DownloadPreflightRow): string {
    return `${row.service ?? "invalid"}:${row.media_id ?? row.input_index}`;
  }

  async function rerunDownloadPreflight(urls: string[]) {
    if (!urls.length) {
      setDownloadPreflightRows([]);
      return;
    }
    const requestId = `preflight-rerun-${Date.now()}`;
    const started = performance.now();
    void diagnosticsTrace("frontend_request_started", { request_id: requestId, span_id: requestId, pane: "download_preflight_rerun" });
    const rows = await invoke<DownloadPreflightRow[]>("library_download_preflight", {
      urls,
      requestId,
      spanId: requestId,
    });
    void diagnosticsTrace("frontend_receive", { request_id: requestId, span_id: requestId, pane: "download_preflight_rerun", elapsed_ms: Math.round(performance.now() - started) });
    setDownloadPreflightRows(rows.filter((row) => row.status !== "ready"));
    requestAnimationFrame(() => void diagnosticsTrace("frontend_render_commit", { request_id: requestId, span_id: requestId, pane: "download_preflight_rerun" }));
  }

  async function queueApprovedMissing(rows: DownloadPreflightRow[]) {
    const approved = rows.filter(
      (row): row is DownloadPreflightRow & { library_item_id: string } =>
        row.status === "missing" && Boolean(row.library_item_id),
    );
    if (!approved.length) return;
    setBusy(true);
    setError(null);
    try {
      const decision = await chooseSelectedDownloadStart(approved.length, false, approved.some((row) => row.service === "youtube"));
      if (decision === null) return;
      const submission = await enqueueDownloadSubmission({
        urls: approved.map((row) => row.url),
        authCookie: null,
        outputDir: urlBatchOutputDir.trim() || null,
        useBrowserCookies: false,
        browserCookieSource: null,
        presetId: urlBatchPresetId.trim() || null,
        approvedMissingItemIds: approved.map((row) => row.library_item_id),
      }, decision);
      const queued = submission.jobs;
      setNotice(`Queued ${queued.length} approved missing-video download${queued.length === 1 ? "" : "s"}. Exact job IDs: ${queued.map((job) => job.id).join(", ")}.`);
      if (submission.submission_error) {
        setError(`The videos are queued and the queue is paused; selected start was not admitted: ${submission.submission_error}`);
        await refreshYoutubeSingleActivity();
        return;
      }
      const startReceipt = submission.start;
      setNotice(
        `Approved redownload for ${queued.length} missing canonical video${queued.length === 1 ? "" : "s"}. The existing library identity is retained.${startReceipt ? ` ${selectedDownloadStartMessage(startReceipt)}` : ""}`,
      );
      await rerunDownloadPreflight(downloadPreflightRows.map((row) => row.url));
      await refreshYoutubeSingleActivity();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function relocateMissingVideo(row: DownloadPreflightRow) {
    if (!row.library_item_id) return;
    const selected = await open({
      multiple: false,
      directory: false,
      title: `Relocate ${row.library_title || "missing video"}`,
    });
    if (!selected || typeof selected !== "string") return;
    setBusy(true);
    setError(null);
    try {
      await invoke("library_canonical_media_relocate", {
        itemId: row.library_item_id,
        newPath: selected,
      });
      setNotice("The canonical library record now points to the selected existing file. No download was queued.");
      await rerunDownloadPreflight(downloadPreflightRows.map((entry) => entry.url));
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function replaceFailedSourceUrl(row: DownloadPreflightRow) {
    if (!row.service || !row.media_id) return;
    const key = preflightIdentityKey(row);
    const newUrl = (replacementUrlByIdentity[key] ?? "").trim();
    if (!newUrl) {
      setError("Enter the replacement link first.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await invoke("library_canonical_source_replace", {
        service: row.service,
        mediaId: row.media_id,
        newUrl,
      });
      const nextRows = downloadPreflightRows.map((entry) =>
        preflightIdentityKey(entry) === key ? { ...entry, url: newUrl } : entry,
      );
      setReplacementUrlByIdentity((current) => ({ ...current, [key]: "" }));
      await rerunDownloadPreflight(nextRows.map((entry) => entry.url));
      setUrlBatchText(nextRows.map((entry) => entry.url).join("\n"));
      setNotice("Replacement link verified as the same canonical video. You can now approve its redownload.");
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function allowDownloadsAgain(row: DownloadPreflightRow) {
    setBusy(true);
    setError(null);
    try {
      const lifted = await invoke<boolean>("downloads_allow_again", { url: row.url });
      setNotice(lifted ? "This video may be downloaded again." : "This video was not removed.");
      await rerunDownloadPreflight(downloadPreflightRows.map((entry) => entry.url));
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function removeMissingLibraryRecord(row: DownloadPreflightRow) {
    if (!row.library_item_id) return;
    const ok = await confirm(
      `Remove the library record for "${row.library_title || row.url}"? This removes metadata only. VoxVulgi will not delete any media file and will not download it again until you allow it.`,
      { title: "Remove missing-video record", kind: "warning" },
    );
    if (!ok) return;
    setBusy(true);
    setError(null);
    try {
      await invoke("library_canonical_record_remove", { itemId: row.library_item_id });
      setNotice("Removed the library metadata record. No media file was deleted. It is not downloaded again until you allow it.");
      await rerunDownloadPreflight(downloadPreflightRows.map((entry) => entry.url));
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }


  function resolveSelectedStart(mode: "only" | "continue_all" | null) {
    const resolve = selectedStartResolve.current;
    selectedStartResolve.current = null;
    setSelectedStartPrompt(null);
    resolve?.(mode);
  }

  async function enqueueDownloadSubmission(args: Record<string, unknown>, mode: "only" | "continue_all" | "normal") {
    if (mode === "normal") {
      return { jobs: await invoke<SinglesEnqueuedJob[]>("jobs_enqueue_download_batch", args), start: null, submission_error: null };
    }
    return invoke<{ jobs: SinglesEnqueuedJob[]; start: { rest_paused: boolean; held: boolean; hold_reason: string | null; next_eligible_at_ms: number | null } | null; submission_error: string | null }>("jobs_enqueue_selected_download_batch", { ...args, mode });
  }

  async function chooseSelectedDownloadStart(count: number, force = false, hasYoutube = true): Promise<"only" | "continue_all" | "normal" | null> {
    const [control, runtime] = await Promise.all([
      invoke<{ paused: boolean }>("jobs_queue_control_get"),
      invoke<{ youtube_gate: YoutubeGateSnapshot }>("jobs_track_runtime_get"),
    ]);
    const gate = runtime.youtube_gate;
    if (!force && !shouldOfferSelectedDownloadStart(control.paused, gate, hasYoutube)) return "normal";
    return new Promise((resolve) => {
      selectedStartResolve.current = resolve;
      setSelectedStartPrompt({ count, reason: control.paused ? "The download queue is paused." : youtubeGateText(gate) || "Choose how to start this selection." });
    });
  }

  async function startSelectedDownloads(jobIds: string[], mode: "only" | "continue_all") {
    const receipt = await invoke<{ job_ids: string[]; held: boolean; hold_reason: string | null; rest_paused: boolean; next_eligible_at_ms: number | null }>("jobs_start_selected_downloads", { jobIds, mode });
    setYoutubeGateMessage(selectedDownloadStartMessage(receipt));
    return receipt;
  }

  async function startExistingDownload(jobId: string, batchId?: string) {
    setBusy(true);
    setError(null);
    try {
      const jobIds = batchId ? await invoke<string[]>("jobs_queued_download_batch_ids", { batchId }) : [jobId];
      if (!jobIds.length) throw new Error("This selection no longer has queued videos. Refresh the activity list.");
      const decision = await chooseSelectedDownloadStart(jobIds.length, true);
      if (decision === null || decision === "normal") return;
      const receipt = await startSelectedDownloads(jobIds, decision);
      setNotice(selectedDownloadStartMessage(receipt));
      await Promise.all([refresh(), refreshYoutubeSingleActivity()]);
    } catch (e) { setError(String(e)); }
    finally { setBusy(false); }
  }

  async function enqueueUrlBatch() {
    if (batchSubmitting.current) return;
    const urls = urlBatchText.split(/[\s,;]+/).map((value) => value.trim()).filter(Boolean);
    if (!urls.length || urls.length > maxBatchUrls) {
      setError(!urls.length ? "Enter at least one URL." : `Too many URLs. Maximum ${maxBatchUrls}.`);
      return;
    }
    batchSubmitting.current = true;
    const reportId = ++batchResultId.current;
    let preflight: DownloadPreflightRow[] | null = null;
    let enqueueInvoked = false;
    const showResults = (rows: SinglesBatchInputResult[]) => setBatchResults({ id: reportId, rows });
    setBatchResults(null);
    setBatchStage(`Checking destination for ${urls.length} links…`);
    setBusy(true);
    projectionGenerationRef.current.preflight += 1;
    setError(null);
    setNotice(null);
    try {
      await (downloadDir ? Promise.resolve(downloadDir) : refreshSharedDownloadDirStatus());
      if (!activeVideoLibrary?.exists && !urlBatchOutputDir.trim()) {
        const ready = await ensureActiveVideoLibraryForUrlBatch();
        if (!ready) {
          showResults(unfinishedSinglesBatchResults(urls, "canceled"));
          setNotice("Nothing was queued. Pick an available video library, or choose a folder to save to.");
          return;
        }
      }
      const requestId = `preflight-enqueue-${Date.now()}`;
      const preflightStarted = performance.now();
      setBatchStage(`Checking ${urls.length} links…`);
      void diagnosticsTrace("frontend_request_started", { request_id: requestId, span_id: requestId, pane: "download_preflight_enqueue" });
      preflight = await invoke<DownloadPreflightRow[]>("library_download_preflight", {
        urls,
        requestId,
        spanId: requestId,
      });
      void diagnosticsTrace("frontend_receive", { request_id: requestId, span_id: requestId, pane: "download_preflight_enqueue", elapsed_ms: Math.round(performance.now() - preflightStarted) });
      const blocked = preflight.filter((row) => row.status !== "ready");
      const readyUrls = preflight.filter((row) => row.status === "ready").map((row) => row.url);
      setDownloadPreflightExpanded(false);
      setDownloadPreflightPage(0);
      setDownloadPreflightRows(blocked);
      requestAnimationFrame(() => void diagnosticsTrace("frontend_render_commit", { request_id: requestId, span_id: requestId, pane: "download_preflight_enqueue" }));
      if (!readyUrls.length) {
        showResults(reconcileSinglesBatchResults(preflight, { kind: "reported", jobs: [] }));
        setNotice(
          `Nothing new was queued. ${blocked.length} input${blocked.length === 1 ? " needs" : "s need"} review below because it is already present, active, missing, unreachable, duplicated, or invalid.`,
        );
        return;
      }
      setBatchStage(`Checked ${urls.length} links. ${readyUrls.length} ready to queue.`);
      const decision = await chooseSelectedDownloadStart(readyUrls.length, false, preflight.some((row) => row.status === "ready" && row.service === "youtube"));
      if (decision === null) {
        showResults(reconcileSinglesBatchResults(preflight, { kind: "canceled" }));
        return;
      }
      setBatchStage(`Queueing ${readyUrls.length} eligible links…`);
      enqueueInvoked = true;
      const submission = await enqueueDownloadSubmission({
        urls: readyUrls,
        authCookie: null,
        outputDir: urlBatchOutputDir.trim() || null,
        useBrowserCookies: false,
        browserCookieSource: null,
        presetId: urlBatchPresetId.trim() || null,
        approvedMissingItemIds: [],
      }, decision);
      const queued = submission.jobs;
      let results = reconcileSinglesBatchResults(preflight, { kind: "reported", jobs: queued });
      showResults(results);
      const unmatched = results.filter((row) => row.disposition === "unconfirmed");
      if (unmatched.length) {
        setBatchStage(`Rechecking ${unmatched.length} links without a queue receipt…`);
        const rechecked = await invoke<DownloadPreflightRow[]>("library_download_preflight", {
          urls: unmatched.map((row) => row.url),
          requestId,
          spanId: requestId,
        }).catch(() => undefined);
        if (rechecked) {
          results = reconcileSinglesBatchResults(preflight, { kind: "reported", jobs: queued, rechecked });
          showResults(results);
        }
      }
      if (submission.submission_error) {
        setError(`The videos are queued and the queue is paused; selected start was not admitted: ${submission.submission_error}`);
        return;
      }
      const startReceipt = submission.start;
      setUrlBatchText(results.filter((row) => row.disposition !== "queued").map((row) => row.url).join("\n"));
      const visibleJobIds = queued.slice(0, 3).map((job) => job.id.slice(0, 8));
      const extraCount = Math.max(0, queued.length - visibleJobIds.length);
      const receipt = visibleJobIds.length
        ? ` Job ${visibleJobIds.join(", ")}${extraCount ? ` + ${extraCount} more` : ""}.`
        : "";
      const tracks = summarizeEnqueuedTracks(queued);
      setNotice(
        `Queued ${queued.length} new download job${queued.length === 1 ? "" : "s"}${tracks ? `: ${tracks}.` : "."}${receipt}${blocked.length ? ` ${blocked.length} input${blocked.length === 1 ? " needs" : "s need"} review below.` : ""}${startReceipt ? ` ${selectedDownloadStartMessage(startReceipt)}` : ""}`,
      );
    } catch (e) {
      const kind = enqueueInvoked ? "unconfirmed" : "not_submitted";
      showResults(preflight ? reconcileSinglesBatchResults(preflight, { kind }) : unfinishedSinglesBatchResults(urls, kind));
      setError(String(e));
    } finally {
      batchSubmitting.current = false;
      setBatchStage(null);
      setBusy(false);
    }
  }

  async function enqueueInstagramBatch() {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const urls = instagramBatchText
        .split(/[\s,;]+/)
        .map((value) => value.trim())
        .filter(Boolean);
      if (!urls.length) {
        throw new Error("Enter at least one Instagram URL.");
      }
      if (urls.length > maxInstagramBatchUrls) {
        throw new Error(`Too many Instagram URLs. Maximum ${maxInstagramBatchUrls}.`);
      }
      const effectiveStatus = downloadDir ?? (await refreshSharedDownloadDirStatus());
      const featureStatus = featureRootStatus(effectiveStatus, "instagram");
      if (!featureStatus?.exists && !instagramBatchOutputDir.trim()) {
        throw new Error(
          "The Instagram folder is not set up yet. Open Options to choose a folder, or type a folder to save to here.",
        );
      }
      const effectiveBrowserCookieSource = instagramBatchUseBrowserCookies
        ? instagramBatchBrowserCookieSource.trim() || DEFAULT_BROWSER_COOKIE_SOURCE
        : null;

      const queued = await invoke<EnqueuedJobReceipt[]>("jobs_enqueue_instagram_batch", {
        urls,
        authCookie: instagramBatchAuthCookie.trim() || null,
        outputDir: instagramBatchOutputDir.trim() || null,
        useBrowserCookies: instagramBatchUseBrowserCookies,
        browserCookieSource: effectiveBrowserCookieSource,
      });

      setInstagramBatchText("");
      setNotice(
        `Queued ${queued.length} Instagram job${queued.length === 1 ? "" : "s"}${queued.length ? `: ${summarizeEnqueuedTracks(queued)}.` : "."}`,
      );
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function enqueueTiktokBatch() {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const urls = tiktokBatchText.split(/[\s,;]+/).map((value) => value.trim()).filter(Boolean);
      if (!urls.length) throw new Error("Enter at least one TikTok video URL.");
      if (urls.length > maxBatchUrls) throw new Error(`Too many TikTok URLs. Maximum ${maxBatchUrls}.`);
      const queued = await invoke<EnqueuedJobReceipt[]>("jobs_enqueue_tiktok_batch", {
        urls,
        authCookie: null,
        outputDir: tiktokBatchOutputDir.trim() || null,
        useBrowserCookies: tiktokBatchUseBrowserCookies,
        browserCookieSource: tiktokBatchUseBrowserCookies
          ? tiktokBatchBrowserCookieSource.trim() || DEFAULT_BROWSER_COOKIE_SOURCE
          : null,
      });
      setTiktokBatchText("");
      setNotice(`Queued ${queued.length} TikTok single job${queued.length === 1 ? "" : "s"}.`);
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function enqueueImageBatch() {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const effectiveStatus = downloadDir ?? (await refreshSharedDownloadDirStatus());
      const featureStatus = featureRootStatus(effectiveStatus, "images");
      if (!featureStatus?.exists && !imageBatchOutputDir.trim()) {
        throw new Error(
          "The image folder is not set up yet. Open Options to choose a folder, use the default, or type a folder to save to here.",
        );
      }

      const startUrls = imageBatchUrlsText
        .split(/[\s,;]+/)
        .map((value) => value.trim())
        .filter(Boolean);
      if (!startUrls.length) {
        throw new Error("Enter at least one blog/forum URL.");
      }
      if (startUrls.length > maxImageBatchUrls) {
        throw new Error(`Too many start URLs. Maximum ${maxImageBatchUrls}.`);
      }

      const skipKeywords = imageBatchSkipKeywords
        .split(/[\s,;]+/)
        .map((value) => value.trim())
        .filter(Boolean);
      const maxPages = Number.isFinite(imageBatchMaxPages)
        ? Math.max(1, Math.min(5000, Math.round(imageBatchMaxPages)))
        : 1500;
      const delayMs = Number.isFinite(imageBatchDelaySeconds)
        ? Math.max(0, Math.round(imageBatchDelaySeconds * 1000))
        : 350;

      const queued = await invoke<EnqueuedJobReceipt>("jobs_enqueue_image_batch", {
        startUrls,
        maxPages,
        delayMs,
        allowCrossDomain: imageBatchAllowCrossDomain,
        followContentLinks: imageBatchFollowContentLinks,
        skipUrlKeywords: skipKeywords,
        outputSubdir: null,
        outputDir: imageBatchOutputDir.trim() || null,
        authCookie: imageBatchAuthCookie.trim() || null,
      });

      setImageBatchUrlsText("");
      setNotice(
        `Queued ${jobTrackLabel(queued.track)} job ${queued.id.slice(0, 8)}. Open Jobs to monitor progress and logs.`,
      );
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function enqueuePinterestBatch() {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const effectiveStatus = downloadDir ?? (await refreshSharedDownloadDirStatus());
      const featureStatus = featureRootStatus(effectiveStatus, "images");
      if (!featureStatus?.exists && !pinterestBatchOutputDir.trim()) {
        throw new Error(
          "The image folder is not set up yet. Open Options to choose a folder, use the default, or type a folder to save to here.",
        );
      }

      const startUrls = pinterestBatchText
        .split(/[\s,;]+/)
        .map((value) => value.trim())
        .filter(Boolean);
      if (!startUrls.length) {
        throw new Error("Enter at least one Pinterest board or folder URL.");
      }
      if (startUrls.length > maxImageBatchUrls) {
        throw new Error(`Too many Pinterest URLs. Maximum ${maxImageBatchUrls}.`);
      }

      const queued = await invoke<EnqueuedJobReceipt>("jobs_enqueue_image_batch", {
        startUrls,
        maxPages: imageBatchMaxPages,
        delayMs: Math.max(0, Math.round(imageBatchDelaySeconds * 1000)),
        allowCrossDomain: true,
        followContentLinks: true,
        skipUrlKeywords: imageBatchSkipKeywords
          .split(/[\s,;]+/)
          .map((value) => value.trim())
          .filter(Boolean),
        outputSubdir: "pinterest_archive",
        outputDir: pinterestBatchOutputDir.trim() || null,
        authCookie: imageBatchAuthCookie.trim() || null,
      });

      setPinterestBatchText("");
      setNotice(
        `Queued ${jobTrackLabel(queued.track)} Pinterest crawl job ${queued.id.slice(0, 8)}. Open Jobs to monitor progress and logs.`,
      );
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  function resetSubscriptionEditor() {
    setSubscriptionEditId(null);
    setSubscriptionTitle("");
    setSubscriptionUrl("");
    setSubscriptionFolderMap("");
    setSubscriptionOutputDirOverride("");
    setSubscriptionActive(true);
    setSubscriptionPresetId("");
    setSubscriptionLibraryId(activeVideoLibrary?.id ?? "");
    setSubscriptionGroupIds([]);
    setSubscriptionRefreshIntervalMinutes(60);
  }

  function editSubscription(sub: YoutubeSubscriptionRow) {
    setSubscriptionEditId(sub.id);
    setSubscriptionTitle(sub.title);
    setSubscriptionUrl(sub.source_url);
    setSubscriptionFolderMap(sub.folder_map);
    setSubscriptionOutputDirOverride(sub.output_dir_override ?? "");
    setSubscriptionActive(sub.active);
    setSubscriptionPresetId(sub.preset_id ?? "");
    setSubscriptionLibraryId(sub.library_id ?? activeVideoLibrary?.id ?? "");
    setSubscriptionGroupIds(sub.group_ids ?? []);
    setSubscriptionRefreshIntervalMinutes(sub.refresh_interval_minutes);
  }

  async function saveSubscription(startIndexing = false) {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const payload: YoutubeSubscriptionUpsert = {
        id: subscriptionEditId,
        title: subscriptionTitle.trim() || subscriptionUrl.trim(),
        source_url: subscriptionUrl.trim(),
        folder_map: subscriptionFolderMap.trim() || null,
        output_dir_override: subscriptionOutputDirOverride.trim() || null,
        library_id: subscriptionLibraryId || activeVideoLibrary?.id || null,
        use_browser_cookies: false,
        browser_cookie_source: null,
        auth_session_input: null,
        clear_auth_session: false,
        active: subscriptionActive,
        preset_id: subscriptionPresetId.trim() || null,
        group_ids: subscriptionGroupIds,
        refresh_interval_minutes: Math.max(
          minSubscriptionRefreshIntervalMinutes,
          Math.min(
            maxSubscriptionRefreshIntervalMinutes,
            Math.round(subscriptionRefreshIntervalMinutes),
          ),
        ),
      };
      if (!payload.title) throw new Error("Subscription title is required.");
      if (!payload.source_url) throw new Error("Subscription URL is required.");

      const showAlreadySubscribed = (existing: YoutubeSubscriptionRow) => {
        const status = existing.source_status === "deleted" ? " (marked deleted)"
          : existing.source_status === "unavailable" ? " (source unavailable)"
          : existing.active ? "" : " (paused)";
        setNotice(`Already subscribed to “${existing.title}”${status}.`);
      };
      if (!payload.id) {
        const existing = await invoke<YoutubeSubscriptionRow | null>("youtube_subscriptions_find_known_source", {
          sourceUrl: payload.source_url,
        });
        if (existing) {
          showAlreadySubscribed(existing);
          return;
        }
      }

      let mergePreview: YoutubeSubscriptionOutputPreview | null = null;
      if (!payload.id && !payload.output_dir_override) {
        const preview = await invoke<YoutubeSubscriptionOutputPreview>(
          "youtube_subscriptions_preview_output_dir",
          {
            request: {
              title: payload.title,
              source_url: payload.source_url,
              folder_map: payload.folder_map,
              output_dir_override: payload.output_dir_override,
              library_id: payload.library_id,
            },
          },
        );
        if (preview.exists && !preview.uses_output_override) {
          const ok = await confirm(
            `A folder already exists for this channel or playlist:\n\n${preview.path}\n\nMerge this saved subscription with that folder? VoxVulgi will keep the files in place and seed its download archive from filenames it can recognize.`,
            {
              title: "Merge with existing folder",
              kind: "warning",
              okLabel: "Merge",
              cancelLabel: "Cancel save",
            },
          );
          if (!ok) {
            setNotice("Subscription not saved.");
            return;
          }
          mergePreview = preview;
        }
      }

      let saved: YoutubeSubscriptionRow;
      if (payload.id) {
        saved = await invoke<YoutubeSubscriptionRow>("youtube_subscriptions_upsert", { subscription: payload });
      } else {
        const receipt = await invoke<YoutubeSubscriptionSubscribeResult>("youtube_subscriptions_subscribe", { subscription: payload });
        if (receipt.disposition === "already_known") {
          showAlreadySubscribed(receipt.subscription);
          return;
        }
        if (receipt.disposition !== "created") throw new Error("The subscription save result could not be verified.");
        saved = receipt.subscription;
      }
      const previous = subscriptions.find((row) => row.id === saved.id);
      const preserveProgress = (row: YoutubeSubscriptionRow): YoutubeSubscriptionRow => previous ? {
        ...row,
        last_checked_at_ms: previous.last_checked_at_ms,
        upstream_total: previous.upstream_total,
        last_new_found: previous.last_new_found,
        last_refresh_queued: previous.last_refresh_queued,
        last_error_message: row.last_error_at_ms == null ? null : previous.last_error_message,
      } : row;
      const savedProjection = preserveProgress(saved);
      // Persistence succeeded even if a later library attachment or refresh fails.
      refreshEpochRef.current += 1;
      projectionGenerationRef.current.summary += 1;
      setSubscriptions((rows) => [...rows.filter((row) => row.id !== saved.id), savedProjection]);
      setSubscriptionsListState("ready");
      setSubscriptionGroupFilterId("");
      setSubscriptionStatusFilter("all");
      setSubscriptionProviderFilter("all");
      setAttentionFilter(null);
      setSubscriptionSearch(saved.source_url);
      setSelectedSubscriptionId(saved.id);
      setSubscriptionDetailTab("overview");
      resetSubscriptionEditor();
      let finalSaved = savedProjection;
      let attachmentNotice = "";
      if (payload.id && !payload.output_dir_override) {
        try {
          finalSaved = preserveProgress(await invoke<YoutubeSubscriptionRow>("youtube_subscriptions_set_library", {
            id: saved.id,
            libraryId: payload.library_id,
          }));
          projectionGenerationRef.current.summary += 1;
          setSubscriptions((rows) => rows.map((row) => row.id === finalSaved.id ? finalSaved : row));
        } catch (e) {
          attachmentNotice = ` Subscription was saved, but attaching its library failed: ${String(e)}`;
        }
      }
      let mergeNotice = "";
      if (mergePreview && !attachmentNotice) {
        try {
          const savedPreview = await invoke<YoutubeSubscriptionOutputPreview>("youtube_subscriptions_preview_output_dir", {
            request: { title: finalSaved.title, source_url: finalSaved.source_url, folder_map: finalSaved.folder_map, output_dir_override: finalSaved.output_dir_override, library_id: finalSaved.library_id },
          });
          if (savedPreview.path !== mergePreview.path) {
            mergeNotice = " Kept the existing subscription folder; the proposed default folder was not merged.";
          } else {
          const summary = await invoke<YoutubeSubscriptionArchiveSeedSummary>(
            "youtube_subscriptions_seed_archive_scan",
            {
              scanDir: mergePreview.path,
              subscriptionId: finalSaved.id,
            },
          );
          mergeNotice =
            summary.inferred_ids > 0
              ? ` Merged existing folder and seeded ${summary.appended_ids} archive ID(s).`
              : " Merged existing folder; no YouTube IDs were inferable from existing filenames.";
          }
        } catch (seedError) {
          mergeNotice = ` Existing folder was attached, but archive seeding failed: ${String(seedError)}`;
        }
      }
      let indexingNotice = "";
      if (startIndexing && !payload.id && !attachmentNotice) {
        try {
          const queued = await invoke<EnqueuedJobReceipt[]>("youtube_subscriptions_queue_one", { id: finalSaved.id });
          indexingNotice = queued.length
            ? " Indexing queued. New videos will download after the source check."
            : " Subscription saved; no new source check was queued. Check its status below.";
        } catch (indexError) {
          indexingNotice = ` Subscription saved, but indexing could not start: ${String(indexError)}. Use Check now to retry.`;
        }
      }
      setNotice(`Saved subscription: ${finalSaved.title}.${attachmentNotice}${mergeNotice}${indexingNotice}${!startIndexing && finalSaved.last_checked_at_ms == null ? " Not checked yet; use Check now to find videos. Saving does not start downloads." : ""}`);
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function setSubscriptionManualStatus(
    sub: YoutubeSubscriptionRow,
    status: "normal" | "deleted",
  ) {
    if (status === "deleted") {
      const ok = await confirm(
        `Mark "${sub.title}" as deleted?\n\nVoxVulgi will stop checking and queueing this subscription. Its saved videos, subtitles, source memberships, metadata, and job history will be kept. You can restore it later.`,
        {
          title: "Mark subscription deleted",
          kind: "warning",
          okLabel: "Mark subscription deleted",
          cancelLabel: "Keep subscription",
        },
      );
      if (!ok) return;
    }
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const receipt = await invoke<YoutubeSubscriptionStatusChangeReceipt>(
        "youtube_subscriptions_set_manual_status",
        { id: sub.id, status },
      );
      setNotice(
        status === "deleted"
          ? `Marked ${receipt.subscription.title} deleted. Preserved its videos and metadata${
              receipt.canceled_refresh_jobs
                ? `; canceled ${receipt.canceled_refresh_jobs} pending refresh check${
                    receipt.canceled_refresh_jobs === 1 ? "" : "s"
                  }`
                : ""
            }.`
          : `Restored ${receipt.subscription.title}. It can be queued again.`,
      );
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function queueSubscription(id: string) {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const queued = await invoke<EnqueuedJobReceipt[]>("youtube_subscriptions_queue_one", { id });
      setNotice(
        `Check requested; matching queued work may be reused${queued.length ? `: ${summarizeEnqueuedTracks(queued)}.` : "."}`,
      );
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function queueAllActiveSubscriptions() {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      if (subscriptionGroupFilterId) {
        const queued = await invoke<EnqueuedJobReceipt[]>("youtube_subscriptions_queue_group", {
          groupId: subscriptionGroupFilterId,
        });
        setNotice(
          `Queued ${queued.length} due job${queued.length === 1 ? "" : "s"} from the group${queued.length ? `: ${summarizeEnqueuedTracks(queued)}.` : "."}`,
        );
      } else {
        // Background enqueue (returns immediately) so the UI never freezes.
        await invoke("youtube_subscriptions_queue_all_active");
        setNotice("Queuing due subscriptions in the background (one channel at a time).");
      }
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  // WP-0254/WP-0255: "Update all now" refreshes every active subscription immediately
  // (ignoring the per-subscription interval) into the conservative recurring lane, and
  // clears any prior Stop. "Stop" pauses only subscription/playlist syncing — single
  // one-off downloads and localization keep running; queued recurring work is remembered.
  async function updateAllSubscriptions() {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      // Returns immediately; the enqueue of all subscriptions runs in the background
      // (one channel at a time in the recurring lane) so the UI never freezes.
      await invoke("youtube_subscriptions_update_all");
      setRecurringStopped(false);
      setNotice(
        `Updating ${activeSubscriptionCount} subscription${activeSubscriptionCount === 1 ? "" : "s"} in the background (one channel at a time so single downloads stay fast). New videos appear in Jobs as they're found.`,
      );
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function stopRecurringSubscriptions() {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      await invoke<boolean>("youtube_subscriptions_stop_recurring");
      setRecurringStopped(true);
      setNotice(
        "Stopped subscription/playlist updating. In-progress single downloads keep running; queued items wait until the next 'Update all'. A restart does not resume them.",
      );
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function openYoutubeSubscriptionFolder(id: string) {
    const key = "youtube-subscription:" + id;
    if (pendingShellItems.has(key)) return;
    const revision = ++shellRequestRevision.current;
    setPendingShellItems((items) => new Set(items).add(key));
    setError(null);
    setNotice("Finding the subscription folder… You can keep browsing.");
    try {
      const path = await invoke<string>("youtube_subscriptions_output_dir", { id });
      const opened = await openPathBestEffort(path);
      if (revision === shellRequestRevision.current) setNotice(`Folder request sent: ${opened.path}`);
    } catch (e) {
      if (revision === shellRequestRevision.current) setError(`Open subscription folder failed: ${String(e)}`);
    } finally {
      setPendingShellItems((items) => { const next = new Set(items); next.delete(key); return next; });
    }
  }

  // WP-0322: builds the FailureExplainer action-handler map for one YouTube subscription,
  // wired only to existing commands/flows (queueSubscription, editSubscription,
  // setSubscriptionManualStatus, openYoutubeSubscriptionFolder, returnYoutubeGateToBaseline,
  // tools_ytdlp_install). Any action id with no safe existing command is left unset, so
  // FailureExplainer omits its button rather than inventing a backend call.
  function subscriptionFailureActionHandlers(sub: YoutubeSubscriptionRow): FailureActionHandlers {
    return {
      retry_now: () => void queueSubscription(sub.id),
      check_again: () => void queueSubscription(sub.id),
      edit_link: () => editSubscription(sub),
      keep_as_archive: () => {
        editSubscription(sub);
        setNotice("Uncheck Active, then save to keep this subscription as a read-only archive.");
      },
      mark_deleted: () => void setSubscriptionManualStatus(sub, "deleted"),
      connect_signin: () => onOpenOptions?.(),
      reconnect_signin: () => onOpenOptions?.(),
      slower_pacing: () => onOpenOptions?.(),
      return_to_normal: () => void returnYoutubeGateToBaseline(),
      open_on_youtube: () => window.open(sub.source_url, "_blank", "noopener,noreferrer"),
      open_folder: () => void openYoutubeSubscriptionFolder(sub.id),
      change_folder: () => editSubscription(sub),
      repair_helper: () => {
        setBusy(true);
        setNotice(null);
        setError(null);
        invoke("tools_ytdlp_install")
          .then(() => setNotice("Repaired the YouTube download helper."))
          .catch((e) => setError(String(e)))
          .finally(() => setBusy(false));
      },
    };
  }

  function resetInstagramSubscriptionEditor() {
    setInstagramSubscriptionEditId(null);
    setInstagramSubscriptionTitle("");
    setInstagramSubscriptionUrl("");
    setInstagramSubscriptionFolderMap("");
    setInstagramSubscriptionOutputDirOverride("");
    setInstagramSubscriptionUseBrowserCookies(false);
    setInstagramSubscriptionBrowserCookieSource(DEFAULT_BROWSER_COOKIE_SOURCE);
    setInstagramSubscriptionActive(true);
    setInstagramSubscriptionRefreshIntervalMinutes(180);
    setInstagramSubscriptionMaxItems(0);
    setInstagramSubscriptionIncludePosts(true);
    setInstagramSubscriptionIncludeReels(true);
    setInstagramSubscriptionIncludeStories(false);
  }

  function editInstagramSubscription(sub: InstagramSubscriptionRow) {
    setInstagramSubscriptionEditId(sub.id);
    setInstagramSubscriptionTitle(sub.title);
    setInstagramSubscriptionUrl(sub.source_url);
    setInstagramSubscriptionFolderMap(sub.folder_map);
    setInstagramSubscriptionOutputDirOverride(sub.output_dir_override ?? "");
    setInstagramSubscriptionUseBrowserCookies(sub.use_browser_cookies);
    setInstagramSubscriptionBrowserCookieSource(
      sub.browser_cookie_source || DEFAULT_BROWSER_COOKIE_SOURCE,
    );
    setInstagramSubscriptionActive(sub.active);
    setInstagramSubscriptionRefreshIntervalMinutes(sub.refresh_interval_minutes);
    setInstagramSubscriptionMaxItems(sub.max_items_per_refresh);
    setInstagramSubscriptionIncludePosts(sub.include_posts);
    setInstagramSubscriptionIncludeReels(sub.include_reels);
    setInstagramSubscriptionIncludeStories(sub.include_stories);
  }

  async function saveInstagramSubscription(startChecking = false) {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const payload: InstagramSubscriptionUpsert = {
        id: instagramSubscriptionEditId,
        title: instagramSubscriptionTitle.trim() || instagramSubscriptionUrl.trim(),
        source_url: instagramSubscriptionUrl.trim(),
        folder_map: instagramSubscriptionFolderMap.trim() || null,
        output_dir_override: instagramSubscriptionOutputDirOverride.trim() || null,
        use_browser_cookies: instagramSubscriptionUseBrowserCookies,
        browser_cookie_source: instagramSubscriptionUseBrowserCookies
          ? instagramSubscriptionBrowserCookieSource.trim() || DEFAULT_BROWSER_COOKIE_SOURCE
          : null,
        auth_session_input: null,
        clear_auth_session: false,
        active: instagramSubscriptionActive,
        refresh_interval_minutes: Math.max(
          minSubscriptionRefreshIntervalMinutes,
          Math.min(
            maxSubscriptionRefreshIntervalMinutes,
            Math.round(instagramSubscriptionRefreshIntervalMinutes),
          ),
        ),
        max_items_per_refresh: instagramSubscriptionMaxItems,
        include_posts: instagramSubscriptionIncludePosts,
        include_reels: instagramSubscriptionIncludeReels,
        include_stories: instagramSubscriptionIncludeStories,
      };
      if (!payload.title) throw new Error("Instagram subscription title is required.");
      if (!payload.source_url) throw new Error("Instagram subscription URL is required.");
      const saved = await invoke<InstagramSubscriptionRow>(payload.id ? "instagram_subscriptions_upsert" : "instagram_subscriptions_subscribe", {
        subscription: payload,
      });
      let checkNotice = "";
      if (startChecking && !payload.id) {
        try {
          const queued = await invoke<EnqueuedJobReceipt[]>("instagram_subscriptions_queue_one", { id: saved.id });
          checkNotice = queued.length ? " Source check queued." : " No new check was queued; see its status below.";
        } catch (checkError) {
          checkNotice = ` Saved, but the source check could not start: ${String(checkError)}. Use Check now to retry.`;
        }
      }
      setNotice(`Saved Instagram subscription: ${saved.title}.${checkNotice}`);
      resetInstagramSubscriptionEditor();
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function deleteInstagramSubscription(id: string) {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      await invoke("instagram_subscriptions_delete", { id });
      if (instagramSubscriptionEditId === id) {
        resetInstagramSubscriptionEditor();
      }
      setNotice("Instagram subscription archived. Its history and media were retained.");
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function queueInstagramSubscription(id: string) {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const queued = await invoke<EnqueuedJobReceipt[]>("instagram_subscriptions_queue_one", {
        id,
      });
      setNotice(
        `Queued ${queued.length} Instagram job${queued.length === 1 ? "" : "s"} from subscription${queued.length ? `: ${summarizeEnqueuedTracks(queued)}.` : "."}`,
      );
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  // WP-0322: FailureExplainer action-handler map for an Instagram/TikTok subscription. Only
  // wired to existing commands; destructive delete is intentionally NOT mapped to mark_deleted
  // (no soft "archive, keep videos" status exists for these providers yet).
  function socialFailureActionHandlers(
    sub: { id: string; source_url: string },
    provider: "instagram" | "tiktok",
  ): FailureActionHandlers {
    const queue = provider === "instagram" ? queueInstagramSubscription : queueTiktokSubscription;
    return {
      retry_now: () => void queue(sub.id),
      check_again: () => void queue(sub.id),
      open_instagram: () => window.open(sub.source_url, "_blank", "noopener,noreferrer"),
      retry_later: () => window.open(sub.source_url, "_blank", "noopener,noreferrer"),
    };
  }

  async function queueAllActiveInstagramSubscriptions() {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const queued = await invoke<EnqueuedJobReceipt[]>(
        "instagram_subscriptions_queue_all_active",
      );
      setNotice(
        `Queued ${queued.length} due Instagram job${queued.length === 1 ? "" : "s"} from saved archive targets${queued.length ? `: ${summarizeEnqueuedTracks(queued)}.` : "."}`,
      );
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function openInstagramSubscriptionFolder(id: string) {
    const key = "instagram-subscription:" + id;
    if (pendingShellItems.has(key)) return;
    const revision = ++shellRequestRevision.current;
    setPendingShellItems((items) => new Set(items).add(key));
    setError(null);
    setNotice("Finding the subscription folder… You can keep browsing.");
    try {
      const path = await invoke<string>("instagram_subscriptions_output_dir", { id });
      const opened = await openPathBestEffort(path);
      if (revision === shellRequestRevision.current) setNotice(`Folder request sent: ${opened.path}`);
    } catch (e) {
      if (revision === shellRequestRevision.current) setError(`Open subscription folder failed: ${String(e)}`);
    } finally {
      setPendingShellItems((items) => { const next = new Set(items); next.delete(key); return next; });
    }
  }

  function resetTiktokSubscriptionEditor() {
    setTiktokSubscriptionEditId(null);
    setTiktokSubscriptionTitle("");
    setTiktokSubscriptionUrl("");
    setTiktokSubscriptionFolderMap("");
    setTiktokSubscriptionOutputDir("");
    setTiktokSubscriptionUseBrowserCookies(false);
    setTiktokSubscriptionBrowserCookieSource(DEFAULT_BROWSER_COOKIE_SOURCE);
    setTiktokSubscriptionActive(true);
    setTiktokSubscriptionRefreshMinutes(180);
    setTiktokSubscriptionMaxItems(0);
  }

  function editTiktokSubscription(sub: TiktokSubscriptionRow) {
    setTiktokSubscriptionEditId(sub.id);
    setTiktokSubscriptionTitle(sub.title);
    setTiktokSubscriptionUrl(sub.source_url);
    setTiktokSubscriptionFolderMap(sub.folder_map);
    setTiktokSubscriptionOutputDir(sub.output_dir_override ?? "");
    setTiktokSubscriptionUseBrowserCookies(sub.use_browser_cookies);
    setTiktokSubscriptionBrowserCookieSource(sub.browser_cookie_source || DEFAULT_BROWSER_COOKIE_SOURCE);
    setTiktokSubscriptionActive(sub.active);
    setTiktokSubscriptionRefreshMinutes(sub.refresh_interval_minutes);
    setTiktokSubscriptionMaxItems(sub.max_items_per_refresh);
  }

  async function saveTiktokSubscription(startChecking = false) {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const payload: TiktokSubscriptionUpsert = {
        id: tiktokSubscriptionEditId,
        title: tiktokSubscriptionTitle.trim() || tiktokSubscriptionUrl.trim(),
        source_url: tiktokSubscriptionUrl.trim(),
        folder_map: tiktokSubscriptionFolderMap.trim() || null,
        output_dir_override: tiktokSubscriptionOutputDir.trim() || null,
        use_browser_cookies: tiktokSubscriptionUseBrowserCookies,
        browser_cookie_source: tiktokSubscriptionUseBrowserCookies
          ? tiktokSubscriptionBrowserCookieSource.trim() || DEFAULT_BROWSER_COOKIE_SOURCE
          : null,
        active: tiktokSubscriptionActive,
        refresh_interval_minutes: Math.max(5, Math.min(10080, Math.round(tiktokSubscriptionRefreshMinutes))),
        max_items_per_refresh: tiktokSubscriptionMaxItems,
      };
      if (!payload.title) throw new Error("TikTok subscription title is required.");
      if (!payload.source_url) throw new Error("TikTok profile URL is required.");
      const saved = await invoke<TiktokSubscriptionRow>(payload.id ? "tiktok_subscriptions_upsert" : "tiktok_subscriptions_subscribe", { subscription: payload });
      let checkNotice = "";
      if (startChecking && !payload.id) {
        try {
          const queued = await invoke<EnqueuedJobReceipt[]>("tiktok_subscriptions_queue_one", { id: saved.id });
          checkNotice = queued.length ? " Source check queued." : " No new check was queued; see its status below.";
        } catch (checkError) {
          checkNotice = ` Saved, but the source check could not start: ${String(checkError)}. Use Check now to retry.`;
        }
      }
      setNotice(`Saved TikTok subscription: ${saved.title}.${checkNotice}`);
      resetTiktokSubscriptionEditor();
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function queueTiktokSubscription(id: string) {
    setBusy(true);
    setError(null);
    try {
      const queued = await invoke<EnqueuedJobReceipt[]>("tiktok_subscriptions_queue_one", { id });
      setNotice(`Queued ${queued.length} TikTok subscription refresh job${queued.length === 1 ? "" : "s"}.`);
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function queueAllTiktokSubscriptions() {
    setBusy(true);
    setError(null);
    try {
      const queued = await invoke<EnqueuedJobReceipt[]>("tiktok_subscriptions_queue_all_active");
      setNotice(`Queued ${queued.length} due TikTok profile refresh job${queued.length === 1 ? "" : "s"}.`);
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function deleteTiktokSubscription(id: string) {
    setBusy(true);
    setError(null);
    try {
      await invoke("tiktok_subscriptions_delete", { id });
      if (tiktokSubscriptionEditId === id) resetTiktokSubscriptionEditor();
      setNotice("TikTok subscription archived. Its history and media were retained.");
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function exportSubscriptionsJson() {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const out = await save({
        title: "Export YouTube subscriptions",
        defaultPath: "youtube_subscriptions_export.json",
        filters: [{ name: "JSON", extensions: ["json"] }],
      });
      if (!out || typeof out !== "string") return;

      const summary = await invoke<YoutubeSubscriptionsExportSummary>(
        "youtube_subscriptions_export_json",
        {
          outPath: out,
        },
      );
      setNotice(`Exported ${summary.count} subscription(s) to ${summary.out_path}`);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function importSubscriptionsJson() {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const selected = await open({
        multiple: false,
        directory: false,
        filters: [{ name: "JSON", extensions: ["json"] }],
        title: "Import YouTube subscriptions JSON",
      });
      if (!selected || typeof selected !== "string") return;
      const summary = await invoke<YoutubeSubscriptionsImportSummary>(
        "youtube_subscriptions_import_json",
        {
          inPath: selected,
        },
      );
      setNotice(
        `Imported ${summary.total_in_file} entries (inserted ${summary.inserted}, updated ${summary.updated}).`,
      );
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  function toggleSubscriptionGroup(groupId: string) {
    setSubscriptionGroupIds((prev) => {
      if (prev.includes(groupId)) {
        return prev.filter((id) => id !== groupId);
      }
      return [...prev, groupId];
    });
  }

  function editGroup(group: YoutubeSubscriptionGroupRow) {
    setGroupEditId(group.id);
    setGroupName(group.name);
  }

  function resetGroupEditor() {
    setGroupEditId(null);
    setGroupName("");
  }

  async function saveGroup() {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const payload: YoutubeSubscriptionGroupUpsert = {
        id: groupEditId,
        name: groupName.trim(),
      };
      if (!payload.name) throw new Error("Group name is required.");
      const saved = await invoke<YoutubeSubscriptionGroupRow>("youtube_subscription_groups_upsert", {
        group: payload,
      });
      setNotice(`Saved group: ${saved.name}`);
      resetGroupEditor();
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function deleteGroup(groupId: string) {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      await invoke("youtube_subscription_groups_delete", { id: groupId });
      setNotice("Group deleted.");
      if (subscriptionGroupFilterId === groupId) {
        setSubscriptionGroupFilterId("");
      }
      setSubscriptionGroupIds((prev) => prev.filter((id) => id !== groupId));
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function clearSubscriptionGroupMemberships() {
    const ok = await confirm(
      "Unlink every subscription from every group? This keeps all subscriptions, videos, downloaded-file records, archives, and the group labels themselves. It only removes the group links.",
      {
        title: "Unlink subscription groups",
        kind: "warning",
        okLabel: "Unlink groups",
        cancelLabel: "Cancel",
      },
    );
    if (!ok) return;
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const removed = await invoke<number>("youtube_subscription_groups_clear_memberships");
      setSubscriptionGroupIds([]);
      setSubscriptionGroupFilterId("");
      setNotice(`Unlinked ${removed} subscription group membership(s). Subscriptions and videos were kept.`);
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  function editPreset(preset: DownloadPreset) {
    setPresetEditId(preset.id);
    setPresetTitle(preset.title);
    setPresetPathTemplate(preset.path_template);
    setPresetFilenameTemplate(preset.filename_template);
    setPresetFormatPreference(preset.format_preference ?? "");
    setPresetQualityPreference(preset.quality_preference ?? "");
    setPresetSubtitleMode(preset.subtitle_mode ?? "auto");
  }

  function resetPresetEditor() {
    setPresetEditId(null);
    setPresetTitle("");
    setPresetPathTemplate("{channel}");
    setPresetFilenameTemplate("{title}_{id}");
    setPresetFormatPreference("bv*+ba/b");
    setPresetQualityPreference("best");
    setPresetSubtitleMode("auto");
  }

  async function savePreset() {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const current = downloadPresets ?? {
        default_preset_id: null,
        presets: [],
      };
      const id = presetEditId ?? `preset_${Date.now()}`;
      const existingPreset = current.presets.find((preset) => preset.id === id);
      const nextPreset: DownloadPreset = {
        id,
        title: presetTitle.trim() || "Preset",
        path_template: presetPathTemplate.trim() || "{channel}",
        filename_template: presetFilenameTemplate.trim() || "{title}_{id}",
        format_preference: presetFormatPreference.trim() || null,
        quality_preference: presetQualityPreference.trim() || null,
        subtitle_mode: presetSubtitleMode.trim() || null,
        // Options is the sole writer for downloader safety/runtime fields. Catalog edits preserve
        // existing values; new presets receive neutral defaults until they become the default,
        // when the protected catalog command carries forward the active Options values.
        yt_dlp_concurrent_fragments: existingPreset?.yt_dlp_concurrent_fragments ?? DEFAULT_PRESET_YT_DLP_CONCURRENT_FRAGMENTS,
        yt_dlp_limit_rate: existingPreset?.yt_dlp_limit_rate ?? null,
        yt_dlp_throttled_rate: existingPreset?.yt_dlp_throttled_rate ?? DEFAULT_PRESET_YT_DLP_THROTTLED_RATE,
        yt_dlp_file_access_retries: existingPreset?.yt_dlp_file_access_retries ?? DEFAULT_PRESET_YT_DLP_FILE_ACCESS_RETRIES,
        yt_dlp_retries: existingPreset?.yt_dlp_retries ?? DEFAULT_PRESET_YT_DLP_RETRIES,
        yt_dlp_fragment_retries: existingPreset?.yt_dlp_fragment_retries ?? DEFAULT_PRESET_YT_DLP_FRAGMENT_RETRIES,
        yt_dlp_sleep_interval: existingPreset?.yt_dlp_sleep_interval ?? DEFAULT_PRESET_YT_DLP_SLEEP_INTERVAL,
        yt_dlp_sleep_requests: existingPreset?.yt_dlp_sleep_requests ?? DEFAULT_PRESET_YT_DLP_SLEEP_REQUESTS,
      };

      const nextPresets = current.presets.filter((preset) => preset.id !== id);
      nextPresets.push(nextPreset);
      const nextConfig: DownloadPresetsConfig = {
        default_preset_id: current.default_preset_id ?? id,
        presets: nextPresets,
      };
      const saved = await invoke<DownloadPresetsConfig>("download_presets_catalog_set", {
        config_value: nextConfig,
        configValue: nextConfig,
      });
      setDownloadPresets(saved);
      setNotice(`Saved preset: ${nextPreset.title}`);
      resetPresetEditor();
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function deletePreset(presetId: string) {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const current = downloadPresets;
      if (!current) return;
      const nextPresets = current.presets.filter((preset) => preset.id !== presetId);
      const nextDefault =
        current.default_preset_id === presetId ? nextPresets[0]?.id ?? null : current.default_preset_id;
      const saved = await invoke<DownloadPresetsConfig>("download_presets_catalog_set", {
        config_value: {
          default_preset_id: nextDefault,
          presets: nextPresets,
        },
        configValue: {
          default_preset_id: nextDefault,
          presets: nextPresets,
        },
      });
      setDownloadPresets(saved);
      if (urlBatchPresetId === presetId) {
        setUrlBatchPresetId(saved.default_preset_id ?? "");
      }
      if (subscriptionPresetId === presetId) {
        setSubscriptionPresetId("");
      }
      setNotice("Preset deleted.");
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function setDefaultPreset(presetId: string) {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      if (!downloadPresets) return;
      const saved = await invoke<DownloadPresetsConfig>("download_presets_catalog_set", {
        config_value: {
          ...downloadPresets,
          default_preset_id: presetId,
        },
        configValue: {
          ...downloadPresets,
          default_preset_id: presetId,
        },
      });
      setDownloadPresets(saved);
      setUrlBatchPresetId(presetId);
      setNotice("Default preset updated.");
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function exportPresetsJson() {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const out = await save({
        title: "Export download presets",
        defaultPath: "download_presets_export.json",
        filters: [{ name: "JSON", extensions: ["json"] }],
      });
      if (!out || typeof out !== "string") return;
      await invoke("download_presets_export_json", { outPath: out });
      setNotice(`Exported presets to ${out}`);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function importPresetsJson() {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const selected = await open({
        multiple: false,
        directory: false,
        filters: [{ name: "JSON", extensions: ["json"] }],
        title: "Import download presets JSON",
      });
      if (!selected || typeof selected !== "string") return;
      const saved = await invoke<DownloadPresetsConfig>("download_presets_import_json", {
        inPath: selected,
      });
      setDownloadPresets(saved);
      setNotice("Imported presets.");
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function scanFolderSeedArchive(subscriptionId?: string) {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const selected = await open({
        multiple: false,
        directory: true,
        title: "Scan folder and seed archive",
      });
      if (!selected || typeof selected !== "string") return;
      const summary = await invoke<YoutubeSubscriptionArchiveSeedSummary>(
        "youtube_subscriptions_seed_archive_scan",
        {
          scanDir: selected,
          subscriptionId: subscriptionId ?? null,
        },
      );
      setNotice(
        `Scanned ${summary.scanned_dir}. Inferred ${summary.inferred_ids} IDs; appended ${summary.appended_ids} across ${summary.archive_files_updated} archive file(s).`,
      );
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  const showVideoTabControls = mode === "video_ingest";
  const showVideoBatchPanel =
    showVideoIngest &&
    (mode !== "video_ingest" ||
      videoArchiverTab === "youtube_single" ||
      videoArchiverTab === "website");
  // WP-0255: selecting the "YouTube playlist/subscription" tab is itself the opt-in —
  // show subscriptions in any view mode (Quick or Advanced). The old `advancedMode &&`
  // gate made this tab render blank in Quick mode even though subscriptions exist.
  const showYoutubeRecurringPanel =
    showVideoIngest &&
    (mode !== "video_ingest" || videoArchiverTab === "youtube_recurring");
  const showYoutubePresetPanel =
    showVideoIngest &&
    (mode === "video_ingest"
      ? videoArchiverTab !== "website"
      : advancedMode);
  const videoBatchTitle =
    mode === "video_ingest" && videoArchiverTab === "website"
      ? "Other website videos"
      : "Single videos";

  // WP-0320: shared YouTube start-gate plain text, shown on the Video Archiver
  // page only (the only place a held/waiting gate blocks a visible queue).
  const youtubeGateStripText = mode === "video_ingest" ? youtubeGateText(youtubeGate) : null;
  const laneActivity = (<>
      <DownloadActivity visible={visible && !(singlesVisible && busy)} compact source={mode === "video_ingest" ? (videoArchiverTab === "youtube_recurring" ? "video_subscriptions" : "video_singles") : mode === "instagram_archive" ? (instagramArchiverTab === "subscriptions" ? "instagram_subscriptions" : "instagram_singles") : mode === "tiktok_archive" ? (tiktokArchiverTab === "subscriptions" ? "tiktok_subscriptions" : "tiktok_singles") : mode === "image_archive" ? (imageArchiverLane === "subscriptions" ? "image_subscriptions" : "image_singles") : "all"} gateText={youtubeGateStripText} />
      {youtubeGateStripText ? (
        <details className="archiver-start-state" data-testid="video-archiver-youtube-gate">
          <summary>{youtubeGateStripText}</summary>
          {youtubeGateMessage ? <small>{youtubeGateMessage}</small> : null}
          <div className="row" style={{ marginTop: 4 }}>
            <button type="button" disabled={youtubeGateBusy} onClick={() => void retryYoutubeGateNow()}>
              Retry now
            </button>
            <button type="button" disabled={youtubeGateBusy} onClick={() => void returnYoutubeGateToBaseline()}>
              Return to baseline
            </button>
            {onOpenOptions ? (
              <button type="button" onClick={onOpenOptions}>
                Open protection settings
              </button>
            ) : null}
          </div>
        </details>
      ) : null}

  </>);

  const mediaLibraryImportControls = showImportControls && <>
    <button type="button" disabled={busy} onClick={importFile}>Import file</button>
    <button type="button" disabled={busy} onClick={() => refresh()}>Refresh</button>
    <details className="media-import-options">
      <summary>Import options</summary>
      <label>
        <span>Source language</span>
        <select value={asrLang} onChange={(event) => {
          const value = event.currentTarget.value;
          setAsrLang(value === "ja" || value === "ko" ? value : "auto");
        }}>
          <option value="auto">auto</option>
          <option value="ja">ja</option>
          <option value="ko">ko</option>
        </select>
      </label>
      <p>{(() => {
        if (!batchRules) return "When videos arrive: -";
        const tasks: string[] = [];
        if (batchRules.auto_asr) tasks.push("write captions");
        if (batchRules.auto_translate) tasks.push("translate to English");
        if (batchRules.auto_separate) tasks.push("split voice from music");
        if (batchRules.auto_diarize) tasks.push("label who is speaking");
        if (batchRules.auto_dub_preview) tasks.push("make a dubbed preview");
        if (!tasks.length) return "When videos arrive: nothing runs automatically.";
        return `When videos arrive, VoxVulgi will automatically: ${tasks.join(", ")}. Change this in Diagnostics.`;
      })()}</p>
    </details>
  </>;
  const mediaLibraryActiveFilters = [
    mediaLibrarySourceFilter !== "all" ? { youtube: "YouTube", instagram: "Instagram", tiktok: "TikTok", local: "Local import" }[mediaLibrarySourceFilter] : null,
    mediaLibraryFileStatus === "operator_deleted" ? "Deleted files" : mediaLibraryFileStatus === "all" ? "Including deleted files" : null,
    mediaLibrarySingleVideoOnly ? "Single videos" : null,
    mediaLibraryTypeFilter === "other" ? "Other media" : null,
    mediaLibraryGroupMode === "container" ? "Grouped by container / folder" : null,
    mediaLibraryAvailability !== "all" ? {
      present: "Last checked: present", missing: "Last checked: missing", unreachable: "Last checked: unreachable",
      slow: "Last check timed out", unknown: "No recorded file check",
    }[mediaLibraryAvailability] : null,
    mediaLibrarySubscriptionId ? mediaLibrarySubscriptionChoices.find((choice) => choice.id === mediaLibrarySubscriptionId)?.title ?? "Saved subscription" : null,
    mediaLibraryDateFrom ? `Added from ${mediaLibraryDateFrom}` : null,
    mediaLibraryDateThrough ? `Added through ${mediaLibraryDateThrough}` : null,
  ].filter((filter): filter is string => filter !== null);
  const mediaLibrarySelectionVisible = showMediaLibrarySelectionTools || mediaLibrarySelectedIds.size > 0;
  const mediaLibraryActionsBlocked = busy || (showMediaLibrary && (canonicalResultsPending || !!collectionRows.error));
  const mediaLibraryRowActionsBlocked = busy || (showMediaLibrary && (canonicalSearchPending || collectionRows.showingPrevious || !!collectionRows.error));
  return (
    <section className={mode !== "media_library" && mode !== "all" ? "archiver-operator" : undefined}>
      <h1>{title}</h1>
      {showVideoTabControls ? (
        <ArchiverLaneTabs label="Video Archiver workflow" actionPrefix="archiver.video.lane" singlesPanelId={videoArchiverTab === "website" ? "video-archiver-website-panel" : "video-archiver-single-panel"} subscriptionsPanelId="video-archiver-subscriptions-panel" lane={videoArchiverTab === "youtube_recurring" ? "subscriptions" : "singles"} onSingles={() => setVideoArchiverTab("youtube_single")} onSubscriptions={() => setVideoArchiverTab("youtube_recurring")} />
      ) : mode === "instagram_archive" ? (
        <ArchiverLaneTabs label="Instagram Archiver workflow" actionPrefix="archiver.instagram.lane" singlesPanelId="instagram-archiver-single-panel" subscriptionsPanelId="instagram-archiver-subscriptions-panel" lane={instagramArchiverTab === "subscriptions" ? "subscriptions" : instagramArchiverTab === "gallery" ? "browse" : "singles"} onSingles={() => setInstagramArchiverTab("posts_single")} onSubscriptions={() => setInstagramArchiverTab("subscriptions")} browse={<button type="button" aria-pressed={instagramArchiverTab === "gallery"} data-agent-action-id="archiver.instagram.browse" data-agent-effect-class="read_only" onClick={() => setInstagramArchiverTab("gallery")}>Browse saved media</button>} />
      ) : mode === "tiktok_archive" ? (
        <ArchiverLaneTabs label="TikTok Archiver workflow" actionPrefix="archiver.tiktok.lane" singlesPanelId="tiktok-archiver-single-panel" subscriptionsPanelId="tiktok-archiver-subscriptions-panel" lane={tiktokArchiverTab === "single" ? "singles" : "subscriptions"} onSingles={() => setTiktokArchiverTab("single")} onSubscriptions={() => setTiktokArchiverTab("subscriptions")} />
      ) : mode === "image_archive" ? (
        <ArchiverLaneTabs label="Image Archive workflow" actionPrefix="archiver.images.lane" singlesPanelId="image-archiver-single-panel" subscriptionsPanelId="image-archiver-subscriptions-panel" lane={imageArchiverLane === "single" ? "singles" : "subscriptions"} onSingles={() => setImageArchiverLane("single")} onSubscriptions={() => setImageArchiverLane("subscriptions")} />
      ) : null}
      {showImageArchive && (mode !== "image_archive" || imageArchiverLane === "single") ? (
        <div className="archiver-tools-inline">
          <label>Save images from <select aria-label="Image source type" data-agent-action-id="archiver.images.source-type" data-agent-effect-class="read_only" data-agent-input-kind="select" value={advancedMode ? "pinterest" : "web"} onChange={(event) => setAdvancedMode(event.currentTarget.value === "pinterest")}><option value="web">Web pages</option><option value="pinterest">Pinterest boards</option></select></label>
        </div>
      ) : null}
      {error ? <div className="error">{error}</div> : null}
      {notice ? <p role="status" className="archiver-notice">{notice}</p> : null}
      <FileDeletionResults receipts={fileActionReceipts} busy={busy} onDeletePermanently={(ids) => void deleteSelectedVideoFiles(ids, "media_library", "permanent")} />

      {showVideoBatchPanel ? (
        <div
          className="archiver-lane-content"
          id={
            mode === "video_ingest" && videoArchiverTab === "website"
              ? "video-archiver-website-panel"
              : "video-archiver-single-panel"
          }
          role={mode === "video_ingest" ? "tabpanel" : undefined}
        >

        <h2>{videoBatchTitle}</h2>
        <p className="archiver-paste-help">Paste up to {maxBatchUrls} video links, one per line. Audio and available captions are included in the MKV.</p>
        <textarea
          aria-label="Video URLs" data-agent-action-id="downloads.urlbatchtext" data-agent-effect-class="reversible_state_change" data-agent-input-kind="text"
          value={urlBatchText}
          onChange={(e) => setUrlBatchText(e.currentTarget.value)}
          disabled={busy}
          placeholder={
            mode === "video_ingest" && videoArchiverTab === "website"
              ? "https://example.com/video-page"
              : "https://www.youtube.com/watch?v=abc123\nhttps://www.youtube.com/shorts/abc123"
          }
          rows={2}
          style={{ width: "100%", boxSizing: "border-box", resize: "vertical" }}
        />
        <div className="row">
          <button type="button" disabled={busy || parsedUrlCount === 0} data-agent-action-id="downloads.enqueue" data-agent-effect-class="reversible_state_change" onClick={enqueueUrlBatch}>Download videos ({parsedUrlCount})</button>
        </div>
        {laneActivity}
        {selectedStartPrompt ? (
          <div role="dialog" aria-modal="false" aria-labelledby="selected-download-start-title" data-testid="selected-download-start-prompt">
            <h3 id="selected-download-start-title">Start {selectedStartPrompt.count === 1 ? "this video" : `this batch of ${selectedStartPrompt.count} videos`}?</h3>
            <p>{selectedStartPrompt.reason} Download only this selection and keep the rest paused, or continue all queued work and put this selection first. Provider cooldown permits only a controlled retry at its next eligible time; sign-in checks and normal pacing still apply.</p>
            <div className="row">
              <button type="button" data-agent-action-id="downloads.start-only" data-agent-effect-class="reversible_state_change" onClick={() => resolveSelectedStart("only")}>Download only {selectedStartPrompt.count === 1 ? "this video" : "this batch"}</button>
              <button type="button" data-agent-action-id="downloads.continue-all" data-agent-effect-class="reversible_state_change" onClick={() => resolveSelectedStart("continue_all")}>Continue all — put {selectedStartPrompt.count === 1 ? "this video" : "this batch"} first</button>
              <button type="button" data-agent-action-id="downloads.start-cancel" data-agent-effect-class="reversible_state_change" onClick={() => resolveSelectedStart(null)}>Cancel</button>
            </div>
          </div>
        ) : null}
        <div className="archiver-tools-inline" role="status">Save to: <span>{urlBatchOutputDir || defaultVideoDownloadsDir || "Default video folder"}</span></div>
        <details className="download-options"><summary>Download options</summary>
        {mode === "video_ingest" ? <div className="archiver-tools-inline"><label>Video source <select aria-label="Single video source" data-agent-action-id="archiver.video.single-source" data-agent-effect-class="read_only" data-agent-input-kind="select" value={videoArchiverTab === "website" ? "website" : "youtube_single"} onChange={(event) => setVideoArchiverTab(event.currentTarget.value === "website" ? "website" : "youtube_single")}><option value="youtube_single">YouTube</option><option value="website">Other websites</option></select></label></div> : null}
        <div style={{ color: "#4b5563", marginTop: 8 }}>
          Save to: <code>{urlBatchOutputDir || defaultVideoDownloadsDir || "Default video folder"}</code>
        </div>
        <div className="row">
          <label style={{ display: "flex", alignItems: "center", gap: 8, flex: 1 }}>
            <span>Save to folder (optional)</span>
            <input
              aria-label="Download folder" data-agent-action-id="downloads.urlbatchoutputdir" data-agent-effect-class="reversible_state_change" data-agent-input-kind="text"
          value={urlBatchOutputDir}
              disabled={busy}
              onChange={(e) => setUrlBatchOutputDir(e.currentTarget.value)}
              placeholder="Optional absolute folder path (overrides the video root)"
              style={{ width: "100%" }}
              title="Pick a folder for just this batch. Leave blank to use the default video folder."
            />
          </label>
          <button type="button" disabled={busy} onClick={chooseVideoOutputDir}>
            Choose folder
          </button>
        </div>
        <div className="row">
          <label style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <span>Preset</span>
            <select
              aria-label="Download preset" data-agent-action-id="downloads.urlbatchpresetid" data-agent-effect-class="reversible_state_change" data-agent-input-kind="select"
          value={urlBatchPresetId}
              disabled={busy || !downloadPresets}
              onChange={(e) => setUrlBatchPresetId(e.currentTarget.value)}
              title="A saved set of quality, subtitle, and folder choices applied to this batch."
            >
              <option value="">(Default preset)</option>
              {(downloadPresets?.presets ?? []).map((preset) => (
                <option key={preset.id} value={preset.id}>
                  {preset.title}
                </option>
              ))}
            </select>
          </label>
          <div style={{ color: "#4b5563" }}>
            Sets the quality, subtitles, and folder for this batch.
          </div>
        </div>
        </details>
        {batchStage && <p role="status" data-testid="singles-batch-stage">{batchStage}</p>}
        {batchResults && <SinglesBatchResults key={batchResults.id} rows={batchResults.rows} visible={visible && !busy} />}
        {downloadPreflightRows.length ? (
          <div
            id="youtube-single-download-preflight"
            data-testid="youtube-single-download-preflight"
            className="download-preflight-panel"
          >
            <div className="row" style={{ justifyContent: "space-between", alignItems: "center" }}>
              <div>
                <strong>{downloadPreflightRows.length} {downloadPreflightRows.length === 1 ? "link needs" : "links need"} review</strong>
                <div style={{ color: "#4b5563", fontSize: 12 }}>
                  Existing and active videos were not queued. Missing records need an explicit relocate or redownload decision.
                </div>
              </div>
              <div className="row">
                <button
                  type="button"
                  aria-expanded={downloadPreflightExpanded}
                  aria-controls="youtube-single-download-preflight-rows"
                  disabled={busy}
                  onClick={() => setDownloadPreflightExpanded((expanded) => !expanded)}
                >
                  {downloadPreflightExpanded ? "Hide review" : "Review links"}
                </button>
                <button
                  type="button"
                  disabled={busy || !downloadPreflightRows.some((row) => row.status === "missing")}
                  onClick={() => queueApprovedMissing(downloadPreflightRows)}
                >
                  Redownload all missing
                </button>
              </div>
            </div>
            <div id="youtube-single-download-preflight-rows" hidden={!downloadPreflightExpanded}>
            <div className="table-wrap" style={{ marginTop: 8 }}>
              <table>
                <thead>
                  <tr>
                    <th>State</th>
                    <th>Video / link</th>
                    <th>Canonical file</th>
                    <th>Actions</th>
                  </tr>
                </thead>
                <tbody>
                  {downloadPreflightExpanded && downloadPreflightRows.slice(downloadPreflightOffset, downloadPreflightOffset + downloadPreflightPageSize).map((row) => {
                    const key = preflightIdentityKey(row);
                    const stateLabel =
                      row.status === "present" ? "Already downloaded" :
                      row.status === "active" ? "Already queued/running" :
                      row.status === "missing" ? "File missing" :
                      row.status === "operator_deleted" ? "Deleted by operator" :
                      row.status === "playlist_excluded" ? "Excluded from downloads" :
                      row.status === "storage_unreachable" ? "Storage unreachable" :
                      row.status === "storage_slow" ? "Storage slow" :
                      row.status === "duplicate_input" ? "Duplicate in this batch" : "Invalid link";
                    return (
                      <tr key={`${key}:${row.input_index}`}>
                        <td><strong>{stateLabel}</strong>{row.observation_state ? <div style={{fontSize: 11, color: "#6b7280"}}>Observed {Math.round((row.observation_age_ms ?? 0) / 1000)}s ago via {row.observation_source}; probe {row.observation_duration_ms ?? 0}ms; refresh in {Math.round((row.observation_refresh_in_ms ?? 0) / 1000)}s.</div> : null}</td>
                        <td style={{ minWidth: 280, overflowWrap: "anywhere" }}>
                          <div style={{ fontWeight: 600 }}>{row.library_title || row.url}</div>
                          {row.library_title ? <div style={{ color: "#4b5563", fontSize: 12 }}>{row.url}</div> : null}
                          {row.active_job_id ? <div>Job <code>{row.active_job_id.slice(0, 8)}</code></div> : null}
                          {row.failed_url ? <div className="error-inline">Failed link: {row.failed_url}</div> : null}
                          {row.last_error ? <div className="error-inline">{row.last_error}</div> : null}
                        </td>
                        <td style={{ minWidth: 220, overflowWrap: "anywhere" }}>
                          {row.media_path ? <code>{row.media_path}</code> : "—"}
                        </td>
                        <td style={{ minWidth: 260 }}>
                          {row.status === "missing" ? (
                            <>
                              <div className="row" style={{ marginTop: 0 }}>
                                <button type="button" disabled={busy} onClick={() => relocateMissingVideo(row)}>
                                  Relocate file
                                </button>
                                <button type="button" disabled={busy} onClick={() => queueApprovedMissing([row])}>
                                  Approve redownload
                                </button>
                              </div>
                              {row.failed_url || row.last_error ? (
                                <div style={{ marginTop: 8 }}>
                                  <input
                                    value={replacementUrlByIdentity[key] ?? ""}
                                    disabled={busy}
                                    onChange={(event) => setReplacementUrlByIdentity((current) => ({
                                      ...current,
                                      [key]: event.currentTarget.value,
                                    }))}
                                    placeholder="Replacement link for the same video"
                                    style={{ width: "100%" }}
                                  />
                                  <div className="row" style={{ marginTop: 6 }}>
                                    <button type="button" disabled={busy} onClick={() => replaceFailedSourceUrl(row)}>
                                      Use replacement link
                                    </button>
                                    <button type="button" disabled={busy} onClick={() => removeMissingLibraryRecord(row)}>
                                      Remove library record
                                    </button>
                                  </div>
                                </div>
                              ) : null}
                            </>
                          ) : row.status === "operator_deleted" ? (
                            <span>
                              Protected from Redownload all. Open Media Library → Deleted and
                              explicitly select this video to redownload it.
                            </span>
                          ) : row.status === "playlist_excluded" ? (
                            <span>
                              You removed this video. Use Restore and redownload in the subscription’s Excluded downloads view, or
                              <button type="button" disabled={busy} data-agent-action-id={`downloads.allow-again.${row.url}`} data-agent-effect-class="reversible_state_change" onClick={() => void allowDownloadsAgain(row)}>Allow downloads again</button>
                            </span>
                          ) : row.status === "storage_unreachable" ? (
                            <span>Check the NAS/storage connection. No record was changed.</span>
                          ) : row.status === "storage_slow" ? (
                            <span>The bounded storage probe was too slow. No record was changed; retry after storage responsiveness recovers.</span>
                          ) : (
                            <span>No action needed.</span>
                          )}
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
            <div className="row" aria-label="Download review pages" role="group">
              <span>{downloadPreflightOffset + 1}–{Math.min(downloadPreflightOffset + downloadPreflightPageSize, downloadPreflightRows.length)} of {downloadPreflightRows.length} to review</span>
              {lastDownloadPreflightPage > 0 && (
                <>
                  <button type="button" disabled={visibleDownloadPreflightPage === 0} onClick={() => setDownloadPreflightPage(visibleDownloadPreflightPage - 1)}>Previous</button>
                  <button type="button" disabled={visibleDownloadPreflightPage === lastDownloadPreflightPage} onClick={() => setDownloadPreflightPage(visibleDownloadPreflightPage + 1)}>Next</button>
                </>
              )}
            </div>
            </div>
          </div>
        ) : null}
        <details className="download-options"><summary>Technical queue state</summary>
        <div
          id="youtube-single-live-queue"
          data-testid="youtube-single-live-queue"
          style={{ borderTop: "1px solid #e5e7eb", marginTop: 16, paddingTop: 12 }}
        >
          <div className="row" style={{ justifyContent: "space-between", alignItems: "center" }}>
            <h3 style={{ margin: 0 }}>Technical queue state</h3>
            <span style={{ color: "#4b5563" }}>
              {youtubeSingleActivityPage
                ? `${youtubeSingleActivityPage.running} downloading · ${youtubeSingleActivityPage.queued} queued`
                : "Loading active single videos…"}
            </span>
          </div>
          {singleActivityRows.error && <p role="alert">{singleActivityRows.error} <button type="button" onClick={singleActivityRows.retry}>Retry</button></p>}
          <VirtualCollection totalCount={singleActivityRows.total} getItem={singleActivityRows.getItem} onRangeChange={singleActivityRows.ensureRange} loading={singleActivityRows.loading} enabled={singlesVisible} estimateSize={100} resetKey="youtube-single-active" label="All active single downloads" getItemKey={(job) => job.id} renderItem={(job) => {
                      const pct = Math.max(0, Math.min(100, Math.round((job.progress || 0) * 100)));
                      const sourceUrl = liveSingleSourceUrl(job);
                      return (
                        <div className="single-activity-row" key={job.id} data-testid={`youtube-single-live-job-${job.id}`}>
                          <div>
                            <strong>{job.status === "running" ? ((job.progress || 0) <= 0.05001 ? "Preparing / provider pacing" : "Downloading") : "Queued"}</strong>
                            <div style={{ color: "#4b5563", fontSize: 12 }}>
                              Job <code>{job.id.slice(0, 8)}</code>
                            </div>
                            {job.status === "queued" ? <button type="button" disabled={busy} data-agent-action-id={`downloads.start-existing.${job.id}`} data-agent-effect-class="reversible_state_change" onClick={() => void startExistingDownload(job.id)}>Start this video…</button> : null}
                          </div>
                          <div style={{ minWidth: 260, overflowWrap: "anywhere" }}>
                            <div style={{ fontWeight: 600 }}>
                              {job.target_title || sourceUrl || "Single video"}
                            </div>
                            {job.target_title && sourceUrl ? (
                              <div style={{ color: "#4b5563", fontSize: 12 }}>{sourceUrl}</div>
                            ) : null}
                          </div>
                          <div>{job.batch_id ? <><code>{job.batch_id.slice(0, 8)}</code>{job.status === "queued" ? <button type="button" disabled={busy} data-agent-action-id={`downloads.start-batch.${job.batch_id}`} data-agent-effect-class="reversible_state_change" onClick={() => void startExistingDownload(job.id, job.batch_id!)}>Start this batch…</button> : null}</> : "—"}</div>
                          <div style={{ minWidth: 180 }}>
                            <div
                              className="job-bar"
                              role="progressbar"
                              aria-label={`${job.target_title || "Video"} ${job.status}`}
                              aria-valuemin={0}
                              aria-valuemax={100}
                              aria-valuenow={job.status === "running" ? pct : undefined}
                            >
                              <div
                                className={`job-bar-fill job-bar-${job.status}${job.status === "queued" ? " is-indeterminate" : ""}`}
                                style={job.status === "running" ? { width: `${pct}%` } : undefined}
                              />
                            </div>
                            <strong>{job.status === "running" ? `Job stage ${pct}% (not transfer progress)` : "Waiting for its track slot"}</strong>
                          </div>
                        </div>
                      );
          }} />
        </div>
        </details>
        <div style={{ borderTop: "1px solid #e5e7eb", marginTop: 16, paddingTop: 12 }}>
          <div className="row" style={{ justifyContent: "space-between", alignItems: "center" }}>
            <h3 style={{ margin: 0 }}>Downloaded single videos</h3>
            <span style={{ color: "#4b5563" }}>
              {youtubeSingleHistoryAppliedSearch && youtubeSingleHistoryPage
                ? `${youtubeSingleHistoryPage.filtered_total} matching of ${youtubeSingleHistoryPage.canonical_total}`
                : youtubeSingleHistoryPage?.canonical_total ?? youtubeSingleVideoItems.length} canonical item
              {(youtubeSingleHistoryPage?.canonical_total ?? youtubeSingleVideoItems.length) === 1 ? "" : "s"}
            </span>
          </div>
          {youtubeSingleHistoryPage ? (
            <div
              data-testid="youtube-single-history-lineage-status"
              style={{ color: "#4b5563", fontSize: 12, marginTop: 6 }}
            >
              {youtubeSingleHistoryPage.backfill.has_more
                ? `Classifying older downloads in the background · ${youtubeSingleHistoryPage.backfill.remaining_candidates} proven job link${youtubeSingleHistoryPage.backfill.remaining_candidates === 1 ? "" : "s"} left to inspect.`
                : "Canonical history classification is up to date."}
              {youtubeSingleUnclassifiedTotal == null
                ? youtubeSingleUnclassifiedError
                  ? " Older unclassified-item count is temporarily unavailable."
                  : " Checking older unclassified items in the background."
                : youtubeSingleUnclassifiedTotal > 0
                  ? ` ${youtubeSingleUnclassifiedTotal} older YouTube item${youtubeSingleUnclassifiedTotal === 1 ? " is" : "s are"} preserved as unclassified and excluded from this single-video list.`
                  : ""}
              {youtubeLineageBackfillError ? (
                <button
                  type="button"
                  style={{ marginLeft: 8 }}
                  onClick={() => {
                    setYoutubeLineageReadFailures(0);
                    setError((previous) => previous === youtubeLineageBackfillError ? null : previous);
                    setYoutubeLineageBackfillError(null);
                  }}
                >
                  Retry classification
                </button>
              ) : null}
            </div>
          ) : null}
          <div className="row">
            <label style={{ display: "flex", alignItems: "center", gap: 8, flex: 1 }}>
              <span>Search</span>
              <input
                value={youtubeSingleHistorySearch}
                disabled={busy}
                onChange={(e) => setYoutubeSingleHistorySearch(e.currentTarget.value)}
                placeholder="Search title, URL, or path"
                style={{ width: "100%" }}
              />
            </label>
            <label style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <span>Order</span>
              <select
                value={youtubeSingleHistoryDirection}
                disabled={busy}
                onChange={(e) =>
                  setYoutubeSingleHistoryDirection(e.currentTarget.value === "asc" ? "asc" : "desc")
                }
              >
                <option value="desc">Latest first</option>
                <option value="asc">Oldest first</option>
              </select>
            </label>
          </div>
          {collectionRows.error && <p role="alert">{collectionRows.error} <button type="button" onClick={collectionRows.retry}>Retry</button></p>}
          <VirtualCollection totalCount={collectionRows.total} getItem={collectionRows.getItem} onRangeChange={collectionRows.ensureRange} loading={collectionRows.loading} enabled={singlesVisible} estimateSize={96} resetKey={collectionKey} label="All downloaded single videos" getItemKey={(item) => item.id} renderItem={(item) => <div className="single-history-row" data-testid={`single-history-${item.id}`}>
            <ThumbnailPreview itemId={item.id} path={item.thumbnail_path} />
            <div><strong>{item.title || fileName(item.media_path) || item.id}</strong><div style={{ overflowWrap: "anywhere" }}>{item.source_uri || item.media_path}</div></div>
            <span>{new Date(item.created_at_ms).toLocaleString()}</span>
            <div className="row"><button type="button" data-agent-action-id={`media.open.${item.id}`} data-agent-effect-class="reversible_state_change" disabled={busy || pendingShellItems.has(item.id)} onClick={() => void openMediaFile(item)}>Open</button><button type="button" data-agent-action-id={`media.reveal.${item.id}`} data-agent-effect-class="reversible_state_change" disabled={busy || pendingShellItems.has(item.id)} onClick={() => void revealMediaFile(item)}>Reveal</button></div>
          </div>} />
        </div>
        </div>
      ) : null}

      {showYoutubeRecurringPanel ? (
        <div
          className="archiver-lane-content"
          id="video-archiver-subscriptions-panel"
          role={mode === "video_ingest" ? "tabpanel" : undefined}
        >
        <h2>Subscriptions</h2>
        <div style={{ color: "#4b5563", marginBottom: 8 }}>
          Automatically check your saved channels and playlists for new videos.
        </div>

        <SubscriptionEntry
          sourceUrl={subscriptionUrl}
          onSourceUrlChange={setSubscriptionUrl}
          editing={subscriptionEditId !== null}
          busy={busy}
          onSubmit={() => void saveSubscription(subscriptionEditId === null)}
          onSaveOnly={() => void saveSubscription(false)}
          onClear={resetSubscriptionEditor}
        >
            <div className="row">
              <label style={{ display: "flex", alignItems: "center", gap: 8, flex: 1 }}>
                <span>Name (optional)</span>
                <input
                  value={subscriptionTitle}
                  aria-label="Subscription title" data-agent-action-id="subscriptions.title" data-agent-effect-class="reversible_state_change" data-agent-input-kind="text"
                  disabled={busy}
                  onChange={(e) => setSubscriptionTitle(e.currentTarget.value)}
                  placeholder="Use the source link until its name is available"
                  style={{ width: "100%" }}
                />
              </label>

            </div>
            <div className="row">
              <label style={{ display: "flex", alignItems: "center", gap: 8, flex: 1 }}>
                <span>Library</span>
                <select
                  value={subscriptionLibraryId}
                  aria-label="Subscription library" data-agent-action-id="subscriptions.library" data-agent-effect-class="reversible_state_change" data-agent-input-kind="select"
                  disabled={busy || videoLibraries.length === 0 || !!subscriptionOutputDirOverride.trim()}
                  onChange={(e) => setSubscriptionLibraryId(e.currentTarget.value)}
                >
                  {videoLibraries.map((library) => (
                    <option key={library.id} value={library.id}>
                      {library.name}{library.exists ? "" : " (missing)"}
                    </option>
                  ))}
                </select>
              </label>
            </div>
            <details>
              <summary style={{ cursor: "pointer", color: "#4b5563", fontSize: 12 }}>
                Folder options (optional)
              </summary>
              <div className="row" style={{ marginTop: 6 }}>
                <label style={{ display: "flex", alignItems: "center", gap: 8, flex: 1 }}>
                  <span>Folder name</span>
                  <input
                    value={subscriptionFolderMap}
                    disabled={busy}
                    onChange={(e) => setSubscriptionFolderMap(e.currentTarget.value)}
                    placeholder="channel_map_name"
                    style={{ width: "100%" }}
                    title="Name of the subfolder these videos are saved into. Leave blank to use a folder named after the channel."
                  />
                </label>
                <label style={{ display: "flex", alignItems: "center", gap: 8, flex: 1 }}>
                  <span>Save to folder (optional)</span>
                  <input
                    value={subscriptionOutputDirOverride}
                    disabled={busy}
                    onChange={(e) => setSubscriptionOutputDirOverride(e.currentTarget.value)}
                    placeholder="Optional absolute folder path"
                    style={{ width: "100%" }}
                    title="Pick a specific folder for this subscription. Leave blank to use the default video folder."
                  />
                </label>
                <button type="button" disabled={busy} onClick={chooseSubscriptionOutputDir}>
                  Choose folder
                </button>
              </div>
            </details>
            <div className="row">
              <label style={{ display: "flex", alignItems: "center", gap: 8 }}>
                <input
                  type="checkbox"
                  checked={subscriptionActive}
                  disabled={
                    busy ||
                    subscriptions.find((candidate) => candidate.id === subscriptionEditId)
                      ?.source_status === "deleted"
                  }
                  onChange={(e) => setSubscriptionActive(e.currentTarget.checked)}
                />
                <span>Active</span>
              </label>
              {subscriptions.find((candidate) => candidate.id === subscriptionEditId)?.source_status ===
              "deleted" ? (
                <span style={{ color: "#475569", fontSize: 12 }}>
                  Deleted status is retained while editing. Restore it from the detail pane to queue it again.
                </span>
              ) : null}
              <label style={{ display: "flex", alignItems: "center", gap: 8 }}>
                <span>Preset</span>
                <select
                  value={subscriptionPresetId}
                  disabled={busy}
                  onChange={(e) => setSubscriptionPresetId(e.currentTarget.value)}
                >
                  <option value="">(Default preset)</option>
                  {(downloadPresets?.presets ?? []).map((preset) => (
                    <option key={preset.id} value={preset.id}>
                      {preset.title}
                    </option>
                  ))}
                </select>
              </label>
              <label style={{ display: "flex", alignItems: "center", gap: 8 }}>
                <span>Refresh every (hours)</span>
                <input
                  type="number"
                  min={1}
                  max={Math.floor(maxSubscriptionRefreshIntervalMinutes / 60)}
                  step={1}
                  value={Math.round((subscriptionRefreshIntervalMinutes / 60) * 10) / 10}
                  disabled={busy}
                  onChange={(e) => {
                    const hours = Number(e.currentTarget.value);
                    const minutes = Number.isFinite(hours)
                      ? Math.round(hours * 60)
                      : minSubscriptionRefreshIntervalMinutes;
                    setSubscriptionRefreshIntervalMinutes(
                      Math.max(
                        minSubscriptionRefreshIntervalMinutes,
                        Math.min(maxSubscriptionRefreshIntervalMinutes, minutes),
                      ),
                    );
                  }}
                  style={{ width: 90 }}
                  title="How often this subscription is auto-checked for new videos. Stored in minutes; edited in hours."
                />
              </label>
            </div>
            {advancedMode ? (
              <div className="row">
                <span style={{ color: "#4b5563" }} title="Optional labels — tick the groups this subscription belongs to">
                  In groups
                </span>
                {subscriptionGroups.length ? (
                  subscriptionGroups.map((group) => (
                    <label key={group.id} style={{ display: "flex", alignItems: "center", gap: 6 }}>
                      <input
                        type="checkbox"
                        checked={subscriptionGroupIds.includes(group.id)}
                        disabled={busy}
                        onChange={() => toggleSubscriptionGroup(group.id)}
                      />
                      <span>{group.name}</span>
                    </label>
                  ))
                ) : (
                  <span style={{ color: "#4b5563" }}>No groups yet.</span>
                )}
              </div>
            ) : null}
        </SubscriptionEntry>
        {laneActivity}

        <SubscriptionTools search={subscriptionSearch} onSearchChange={setSubscriptionSearch} busy={busy} actions={<>
          <button
            type="button"
            disabled={busy || !youtubeSubscriptionsKnown || allActiveSubscriptionCount === 0}
            onClick={updateAllSubscriptions}
            style={{ fontWeight: 700 }}
            title="Check EVERY active subscription for new videos right now — ignores each subscription's interval and any group filter, and clears Stop. New videos appear in Jobs."
          >
            {!youtubeSubscriptionsKnown ? (subscriptionsListState === "failed" ? "Subscriptions unavailable" : "Loading subscriptions…") : subscriptionGroupFilterId
              ? `Update ALL now (${allActiveSubscriptionCount}, ignores filter)`
              : `Update all now (${allActiveSubscriptionCount})`}
          </button>
          <button
            type="button"
            disabled={busy}
            onClick={stopRecurringSubscriptions}
            title="Pause recurring subscription syncing. One-off downloads keep running; paused work waits until the next Update all; a restart does not resume it."
          >
            {recurringStopped ? "Stopped — Stop again" : "Stop"}
          </button>
        </>}>
          <label style={{ display: "flex", alignItems: "center", gap: 6 }}>
            <span style={{ fontSize: 12, fontWeight: 600, color: "#4b5563" }}>Provider:</span>
            <select
              value={subscriptionProviderFilter}
              aria-label="Subscription provider filter" data-agent-action-id="subscriptions.filter-provider" data-agent-effect-class="read_only" data-agent-input-kind="select"
              disabled={busy}
              onChange={(e) => setSubscriptionProviderFilter(e.currentTarget.value as any)}
            >
              <option value="all">All providers</option>
              <option value="youtube">YouTube</option>
              <option value="instagram">Instagram</option>
              <option value="tiktok">TikTok</option>
            </select>
          </label>
          <label style={{ display: "flex", alignItems: "center", gap: 6 }}>
            <span style={{ fontSize: 12, fontWeight: 600, color: "#4b5563" }}>Status:</span>
            <select
              value={subscriptionStatusFilter}
              aria-label="Subscription status filter" data-agent-action-id="subscriptions.filter-status" data-agent-effect-class="read_only" data-agent-input-kind="select"
              disabled={busy}
              onChange={(e) => setSubscriptionStatusFilter(e.currentTarget.value as any)}
            >
              <option value="all">All statuses</option>
              <option value="normal">Normal</option>
              <option value="needs_attention">Needs attention</option>
              <option value="unavailable">Unavailable</option>
              <option value="deleted">Deleted</option>
              <option value="paused">Paused</option>
            </select>
          </label>
          <label style={{ display: "flex", alignItems: "center", gap: 6 }}>
            <span style={{ fontSize: 12, fontWeight: 600, color: "#4b5563" }}>Group:</span>
            <select
              value={subscriptionGroupFilterId}
              aria-label="Subscription group filter" data-agent-action-id="subscriptions.filter-group" data-agent-effect-class="read_only" data-agent-input-kind="select"
              disabled={busy}
              onChange={(e) => setSubscriptionGroupFilterId(e.currentTarget.value)}
            >
              <option value="">All groups</option>
              {subscriptionGroups.map((group) => (
                <option key={group.id} value={group.id}>
                  {group.name}
                </option>
              ))}
            </select>
          </label>
          <label style={{ display: "flex", alignItems: "center", gap: 6 }}>
            <span style={{ fontSize: 12, fontWeight: 600, color: "#4b5563" }}>Sort:</span>
            <select
              value={subscriptionSort}
              aria-label="Subscription sort" data-agent-action-id="subscriptions.sort" data-agent-effect-class="read_only" data-agent-input-kind="select"
              disabled={busy}
              onChange={(e) => setSubscriptionSort(e.currentTarget.value as any)}
            >
              <option value="title_asc">Title (A-Z)</option>
              <option value="title_desc">Title (Z-A)</option>
              <option value="last_checked">Recently checked</option>
              <option value="count_desc">Most downloaded</option>
            </select>
          </label>
          <button
            type="button"
            disabled={busy || !youtubeSubscriptionsKnown || activeSubscriptionCount === 0}
            onClick={queueAllActiveSubscriptions}
            title="Check only the subscriptions whose interval has elapsed since their last check (respects the group filter)."
          >
            {youtubeSubscriptionsKnown ? `${subscriptionGroupFilterId ? "Check due in group" : "Check due now"} (${activeSubscriptionCount})` : "Waiting for subscription list"}
          </button>
          <button
            type="button"
            disabled={busy}
            onClick={() => refresh()}
            title="Reload this list from the local database (updated counts, last-checked times). Does not contact YouTube or download anything."
          >
            Reload list
          </button>
        </SubscriptionTools>

        {/* Import / Export and Migration */}
        <details style={{ display: "inline-block", marginBottom: 8 }}>
          <summary style={{ cursor: "pointer", color: "#4b5563", fontSize: 12 }}>
            Import / export &amp; migration
          </summary>
          <div className="row" style={{ marginTop: 6 }}>
            <button type="button" disabled={busy} onClick={exportSubscriptionsJson}>
              Export JSON
            </button>
            <button type="button" disabled={busy} onClick={importSubscriptionsJson}>
              Import JSON
            </button>
            <button
              type="button"
              disabled={busy}
              onClick={() => scanFolderSeedArchive()}
              title="Scan a folder of videos you already downloaded so VoxVulgi knows not to download them again."
            >
              Mark existing videos as done
            </button>
          </div>
        </details>



        {visible && mode === "video_ingest" ? <SubscriptionStatusScreen
          known={youtubeSubscriptionsKnown}
          loadingFailed={subscriptionsListState === "failed"}
          total={subscriptionOverview.total}
          filtered={Boolean(subscriptionGroupFilterId || subscriptionStatusFilter !== "all" || subscriptionSearch.trim())}
          updating={subscriptionOverview.updating}
          needsYourAction={subscriptionOverview.needsYourAction}
          appIsRetrying={subscriptionOverview.appIsRetrying}
          lastSyncLabel={formatTimeAgo(subscriptionOverview.lastSync)}
          breakdown={subscriptionOverview.breakdown.map((entry) => ({ key: entry.label, label: compactFailureLabel(entry.label), count: entry.count, whoActs: entry.whoActs }))}
          activeFilter={attentionFilter}
          onFilter={setAttentionFilter}
          summaryError={subscriptionSummaryError}
          projectionNotice={Object.values(subscriptionProjectionState).some((state) => state === "stale")
            ? "Some subscription totals could not refresh; showing the last confirmed values."
            : Object.values(subscriptionProjectionState).some((state) => state === "error")
              ? "Subscription totals are unavailable; failed polls are not shown as empty results." : null}
        /> : null}

        {!hideProcessingList && (() => {
          const checkingIds = new Set<string>(activeRefreshSubIds);
          for (const a of Object.values(subActivity)) {
            if (a.phase === "checking") checkingIds.add(a.subscription_id);
          }
          if (!checkingIds.size) return null;
          return (
            <div className="sub-processing">
              {Array.from(checkingIds).map((subId) => {
                const sub = subscriptions.find((s) => s.id === subId);
                const title = sub?.title ?? subId;
                return (
                  <div key={subId} className="sub-processing-row">
                    <span className="sub-processing-label">
                      Checking {title} for new videos…
                    </span>
                    <div className="sub-bar sub-processing-bar">
                      <div className="sub-bar-fill sub-bar-fill-downloading" style={{ width: "100%" }} />
                    </div>
                  </div>
                );
              })}
            </div>
          );
        })()}

        <section className={`subscription-browser${selectedSubscription ? " has-selection" : ""}`} aria-label="Saved subscription browser" data-testid="subscription-browser">
          <SubscriptionBrowser
            active={visible}
            rows={renderedSubscriptions.map((sub) => {
              const downloaded = archiveStats[sub.id] ?? 0;
              const activity = resolveSubscriptionActivity(sub.id, activeRefreshSubIds.has(sub.id), subDownloadActivity, subActivity);
              const runState = subscriptionRunState(sub, activity);
              const pres = subscriptionRunPresentation(runState);
              const failure = subscriptionAttentionChip(sub);
              const errorPres = runState === "error" ? whoActsPillPresentation(failure?.whoActs) : null;
              const provider = inferSubscriptionProvider(sub.source_url);
              const statusDetail = activity.checking ? "Checking for new videos…"
                : activity.running > 0 ? `${activity.running} running · ${activity.queued} queued`
                : activity.queued > 0 ? `${activity.queued} queued · waiting to download`
                : sub.source_status === "deleted" ? "Deleted · not queued"
                : sub.source_status === "unavailable" ? "Source URL unavailable"
                : !sub.active ? "Paused"
                : sub.last_checked_at_ms == null ? (!subscriptionSummaryReady || subscriptionSummaryError ? "Check status awaiting confirmation" : "Never checked") : "";
              return {
                id: sub.id, title: sub.title, sourceUrl: sub.source_url,
                provider: provider === "youtube" ? "YouTube" : provider === "instagram" ? "Instagram" : provider === "tiktok" ? "TikTok" : "Web",
                kind: inferSubscriptionType(sub.source_url), saved: downloaded, indexed: sub.upstream_total ?? null,
                providerMark: provider === "youtube" ? <img src={youtubeLogo} alt="YouTube" className="subscription-youtube-logo" /> : undefined,
                folderPending: pendingShellItems.has(`youtube-subscription:${sub.id}`),
                status: <span className="subscription-bar-status-label">{errorPres?.label ?? pres.label}</span>,
                statusDetail,
                statusTitle: [statusDetail, subActivity[sub.id]?.current_title, sub.last_error_message].filter(Boolean).join("\n"),
              };
            })}
            selectedId={selectedSubscriptionId}
            onSelect={(id) => {
              const expanding = selectedSubscriptionId !== id;
              setSelectedSubscriptionId(expanding ? id : null);
              if (expanding) requestAnimationFrame(() => subscriptionBrowserDetailsRef.current?.scrollIntoView({ block: "nearest", behavior: "auto" }));
            }}
            onOpenFolder={(id) => { void openYoutubeSubscriptionFolder(id); }}
            selectedOutsidePage={false}
            matchingCount={youtubeSubscriptionsKnown ? displayedSubscriptions.length : null}
            summary={<div role="status" data-testid="youtube-saved-subscription-count" style={{ color: "#4b5563", marginTop: 4 }}>
          {subscriptionsListState === "failed"
            ? subscriptions.length
              ? `Saved subscriptions: ${subscriptions.length} (could not refresh — database busy; retrying)`
              : "Could not load your subscriptions (database busy) — retrying automatically; use Reload list if this persists."
            : subscriptionsListState === "loading" && !subscriptions.length
              ? "Loading your subscriptions…"
              : `Saved subscriptions: ${subscriptions.length}`}
          {subscriptionGroupFilterId ? ` (filtered: ${groupNameById.get(subscriptionGroupFilterId) ?? "group"})` : ""}
        </div>}
            tools={<button
            type="button"
            data-agent-action-id="subscriptions.activity.toggle" data-agent-effect-class="read_only" aria-pressed={!hideProcessingList}
            onClick={() =>
              setHideProcessingList((v) => {
                const next = !v;
                safeLocalStorageSet(
                  "voxvulgi.v1.library.hide_processing_list",
                  next ? "1" : "0",
                );
                return next;
              })
            }
            title="Show or hide the green 'Checking for new videos' activity list"
          >
            {hideProcessingList ? "Show activity list" : "Hide activity list"}
          </button>}
            footer={<span>{displayedSubscriptions.length} subscriptions</span>}
            empty={!youtubeSubscriptionsKnown ? (subscriptionsListState === "failed" ? "Could not load saved subscriptions. Reload the list to retry." : "Loading saved subscriptions…") : subscriptions.length ? "No subscriptions match this filter. Clear the filter to see all." : "No subscriptions yet. Add one with the form above."}
            details={selectedSubscription ? <div ref={subscriptionBrowserDetailsRef} className="subscription-browser-detail sub-detail" role="region" aria-label="Selected subscription details" data-testid="subscription-browser-details">
            <div className="subscription-browser-detail-tools"><button type="button" data-agent-action-id="subscriptions.details.close" data-agent-effect-class="read_only" onClick={() => setSelectedSubscriptionId(null)}>Close details</button></div>
            {(() => {
              const sub = selectedSubscription;
              const boundLibrary = sub.library_id ? videoLibraryById.get(sub.library_id) : null;
              const subscriptionRoot = boundLibrary
                ? boundLibrary.root_path
                : defaultSubscriptionDownloadsDir;
              const target = describeRecurringTarget(
                sub.output_dir_override,
                subscriptionRoot,
                sub.folder_map,
              );
              const downloaded = archiveStats[sub.id] ?? 0;
              const total = sub.upstream_total ?? null;
              const isRefreshing = activeRefreshSubIds.has(sub.id);
              const activity = resolveSubscriptionActivity(
                sub.id,
                isRefreshing,
                subDownloadActivity,
                subActivity,
              );
              const runState = subscriptionRunState(sub, activity);
              const pres = subscriptionRunPresentation(runState);
              const detailFailure = subscriptionAttentionChip(sub);
              const detailErrorPres = runState === "error" ? whoActsPillPresentation(detailFailure?.whoActs) : null;
              const stateLabel = detailErrorPres?.label ?? pres.label;
              const act = subActivity[sub.id];
              const liveActive =
                activity.checking || activity.running > 0 || activity.queued > 0;
              const showDetailFailure = detailFailure != null;

              return (
                <>
                  <div className="sub-detail-head">
                    <span className="sub-detail-title">{sub.title}</span>
                    <span className={`sub-pill ${pres.pillClassName}`} style={detailErrorPres ? { background: "#f5ebce", color: "#775923" } : pres.pillStyle}>{stateLabel}</span>
                  </div>
                  <SubscriptionIndexStatus key={sub.id} subscriptionId={sub.id} jobId={act?.refresh_job_id ?? null} />
                  {sub.last_checked_at_ms == null && sub.source_status !== "deleted" ? (
                    <div role="status" className="sub-detail-progress">
                      {!subscriptionSummaryReady || subscriptionSummaryError
                        ? "Check status could not yet be confirmed. The last loaded subscription details are retained; refresh will retry automatically."
                        : isRefreshing
                        ? "First check is queued or running; no upstream check has completed yet. See Activity for queue status."
                        : "This subscription is saved but has never been checked. Use Check now to find videos; the subscription's download settings still apply."}
                    </div>
                  ) : null}

                  {/* 4 Detail Tabs: Overview, Media, Activity, Settings */}
                  <div role="tablist" className="sub-detail-tabs" aria-label="Subscription details">
                    <button
                      type="button"
                      role="tab"
                      className={subscriptionDetailTab === "overview" ? "seg-on" : undefined}
                      aria-pressed={subscriptionDetailTab === "overview"}
                      aria-selected={subscriptionDetailTab === "overview"}
                      data-agent-action-id="subscriptions.details.overview" data-agent-effect-class="read_only" onClick={() => setSubscriptionDetailTab("overview")}
                    >
                      Overview
                    </button>
                    <button
                      type="button"
                      role="tab"
                      className={subscriptionDetailTab === "media" ? "seg-on" : undefined}
                      aria-pressed={subscriptionDetailTab === "media"}
                      aria-selected={subscriptionDetailTab === "media"}
                      data-agent-action-id="subscriptions.details.media" data-agent-effect-class="read_only" onClick={() => setSubscriptionDetailTab("media")}
                    >
                      Media ({downloaded} archived)
                    </button>
                    <button
                      type="button"
                      role="tab"
                      className={subscriptionDetailTab === "activity" ? "seg-on" : undefined}
                      aria-pressed={subscriptionDetailTab === "activity"}
                      aria-selected={subscriptionDetailTab === "activity"}
                      data-agent-action-id="subscriptions.details.activity" data-agent-effect-class="read_only" onClick={() => setSubscriptionDetailTab("activity")}
                    >
                      Activity {liveActive ? "· active" : ""}
                    </button>
                    <button
                      type="button"
                      role="tab"
                      className={subscriptionDetailTab === "settings" ? "seg-on" : undefined}
                      aria-pressed={subscriptionDetailTab === "settings"}
                      aria-selected={subscriptionDetailTab === "settings"}
                      data-agent-action-id="subscriptions.details.settings" data-agent-effect-class="read_only" onClick={() => setSubscriptionDetailTab("settings")}
                    >
                      Settings
                    </button>
                  </div>

                  {/* TAB 1: OVERVIEW */}
                  {subscriptionDetailTab === "overview" ? (
                    <div>
                      <SubscriptionWaitLine sub={sub} testId={`subscription-wait-${sub.id}`} />
                      {showDetailFailure && detailFailure ? (
                        <div className="sub-detail-progress">
                          <FailureExplainer
                            appearance="display"
                            failure={detailFailure}
                            rawMessage={sub.last_error_message}
                            lastErrorAtMs={sub.last_error_at_ms}
                            nextCheckAtMs={sub.next_check_at_ms ?? sub.next_allowed_refresh_at_ms}
                            actionHandlers={subscriptionFailureActionHandlers(sub)}
                            disabled={busy}
                          />
                        </div>
                      ) : null}
                      <div className="sub-detail-progress">
                        {total != null ? (
                          <>
                            <strong>{downloaded}</strong> of <strong>{total}</strong> videos downloaded
                            {sub.last_new_found ? ` · ${sub.last_new_found} new at last check` : ""}
                          </>
                        ) : (
                          <>
                            <strong>{downloaded}</strong> downloaded · total unknown until the first check
                          </>
                        )}
                      </div>
                      <dl className="sub-detail-grid">
                        <dt>Type</dt>
                        <dd>
                          {inferSubscriptionType(sub.source_url)}
                          {sub.source_status === "normal" && !sub.active ? " (paused)" : ""}
                        </dd>
                        <dt>Status</dt>
                        <dd>
                          {sub.source_status === "normal"
                            ? "Normal"
                            : sub.source_status === "unavailable"
                              ? "Unavailable — the subscription URL returned HTTP 404. This does not prove its hosting channel was deleted."
                              : "Deleted — manually marked; refresh queueing is blocked."}
                          {sub.source_status_changed_at_ms
                            ? ` · ${new Date(sub.source_status_changed_at_ms).toLocaleString()}`
                            : ""}
                          {sub.source_status_change_source
                            ? ` · ${sub.source_status_change_source.replace(/_/g, " ")}`
                            : ""}
                        </dd>
                        <dt>URL</dt>
                        <dd className="sub-detail-wrap">{sub.source_url}</dd>
                        <dt>Target</dt>
                        <dd className="sub-detail-wrap">
                          {target.mode}{target.path ? ` — ${target.path}` : ""}
                          {boundLibrary ? (
                            <span className={boundLibrary.exists ? "sub-lib-ok" : "sub-lib-missing"}>
                              {" "}({boundLibrary.name}{boundLibrary.exists ? "" : " missing"})
                            </span>
                          ) : null}
                        </dd>
                        <dt>Already-downloaded tracking</dt>
                        <dd>
                          Stored by VoxVulgi separately from this target folder. Existing target-folder
                          history is merged into the managed tracking state when needed.
                        </dd>
                        <dt>Folder name</dt>
                        <dd>{sub.folder_map || "-"}</dd>
                        <dt>Preset</dt>
                        <dd>
                          {sub.preset_id
                            ? downloadPresets?.presets.find((p) => p.id === sub.preset_id)?.title ??
                              sub.preset_id
                            : "(default)"}
                        </dd>
                        <dt>Groups</dt>
                        <dd>
                          {sub.group_ids.length
                            ? sub.group_ids.map((id) => groupNameById.get(id) ?? id).join(", ")
                            : "-"}
                        </dd>
                        <dt>Refresh</dt>
                        <dd>{formatRefreshIntervalHours(sub.refresh_interval_minutes)}</dd>
                        <dt>Last checked</dt>
                        <dd data-testid={`subscription-last-checked-${sub.id}`} aria-label={sub.last_checked_at_ms ? `Last checked ${new Date(sub.last_checked_at_ms).toISOString()}` : "Last checked never"}>
                          {sub.last_checked_at_ms
                            ? `${new Date(sub.last_checked_at_ms).toLocaleString()} (${formatTimeAgo(sub.last_checked_at_ms)})`
                            : "never"}
                        </dd>
                        <dt>Last queued</dt>
                        <dd>{sub.last_queued_at_ms ? new Date(sub.last_queued_at_ms).toLocaleString() : "-"}</dd>
                        <dt>Backoff</dt>
                        <dd>
                          {sub.next_allowed_refresh_at_ms && sub.next_allowed_refresh_at_ms > Date.now()
                            ? `retry after ${new Date(sub.next_allowed_refresh_at_ms).toLocaleString()}`
                            : "ready"}
                          {sub.consecutive_failures > 0 ? ` (${sub.consecutive_failures} fail)` : ""}
                        </dd>
                      </dl>
                      <div className="row sub-detail-actions">
                        <button
                          type="button"
                          disabled={busy || sub.source_status === "deleted" || Boolean(sub.stopped_at_ms)}
                          onClick={() => queueSubscription(sub.id)}
                          data-agent-action-id={`subscriptions.check.${sub.id}`} data-agent-effect-class="reversible_state_change"
                          title={
                            sub.source_status === "deleted"
                              ? "Restore this subscription before queueing it."
                              : sub.source_status === "unavailable"
                                ? "Check the URL again. A success restores Normal; another HTTP 404 keeps it Unavailable."
                                : "Queue a check for this subscription only. Newly found videos use its normal download settings; provider and queue holds still apply. Does not resume unrelated jobs."
                          }
                        >
                          Check now
                        </button>
                        <SubscriptionStopButton lane="youtube" id={sub.id} title={sub.title} stopped={Boolean(sub.stopped_at_ms)} busy={busy} onDone={(text) => { setNotice(text); void refresh(); }} onError={setError} />
                        <button
                          type="button"
                          disabled={busy}
                          onClick={() => editSubscription(sub)}
                          data-agent-action-id={`subscriptions.edit.${sub.id}`}
                          data-agent-effect-class="read_only"
                        >
                          Edit
                        </button>
                        <button
                          type="button"
                          disabled={busy}
                          onClick={() => {
                            editSubscription(sub);
                            setNotice("Paste the corrected channel or playlist URL in the YouTube URL field, then save.");
                          }}
                          title="Load this subscription into the form so you can paste a corrected @handle or stable /channel/UC... URL."
                        >
                          Refresh URL
                        </button>
                        <button
                          type="button"
                          disabled={busy}
                          onClick={() => openYoutubeSubscriptionFolder(sub.id)}
                        >
                          Open folder
                        </button>
                        <button
                          type="button"
                          disabled={busy}
                          onClick={() => scanFolderSeedArchive(sub.id)}
                          title="Scan this folder for videos you already have so they are not downloaded again."
                        >
                          Mark existing as done
                        </button>
                        <button
                          type="button"
                          disabled={busy}
                          onClick={() =>
                            setSubscriptionManualStatus(
                              sub,
                              sub.source_status === "deleted" ? "normal" : "deleted",
                            )
                          }
                          title={
                            sub.source_status === "deleted"
                              ? "Restore this preserved subscription and allow refresh queueing again."
                              : "Stop all future refresh queueing while keeping videos, subtitles, metadata, memberships, and history."
                          }
                        >
                          {sub.source_status === "deleted"
                            ? "Restore subscription"
                            : "Mark subscription deleted"}
                        </button>
                      </div>
                      <div style={{ color: "#64748b", fontSize: 12, marginTop: 8 }}>
                        Preserved subscription safety: saved videos, subtitles, source memberships, metadata, and job history will be kept when marking deleted.
                      </div>
                    </div>
                  ) : null}

                  {subscriptionDetailTab === "media" ? (
                    <SubscriptionMedia key={sub.id} hostDownloads={downloadDir?.host_download_dir} subscriptionId={sub.id} revision={subscriptionMediaRevision + (sub.last_checked_at_ms ?? 0) + (archiveStats[sub.id] ?? 0)} deleteMode={libraryFileDeleteMode} onDeleteModeChange={setLibraryFileDeleteMode} onOpen={openMediaFile} onReveal={revealMediaFile} onDelete={(ids) => deleteSelectedVideoFiles(ids, "subscription")} onRestore={(ids) => redownloadSelectedDeletedVideos(ids, "subscription")} />
                  ) : null}

                    {/* TAB 3: ACTIVITY */}
                    {subscriptionDetailTab === "activity" ? (
                      <div style={{ marginTop: 8 }}>
                        <div className="sub-detail-progress" style={{ padding: 10, background: "rgba(255, 255, 255, 0.4)", borderRadius: 6 }}>
                          <div style={{ fontWeight: 600, marginBottom: 4 }}>
                            Drain &amp; Sync Status: {stateLabel}
                          </div>
                          {liveActive ? (
                            <div>
                              {runState === "checking" ? (
                                "Checking channel for new videos…"
                              ) : runState === "waiting" ? (
                                <>
                                  <strong>{activity.queued}</strong> queued · waiting to download
                                </>
                              ) : (
                                <>
                                  Queued <strong>{activity.queued}</strong> · Running <strong>{activity.running}</strong> · Succeeded <strong>{act?.succeeded ?? 0}</strong>
                                  {act && act.failed > 0 ? <> · Failed <strong>{act.failed}</strong></> : null}
                                </>
                              )}
                              {runState === "downloading" && act?.current_title ? (
                                <div className="sub-detail-wrap" style={{ marginTop: 4, fontStyle: "italic" }}>
                                  Downloading: {act.current_title}
                                </div>
                              ) : null}
                            </div>
                          ) : (
                            <div style={{ color: "#64748b" }}>
                              No active refresh or download jobs in progress. Next scheduled check is governed by interval settings.
                            </div>
                          )}
                        </div>
                        <dl className="sub-detail-grid" style={{ marginTop: 12 }}>
                          <dt>Last checked</dt>
                          <dd data-testid={`subscription-last-checked-${sub.id}`} aria-label={sub.last_checked_at_ms ? `Last checked ${new Date(sub.last_checked_at_ms).toISOString()}` : "Last checked never"}>{sub.last_checked_at_ms ? `${new Date(sub.last_checked_at_ms).toLocaleString()} (${formatTimeAgo(sub.last_checked_at_ms)})` : "never"}</dd>
                          <dt>Last queued</dt>
                          <dd>{sub.last_queued_at_ms ? new Date(sub.last_queued_at_ms).toLocaleString() : "-"}</dd>
                          <dt>Backoff status</dt>
                          <dd>
                            {sub.next_allowed_refresh_at_ms && sub.next_allowed_refresh_at_ms > Date.now()
                              ? `retry allowed after ${new Date(sub.next_allowed_refresh_at_ms).toLocaleString()}`
                              : "ready for refresh"}
                          </dd>
                        </dl>
                      </div>
                    ) : null}

                    {/* TAB 4: SETTINGS */}
                    {subscriptionDetailTab === "settings" ? (
                      <div style={{ marginTop: 8 }}>
                        <div className="row">
                          <label style={{ display: "flex", alignItems: "center", gap: 8, flex: 1 }}>
                            <span>Subfolder map name</span>
                            <input
                              value={sub.folder_map || ""}
                              disabled={true}
                              style={{ width: "100%" }}
                            />
                          </label>
                        </div>
                        <div className="row">
                          <label style={{ display: "flex", alignItems: "center", gap: 8, flex: 1 }}>
                            <span>Folder override</span>
                            <input
                              value={sub.output_dir_override || ""}
                              disabled={true}
                              style={{ width: "100%" }}
                            />
                          </label>
                        </div>
                        <div className="row">
                          <label style={{ display: "flex", alignItems: "center", gap: 8 }}>
                            <span>Refresh interval</span>
                            <input
                              value={formatRefreshIntervalHours(sub.refresh_interval_minutes)}
                              disabled={true}
                              style={{ width: 120 }}
                            />
                          </label>
                          <button type="button" disabled={busy} onClick={() => editSubscription(sub)}>
                            Edit in Form
                          </button>
                        </div>
                        <div style={{ color: "#64748b", fontSize: 12, marginTop: 12 }}>
                          Provider capabilities: Managed through <strong>Options → Video Archiver</strong>. Pacing, quality thresholds, format preferences, and session tokens apply automatically.
                        </div>
                      </div>
                    ) : null}
                  </>
                );
              })()}
            </div> : null}

          />

        </section>
        </div>
      ) : null}
      {/* Single posts lane: batch ingest form + recent Instagram media */}
      {showInstagramArchive && (mode !== "instagram_archive" || instagramArchiverTab === "posts_single") ? (
        <>
        <div
          className="card"
          id={mode === "instagram_archive" ? "instagram-archiver-single-panel" : undefined}
          role={mode === "instagram_archive" ? "tabpanel" : undefined}
        >
        <h2>Instagram posts, stories and reels</h2>
        <div style={{ color: "#4b5563", marginBottom: 8 }}>
          Paste individual Instagram post, story, or reel links to save them once. For private accounts,
          use your connected browser sign-in. To keep a complete profile updated over time, add it in the <strong>Subscriptions</strong> tab.
        </div>
        <textarea
          aria-label="instagram source links" data-agent-action-id="archiver.instagram.links" data-agent-effect-class="reversible_state_change" data-agent-input-kind="text" value={instagramBatchText}
          onChange={(e) => setInstagramBatchText(e.currentTarget.value)}
          disabled={busy}
          placeholder={"https://www.instagram.com/p/abc123\nhttps://www.instagram.com/yourdad/"}
          rows={4}
          style={{ width: "100%", boxSizing: "border-box", resize: "vertical" }}
        />
        <div className="row"><button type="button" disabled={busy || parsedInstagramUrlCount === 0} data-agent-action-id="archiver.instagram.enqueue" data-agent-effect-class="reversible_state_change" onClick={enqueueInstagramBatch}>Download posts ({parsedInstagramUrlCount})</button></div>
        {laneActivity}
        <details className="download-options"><summary>Sign-in and folder options</summary>
        <div style={{ color: "#4b5563", marginTop: 8 }}>
          Posts are saved to <code>{defaultInstagramDownloadsDir || "-"}</code>. You can change the
          default in <strong>Options</strong>, or pick a folder just for this batch below.
        </div>
        <div className="row">
          <label style={{ display: "grid", gap: 6, flex: 1 }}>
            <span title="Your Instagram sign-in, needed only for private posts or profiles.">Sign-in (optional)</span>
            <textarea
              value={instagramBatchAuthCookie}
              disabled={busy}
              onChange={(e) => setInstagramBatchAuthCookie(e.currentTarget.value)}
              placeholder="Paste your saved Instagram sign-in, or the path to a sign-in file"
              rows={3}
              style={{ width: "100%", boxSizing: "border-box", resize: "vertical" }}
            />
          </label>
        </div>
        <details>
          <summary style={{ cursor: "pointer", color: "#4b5563", fontSize: 12 }}>
            Sign-in from your browser (optional)
          </summary>
          <div className="row" style={{ marginTop: 6 }}>
            <label style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <input
                type="checkbox"
                checked={instagramBatchUseBrowserCookies}
                disabled={busy}
                onChange={(e) => {
                  const checked = e.currentTarget.checked;
                  setInstagramBatchUseBrowserCookies(checked);
                  if (checked && !instagramBatchBrowserCookieSource.trim()) {
                    setInstagramBatchBrowserCookieSource(DEFAULT_BROWSER_COOKIE_SOURCE);
                  }
                }}
              />
              <span>Use browser cookies (fallback)</span>
            </label>
            <label style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <span>Browser</span>
              <select
                value={instagramBatchBrowserCookieSource}
                disabled={busy || !instagramBatchUseBrowserCookies}
                onChange={(e) => setInstagramBatchBrowserCookieSource(e.currentTarget.value)}
              >
                {browserCookieSourceOptions.filter((opt) => opt.value !== "").map((opt) => (
                  <option key={opt.value} value={opt.value}>
                    {opt.label}
                  </option>
                ))}
              </select>
            </label>
            <div style={{ color: "#4b5563" }}>
              Only used as a backup when the pasted sign-in above is not enough.
            </div>
          </div>
        </details>
        <div className="row">
          <label style={{ display: "flex", alignItems: "center", gap: 8, flex: 1 }}>
            <span>Save to folder (optional)</span>
            <input
              value={instagramBatchOutputDir}
              disabled={busy}
              onChange={(e) => setInstagramBatchOutputDir(e.currentTarget.value)}
              placeholder="Optional absolute folder path"
              style={{ width: "100%" }}
              title="Pick a folder for just this batch. Leave blank to use the default Instagram folder."
            />
          </label>
          <button type="button" disabled={busy} onClick={chooseInstagramOutputDir}>
            Choose folder
          </button>
        </div>
        </details>
        </div>

        <div className="card">
        <h2>Recent Instagram media</h2>
        <div style={{ color: "#4b5563", marginBottom: 8 }}>
          Latest 10 Instagram items already indexed in the library. Thumbnails are shown without
          crop framing so posts, stories, and reels are easier to inspect quickly. Star items with ★ to save them to your Favorites gallery.
        </div>
        {recentInstagramItems.length ? (
          <div
            style={{
              display: "grid",
              gap: 12,
              gridTemplateColumns: "repeat(auto-fill, minmax(170px, 1fr))",
            }}
          >
            {recentInstagramItems.map((item) => {
              const isFav = mediaFavorites.has(item.id);
              return (
              <article
                key={item.id}
                style={{
                  display: "grid",
                  gap: 10,
                  padding: 12,
                  borderRadius: 10,
                  border: "1px solid rgba(126, 145, 167, 0.3)",
                  background: "linear-gradient(154deg, #edf2f7 0%, #dce3eb 54%, #c9d2dc 100%)",
                  position: "relative",
                }}
              >
                <div style={{ position: "relative", width: 146, height: 146 }}>
                  <ThumbnailPreview
                    itemId={item.id}
                    path={item.thumbnail_path}
                    fit="contain"
                    width={146}
                    height={146}
                  />
                  <button
                    type="button"
                    aria-label={isFav ? "Remove from favorites" : "Add to favorites"}
                    title={isFav ? "Remove from favorites" : "Mark as favorite"}
                    style={{
                      position: "absolute",
                      top: 4,
                      right: 4,
                      background: "rgba(0, 0, 0, 0.6)",
                      border: "none",
                      borderRadius: 6,
                      cursor: "pointer",
                      fontSize: 16,
                      lineHeight: "1",
                      padding: "3px 6px",
                      color: isFav ? "#f59e0b" : "#e5e7eb",
                    }}
                    onClick={() => {
                      setMediaFavorites((prev) => {
                        const next = new Set(prev);
                        if (next.has(item.id)) next.delete(item.id);
                        else next.add(item.id);
                        return next;
                      });
                    }}
                  >
                    {isFav ? "★" : "☆"}
                  </button>
                </div>
                <strong style={{ lineHeight: 1.2 }}>{item.title}</strong>
                {titleProvenanceLabel(item.title_provenance) ? (
                  <div style={{ color: "#4b5563", fontSize: 12 }}>
                    {titleProvenanceLabel(item.title_provenance)}
                    {item.title_problem ? ` · ${item.title_problem.replace(/_/g, " ")}` : ""}
                  </div>
                ) : null}
                <div style={{ color: "#4b5563", fontSize: 12, wordBreak: "break-word" }}>
                  {item.media_path}
                </div>
                <div className="row" style={{ marginTop: 0 }}>
                  <button type="button" disabled={busy || pendingShellItems.has(item.id)} onClick={() => openMediaFile(item)}>
                    Open file
                  </button>
                  <button type="button" disabled={busy || pendingShellItems.has(item.id)} onClick={() => revealMediaFile(item)}>
                    Open folder
                  </button>
                </div>
              </article>
            );
          })}
          </div>
        ) : (
          <div style={{ color: "#4b5563" }}>
            No Instagram items are indexed yet. Queue a batch or a saved subscription first.
          </div>
        )}
        </div>
        </>
      ) : null}

      {/* Subscriptions lane */}
      {showInstagramArchive && (mode !== "instagram_archive" ? advancedMode : instagramArchiverTab === "subscriptions") ? (
        <div
          className="card"
          id={mode === "instagram_archive" ? "instagram-archiver-subscriptions-panel" : undefined}
          role={mode === "instagram_archive" ? "tabpanel" : undefined}
        >
        <h2>Instagram subscriptions</h2>
        <SubscriptionEntry sourceUrl={instagramSubscriptionUrl} onSourceUrlChange={setInstagramSubscriptionUrl} editing={instagramSubscriptionEditId !== null} busy={busy} onSubmit={() => void saveInstagramSubscription(instagramSubscriptionEditId === null)} onSaveOnly={() => void saveInstagramSubscription(false)} onClear={resetInstagramSubscriptionEditor} actionPrefix="archiver.instagram.subscription" sourceLabel="Paste an Instagram profile link" placeholder="https://www.instagram.com/username/" primaryLabel="Subscribe & check" description="Index all available posts first, then download new dated items newest first. Saved or deleted items stay skipped.">
        {/* Recurring profiles use the pinned profile provider and a browser session. */}
        <div style={{ color: "#4b5563", marginBottom: 8 }}>
          Save an Instagram profile so VoxVulgi checks it for new posts on its own. To save an
          individual post, story, or reel just once instead, use the first lane. Checking runs slowly and one profile at a
          time &mdash; Meta is strict about automation, so this is kept deliberately passive.
        </div>
        <div
          style={{
            marginBottom: 10,
            padding: "8px 10px",
            borderRadius: 8,
            background: "rgba(75, 123, 176, 0.10)",
            color: "#2b557d",
            fontSize: 13,
          }}
        >
          Your connected Instagram browser in <strong>Options &rarr; Instagram sign-in</strong>{" "}
          is used automatically. You can select a different signed-in browser for one profile below.
        </div>
          <label className="archiver-optional-name">Name (optional)<input value={instagramSubscriptionTitle} disabled={busy} onChange={(event) => setInstagramSubscriptionTitle(event.currentTarget.value)} placeholder="Use the profile link until its name is available" /></label>
          <div className="row" style={{ marginTop: 8, flexWrap: "wrap", gap: 12 }}>
            <label style={{ display: "grid", gap: 6, minWidth: 200, flex: 1 }}>
              <span>Folder name inside downloads</span>
              <input
                value={instagramSubscriptionFolderMap}
                disabled={busy}
                onChange={(e) => setInstagramSubscriptionFolderMap(e.currentTarget.value)}
                placeholder="Subfolder name (defaults to profile name)"
              />
            </label>
            <div style={{ display: "grid", gap: 6, minWidth: 240, flex: 1 }}>
              <span>Save to folder (overrides default)</span>
              <div style={{ display: "flex", gap: 6 }}>
                <input
                  style={{ flex: 1 }}
                  value={instagramSubscriptionOutputDirOverride}
                  disabled={busy}
                  onChange={(e) =>
                    setInstagramSubscriptionOutputDirOverride(e.currentTarget.value)
                  }
                  placeholder={defaultInstagramSubscriptionDownloadsDir || "Optional absolute folder path"}
                />
                <button
                  type="button"
                  disabled={busy}
                  onClick={chooseInstagramSubscriptionOutputDir}
                >
                  Browse...
                </button>
              </div>
            </div>
            <label style={{ display: "grid", gap: 6, minWidth: 160 }}>
              <span>Check for new posts</span>
              <select
                value={instagramSubscriptionRefreshIntervalMinutes}
                disabled={busy}
                onChange={(e) =>
                  setInstagramSubscriptionRefreshIntervalMinutes(Number(e.currentTarget.value))
                }
              >
                <option value={30}>Every 30 minutes</option>
                <option value={60}>Every hour</option>
                <option value={120}>Every 2 hours</option>
                <option value={360}>Every 6 hours</option>
                <option value={720}>Every 12 hours</option>
                <option value={1440}>Once a day</option>
              </select>
            </label>
            <label style={{ display: "flex", alignItems: "center", gap: 8 }}><input type="checkbox" checked={instagramSubscriptionIncludePosts} disabled={busy} onChange={(e) => setInstagramSubscriptionIncludePosts(e.currentTarget.checked)} />Posts</label>
            <label style={{ display: "flex", alignItems: "center", gap: 8 }}><input type="checkbox" checked={instagramSubscriptionIncludeReels} disabled={busy} onChange={(e) => setInstagramSubscriptionIncludeReels(e.currentTarget.checked)} />Reels</label>
            <label style={{ display: "flex", alignItems: "center", gap: 8 }}><input type="checkbox" checked={instagramSubscriptionIncludeStories} disabled={busy} onChange={(e) => setInstagramSubscriptionIncludeStories(e.currentTarget.checked)} />Stories</label>
            <label style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 160 }}>
              <input
                type="checkbox"
                checked={instagramSubscriptionActive}
                disabled={busy}
                onChange={(e) => setInstagramSubscriptionActive(e.currentTarget.checked)}
              />
              <span>Active</span>
            </label>
          </div>
          <div className="row" style={{ marginTop: 8 }}>
            <label style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <input
                type="checkbox"
                checked={instagramSubscriptionUseBrowserCookies}
                disabled={busy}
                onChange={(e) => {
                  const checked = e.currentTarget.checked;
                  setInstagramSubscriptionUseBrowserCookies(checked);
                  if (checked && !instagramSubscriptionBrowserCookieSource.trim()) {
                    setInstagramSubscriptionBrowserCookieSource(DEFAULT_BROWSER_COOKIE_SOURCE);
                  }
                }}
              />
              <span>Use a profile-specific browser sign-in</span>
            </label>
            <label style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <span>Browser</span>
              <select
                value={instagramSubscriptionBrowserCookieSource}
                disabled={busy || !instagramSubscriptionUseBrowserCookies}
                onChange={(e) =>
                  setInstagramSubscriptionBrowserCookieSource(e.currentTarget.value)
                }
              >
                {browserCookieSourceOptions.filter((opt) => opt.value !== "").map((opt) => (
                  <option key={opt.value} value={opt.value}>
                    {opt.label}
                  </option>
                ))}
              </select>
            </label>
          </div>
        </SubscriptionEntry>
        {laneActivity}

        {/* Master-detail subscription list */}
        <div style={{ marginTop: 14 }}>
          {/* Status strip */}
          <div className="sub-overview-strip" role="region" aria-label="Instagram subscription status summary">
            <span className="sub-overview-pill" role="status" data-testid="instagram-saved-subscription-count">
              {instagramSubscriptionsKnown ? <><strong>{instagramSubscriptionOverview.total}</strong> {instagramSubscriptionOverview.total === 1 ? "subscription" : "subscriptions"}</> : instagramSubscriptionsListState === "failed" ? "Could not load saved Instagram subscriptions. Reload this page to retry." : "Loading saved Instagram subscriptions…"}
            </span>
            {instagramSubscriptionsKnown ? <span className="sub-overview-pill">
              <strong>{activeInstagramSubscriptionCount}</strong> active
            </span> : null}
            {activeRefreshSubIds.size > 0 ? (
              <span className="sub-overview-pill sub-overview-pill--updating">
                <span className="sub-status-dot sub-status-dot--updating" aria-hidden="true" />
                <strong>{activeRefreshSubIds.size}</strong> checking
              </span>
            ) : null}
            {instagramSubscriptionOverview.lastSync ? (
              <span className="sub-overview-last-sync">
                Last check: {new Date(instagramSubscriptionOverview.lastSync).toLocaleTimeString()}
              </span>
            ) : null}
            <div className="sub-overview-actions">
              <button
                type="button"
                className="sub-refresh-all-btn"
                disabled={busy || !instagramSubscriptionsKnown || !activeInstagramSubscriptionCount}
                onClick={queueAllActiveInstagramSubscriptions}
                title="Check every active Instagram subscription for new posts now"
              >
                {instagramSubscriptionsKnown ? "Check all now" : "Waiting for subscription list"}
              </button>
            </div>
          </div>

          <div className="sub-master-detail" style={{ marginTop: 10 }}>
            {/* Master: list */}
            <VirtualCollection totalCount={instagramSubscriptions.length} getItem={(index) => instagramSubscriptions[index]} getItemKey={(sub) => sub.id} estimateSize={66} resetKey="instagram-sources" label="All Instagram subscriptions" enabled={visible} loading={instagramSubscriptionsListState === "loading"} className="sub-master-list" empty={instagramSubscriptionsListState === "failed" ? "Could not load saved Instagram subscriptions. Reload to retry." : "No Instagram subscriptions yet. Add an Instagram profile link above."} renderItem={(sub) => {
                  const isSelected = sub.id === selectedInstagramSubscriptionId;
                  const isUpdating = activeRefreshSubIds.has(sub.id);
                  return (
                    <div
                      key={sub.id}
                      role="button"
                      aria-pressed={isSelected} data-agent-action-id={`instagram.subscription.select.${sub.id}`} data-agent-effect-class="read_only"
                      tabIndex={0}
                      className={`sub-master-row ${isSelected ? "sub-master-row--selected" : ""} ${isUpdating ? "sub-master-row--updating" : ""}`}
                      onClick={() => setSelectedInstagramSubscriptionId(sub.id)}
                      onKeyDown={(e) => {
                        if (e.key === "Enter" || e.key === " ") {
                          e.preventDefault();
                          setSelectedInstagramSubscriptionId(sub.id);
                        }
                      }}
                    >
                      <span
                        className={`sub-status-dot ${isUpdating ? "sub-status-dot--updating" : sub.active ? "sub-status-dot--active" : "sub-status-dot--paused"}`}
                        title={isUpdating ? "Checking now" : sub.active ? "Active" : "Paused"}
                        aria-hidden="true"
                      />
                      <div className="sub-master-row-main">
                        <strong className="sub-master-title">{sub.title || sub.source_url}</strong>
                        <span className="sub-master-url">{sub.source_url}</span>
                      </div>
                    </div>
                  );
            }} />

            {/* Detail: selected subscription panel */}
            <div className="sub-detail-panel" role="region" aria-label="Subscription details">
              {selectedInstagramSubscription ? (
                (() => {
                  const sub = selectedInstagramSubscription;
                  const isUpdating = activeRefreshSubIds.has(sub.id);
                  return (
                    <>
                      <div className="sub-detail-header">
                        <div className="sub-detail-title-block">
                          <h3>{sub.title || sub.source_url}</h3>
                          <a
                            href={sub.source_url}
                            target="_blank"
                            rel="noreferrer"
                            className="sub-detail-url-link"
                          >
                            {sub.source_url} &rarr;
                          </a>
                        </div>
                        <div className="sub-detail-badge-group">
                          <span className={`sub-status-badge ${sub.active ? "sub-status-badge--active" : "sub-status-badge--paused"}`}>
                            {sub.stopped_at_ms ? "Stopped" : sub.active ? "Active" : "Paused"}
                          </span>
                          {isUpdating ? (
                            <span className="sub-status-badge sub-status-badge--updating">
                              Checking now
                            </span>
                          ) : null}
                          {sub.attention_reason ? (
                            <span className="sub-status-badge" style={whoActsPillPresentation(classifyFailure(sub.last_error ?? sub.attention_reason)?.whoActs).pillStyle}>
                              {whoActsPillPresentation(classifyFailure(sub.last_error ?? sub.attention_reason)?.whoActs).label}
                            </span>
                          ) : null}
                          {sub.auth_session_configured ? (
                            <span className="sub-status-badge" style={{ background: "rgba(22, 101, 52, 0.10)", color: "#166534" }}>
                              Custom sign-in
                            </span>
                          ) : (
                            <span className="sub-status-badge" style={{ background: "rgba(75, 123, 176, 0.10)", color: "#2b557d" }}>
                              Options sign-in
                            </span>
                          )}
                        </div>
                      </div>

                      <SubscriptionIndexStatus key={`${sub.id}-${sub.last_queued_at_ms ?? 0}`} subscriptionId={sub.id} jobId={null} />
                      <dl className="sub-detail-meta-grid">
                        <div>
                          <dt>Folder name</dt>
                          <dd><code>{sub.folder_map || sub.title || "—"}</code></dd>
                        </div>
                        <div>
                          <dt>Folder location</dt>
                          <dd>
                            <code>
                              {sub.output_dir_override || defaultInstagramDownloadsDir || "Default Instagram folder"}
                            </code>
                          </dd>
                        </div>
                        <div>
                          <dt>Check frequency</dt>
                          <dd>Every {sub.refresh_interval_minutes} minutes</dd>
                        </div>
                        <div>
                          <dt>Last queued</dt>
                          <dd>{sub.last_queued_at_ms ? new Date(sub.last_queued_at_ms).toLocaleString() : "Never"}</dd>
                        </div>
                        <div>
                          <dt>Provider</dt>
                          <dd>{sub.provider_name}{sub.provider_version ? ` ${sub.provider_version}` : ""} · capability {sub.capability_epoch}</dd>
                        </div>
                        <div>
                          <dt>Last successful check</dt>
                          <dd>{sub.last_success_at_ms ? new Date(sub.last_success_at_ms).toLocaleString() : "Never"}</dd>
                        </div>
                        <div>
                          <dt>Last discovery</dt>
                          <dd>{sub.last_canonical_discovery_count} canonical item{sub.last_canonical_discovery_count === 1 ? "" : "s"} · checkpoint {sub.cursor_json ? "saved" : "not established"}</dd>
                        </div>
                        <div>
                          <dt>Canonical profile</dt>
                          <dd><code>{sub.canonical_profile_id || "Not resolved yet"}</code></dd>
                        </div>
                      </dl>
                      <SubscriptionWaitLine sub={sub} testId={`subscription-wait-${sub.id}`} />
                      {sub.last_error ? (
                        <FailureExplainer
                          failure={classifyFailure(sub.last_error, { consecutiveFailures: sub.consecutive_failures })}
                          rawMessage={sub.last_error}
                          lastErrorAtMs={sub.last_error_at_ms}
                          nextCheckAtMs={sub.next_allowed_refresh_at_ms}
                          actionHandlers={socialFailureActionHandlers(sub, "instagram")}
                          disabled={busy}
                        />
                      ) : null}
                      <div className="row sub-detail-actions">
                        <button type="button" disabled={busy || Boolean(sub.stopped_at_ms)} onClick={() => queueInstagramSubscription(sub.id)}>
                          Queue now
                        </button>
                        <SubscriptionStopButton lane="instagram" id={sub.id} title={sub.title} stopped={Boolean(sub.stopped_at_ms)} busy={busy} onDone={(text) => { setNotice(text); void refresh(); }} onError={setError} />
                        <button type="button" disabled={busy} onClick={() => editInstagramSubscription(sub)}>
                          Edit
                        </button>
                        <button
                          type="button"
                          disabled={busy}
                          onClick={() => openInstagramSubscriptionFolder(sub.id)}
                        >
                          Open folder
                        </button>
                        <button type="button" aria-expanded={socialVideosOpen === sub.id} data-agent-action-id={`subscriptions.instagram.videos.${sub.id}`} data-agent-effect-class="read_only" onClick={() => setSocialVideosOpen((open) => open === sub.id ? null : sub.id)}>Videos and removals</button>
                        <button type="button" disabled={busy} onClick={() => deleteInstagramSubscription(sub.id)}>
                          Archive
                        </button>
                      </div>
                      {socialVideosOpen === sub.id ? (
                        <SubscriptionMedia key={`${sub.id}-videos`} service="instagram" subscriptionId={sub.id} revision={sub.last_success_at_ms ?? 0} deleteMode={libraryFileDeleteMode} onDeleteModeChange={setLibraryFileDeleteMode} onOpen={openMediaFile} onReveal={revealMediaFile} onDelete={async () => false} onRestore={async () => false} />
                      ) : null}
                    </>
                  );
                })()
              ) : (
                <div className="sub-detail-empty">
                  Select a profile on the left to see its details and actions.
                </div>
              )}
            </div>
          </div>
        </div>
        </div>
      ) : null}

      {/* Gallery lane: dedicated Instagram gallery with subscription filter and favorites */}
      {showInstagramArchive && (mode !== "instagram_archive" || instagramArchiverTab === "gallery") ? (
        <div
          className="card"
          id={mode === "instagram_archive" ? "instagram-archiver-gallery-panel" : undefined}
          role={mode === "instagram_archive" ? "tabpanel" : undefined}
        >
          <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", flexWrap: "wrap", gap: 10, marginBottom: 12 }}>
            <div>
              <h2 style={{ margin: 0 }}>Instagram Gallery</h2>
              <div style={{ color: "#4b5563", fontSize: 13, marginTop: 2 }}>
                Browse your archived Instagram media by subscription, or filter for your starred favorites (★).
              </div>
            </div>
            <div style={{ display: "flex", gap: 8, alignItems: "center", flexWrap: "wrap" }}>
              <select
                aria-label="Filter by Instagram profile"
                data-agent-action-id="archiver.instagram.gallery.profile" data-agent-effect-class="read_only" data-agent-input-kind="select"
                value={instagramGalleryProfileFilter}
                onChange={(e) => setInstagramGalleryProfileFilter(e.currentTarget.value)}
                style={{ padding: "6px 10px", borderRadius: 6 }}
              >
                <option value="">All profiles ({instagramSubscriptions.length} subscriptions)</option>
                {instagramSubscriptions.map((sub) => (
                  <option key={sub.id} value={sub.id}>
                    {sub.title || sub.source_url}
                  </option>
                ))}
              </select>
              <button
                type="button"
                className={instagramGalleryFavoritesOnly ? "seg-on" : undefined}
                aria-pressed={instagramGalleryFavoritesOnly}
                data-agent-action-id="archiver.instagram.gallery.favorites" data-agent-effect-class="read_only"
                onClick={() => setInstagramGalleryFavoritesOnly(!instagramGalleryFavoritesOnly)}
                style={{
                  padding: "6px 12px",
                  fontWeight: 600,
                  color: instagramGalleryFavoritesOnly ? "#d97706" : undefined,
                }}
              >
                ★ Favorites only
              </button>
              <input
                type="search"
                placeholder="Search all saved Instagram media…"
                aria-label="Search all saved Instagram media" data-agent-action-id="archiver.instagram.gallery.search" data-agent-effect-class="read_only" data-agent-input-kind="text"
                value={instagramGallerySearch}
                onChange={(e) => setInstagramGallerySearch(e.currentTarget.value)}
                style={{ padding: "6px 10px", width: 180 }}
              />
              <span style={{ color: "#6b7280", fontSize: 12 }}>
                {mediaLibraryFilteredTotal} matching items
              </span>
            </div>
          </div>

          {canonicalResultsPending ? <p role="status">Searching all saved Instagram media…</p> : null}
          {collectionRows.error && <p role="alert">{collectionRows.error} <button type="button" onClick={collectionRows.retry}>Retry</button></p>}
          <VirtualCollection totalCount={collectionRows.total} getItem={collectionRows.getItem} onRangeChange={collectionRows.ensureRange} loading={canonicalResultsPending} enabled={visible} estimateSize={340} resetKey={collectionKey} label="Complete Instagram gallery" scrollElementRef={instagramColumns.ref} columns={instagramColumns.columns} getItemKey={(item) => item.id} renderItem={(item) => {
                const isFav = mediaFavorites.has(item.id);
                return (
                  <article
                    key={item.id}
                    style={{
                      display: "grid",
                      gap: 8,
                      padding: 12,
                      borderRadius: 10,
                      border: "1px solid rgba(126, 145, 167, 0.3)",
                      background: "linear-gradient(154deg, #edf2f7 0%, #dce3eb 54%, #c9d2dc 100%)",
                      position: "relative",
                    }}
                  >
                    <label className="gallery-item-selection"><input type="checkbox" checked={mediaLibrarySelectedIds.has(item.id)} onChange={() => toggleSelectedId(setMediaLibrarySelectedIds, item.id)} aria-label={`Select ${item.title || item.media_path}`} data-agent-action-id={`archiver.instagram.gallery.select.${item.id}`} data-agent-effect-class="read_only" /> Select</label>
                    <div style={{ position: "relative", width: "100%", height: 180, overflow: "hidden", borderRadius: 6, background: "#000" }}>
                      <ThumbnailPreview
                        itemId={item.id}
                        path={item.thumbnail_path}
                        fit="contain"
                        width={200}
                        height={180}
                      />
                      <button
                        type="button"
                        aria-label={isFav ? "Remove from favorites" : "Add to favorites"}
                        title={isFav ? "Remove from favorites" : "Mark as favorite"}
                        style={{
                          position: "absolute",
                          top: 6,
                          right: 6,
                          background: "rgba(0, 0, 0, 0.6)",
                          border: "none",
                          borderRadius: 6,
                          cursor: "pointer",
                          fontSize: 18,
                          lineHeight: "1",
                          padding: "4px 8px",
                          color: isFav ? "#f59e0b" : "#e5e7eb",
                        }}
                        onClick={() => {
                          setMediaFavorites((prev) => {
                            const next = new Set(prev);
                            if (next.has(item.id)) next.delete(item.id);
                            else next.add(item.id);
                            return next;
                          });
                        }}
                      >
                        {isFav ? "★" : "☆"}
                      </button>
                    </div>
                    <strong style={{ lineHeight: 1.25, fontSize: 13, minHeight: 32, overflow: "hidden", textOverflow: "ellipsis", display: "-webkit-box", WebkitLineClamp: 2, WebkitBoxOrient: "vertical" }}>
                      {item.title || "Instagram Post"}
                    </strong>
                    <div style={{ color: "#4b5563", fontSize: 11, wordBreak: "break-word", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                      <MediaDestination path={item.media_path} hostDownloads={downloadDir?.host_download_dir} />
                    </div>
                    <div className="row" style={{ marginTop: 2, gap: 6 }}>
                      <button type="button" disabled={busy || pendingShellItems.has(item.id)} onClick={() => openMediaFile(item)} style={{ flex: 1, padding: "4px 8px", fontSize: 12 }}>
                        Open
                      </button>
                      <button type="button" disabled={busy || pendingShellItems.has(item.id)} onClick={() => revealMediaFile(item)} style={{ flex: 1, padding: "4px 8px", fontSize: 12 }}>
                        Folder
                      </button>
                    </div>
                  </article>
                );
          }} />
          <div className="library-selection-toolbar media-collection-selection" aria-label="Instagram gallery selection actions">
            <span>{mediaLibrarySelectedIds.size} selected</span>
            <button type="button" disabled={busy || canonicalResultsPending || selectingAllMatches || mediaLibraryFilteredTotal === 0} data-agent-action-id="archiver.instagram.gallery.select-all" data-agent-effect-class="read_only" onClick={() => void selectAllMatchingMedia()}>Select all {mediaLibraryFilteredTotal} matches</button>
            <button type="button" disabled={busy || canonicalResultsPending || mediaLibrarySelectedIds.size === 0} data-agent-safe-action="true" onClick={() => setMediaLibrarySelectedIds(new Set())}>Clear selection</button>
            <label>Delete method <select value={libraryFileDeleteMode} data-agent-action-id="archiver.instagram.gallery.delete-method" data-agent-effect-class="read_only" data-agent-input-kind="select" onChange={(event) => setLibraryFileDeleteMode(event.currentTarget.value === "permanent" ? "permanent" : "trash")}><option value="trash">Recycle Bin (empty it to free space)</option><option value="permanent">Permanent (free space now)</option></select></label>
            <button type="button" disabled={busy || canonicalResultsPending || mediaLibrarySelectedIds.size === 0} onClick={() => void deleteSelectedVideoFiles(Array.from(mediaLibrarySelectedIds), "media_library")}>Delete selected files ({mediaLibrarySelectedIds.size})</button>
          </div>

        </div>
      ) : null}

      {showTiktokArchive ? (
        <div className="archiver-workspace" data-testid="tiktok-archiver-workspace">
          {tiktokArchiverTab === "single" ? (
            <div id="tiktok-archiver-single-panel" role="tabpanel" style={{ marginTop: 16 }}>
              <h2>TikTok single videos</h2>
              <p>Paste TikTok video links to download them once.</p>
              <textarea aria-label="tiktok source links" data-agent-action-id="archiver.tiktok.links" data-agent-effect-class="reversible_state_change" data-agent-input-kind="text" value={tiktokBatchText} onChange={(event) => setTiktokBatchText(event.currentTarget.value)} rows={5} disabled={busy} placeholder={"https://www.tiktok.com/@creator/video/1234567890"} style={{ width: "100%", boxSizing: "border-box" }} />
              <div className="row">                <button type="button" disabled={busy || !tiktokBatchText.trim()} data-agent-action-id="archiver.tiktok.enqueue" data-agent-effect-class="reversible_state_change" onClick={enqueueTiktokBatch}>Queue TikTok videos</button></div>
              {laneActivity}
              <details><summary>Folder and sign-in options</summary>              <div className="row">
                <label style={{ flex: 1 }}>Save to folder (optional)<input value={tiktokBatchOutputDir} onChange={(event) => setTiktokBatchOutputDir(event.currentTarget.value)} disabled={busy} style={{ width: "100%" }} /></label>
                <label style={{ display: "flex", alignItems: "center", gap: 8 }}><input type="checkbox" checked={tiktokBatchUseBrowserCookies} onChange={(event) => setTiktokBatchUseBrowserCookies(event.currentTarget.checked)} disabled={busy} />Use browser sign-in</label>
                {tiktokBatchUseBrowserCookies ? <select value={tiktokBatchBrowserCookieSource} onChange={(event) => setTiktokBatchBrowserCookieSource(event.currentTarget.value)}><option value="firefox">Firefox</option><option value="chrome">Chrome</option><option value="edge">Edge</option><option value="opera">Opera</option></select> : null}

              </div></details>
            </div>
          ) : (
            <div id="tiktok-archiver-subscriptions-panel" role="tabpanel" style={{ marginTop: 16 }}>
              <div className="row" style={{ justifyContent: "space-between" }}>
                <div><h2>TikTok profile subscriptions</h2><p>Automatically check these profiles for new videos.</p></div>
                <button type="button" disabled={busy} onClick={queueAllTiktokSubscriptions}>Check for new videos</button>
              </div>
              <SubscriptionEntry sourceUrl={tiktokSubscriptionUrl} onSourceUrlChange={setTiktokSubscriptionUrl} editing={tiktokSubscriptionEditId !== null} busy={busy} onSubmit={() => void saveTiktokSubscription(tiktokSubscriptionEditId === null)} onSaveOnly={() => void saveTiktokSubscription(false)} onClear={resetTiktokSubscriptionEditor} actionPrefix="archiver.tiktok.subscription" sourceLabel="Paste a TikTok profile link" placeholder="https://www.tiktok.com/@creator" primaryLabel="Subscribe & check" description="Index all available videos first, then download new dated videos newest first. Saved or deleted videos stay skipped.">
                <label className="archiver-optional-name">Name (optional)<input value={tiktokSubscriptionTitle} disabled={busy} onChange={(event) => setTiktokSubscriptionTitle(event.currentTarget.value)} /></label>
              <div className="row">
                <label>Check every (minutes)<input type="number" min={5} max={10080} value={tiktokSubscriptionRefreshMinutes} onChange={(event) => setTiktokSubscriptionRefreshMinutes(Number(event.currentTarget.value))} /></label>
                <label>Folder name<input value={tiktokSubscriptionFolderMap} onChange={(event) => setTiktokSubscriptionFolderMap(event.currentTarget.value)} /></label>
                <label style={{ flex: 1 }}>Save to folder (optional)<input value={tiktokSubscriptionOutputDir} onChange={(event) => setTiktokSubscriptionOutputDir(event.currentTarget.value)} style={{ width: "100%" }} /></label>
              </div>
              <div className="row">
                <label style={{ display: "flex", alignItems: "center", gap: 8 }}><input type="checkbox" checked={tiktokSubscriptionActive} onChange={(event) => setTiktokSubscriptionActive(event.currentTarget.checked)} />Active</label>
                <label style={{ display: "flex", alignItems: "center", gap: 8 }}><input type="checkbox" checked={tiktokSubscriptionUseBrowserCookies} onChange={(event) => setTiktokSubscriptionUseBrowserCookies(event.currentTarget.checked)} />Use browser sign-in</label>
                {tiktokSubscriptionUseBrowserCookies ? <select value={tiktokSubscriptionBrowserCookieSource} onChange={(event) => setTiktokSubscriptionBrowserCookieSource(event.currentTarget.value)}><option value="firefox">Firefox</option><option value="chrome">Chrome</option><option value="edge">Edge</option><option value="opera">Opera</option></select> : null}
              </div>
              </SubscriptionEntry>
              {laneActivity}
              <p role="status" data-testid="tiktok-saved-subscription-count">{tiktokSubscriptionsListState === "loading" && !tiktokSubscriptions.length ? "Loading saved TikTok subscriptions…" : tiktokSubscriptionsListState === "failed" && !tiktokSubscriptions.length ? "Could not load saved TikTok subscriptions. Reload this page to retry." : `Saved TikTok subscriptions: ${tiktokSubscriptions.length}`}</p>
              {tiktokSubscriptions.filter((sub) => sub.last_queued_at_ms !== null).sort((a,b) => (b.last_queued_at_ms ?? 0) - (a.last_queued_at_ms ?? 0)).slice(0,1).map((sub) => (
                <SubscriptionIndexStatus key={`${sub.id}-${sub.last_queued_at_ms}`} subscriptionId={sub.id} jobId={null} />
              ))}
              {tiktokSubscriptions.filter((sub) => sub.id === socialVideosOpen).map((sub) => (
                <div key={sub.id} data-testid="tiktok-subscription-videos">
                  <strong>{sub.title}</strong>
                  <SubscriptionMedia key={`${sub.id}-videos`} service="tiktok" subscriptionId={sub.id} revision={sub.last_success_at_ms ?? 0} deleteMode={libraryFileDeleteMode} onDeleteModeChange={setLibraryFileDeleteMode} onOpen={openMediaFile} onReveal={revealMediaFile} onDelete={async () => false} onRestore={async () => false} />
                </div>
              ))}
              <VirtualCollection totalCount={tiktokSubscriptions.length} getItem={(index) => tiktokSubscriptions[index]} getItemKey={(sub) => sub.id} estimateSize={132} resetKey="tiktok-sources" label="All TikTok subscriptions" enabled={visible} loading={tiktokSubscriptionsListState === "loading"} empty={tiktokSubscriptionsListState === "failed" ? "Could not load saved TikTok subscriptions. Reload to retry." : "No TikTok profile subscriptions yet."} renderItem={(sub) => (
                  <div key={sub.id} className="row" style={{ justifyContent: "space-between", borderTop: "1px solid rgba(126,145,167,.3)", paddingTop: 10 }}>
                    <div style={{ minWidth: 0, flex: 1 }}>
                      <strong>{sub.title}</strong>
                      <div style={{ color: "#4b5563", overflow: "hidden", textOverflow: "ellipsis" }}>{sub.source_url}</div>
                      <small>{sub.stopped_at_ms ? "Stopped" : sub.active ? "Active" : "Paused"} · every {sub.refresh_interval_minutes} min · indexes all available videos · {sub.provider_name}{sub.provider_version ? ` ${sub.provider_version}` : ""} · last discovery {sub.last_canonical_discovery_count}</small>
                      <SubscriptionWaitLine sub={sub} testId={`subscription-wait-${sub.id}`} />
                      {sub.last_error ? (
                        <FailureExplainer
                          failure={classifyFailure(sub.last_error, { consecutiveFailures: sub.consecutive_failures })}
                          rawMessage={sub.last_error}
                          nextCheckAtMs={sub.next_allowed_refresh_at_ms}
                          actionHandlers={socialFailureActionHandlers(sub, "tiktok")}
                          disabled={busy}
                        />
                      ) : null}
                    </div>
                    <button type="button" disabled={busy || Boolean(sub.stopped_at_ms)} onClick={() => queueTiktokSubscription(sub.id)}>Queue now</button>
                    <SubscriptionStopButton lane="tiktok" id={sub.id} title={sub.title} stopped={Boolean(sub.stopped_at_ms)} busy={busy} onDone={(text) => { setNotice(text); void refresh(); }} onError={setError} />
                    <button type="button" disabled={busy} onClick={() => editTiktokSubscription(sub)}>Edit</button>
                    <button type="button" aria-expanded={socialVideosOpen === sub.id} data-agent-action-id={`subscriptions.tiktok.videos.${sub.id}`} data-agent-effect-class="read_only" onClick={() => setSocialVideosOpen((open) => open === sub.id ? null : sub.id)}>Videos and removals</button>
                    <button type="button" disabled={busy} onClick={() => deleteTiktokSubscription(sub.id)}>Archive</button>
                  </div>
              )} />
            </div>
          )}
        </div>
      ) : null}

      {mode === "image_archive" && imageArchiverLane === "subscriptions" ? (
        <div id="image-archiver-subscriptions-panel" role="tabpanel" className="archiver-lane-content">
          <ImageSubscriptions visible={visible} defaultFolder={defaultImageDownloadsDir} activity={laneActivity} />
        </div>
      ) : null}

      {showImageArchive && advancedMode && (mode !== "image_archive" || imageArchiverLane === "single") ? (
        <div className="archiver-lane-content" id="image-archiver-single-panel" role="tabpanel">
        <h2>Pinterest archive crawler</h2>
        <div style={{ color: "#4b5563", marginBottom: 8 }}>
          Paste Pinterest board links to save whole boards at once. VoxVulgi follows each board so
          you do not have to add pins one at a time.
        </div>
        <textarea
          aria-label="pinterest source links" data-agent-action-id="archiver.pinterest.links" data-agent-effect-class="reversible_state_change" data-agent-input-kind="text" value={pinterestBatchText}
          onChange={(e) => setPinterestBatchText(e.currentTarget.value)}
          disabled={busy}
          placeholder={"https://www.pinterest.com/example/board-name/\nhttps://www.pinterest.com/example/another-board/"}
          rows={4}
          style={{ width: "100%", boxSizing: "border-box", resize: "vertical" }}
        />
        <div className="row">
          <button
            type="button"
            disabled={busy || parsedPinterestUrlCount === 0}
            data-agent-action-id="archiver.pinterest.enqueue" data-agent-effect-class="reversible_state_change" onClick={enqueuePinterestBatch}
          >
            Queue Pinterest crawl ({parsedPinterestUrlCount})
          </button>
        </div>
        {laneActivity}
        <div style={{ color: "#4b5563", marginTop: 8 }}>
          Images are saved to <code>{defaultImageDownloadsDir || "-"}</code>. You can change the
          default in <strong>Options</strong>, or pick a folder just for this batch below.
        </div>
        <div className="row">
          <label style={{ display: "flex", alignItems: "center", gap: 8, flex: 1 }}>
            <span>Save to folder (optional)</span>
            <input
              value={pinterestBatchOutputDir}
              disabled={busy}
              onChange={(e) => setPinterestBatchOutputDir(e.currentTarget.value)}
              placeholder="Optional absolute folder path"
              style={{ width: "100%" }}
              title="Pick a folder for just this batch. Leave blank to use the default image folder."
            />
          </label>
          <button type="button" disabled={busy} onClick={choosePinterestOutputDir}>
            Choose folder
          </button>
        </div>
        <div style={{ color: "#4b5563", marginTop: 8 }}>
          Parsed Pinterest URLs: {parsedPinterestUrlCount}
        </div>

        </div>
      ) : null}

      {showImageArchive && !advancedMode && (mode !== "image_archive" || imageArchiverLane === "single") ? (
        <div className="archiver-lane-content" id="image-archiver-single-panel" role="tabpanel">
        <h2>Collect images</h2>
        <div style={{ color: "#4b5563", marginBottom: 8 }}>
          Paste web page links to collect their full-size images.
        </div>
        <div style={{ color: "#4b5563", marginBottom: 8 }}>
          Images are saved to <code>{defaultImageDownloadsDir || "-"}</code>. You can change the
          default in <strong>Options</strong>, or pick a folder just for this batch below.
        </div>
        <textarea
          aria-label="images source links" data-agent-action-id="archiver.images.links" data-agent-effect-class="reversible_state_change" data-agent-input-kind="text" value={imageBatchUrlsText}
          onChange={(e) => setImageBatchUrlsText(e.currentTarget.value)}
          disabled={busy}
          placeholder={"https://example.com/blog\nhttps://example.com/forum"}
          rows={4}
          style={{ width: "100%", boxSizing: "border-box", resize: "vertical" }}
        />
        <div className="row">
          <button
            type="button"
            disabled={busy || parsedImageUrlCount === 0}
            data-agent-action-id="archiver.images.enqueue" data-agent-effect-class="reversible_state_change" onClick={enqueueImageBatch}
          >
            Queue image batch ({parsedImageUrlCount})
          </button>
        </div>
        {laneActivity}
        <details>
          <summary style={{ cursor: "pointer", color: "#4b5563", fontSize: 12 }}>
            Advanced options
          </summary>
          <div className="row" style={{ marginTop: 6 }}>
            <label style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <span>Max pages</span>
              <input
                type="number"
                min={1}
                max={5000}
                value={imageBatchMaxPages}
                disabled={busy}
                onChange={(e) => setImageBatchMaxPages(Number(e.currentTarget.value))}
                style={{ width: 120 }}
                title="Most pages VoxVulgi will visit before stopping. Higher finds more but takes longer."
              />
            </label>
            <label style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <span>Wait between pages (s)</span>
              <input
                type="number"
                min={0}
                step={0.05}
                value={imageBatchDelaySeconds}
                disabled={busy}
                onChange={(e) => setImageBatchDelaySeconds(Number(e.currentTarget.value))}
                style={{ width: 110 }}
                title="Pause between pages, in seconds. A small wait is gentler on the website."
              />
            </label>
            <label style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <input
                type="checkbox"
                checked={imageBatchFollowContentLinks}
                disabled={busy}
                onChange={(e) => setImageBatchFollowContentLinks(e.currentTarget.checked)}
                title="Also open the individual posts or threads linked from each page to find more images."
              />
              <span>Also open linked posts</span>
            </label>
            <label style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <input
                type="checkbox"
                checked={imageBatchAllowCrossDomain}
                disabled={busy}
                onChange={(e) => setImageBatchAllowCrossDomain(e.currentTarget.checked)}
                title="Allow following links to other websites. Off keeps VoxVulgi on the site you pasted."
              />
              <span>Allow other websites</span>
            </label>
          </div>
          <p className="muted">
            Also open linked posts visits individual posts or threads found on each page. Allow other
            websites permits those links to leave the website you pasted; leave it off to keep the
            crawl on the original site.
          </p>
          <div className="row">
            <label style={{ display: "flex", alignItems: "center", gap: 8, flex: 1 }}>
              <span>Skip words</span>
              <input
                value={imageBatchSkipKeywords}
                disabled={busy}
                onChange={(e) => setImageBatchSkipKeywords(e.currentTarget.value)}
                placeholder="avatar profile userpic"
                style={{ width: "100%" }}
                title="Skip images whose link contains any of these words (space-separated), such as avatar or profile."
              />
            </label>
          </div>
        </details>
        <div className="row">
          <label style={{ display: "flex", alignItems: "center", gap: 8, flex: 1 }}>
            <span>Save to folder (optional)</span>
            <input
              value={imageBatchOutputDir}
              disabled={busy}
              onChange={(e) => setImageBatchOutputDir(e.currentTarget.value)}
              placeholder="Optional absolute folder path"
              style={{ width: "100%" }}
              title="Pick a folder for just this batch. Leave blank to use the default image folder."
            />
          </label>
          <button type="button" disabled={busy} onClick={chooseImageOutputDir}>
            Choose folder
          </button>
        </div>

        <details>
          <summary style={{ cursor: "pointer", color: "#4b5563", fontSize: 12 }}>
            Sign-in for login-only sites (optional)
          </summary>
          <div className="row" style={{ marginTop: 6 }}>
            <label style={{ display: "flex", alignItems: "center", gap: 8, flex: 1 }}>
              <span>Sign-in</span>
              <input
                value={imageBatchAuthCookie}
                disabled={busy}
                onChange={(e) => setImageBatchAuthCookie(e.currentTarget.value)}
                placeholder="session=...; auth=..."
                style={{ width: "100%" }}
                title="Paste your saved sign-in for sites that require a login. Leave blank for public pages."
              />
            </label>
          </div>
        </details>
        <div style={{ color: "#4b5563", marginTop: 8 }}>
          Parsed start URLs: {parsedImageUrlCount}
        </div>

        </div>
      ) : null}

      {showMediaLibrary || showTiktokArchive ? (
        <div className="archiver-lane-content">
          {showTiktokArchive ? <h2>Saved TikTok media</h2> : null}
          {!showMediaLibrary && canonicalResultsPending ? <p role="status">Searching all saved media…</p> : null}
          <MediaLibraryTools
            query={mediaLibrarySearch}
            onQueryChange={setMediaLibrarySearch}
            busy={busy}
            libraryControls={showMediaLibrary ? {
              category: mediaLibraryTypeFilter,
              onCategoryChange: setMediaLibraryTypeFilter,
              activeFilters: mediaLibraryActiveFilters,
              onResetFilters: () => {
                setMediaLibrarySourceFilter("all");
                setMediaLibraryFileStatus("available");
                setMediaLibrarySingleVideoOnly(false);
                setMediaLibraryGroupMode("flat");
                setMediaLibraryAvailability("all");
                setMediaLibrarySubscriptionId("");
                setMediaLibraryDateFrom("");
                setMediaLibraryDateThrough("");
                if (mediaLibraryTypeFilter === "other") setMediaLibraryTypeFilter("all");
              },
              savedViews: <MediaLibrarySavedViews current={currentMediaLibraryView} onApply={applyMediaLibraryView} disabled={busy} />,
              primaryActions: <>
                <label>Sort
                  <select value={`${mediaLibrarySortBy}_${mediaLibrarySortDirection}`} disabled={busy} data-agent-action-id="library.sort" data-agent-effect-class="read_only" data-agent-input-kind="select" onChange={(event) => {
                    const value = event.currentTarget.value;
                    setMediaLibrarySortBy(value === "title_asc" || value === "title_desc" ? "title" : "date");
                    setMediaLibrarySortDirection(value === "title_asc" || value === "date_asc" ? "asc" : "desc");
                  }}>
                    <option value="date_desc">Newest first</option>
                    <option value="date_asc">Oldest first</option>
                    <option value="title_asc">Title A–Z</option>
                    <option value="title_desc">Title Z–A</option>
                  </select>
                </label>
                <label>View
                  <select value={mediaLibraryViewMode} disabled={busy} data-agent-action-id="library.filter.view" data-agent-effect-class="read_only" data-agent-input-kind="select" onChange={(event) => setMediaLibraryViewMode(event.currentTarget.value === "cards" ? "cards" : "list")}>
                    <option value="list">List</option>
                    <option value="cards">Grid</option>
                  </select>
                </label>
                {mediaLibrarySelectedIds.size === 0 && <button type="button" aria-expanded={mediaLibrarySelectionVisible} aria-controls="media-library-selection-tools" data-agent-action-id="library.selection.toggle" data-agent-effect-class="read_only" disabled={busy} onClick={() => setShowMediaLibrarySelectionTools((value) => !value)}>
                  {mediaLibrarySelectionVisible ? "Hide selection tools" : "Select items"}
                </button>}
                {mediaLibraryImportControls}
              </>,
            } : undefined}
          >
          <div className="row">
            {showMediaLibrary && <>
              <label>Subscription
                <select value={mediaLibrarySubscriptionId} disabled={busy} data-agent-action-id="library.filter.subscription" data-agent-effect-class="read_only" data-agent-input-kind="select" onChange={(event) => setMediaLibrarySubscriptionId(event.currentTarget.value)}>
                  <option value="">All subscriptions</option>
                  {mediaLibrarySubscriptionId && !mediaLibrarySubscriptionChoices.some((choice) => choice.id === mediaLibrarySubscriptionId) && <option value={mediaLibrarySubscriptionId}>Saved subscription</option>}
                  {mediaLibrarySubscriptionChoices.map((choice) => <option key={choice.id} value={choice.id}>{choice.title}</option>)}
                </select>
                {mediaLibrarySubscriptionStatus !== "ready" && <small>{mediaLibrarySubscriptionStatus === "loading" ? "Loading sources…" : "Some sources could not be loaded."}</small>}
              </label>
              <label>File availability
                <select value={mediaLibraryAvailability} disabled={busy} data-agent-action-id="library.filter.availability" data-agent-effect-class="read_only" data-agent-input-kind="select" onChange={(event) => {
                  const value = event.currentTarget.value;
                  if (isLibraryAvailability(value)) setMediaLibraryAvailability(value);
                }}>
                  <option value="all">Any last known state</option>
                  <option value="present">Present when checked</option>
                  <option value="missing">Missing when checked</option>
                  <option value="unreachable">Storage unreachable when checked</option>
                  <option value="slow">Check timed out</option>
                  <option value="unknown">No recorded check</option>
                </select>
              </label>
              <label>Added from <input type="date" value={mediaLibraryDateFrom} max={mediaLibraryDateThrough || undefined} disabled={busy} onChange={(event) => setMediaLibraryDateFrom(event.currentTarget.value)} /></label>
              <label>Added through <input type="date" value={mediaLibraryDateThrough} min={mediaLibraryDateFrom || undefined} disabled={busy} onChange={(event) => setMediaLibraryDateThrough(event.currentTarget.value)} /></label>
            </>}

            {showMediaLibrary ? <label>
              <input type="checkbox" checked={mediaLibraryTypeFilter === "other"} disabled={busy} data-agent-action-id="library.filter.other-media" data-agent-effect-class="read_only" onChange={(event) => setMediaLibraryTypeFilter(event.currentTarget.checked ? "other" : "all")} />
              <span>Other media</span>
            </label> : <label style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <span>Type</span>
              <select
                value={mediaLibraryTypeFilter}
                data-agent-action-id="library.filter.type" data-agent-effect-class="read_only" data-agent-input-kind="select"
                disabled={busy}
                onChange={(e) =>
                  setMediaLibraryTypeFilter(
                    e.currentTarget.value as typeof mediaLibraryTypeFilter,
                  )
                }
              >
                <option value="all">All</option>
                <option value="video">Video</option>
                <option value="image">Image</option>
                <option value="audio">Audio</option>
                <option value="favorites">Favorites</option>
                <option value="other">Other</option>
              </select>
            </label>}
            {!showTiktokArchive ? (
            <label style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <span>Source</span>
              <select
                value={mediaLibrarySourceFilter}
                data-agent-action-id="library.filter.source" data-agent-effect-class="read_only" data-agent-input-kind="select"
                disabled={busy}
                onChange={(e) =>
                  setMediaLibrarySourceFilter(
                    e.currentTarget.value as typeof mediaLibrarySourceFilter,
                  )
                }
              >
                <option value="all">All</option>
                <option value="youtube">YouTube</option>
                <option value="instagram">Instagram</option>
                <option value="tiktok">TikTok</option>
                <option value="local">Local import</option>
              </select>
            </label>
            ) : null}
            <label style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <span>File status</span>
              <select
                value={mediaLibraryFileStatus}
                data-agent-action-id="library.filter.file-status" data-agent-effect-class="read_only" data-agent-input-kind="select"
                disabled={busy}
                onChange={(event) =>
                  setMediaLibraryFileStatus(
                    event.currentTarget.value as typeof mediaLibraryFileStatus,
                  )
                }
              >
                <option value="available">Available</option>
                <option value="operator_deleted">Deleted</option>
                <option value="all">All (deleted last)</option>
              </select>
            </label>
            <label style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <input
                type="checkbox"
                checked={mediaLibrarySingleVideoOnly}
                disabled={busy}
                onChange={(e) => setMediaLibrarySingleVideoOnly(e.currentTarget.checked)}
              />
              <span>Single videos</span>
            </label>
            {!showMediaLibrary && <><label style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <span>Sort</span>
              <select
                value={mediaLibrarySortBy}
                data-agent-action-id="library.filter.sort" data-agent-effect-class="read_only" data-agent-input-kind="select"
                disabled={busy}
                onChange={(e) =>
                  setMediaLibrarySortBy(e.currentTarget.value as typeof mediaLibrarySortBy)
                }
              >
                <option value="date">Date added</option>
                <option value="title">Title</option>
              </select>
            </label>
            <label style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <span>Direction</span>
              <select
                value={mediaLibrarySortDirection}
                data-agent-action-id="library.filter.direction" data-agent-effect-class="read_only" data-agent-input-kind="select"
                disabled={busy}
                onChange={(e) =>
                  setMediaLibrarySortDirection(
                    e.currentTarget.value as typeof mediaLibrarySortDirection,
                  )
                }
              >
                <option value="desc">Descending</option>
                <option value="asc">Ascending</option>
              </select>
            </label>
            <label style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <span>View</span>
              <select
                value={mediaLibraryViewMode}
                data-agent-action-id="library.filter.view" data-agent-effect-class="read_only" data-agent-input-kind="select"
                disabled={busy}
                onChange={(e) =>
                  setMediaLibraryViewMode(e.currentTarget.value as typeof mediaLibraryViewMode)
                }
              >
                <option value="list">Archive list</option>
                <option value="cards">Cards</option>
              </select>
            </label></>}
            <label style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <span>Group by</span>
              <select
                value={mediaLibraryGroupMode}
                data-agent-action-id="library.filter.group" data-agent-effect-class="read_only" data-agent-input-kind="select"
                disabled={busy}
                onChange={(e) =>
                  setMediaLibraryGroupMode(e.currentTarget.value as typeof mediaLibraryGroupMode)
                }
              >
                <option value="container">Container / folder</option>
                <option value="flat">Flat list</option>
              </select>
            </label>
            <label style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <span>Singles</span>
              <select
                value={mediaLibrarySinglesPlacement}
                data-agent-action-id="library.filter.singles-placement" data-agent-effect-class="read_only" data-agent-input-kind="select"
                disabled={busy || mediaLibraryGroupMode === "flat"}
                onChange={(e) =>
                  setMediaLibrarySinglesPlacement(
                    e.currentTarget.value as typeof mediaLibrarySinglesPlacement,
                  )
                }
              >
                <option value="top">Top</option>
                <option value="bottom">Bottom</option>
                <option value="mixed">Mixed</option>
              </select>
            </label>
          </div>
          </MediaLibraryTools>
          {showMediaLibrary && <MediaLibraryResultStatus state={
            collectionRows.error && !canonicalSearchPending
              ? { kind: "failed", message: collectionRows.error, retry: collectionRows.retry }
              : canonicalResultsPending
                ? { kind: "pending", showingPrevious: collectionRows.showingPrevious || (canonicalSearchPending && collectionRows.total > 0) }
                : { kind: "ready", total: collectionRows.total }
          } />}
          {(!showMediaLibrary || mediaLibrarySelectionVisible) && <div id={showMediaLibrary ? "media-library-selection-tools" : undefined} className="library-selection-toolbar media-collection-selection" aria-label="Media library selection actions">
            <strong>{mediaLibrarySelectedIds.size} selected</strong>
            <button type="button" disabled={mediaLibraryActionsBlocked || canonicalResultsPending || selectingAllMatches || !collectionRows.total} data-agent-action-id="library.select-all-matching" data-agent-effect-class="read_only" onClick={() => void selectAllMatchingMedia()}>{selectingAllMatches ? "Selecting…" : canonicalResultsPending ? "Select all matches" : `Select all ${collectionRows.total.toLocaleString()} matches`}</button>
            <button
              type="button"
              data-agent-safe-action="true"
              disabled={mediaLibraryActionsBlocked || (showMediaLibrary ? collectionRows.loadedItems : filteredMediaItems).length === 0}
              onClick={() =>
                setMediaLibrarySelectedIds(new Set((showMediaLibrary ? collectionRows.loadedItems : filteredMediaItems).map((item) => item.id)))
              }
            >
              Select loaded
            </button>
            <button
              type="button"
              data-agent-safe-action="true"
              disabled={busy || canonicalResultsPending || mediaLibrarySelectedIds.size === 0}
              onClick={() => setMediaLibrarySelectedIds(new Set())}
            >
              Clear
            </button>
            {mediaLibrarySelectedIds.size > 0 && (!showMediaLibrary || mediaLibraryFileStatus !== "operator_deleted") ? <><label>
              <span>Delete method</span>
              <select
                value={libraryFileDeleteMode}
                disabled={busy}
                onChange={(event) =>
                  setLibraryFileDeleteMode(
                    event.currentTarget.value as "trash" | "permanent",
                  )
                }
              >
                <option value="trash">Recycle Bin (empty it to free space)</option>
                <option value="permanent">Permanent (free space now)</option>
              </select>
            </label>
            <button
              type="button"
              disabled={mediaLibraryActionsBlocked || mediaLibrarySelectedAvailableIds.length === 0}
              onClick={() =>
                deleteSelectedVideoFiles(mediaLibrarySelectedAvailableIds, "media_library")
              }
            >
              Delete selected ({mediaLibrarySelectedAvailableIds.length})
            </button></> : null}
            {mediaLibrarySelectedDeletedIds.length > 0 ? (
            <button
              type="button"
              disabled={mediaLibraryActionsBlocked}
              onClick={() =>
                redownloadSelectedDeletedVideos(
                  mediaLibrarySelectedDeletedIds,
                  "media_library",
                )
              }
            >
              Redownload selected YouTube videos ({mediaLibrarySelectedDeletedIds.length})
            </button>
            ) : null}
          </div>}
          {!showMediaLibrary && collectionRows.error && <p role="alert">{collectionRows.error} <button type="button" onClick={collectionRows.retry}>Retry</button></p>}
          <div className={`media-library-results-layout${mediaLibraryInspected ? " has-inspector" : ""}`}>
          <div className="media-library-results">
          {showMediaLibrary && mediaLibraryViewMode === "list" && collectionRows.displayTotal > 0 && <div className="media-library-compact-row media-library-column-headings" aria-hidden="true">
            <span /><span /><span>Title</span><span>Duration</span><span>Source</span><span>Date added</span><span>Status</span><span />
          </div>}
          <VirtualCollection totalCount={collectionRows.displayTotal} getItem={collectionRows.getDisplayItem} onRangeChange={collectionRows.ensureRange} loading={canonicalResultsPending && (!showMediaLibrary || !collectionRows.error || canonicalSearchPending)} empty={collectionRows.error ? "Results unavailable." : "No media matches the current search and filters."} enabled={visible} height={libraryViewportHeight} resetKey={`${collectionRows.displayKey}:${mediaLibraryViewMode}`} label="Complete media library" scrollElementRef={galleryColumns.ref} columns={mediaLibraryViewMode === "list" ? 1 : galleryColumns.columns} estimateSize={mediaLibraryViewMode === "list" ? 64 : 200} measureRows={mediaLibraryViewMode === "list" || groupingEnabled} getItemKey={(item) => item.id} renderItem={(item) => {
            const row = { item, mediaKind: inferMediaKind(item), containerMeta: deriveLibraryContainerMeta(item, effectiveDownloadRoot) };
            const group = collection.groupHeaders.get(item.id);
            const matchLabel = collectionRows.showingPrevious ? null : mediaLibraryMatchLabel(item, settledCanonicalQuery);
            return <>
              {group && <div className="media-collection-group">{group.label} · {group.count} items</div>}
              {mediaLibraryViewMode === "list" ? <MediaLibraryRow
                key={item.id} item={item} selected={mediaLibrarySelectedIds.has(item.id)}
                favorite={mediaFavorites.has(item.id)} busy={mediaLibraryRowActionsBlocked}
                opening={pendingShellItems.has(item.id)} duration={formatDuration(item.duration_ms)}
                provider={row.containerMeta.providerLabel} hostDownloads={downloadDir?.host_download_dir}
                inspecting={mediaLibraryInspected?.item.id === item.id}
                search={collectionRows.showingPrevious ? undefined : settledCanonicalQuery}
                onSelect={() => toggleSelectedId(setMediaLibrarySelectedIds, item.id)}
                onFavorite={() => toggleSelectedId(setMediaFavorites, item.id)}
                onOpen={() => void openMediaFile(item)}
                onInspect={() => setMediaLibraryInspected({ item, provider: row.containerMeta.providerLabel, mediaKind: row.mediaKind })}
              /> : <div className="media-collection-gallery-item" role="group" aria-label={item.title || item.media_path}>
                <div className="media-library-tile-tools">
                  <input type="checkbox" checked={mediaLibrarySelectedIds.has(item.id)} disabled={mediaLibraryRowActionsBlocked}
                    aria-label={`Select ${item.title || item.media_path}`} data-agent-action-id={`library.item.select.${item.id}`}
                    data-agent-effect-class="read_only" onChange={() => toggleSelectedId(setMediaLibrarySelectedIds, item.id)} />
                  <button type="button" className="media-favorite" disabled={mediaLibraryRowActionsBlocked}
                    aria-label={mediaFavorites.has(item.id) ? "Remove from favorites" : "Add to favorites"}
                    aria-pressed={mediaFavorites.has(item.id)} data-agent-action-id={`library.item.favorite.${item.id}`}
                    data-agent-effect-class="reversible_state_change" onClick={() => toggleSelectedId(setMediaFavorites, item.id)}>
                    {mediaFavorites.has(item.id) ? "★" : "☆"}
                  </button>
                </div>
                <button type="button" className="media-library-tile-inspect" disabled={mediaLibraryRowActionsBlocked}
                  aria-expanded={mediaLibraryInspected?.item.id === item.id} data-agent-action-id={`library.item.inspect.${item.id}`}
                  data-agent-effect-class="read_only" onClick={() => setMediaLibraryInspected({ item, provider: row.containerMeta.providerLabel, mediaKind: row.mediaKind })}>
                  <ThumbnailPreview itemId={item.id} path={item.thumbnail_path} width={178} height={100} />
                  <strong className="media-gallery-title" title={item.title}>{item.title || item.media_path}</strong>
                </button>
                <small>{row.containerMeta.providerLabel} · {formatDuration(item.duration_ms)}{isOperatorDeletedItem(item) ? " · Deleted" : ""}{matchLabel ? ` · Matched ${matchLabel}` : ""}</small>
              </div>}
            </>;
          }} />
          </div>
          {mediaLibraryInspected && (() => {
            const { item, provider, mediaKind } = mediaLibraryInspected;
            const sourceUrl = publicMediaSourceUrl(item.source_uri);
            return <MediaLibraryInspector key={item.id} item={item} provider={provider} mediaKind={mediaKind}
              duration={formatDuration(item.duration_ms)} hostDownloads={downloadDir?.host_download_dir}
              busy={busy} opening={pendingShellItems.has(item.id)} availability={item.availability_observation ?? undefined}
              onClose={closeMediaLibraryInspector} onOpen={() => void openMediaFile(item)}
              onReveal={() => void revealMediaFile(item)}
              onViewSource={sourceUrl ? () => void openUrl(sourceUrl).catch((failure: unknown) => setError(String(failure))) : undefined}
              onLocalize={onOpenLocalization && (mediaKind === "video" || mediaKind === "audio") ? () => onOpenLocalization(item.id) : undefined}
              activity={<MediaLibraryItemActivity key={item.id} itemId={item.id} />} />;
          })()}
          </div>
          {!showMediaLibrary && <p role="status">{collectionRows.total} matching items</p>}
        </div>
      ) : null}
      {showVideoIngest ? <details className="archiver-secondary-tools"><summary>Library, presets and organization</summary>
      {showVideoIngest ? (
        <details
          style={{
            display: "grid",
            gap: 10,
            padding: "10px 0 14px",
            borderBottom: "1px solid rgba(126, 145, 167, 0.24)",
          }}
        >
          <summary>Library and storage</summary>
          <div className="row" style={{ alignItems: "center" }}>
            <label style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 280 }}>
              <span>Active library</span>
              <select
                value={activeVideoLibrary?.id ?? ""}
                disabled={busy || videoLibraries.length === 0}
                onChange={(e) => setActiveVideoLibrary(e.currentTarget.value)}
              >
                {videoLibraries.map((library) => (
                  <option key={library.id} value={library.id}>
                    {library.name}{library.exists ? "" : " (missing)"}
                  </option>
                ))}
              </select>
            </label>
            <div style={{ color: activeVideoLibrary?.exists ? "#166534" : "#92400e", fontSize: 12 }}>
              {activeVideoLibrary
                ? `${activeVideoLibrary.exists ? "Ready" : "Missing"} - ${activeVideoLibrary.root_path}`
                : "No video library configured"}
            </div>
          </div>
          {/* WP-0255: collapse the create/rename/export/move controls so the archiver
              isn't this busy. The Active-library selector above stays visible. */}
          <details>
            <summary style={{ cursor: "pointer", color: "#4b5563", fontSize: 12 }}>
              Manage libraries (create / rename / export / move metadata)
            </summary>
          <div className="row">
            <label style={{ display: "flex", alignItems: "center", gap: 8, flex: "1 1 220px" }}>
              <span>Name</span>
              <input
                value={videoLibraryName}
                disabled={busy}
                onChange={(e) => setVideoLibraryName(e.currentTarget.value)}
                placeholder="NAS Kpop, Local research, Active work..."
                style={{ width: "100%" }}
              />
            </label>
            <label style={{ display: "flex", alignItems: "center", gap: 8, flex: "2 1 360px" }}>
              <span>Root</span>
              <input
                value={videoLibraryRoot}
                disabled={busy}
                onChange={(e) => setVideoLibraryRoot(e.currentTarget.value)}
                placeholder="Absolute folder path"
                style={{ width: "100%" }}
              />
            </label>
            <button type="button" disabled={busy} onClick={chooseVideoLibraryRoot}>
              Load library
            </button>
            <button type="button" disabled={busy || !videoLibraryName.trim() || !videoLibraryRoot.trim()} onClick={saveVideoLibrary}>
              New library
            </button>
            <button
              type="button"
              disabled={busy || !activeVideoLibrary || activeVideoLibrary.kind === "default"}
              onClick={() => activeVideoLibrary && removeVideoLibrary(activeVideoLibrary.id)}
            >
              Remove library
            </button>
          </div>
          <div className="row" data-testid="video-library-bundle-controls">
            <button type="button" disabled={busy || videoLibraries.length === 0} onClick={exportVideoLibraryBundle}>
              Export library
            </button>
            <button type="button" disabled={busy} onClick={importVideoLibraryBundle}>
              Import library
            </button>
            <label style={{ display: "flex", alignItems: "center", gap: 8, flex: "1 1 240px" }}>
              <span>Target</span>
              <select
                value={videoLibraryTransferTargetId}
                disabled={busy || otherVideoLibraries.length === 0}
                onChange={(e) => setVideoLibraryTransferTargetId(e.currentTarget.value)}
              >
                {otherVideoLibraries.length ? (
                  otherVideoLibraries.map((library) => (
                    <option key={library.id} value={library.id}>
                      {library.name}{library.exists ? "" : " (missing)"}
                    </option>
                  ))
                ) : (
                  <option value="">No other library</option>
                )}
              </select>
            </label>
            <button
              type="button"
              disabled={busy || !activeVideoLibrary || !videoLibraryTransferTargetId}
              onClick={() => transferVideoLibraryMetadata("copy", true, false)}
            >
              Copy items
            </button>
            <button
              type="button"
              disabled={busy || !activeVideoLibrary || !videoLibraryTransferTargetId}
              onClick={() => transferVideoLibraryMetadata("move", true, false)}
            >
              Move items
            </button>
            <button
              type="button"
              disabled={busy || !activeVideoLibrary || !videoLibraryTransferTargetId}
              onClick={() => transferVideoLibraryMetadata("move", false, true)}
            >
              Move subscriptions
            </button>
          </div>
          <div style={{ color: "#4b5563", fontSize: 12 }}>
            Export/import and copy/move operate on VoxVulgi metadata. Media files stay in place.
          </div>
          </details>
        </details>
      ) : null}

      {showYoutubePresetPanel ? (
        <details className="archiver-presets">
        <summary>Download presets</summary>
        <div className="archiver-presets-body">
        <h2>Download presets + templates</h2>
        <div style={{ color: "#4b5563", marginBottom: 8 }}>
          Define reusable output folder/file templates and quality/subtitle preferences.
          Supported variables: <code>{"{provider}"}</code>, <code>{"{channel}"}</code>,{" "}
          <code>{"{playlist}"}</code>, <code>{"{upload_date}"}</code>, <code>{"{title}"}</code>,{" "}
          <code>{"{id}"}</code>.
        </div>
        <div className="row">
          <label style={{ display: "flex", alignItems: "center", gap: 8, flex: 1 }}>
            <span>Title</span>
            <input
              value={presetTitle}
              disabled={busy}
              onChange={(e) => setPresetTitle(e.currentTarget.value)}
              placeholder="Preset name"
              style={{ width: "100%" }}
            />
          </label>
          <label style={{ display: "flex", alignItems: "center", gap: 8, flex: 1 }}>
            <span>Path template</span>
            <input
              value={presetPathTemplate}
              disabled={busy}
              onChange={(e) => setPresetPathTemplate(e.currentTarget.value)}
              placeholder="{channel}"
              style={{ width: "100%" }}
            />
          </label>
          <label style={{ display: "flex", alignItems: "center", gap: 8, flex: 1 }}>
            <span>Filename template</span>
            <input
              value={presetFilenameTemplate}
              disabled={busy}
              onChange={(e) => setPresetFilenameTemplate(e.currentTarget.value)}
              placeholder="{title}_{id}"
              style={{ width: "100%" }}
            />
          </label>
        </div>
        <p>Best available video and original audio · MKV · Original-language and English subtitles when available.</p>
        <p className="muted">
          Download speed, retries, throttling, and request pacing are owned by Options → Video Archiver.
          Changing a preset here preserves those Options-managed runtime values.
        </p>
        <p className="muted">
          Archived videos have no resolution cap. Authored captions are preferred; automatic captions and
          source-provided English translations are used when needed. Missing captions are reported.
          Path and filename templates decide the folders and names created for this preset.
        </p>
        <div className="row">
          <button type="button" disabled={busy} onClick={savePreset}>
            {presetEditId ? "Update preset" : "Save preset"}
          </button>
          <button type="button" disabled={busy} onClick={resetPresetEditor}>
            Clear editor
          </button>
          <button type="button" disabled={busy} onClick={exportPresetsJson}>
            Export presets
          </button>
          <button type="button" disabled={busy} onClick={importPresetsJson}>
            Import presets
          </button>
        </div>
        <div style={{ color: "#4b5563", marginTop: 8 }}>
          Default preset:{" "}
          {downloadPresets?.presets.find((preset) => preset.id === downloadPresets.default_preset_id)?.title ??
            "-"}
        </div>
        <div className="table-wrap">
          <table>
            <thead>
              <tr>
                <th>Title</th>
                <th>Path template</th>
                <th>Filename template</th>
                <th>Default</th>
                <th>Actions</th>
              </tr>
            </thead>
            <tbody>
              {(downloadPresets?.presets ?? []).length ? (
                (downloadPresets?.presets ?? []).map((preset) => (
                  <tr key={preset.id}>
                    <td>{preset.title}</td>
                    <td>{preset.path_template}</td>
                    <td>{preset.filename_template}</td>
                    <td>{downloadPresets?.default_preset_id === preset.id ? "yes" : "no"}</td>
                    <td>
                      <div className="row" style={{ marginTop: 0 }}>
                        <button type="button" disabled={busy} onClick={() => editPreset(preset)}>
                          Edit
                        </button>
                        <button type="button" disabled={busy} onClick={() => setDefaultPreset(preset.id)}>
                          Set default
                        </button>
                        <button type="button" disabled={busy} onClick={() => deletePreset(preset.id)}>
                          Archive
                        </button>
                      </div>
                    </td>
                  </tr>
                ))
              ) : (
                <tr>
                  <td colSpan={5}>No presets yet.</td>
                </tr>
              )}
            </tbody>
          </table>
        </div>
        </div>
        <div style={{ color: "#4b5563", marginTop: 6 }}>
          The selector controls source stream quality. Every new video is finalized as MKV;
          saved legacy presets cannot change the output container.
        </div>
        </details>
      ) : null}

      {showYoutubeRecurringPanel && (mode === "video_ingest" || advancedMode) ? (
        <details>
        <summary>Organize subscription groups</summary>
        <div style={{ color: "#4b5563", marginBottom: 8 }}>
          Groups are optional <strong>labels</strong> for organizing your subscriptions — like
          folders you can drop channels/playlists into. A subscription can be in several groups at
          once, and grouping never moves or copies anything: every subscription still lives in the
          one list below. Use a group to <strong>bulk-update or filter just that set</strong> (e.g.
          update only the channels in one group instead of all 255).
          <br />
          <strong>How to use:</strong> type a name and <em>Save group</em> &rarr; open a
          subscription's editor and tick the group(s) it belongs to &rarr; pick a group in
          <em> Filter subscriptions</em> to view/queue only that set. Deleting a group removes the
          label only &mdash; never the subscriptions.
        </div>
        <div className="row">
          <label style={{ display: "flex", alignItems: "center", gap: 8, flex: 1 }}>
            <span>Group name</span>
            <input
              value={groupName}
              disabled={busy}
              onChange={(e) => setGroupName(e.currentTarget.value)}
              placeholder="My group"
              style={{ width: "100%" }}
            />
          </label>
        </div>
        <div className="row">
          <button type="button" disabled={busy} onClick={saveGroup}>
            {groupEditId ? "Update group" : "Save group"}
          </button>
          <button type="button" disabled={busy} onClick={resetGroupEditor}>
            Clear editor
          </button>
          <button type="button" disabled={busy} onClick={clearSubscriptionGroupMemberships}>
            Unlink all subscriptions from groups
          </button>
          <label style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <span>Filter subscriptions</span>
            <select
              value={subscriptionGroupFilterId}
              disabled={busy}
              onChange={(e) => setSubscriptionGroupFilterId(e.currentTarget.value)}
            >
              <option value="">All groups</option>
              {subscriptionGroups.map((group) => (
                <option key={group.id} value={group.id}>
                  {group.name}
                </option>
              ))}
            </select>
          </label>
        </div>
        <div className="table-wrap">
          <table>
            <thead>
              <tr>
                <th>Name</th>
                <th>Actions</th>
              </tr>
            </thead>
            <tbody>
              {subscriptionGroups.length ? (
                subscriptionGroups.map((group) => (
                  <tr key={group.id}>
                    <td>{group.name}</td>
                    <td>
                      <div className="row" style={{ marginTop: 0 }}>
                        <button type="button" disabled={busy} onClick={() => editGroup(group)}>
                          Edit
                        </button>
                        <button type="button" disabled={busy} onClick={() => deleteGroup(group.id)}>
                          Delete
                        </button>
                        <button
                          type="button"
                          disabled={busy}
                          onClick={() => setSubscriptionGroupFilterId(group.id)}
                        >
                          Filter
                        </button>
                      </div>
                    </td>
                  </tr>
                ))
              ) : (
                <tr>
                  <td colSpan={2}>No groups yet.</td>
                </tr>
              )}
            </tbody>
          </table>
        </div>
        </details>
      ) : null}

      </details> : null}
    </section>
  );
}
