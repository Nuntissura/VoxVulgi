import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { join } from "node:path";
import test from "node:test";
import assert from "node:assert/strict";
import { readDesktopBackendSource, readEngineSource } from "./support/desktopBackendSource.ts";

const root = fileURLToPath(new URL("..", import.meta.url));

function readRepoFile(...parts: string[]): string {
  return readFileSync(join(root, ...parts), "utf8");
}

test("Jobs exposes a backend-filtered canonical source selector", () => {
  const page = readRepoFile("src", "pages", "JobsPage.tsx");
  const bridge = readDesktopBackendSource();
  const engine = readEngineSource();

  for (const track of [
    "youtube_single",
    "youtube_recurring",
    "instagram_single",
    "instagram_recurring",
    "tiktok_single",
    "tiktok_recurring",
    "other_video",
    "image_archive",
    "localization",
  ]) {
    assert.match(page, new RegExp(`"${track}"`));
  }
  assert.match(page, /data-testid="jobs-track-filter"/);
  assert.match(page, /setSelectedTrack\(event\.currentTarget\.value as DisplayJobTrack \| "all"\)/);
  assert.match(page, /invoke<JobsOverviewSnapshot>\("jobs_overview",\s*\{\s*view:\s*primaryView,\s*track:\s*selectedTrack/s);
  // WP-0354 L3: the command gained its timer and the caller's request and span identity, so the
  // store call sits further from the signature; it is still inside the same command.
  const overviewStart = bridge.indexOf("async fn jobs_overview(");
  const overview = bridge.slice(overviewStart, bridge.indexOf("#[tauri::command]", overviewStart));
  assert.ok(overviewStart >= 0 && overview.length < 900, "jobs_overview command must remain locatable and small");
  assert.match(overview, /store\.desktop_jobs_overview\(view\.as_deref\(\), track\.as_deref\(\)\)/);
  assert.match(engine, /selected_counts:\s*JobsOverviewCounts/);
});

test("single-video queue and Jobs progress use bounded element-level projections", () => {
  const library = readRepoFile("src", "pages", "LibraryPage.tsx");
  const jobs = readRepoFile("src", "pages", "JobsPage.tsx");
  const engine = readEngineSource();

  assert.match(library, /invoke<JobsTrackActivityPage>\("jobs_track_activity"/);
  assert.match(library, /youtube-single-live-job-/);
  assert.match(library, /const\s+singleActivityPageSize\s*=\s*100;/);
  assert.match(library, /"jobs_track_activity",\s*\{\s*track:\s*"youtube_single",\s*limit:\s*singleActivityPageSize,\s*offset:\s*youtubeSingleActivityOffset,/);
  assert.match(library, /usePollingLoop\(\s*refreshYoutubeSingleActivity,\s*\{\s*enabled: \(singlesVisible \|\| singleActivityVisible\) && !busy,\s*intervalMs: 5_000,/);
  assert.match(library, /const singlesVisible = visible && showVideoIngest && videoArchiverTab === "youtube_single" && !videoActivityOpen;/);
  assert.match(library, /const singleActivityVisible = visible && showVideoIngest && videoActivityOpen && videoActivityScope === "video_singles";/);
  assert.match(jobs, /invoke<JobRow\[]>\("jobs_progress_many"/);
  assert.match(jobs, /ACTIVE_JOB_PROGRESS_POLL_INTERVAL_MS\s*=\s*750/);
  assert.match(engine, /--progress-template/);
  assert.match(engine, /VV_PROGRESS:/);
});

test("canonical duplicate and missing-media repair remains explicit and data-safe", () => {
  const libraryPage = readRepoFile("src", "pages", "LibraryPage.tsx");
  const libraryEngine = readEngineSource();
  const schema = readEngineSource();

  // WP-0354: the source identity is a SurrealDB record (no SQLite table definition exists).
  assert.match(schema, /type::record\('media_source_identity'/);
  assert.match(libraryPage, /library_download_preflight/);
  assert.match(libraryPage, /Relocate/);
  assert.match(libraryPage, /Approve redownload/);
  assert.match(libraryPage, /Replacement link for the same video/);
  assert.match(libraryPage, /No media file was deleted/);
  assert.match(libraryEngine, /storage_unreachable/);
  assert.match(libraryEngine, /MEDIA_PATH_OBSERVATION_TIMEOUT/);
  // WP-0354: the approved repair updates the existing library record in place on SurrealDB.
  assert.match(libraryEngine, /UPDATE \$repair_item SET source_type=\$item\.source_type/);
});

test("subscription-only disk projections do not run on Single Videos", () => {
  const library = readRepoFile("src", "pages", "LibraryPage.tsx");

  assert.match(
    library,
    /const wantsSubscriptions = wantsVideo && videoArchiverTab === "youtube_recurring"/,
  );
  assert.match(
    library,
    /recurringViewRef\.current = visible && showVideoIngest && \(\(!videoActivityOpen && videoArchiverTab === "youtube_recurring"\) \|\| subscriptionActivityVisible\);/,
  );
  assert.match(
    library,
    /const refreshSubscriptionSummary = useCallback\(async \(\) => \{\s*if \(!recurringViewRef\.current\) return;/,
  );
});
