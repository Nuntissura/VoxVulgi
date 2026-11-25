import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { join } from "node:path";
import test from "node:test";
import assert from "node:assert/strict";

const root = fileURLToPath(new URL("..", import.meta.url));

function readRepoFile(...parts: string[]): string {
  return readFileSync(join(root, ...parts), "utf8");
}

test("Video Archiver visible list reads run off the Tauri command lane", () => {
  // WP-0354: these commands are the SurrealDB desktop's; store reads leave the command lane
  // through `query_store`, which runs them on the blocking pool.
  const tauriSource = readRepoFile("src-tauri", "src", "surreal_desktop_mode.rs");

  assert.match(
    tauriSource,
    /async fn query_store<[\s\S]{0,400}tauri::async_runtime::spawn_blocking\(move \|\| query\(&store\)\)/,
    "query_store must move database work onto the blocking pool",
  );
  for (const command of [
    "youtube_subscriptions_list",
    "youtube_subscription_groups_list",
    "video_libraries_list",
  ]) {
    assert.match(
      tauriSource,
      new RegExp(`async fn ${command}\\(`),
      `${command} must be async so visible UI refreshes do not block the Tauri command lane`,
    );
    assert.match(
      tauriSource,
      new RegExp(`async fn ${command}\\([\\s\\S]{0,900}query_store\\(`),
      `${command} must read the store through query_store`,
    );
  }
});

test("Video Archiver base refresh does not wait for archive counts", () => {
  const librarySource = readRepoFile("src", "pages", "LibraryPage.tsx");
  const refreshStart = librarySource.indexOf("const refresh = useCallback");
  // WP-0354: `loadMoreItems` left LibraryPage in the WP-0340 rework (paging is usePagedRows), so
  // the refresh callback now ends where it is published through `refreshRef`.
  const refreshEnd = librarySource.indexOf("refreshRef.current = refresh;", refreshStart);
  assert.notEqual(refreshStart, -1, "LibraryPage refresh callback must exist");
  assert.notEqual(refreshEnd, -1, "LibraryPage refresh callback must be published through refreshRef");
  const refreshBlock = librarySource.slice(refreshStart, refreshEnd);
  assert.match(refreshBlock, /await Promise\.all\(\[[\s\S]*?invoke<YoutubeSubscriptionRow\[\]>\("youtube_subscriptions_list"\)/);

  // WP-0354: the WP-0340 rework replaced `refreshArchiveStats` and its 15 s
  // `ARCHIVE_STATS_DEFER_MS` timer by the single-flight subscription summary projection. The
  // archive counts are still read outside the base refresh: in `refreshSubscriptionSummary`, only
  // while the subscriptions lane is shown and one flight at a time. That read is no longer
  // delayed: an effect starts it when the lane opens, and the 5 s polling loop below repeats it.
  const summaryStart = librarySource.indexOf("const refreshSubscriptionSummary = useCallback");
  const summaryEnd = librarySource.indexOf("const refreshSubscriptionActivity = useCallback", summaryStart);
  assert.notEqual(summaryStart, -1, "archive stats should have a separate refresh");
  assert.notEqual(summaryEnd, -1, "subscription summary refresh must precede the activity refresh");
  assert.ok(summaryEnd < refreshStart, "subscription summary refresh is a callback of its own, not part of the base refresh");
  const summaryBlock = librarySource.slice(summaryStart, summaryEnd);
  assert.match(summaryBlock, /if \(!recurringViewRef\.current\) return;/, "archive stats are read only while the subscriptions lane is shown");
  assert.match(
    summaryBlock,
    /if \(subscriptionSummaryFlight\.current\) return subscriptionSummaryFlight\.current;/,
    "archive stats reads must not stack: one flight at a time",
  );
  assert.match(summaryBlock, /invoke<Record<string, number>>\("youtube_subscriptions_archive_stats"\)/);
  assert.match(
    librarySource,
    /usePollingLoop\(async \(\) => \{\s*await Promise\.all\(\[refreshSubscriptionSummary\(\), refreshActiveRefreshIds\(\),[\s\S]{0,260}intervalMs: ACTIVE_REFRESH_IDS_DEFER_MS, initialDelayMs: ACTIVE_REFRESH_IDS_DEFER_MS \}\);/,
    "archive stats and active refresh ids are repeated by the polling loop, not by the base refresh",
  );
  assert.match(
    librarySource,
    /const\s+ACTIVE_REFRESH_IDS_DEFER_MS\s*=\s*5_000;/,
    "active refresh id status should be delayed out of the cold startup read burst",
  );
  assert.doesNotMatch(
    refreshBlock,
    /youtube_subscriptions_archive_stats/,
    "base refresh must not await archive stats",
  );
  assert.doesNotMatch(
    refreshBlock,
    /youtube_subscriptions_active_refresh_ids/,
    "base refresh must not await active refresh ids",
  );
  assert.match(
    librarySource,
    /const\s+refreshActiveRefreshIds\s*=\s*useCallback/,
    "active refresh ids should have a separate deferred refresh",
  );
});
