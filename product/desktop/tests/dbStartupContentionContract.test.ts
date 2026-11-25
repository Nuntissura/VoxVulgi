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
  const loadMoreStart = librarySource.indexOf("const loadMoreItems = useCallback", refreshStart);
  assert.notEqual(refreshStart, -1, "LibraryPage refresh callback must exist");
  assert.notEqual(loadMoreStart, -1, "LibraryPage loadMore callback must follow refresh");
  const refreshBlock = librarySource.slice(refreshStart, loadMoreStart);

  assert.match(
    librarySource,
    /const\s+ARCHIVE_STATS_DEFER_MS\s*=\s*15_000;/,
    "archive stats should be delayed long enough that Video Archiver can paint first",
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
    /const\s+refreshArchiveStats\s*=\s*useCallback/,
    "archive stats should have a separate deferred refresh",
  );
  assert.match(
    librarySource,
    /const\s+refreshActiveRefreshIds\s*=\s*useCallback/,
    "active refresh ids should have a separate deferred refresh",
  );
});
