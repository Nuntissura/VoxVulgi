import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { join } from "node:path";
import test from "node:test";
import assert from "node:assert/strict";
import { SubscriptionMediaController, type SubscriptionMediaScope } from "../src/components/archiver/subscriptionMediaController";
import { readDesktopBackendSource, readEngineSource } from "./support/desktopBackendSource.ts";

const root = fileURLToPath(new URL("..", import.meta.url));

function readRepoFile(...parts: string[]): string {
  return readFileSync(join(root, ...parts), "utf8");
}

test("Video Archiver uses two primary lanes with contextual website choice and complete logical media lists", async () => {
  const source = readRepoFile("src", "pages", "LibraryPage.tsx");
  const lanes = readRepoFile("src", "components", "archiver", "ArchiverLaneTabs.tsx");
  const media = readRepoFile("src", "components", "archiver", "SubscriptionMedia.tsx");
  assert.match(source, /<ArchiverLaneTabs label="Video Archiver workflow"/);
  assert.match(lanes, />Singles<\/button>/);
  assert.match(lanes, />Subscriptions<\/button>/);
  assert.doesNotMatch(lanes, /Other websites/);
  assert.match(source, /<option value="website">Other websites<\/option>/);
  assert.match(source, /<details className="download-options"><summary>Download options<\/summary>[\s\S]*?aria-label="Single video source"/);
  assert.match(source, /<details className="archiver-presets">/);
  assert.match(source, /<summary>Download presets<\/summary>/);
  assert.match(source, /const renderedSubscriptions = displayedSubscriptions/);
  assert.doesNotMatch(source, /SUBSCRIPTION_LIST_RENDER_STEP|setSubscriptionListRenderLimit/);
  assert.match(media, /pageSize: 200/);
  assert.match(media, /<VirtualCollection totalCount=\{total\}/);
  assert.match(media, /onRangeChange=\{rows.ensureRange\}/);
  assert.doesNotMatch(media, /<LibraryResultNavigation|slice\(0, (pending|downloaded)VideoRenderLimit/);
  const controller = new SubscriptionMediaController();
  const scope: SubscriptionMediaScope = { subscriptionId: "canonical-source", query: "", view: "pending", offset: 1200, limit: 200 };
  controller.select(scope);
  const result = await controller.read(scope, {
    library: async () => { throw new Error("pending view cannot be a loaded-library projection"); },
    jobs: async (request) => {
      assert.equal(request.subscriptionId, "canonical-source");
      assert.equal(request.offset, 1200); assert.equal(request.limit, 200);
      return { jobs: [{ id: "deep-pending", target_title: "Video beyond the old cap", status: "queued", params_json: "{}" }], filtered_total: 5001 };
    },
  });
  assert.equal(result.kind, "ready");
  if (result.kind === "ready") assert.equal(result.page.total, 5001);
});

test("Jobs uses one canonical source filter, disclosed scheduler health, and bounded groups", () => {
  const source = readRepoFile("src", "pages", "JobsPage.tsx");
  const styles = readRepoFile("src", "App.css");

  assert.match(source, /<details className="jobs-scheduler-health">/);
  assert.match(source, /data-testid="jobs-track-filter"/);
  assert.doesNotMatch(source, /jobs-track-tab-\$\{track\}/);
  assert.match(source, /invoke<JobGroupPage>\("jobs_groups_page"/);
  assert.match(source, /totalCount=\{groupRows.total\}/);
  assert.match(source, /onRangeChange=\{onGroupRangeChange\}/);
  assert.match(source, /groupRows.ensureRange\(start, end\)/);
  assert.match(source, /<JobsGroupAttempts<JobRow>/);
  assert.doesNotMatch(source, /groupRenderLimit|groupPreviewRenderLimit|jobs.search.next|jobs.search.previous/);
  const members = readRepoFile("src", "components", "JobsGroupAttempts.tsx");
  assert.match(members, /totalCount=\{rows.total\}/);
  assert.match(members, /jobs_search_page/);
  assert.match(styles, /\.jobs-table-wrap[\s\S]*?max-height:/);
  assert.match(styles, /\.jobs-scheduler-health:not\(\[open\]\)/);
});

test("compact narrow shell preserves navigation, safe mode, and window-control ownership", () => {
  const source = readRepoFile("src", "App.tsx");
  const styles = readRepoFile("src", "App.css");
  const chromeStart = source.indexOf('<div className="topbar-chrome">');
  const chromeEnd = source.indexOf("</div>", source.indexOf('className="window-controls"', chromeStart));
  const chrome = source.slice(chromeStart, chromeEnd);

  assert.match(chrome, /className=\{`safe-mode-pill/);
  assert.match(chrome, /className="move-handle"/);
  assert.match(chrome, /className="window-controls"/);
  assert.match(source, /data-tauri-drag-region=""/);
  assert.match(source, /data-no-drag="true" data-tauri-drag-region="false"/);
  assert.match(styles, /@media \(max-width: 900px\)[\s\S]*?\.topbar-center \.module-navigation-group > button[\s\S]*?min-width: 0[\s\S]*?font-size: 0\.74rem/);
  assert.match(styles, /@media \(max-width: 900px\)[\s\S]*?\.content \{[\s\S]*?margin-top: 8px/);
});

test("subscription download activity aggregates only active drain batches", () => {
  const source = readEngineSource();

  // WP-0354: the SQLite statement (active_batches CTE) is gone; the SurrealDB statement keeps
  // the same scope: only batches with a queued or running download, then counts per batch and
  // status for the refresh jobs that own them.
  const statement = source.slice(source.indexOf("const YOUTUBE_DOWNLOAD_ACTIVITY"), source.indexOf("struct RefreshActivity"));
  assert.match(statement, /LET \$active = \(SELECT batch_id FROM job[\s\S]{0,160}status IN \['queued', 'running'\]/);
  assert.match(statement, /LET \$refreshers = SELECT vv_id, params_json FROM \$active\.map\(/);
  assert.match(statement, /batch_id IN \$refreshers\.vv_id AND type = 'download_direct_url' GROUP BY batch_id, status/);
  assert.match(source, /pub fn desktop_subscription_download_activity/);
});

test("batch retry and repair use bounded background receipts without globally blocking Jobs", () => {
  const tauri = readDesktopBackendSource();
  const source = readRepoFile("src", "pages", "JobsPage.tsx");
  const styles = readRepoFile("src", "App.css");

  assert.match(tauri, /struct JobsBatchOperationSnapshot/);
  assert.match(tauri, /const MAX_RECEIPTS: usize = 128/);
  assert.match(tauri, /const COMPLETED_RETENTION_MS: i64 = 60 \* 60 \* 1000/);
  assert.match(tauri, /jobs_batch_operation_start/);
  assert.match(tauri, /jobs_batch_operation_get/);
  assert.match(tauri, /jobs_batch_operation_started/);
  assert.match(tauri, /jobs_batch_operation_completed/);
  assert.match(tauri, /tauri::async_runtime::spawn\(async move/);
  assert.match(tauri, /tauri::async_runtime::spawn_blocking/);
  assert.match(
    tauri,
    /operation\.state == "running"[\s\S]*?operation\.mode == mode[\s\S]*?operation\.batch_query == batch_query/,
  );

  assert.match(source, /invoke<BatchOperationSnapshot>\("jobs_batch_operation_start"/);
  assert.match(source, /invoke<BatchOperationSnapshot>\("jobs_batch_operation_get"/);
  assert.match(source, /Running in the background — this page remains usable\./);
  assert.match(source, /aria-label="Batch operation status"/);
  assert.match(source, /batchOperationRunning\(canonicalBatchId\)/);
  const retryGroup = source.slice(
    source.indexOf("async function retryGroup"),
    source.indexOf("\n    setBusy(true);", source.indexOf("async function retryGroup")),
  );
  assert.match(retryGroup, /if \(groupBatchId && !group.isSingle\)/);
  assert.match(retryGroup, /runBatchOperation\("dry_run", groupBatchId\)/);
  assert.match(retryGroup, /runBatchOperation\("retry", groupBatchId\)/);
  assert.match(retryGroup, /return;\s*}\s*$/);
  assert.doesNotMatch(retryGroup, /setBusy\(true\)/);
  assert.match(styles, /\.jobs-batch-operations/);
});

test("Single videos renders before the full-library unclassified diagnostic count", () => {
  const engine = readEngineSource();
  const tauri = readDesktopBackendSource();
  const source = readRepoFile("src", "pages", "LibraryPage.tsx");

  // WP-0354: `library::count_youtube_single_unclassified` became the store method
  // `desktop_youtube_single_unclassified_total`; it stays a separate count, so the history page
  // itself still answers with `unclassified_total: None`.
  assert.match(engine, /pub fn desktop_youtube_single_unclassified_total\(&self\) -> Result<usize, String>/);
  assert.match(tauri, /query_store\(state, SurrealTrial::desktop_youtube_single_unclassified_total\)/);
  assert.match(
    engine,
    /YoutubeSingleHistoryPage \{[\s\S]*?unclassified_total: None,[\s\S]*?items,/,
  );
  assert.match(tauri, /async fn library_youtube_single_unclassified_total/);
  assert.match(
    tauri,
    /library_youtube_single_unclassified_total,[\s\S]*?library_download_lineage_backfill_step/,
  );
  assert.match(source, /invoke<number>\("library_youtube_single_unclassified_total"\)/);
  assert.match(source, /Checking older unclassified items in the background\./);
  assert.match(source, /youtubeSingleUnclassifiedTotal != null/);
});
