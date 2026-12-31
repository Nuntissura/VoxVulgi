import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { readEngineSource } from "./support/desktopBackendSource.ts";

const jobs = readFileSync(new URL("../src/pages/JobsPage.tsx", import.meta.url), "utf8");
const library = readFileSync(new URL("../src/pages/LibraryPage.tsx", import.meta.url), "utf8");
const options = readFileSync(new URL("../src/pages/OptionsPage.tsx", import.meta.url), "utf8");
const engineLibrary = readEngineSource();

test("WP-0298 touched Jobs polls preserve verified projections on errors and invalidate on exit", () => {
  assert.match(jobs, /jobsProjectionGenerationRef\.current\.lookups \+= 1/);
  assert.match(jobs, /jobsProjectionGenerationRef\.current\.download \+= 1/);
  assert.match(jobs, /jobsProjectionGenerationRef\.current\.active \+= 1/);
  assert.match(jobs, /youtube_subscriptions_list"\)\.catch\(\(\) => null\)/);
  assert.match(jobs, /subscription_download_activity"[\s\S]*?\.catch\(\(\) => null\)/);
  assert.match(jobs, /youtube_subscriptions_active_refresh_ids"\)\.catch\(\(\) => null\)/);
  assert.match(jobs, /showing the last confirmed state/);
  assert.doesNotMatch(jobs, /subscription_download_activity"[\s\S]{0,180}\.catch\(\(\) => \[\]/);
});

test("WP-0298 touched Library polls never project a failed response as empty", () => {
  for (const key of ["archive", "activity", "download", "active", "loadMore", "preflight", "youtubeSingleActivity"]) {
    assert.match(library, new RegExp(`projectionGenerationRef\\.current\\.${key} \\+= 1`));
  }
  assert.match(library, /youtube_subscriptions_archive_stats"[\s\S]*?\.catch\(\(\) => null\)/);
  assert.match(library, /youtube_subscriptions_activity"[\s\S]*?\.catch\(\(\) => null\)/);
  assert.match(library, /subscription_download_activity"[\s\S]*?\.catch\(\(\) => null\)/);
  assert.match(library, /youtube_subscriptions_active_refresh_ids"[\s\S]*?\.catch\(\(\) => null\)/);
  assert.match(library, /state === "error"\)\s*\? "Some activity or archive data is unavailable"/);
});

test("YouTube single activity and nested history reject stale mode and query generations", () => {
  const start = library.indexOf("const refreshYoutubeSingleActivity = useCallback");
  const end = library.indexOf("const refresh = useCallback", start);
  assert.ok(start >= 0 && end > start, "missing single-activity callback");
  const body = library.slice(start, end);
  assert.match(body, /const generation = \+\+projectionGenerationRef\.current\.youtubeSingleActivity/);
  assert.match(body, /queryKey !== youtubeSingleActivityQueryKeyRef\.current/);
  const firstCommit = body.indexOf("setYoutubeSingleActivityPage");
  const nestedCommit = body.indexOf("setYoutubeSingleHistoryPage(history)");
  assert.ok(firstCommit > body.indexOf("generation !== projectionGenerationRef.current.youtubeSingleActivity"));
  assert.ok(nestedCommit > firstCommit);
  assert.ok(
    body.lastIndexOf("generation !== projectionGenerationRef.current.youtubeSingleActivity", nestedCommit) > firstCommit,
    "nested history commit needs a second post-await generation guard",
  );
  assert.match(library, /projectionGenerationRef\.current\.youtubeSingleActivity \+= 1/);
});

test("Library load-more guards every success, error, and finally commit against supersession", () => {
  // WP-0354: LibraryPage's `loadMoreItems` callback was replaced in the WP-0340 rework by the
  // shared pager lib/usePagedRows.ts (`collectionRows`). The same three guarantees live there: a
  // page read that was superseded (query key changed or the collection was refreshed) commits
  // neither rows nor an error, and it cannot end the loading state of the read that replaced it.
  const pager = readFileSync(new URL("../src/lib/usePagedRows.ts", import.meta.url), "utf8");
  const start = pager.indexOf("const pump = useCallback(");
  const end = pager.indexOf("pumpRef.current = pump;", start);
  assert.ok(start >= 0 && end > start, "missing usePagedRows page pump");
  const body = pager.slice(start, end);
  assert.match(library, /const collectionRows = usePagedRows<LibraryItem>\(\{ queryKey: collectionKey,/);
  assert.ok(
    pager.indexOf("config.current = { key, enabled, size, retainPreviousOnQueryChange, loadPage };") >= 0
      && pager.indexOf("config.current = { key, enabled, size, retainPreviousOnQueryChange, loadPage };") < start,
    "render must synchronously publish the current query identity before passive effects",
  );
  const superseded = "if (state.current !== current || config.current.key !== current.key) return;";
  const successAt = body.indexOf(".then((result) => {");
  const errorAt = body.indexOf(".catch((error: unknown) => {");
  const finallyAt = body.indexOf(".finally(() => {");
  assert.ok(successAt >= 0 && errorAt > successAt && finallyAt > errorAt, "page read must have success, error and finally handlers");
  // Success: the supersession guard is the first statement, ahead of every commit.
  assert.match(
    body.slice(successAt, errorAt),
    /^\.then\(\(result\) => \{\s*if \(state\.current !== current \|\| config\.current\.key !== current\.key\) return;/,
    "success handler must start with the supersession guard",
  );
  for (const commit of ["current.total = result.total;", "current.pages.set(page, result.items);"]) {
    const commitAt = body.indexOf(commit);
    assert.ok(commitAt > successAt && commitAt < errorAt, `missing ${commit}`);
    assert.ok(body.lastIndexOf(superseded, commitAt) > successAt, `${commit} must follow a supersession guard`);
  }
  // Error: a superseded read records no failure.
  assert.match(
    body.slice(errorAt, finallyAt),
    /^\.catch\(\(error: unknown\) => \{\s*if \(state\.current !== current \|\| config\.current\.key !== current\.key\) return;\s*current\.failed\.add\(page\);\s*current\.error = String\(error\);\s*\}\)$/,
  );
  // Finally: one read at a time. The pump refuses to start while a read is in the air, so the
  // read that ends is always the one that set `flight`, and the pump then continues for the
  // current query.
  assert.match(body, /if \(!mounted\.current \|\| !options\.enabled \|\| current\.key !== options\.key \|\| flight\.current\) return;/);
  assert.match(body.slice(finallyAt), /^\.finally\(\(\) => \{\s*flight\.current = null;\s*notify\(\);\s*pumpRef\.current\(\);\s*\}\);/);
  // Only the current query's rows, total and error are exposed to the page.
  assert.match(pager, /const matches = current\.key === key;/);
  assert.match(pager, /total: matches \? current\.total : 0,/);
  assert.match(pager, /error: matches \? current\.error : null,/);
  assert.match(pager, /const loadedItems = useMemo\(\(\) => state\.current\.key === key\s*\?/);
  assert.match(
    library,
    /useEffect\(\(\) => \{ setItems\(collectionRows\.loadedItems\); setMediaLibraryFilteredTotal\(collectionRows\.total\); \}, \[collectionRows\.loadedItems, collectionRows\.total\]\);/,
  );
});

test("single-video backfill guards render-before-effect races and every post-await commit", () => {
  const start = library.indexOf("const backfill = youtubeSingleHistoryPage?.backfill");
  const end = library.indexOf("\n  }, [", start);
  assert.ok(start >= 0 && end > start, "missing single-video backfill effect");
  const body = library.slice(start, end);
  assert.ok(
    library.indexOf("youtubeSingleBackfillQueryKeyRef.current = youtubeSingleBackfillQueryKey") < start,
    "render must synchronously publish the current backfill query identity",
  );
  assert.match(body, /projectionGenerationRef\.current\.youtubeSingleBackfill/);
  assert.match(body, /isProjectionRequestCurrent\([\s\S]*?youtubeSingleBackfillQueryKeyRef\.current/);
  assert.match(body, /if \(canceled \|\| isSuperseded\(\)\) return;[\s\S]*?setYoutubeSingleHistoryPage\(page\)/);
  assert.match(body, /if \(!canceled && !isSuperseded\(\)\) \{[\s\S]*?setYoutubeLineageBackfillError\(message\)/);
  assert.match(body, /finally \{\s*if \(!canceled && !isSuperseded\(\)\) setYoutubeLineageBackfillBusy\(false\)/);
});

test("media path rewrites invalidate both prior and replacement observations", () => {
  // WP-0354: the SQLite functions named here before (relocate_canonical_media,
  // resync_local_fallback_downloads, transfer_item_metadata_between_roots,
  // import_downloaded_file_with_lineage) are SurrealDB store methods now. The in-process half is
  // still `invalidate_media_path_observation_rewrite_memory` (old path, and the new path unless
  // it differs only by letter case); the stored half is written in the same transaction as the
  // path rewrite.
  assert.match(
    engineLibrary,
    /fn invalidate_media_path_observation_rewrite_memory\(old_path: &str, new_path: &str\) \{\s*invalidate_media_path_observation_memory\(old_path\);\s*if !old_path\.eq_ignore_ascii_case\(new_path\) \{\s*invalidate_media_path_observation_memory\(new_path\);/,
  );
  const methodBody = (name: string, nextMarker: string) => {
    const start = engineLibrary.indexOf(`pub fn ${name}(`);
    const end = engineLibrary.indexOf(nextMarker, start + 1);
    assert.ok(start >= 0 && end > start, `missing ${name}`);
    return engineLibrary.slice(start, end);
  };

  // Relocation: stored invalidation of the previous path and of the new one, then memory.
  const relocate = methodBody("desktop_relocate_canonical_media", "pub fn desktop_replace_canonical_source_url(");
  assert.match(relocate, /self\.query\(RELOCATE_MEDIA, json!\(\{[\s\S]{0,400}"invalidate_new_path": !previous_path\.eq_ignore_ascii_case\(&canonical_text\),/);
  assert.match(relocate, /library::invalidate_media_path_observation_rewrite_memory\(&previous_path, &canonical_text\);/, "relocation must invalidate both paths");
  assert.match(
    engineLibrary,
    /LET \$old_observations = SELECT VALUE id FROM media_availability_observation WHERE path = \$previous;\s*LET \$new_observations = SELECT VALUE id FROM media_availability_observation WHERE path = \$new_path;\s*UPDATE \$old_observations SET invalidated_at_ms = \$now, next_refresh_at_ms = 0 RETURN NONE;[\s\S]{0,500}IF \$invalidate_new_path \{\s*UPDATE \$new_observations SET invalidated_at_ms = \$now, next_refresh_at_ms = 0 RETURN NONE;/,
  );

  // Fallback resync and root transfer: both record the rewrite in the chunk's observation list,
  // which the chunk transaction invalidates in the store and `lt_apply` then drops from memory.
  assert.match(
    engineLibrary,
    /fn rewrite\(&mut self, old: &str, new: &str\) \{\s*self\.add\(old\);\s*if !old\.eq_ignore_ascii_case\(new\) \{\s*self\.add\(new\);/,
  );
  const resync = methodBody("desktop_resync_local_fallback_downloads", "fn lt_apply(");
  assert.match(
    resync,
    /obs\.rewrite\(media_path, &target_str\);[\s\S]{0,1200}let mut chunk = Chunk \{ ops: vec!\[op\], obs: obs\.paths, \.\.Chunk::default\(\) \};[\s\S]{0,120}self\.lt_apply\(None, &chunk, now_ms\(\)\)/,
    "fallback resync must invalidate both paths",
  );
  assert.match(
    engineLibrary,
    /\/\/ SQLite invalidated both paths whether or not its UPDATE matched a row\.\s*builder\.obs\.rewrite\(&listed\.media_path, &target_path\);/,
    "root transfer must invalidate both paths",
  );
  assert.match(engineLibrary, /LET \$obs_paths = \$obs\.map\(\|\$p\| string::slice\(\$p, 1\)\);[\s\S]{0,2600}FOR \$p IN \$obs_paths \{/);
  assert.match(
    engineLibrary,
    /fn lt_apply\([\s\S]{0,1200}if outcome\.applied \{\s*invalidate_memory\(chunk\);\s*\}/,
  );
  assert.match(
    engineLibrary,
    /fn invalidate_memory\(chunk: &Chunk\) \{\s*for path in &chunk\.obs \{\s*library::invalidate_media_path_observation_rewrite_memory\(path, path\);/,
  );

  // Media cleanup moves: every (old, new) pair, stored and in memory.
  assert.match(
    engineLibrary,
    /fn media_cleanup_observations\(pairs: &\[\(String, String\)\]\)[\s\S]{0,300}let mut targets = vec!\[old\];\s*if !old\.eq_ignore_ascii_case\(new\) \{\s*targets\.push\(new\);/,
  );
  assert.match(
    engineLibrary,
    /fn media_cleanup_forget_observations\(pairs: &\[\(String, String\)\]\) \{\s*for \(old, new\) in pairs \{\s*library::invalidate_media_path_observation_rewrite_memory\(old, new\);/,
  );

  // Download publication (was import_downloaded_file_with_lineage): the repair and the authorized
  // replacement both move an existing record to the new file and invalidate the stored
  // observations of the old and the new path in that same transaction.
  const publishedInvalidations = engineLibrary.match(
    /LET \$old_path = \$(?:repair_item|replacement)\.media_path;[\s\S]{0,1500}?UPDATE media_availability_observation SET invalidated_at_ms=\$now\s*WHERE path IN \[\$old_path, \$item\.media_path\] RETURN NONE;/g,
  ) ?? [];
  assert.equal(publishedInvalidations.length, 2, "download repair and replacement must both invalidate the old and the new path");

  // WP-0354: the two SQLite store tests named here before (relocate/root transfer, fallback
  // resync) were deleted with library_sqlite.rs; the rewrite primitive keeps its own unit test.
  assert.match(engineLibrary, /fn media_probe_rewrite_invalidation_covers_the_old_and_the_new_path_once_each\(\)/);

  // WP-0354: the SQLite import also dropped the in-process observation of both paths after its
  // commit (`invalidate_media_path_observation_rewrite_memory(&previous_path, &item.media_path)`,
  // the WP-0320 MT-2 fresh-probe rule). The SurrealDB download publication reads the old path of
  // a repair or authorized replacement before FINISH replaces it and drops the cached
  // observation of the old and the new path after it, so a 30-second preflight result does not
  // survive a finished download, repair or redownload.
  const publication = readFileSync(new URL("../../engine/src/surreal_trial_work_store.rs", import.meta.url), "utf8");
  assert.match(
    publication,
    /self\.query\(&with_text\(FINISH\), guard_finish\(prepared\.clone\(\)\)\)\?;[\s\S]{0,500}crate::library::invalidate_media_path_observation_memory\(new_path\);[\s\S]{0,260}crate::library::invalidate_media_path_observation_rewrite_memory\(old_path, new_path\);/,
    "download publication must also drop the in-process observations of the old and the new path",
  );
  assert.match(publication, /const PUBLICATION_PREVIOUS_PATHS: &str = r#"[\s\S]{0,400}type::record\('library_item', \$replacement_id\)\.media_path[\s\S]{0,200}type::record\('library_item', \$repair_id\)\.media_path/);
});

test("slow storage is preserved as a distinct operator-visible outcome", () => {
  assert.match(options, /slow_jobs: number/);
  assert.match(options, /slow_jobs: 0/);
  assert.match(options, /storage probe was slow/);
  // WP-0354: the preflight outcome table of surreal_desktop_downloads.rs.
  assert.match(engineLibrary, /MediaPathObservation::Slow => \("storage_slow", "slow"\)/);
  assert.match(engineLibrary, /"slow" => MediaPathObservation::Slow/);
  assert.match(library, /\| "storage_slow" \|/);
  assert.match(library, /row\.status === "storage_slow" \? "Storage slow"/);
  assert.match(library, /row\.status === "storage_slow" \? \([\s\S]*?bounded storage probe was too slow/);
  assert.doesNotMatch(library, /row\.status === "storage_slow"[\s\S]{0,100}"Invalid link"/);
});
