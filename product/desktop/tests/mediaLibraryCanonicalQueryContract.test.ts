import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import ts from "typescript";
import { readDesktopBackendSource, readEngineSource } from "./support/desktopBackendSource.ts";

const here = path.dirname(fileURLToPath(import.meta.url));
const desktopRoot = path.resolve(here, "..");
const repoRoot = path.resolve(desktopRoot, "..", "..");
const page = fs.readFileSync(path.join(desktopRoot, "src", "pages", "LibraryPage.tsx"), "utf8");
const tauri = readDesktopBackendSource();
const library = readEngineSource();

// WP-0354: the Media Library query is the SurrealDB library query of the engine. The SQLite
// query crate (product/library-query) is no longer linked into the desktop and is not read here.
const enginePath = (...parts: string[]) => path.join(repoRoot, "product", "engine", "src", ...parts);
const queryStore = fs.readFileSync(enginePath("surreal_desktop_library.rs"), "utf8");
const queryHydration = fs.readFileSync(enginePath("surreal_desktop_library", "hydration.rs"), "utf8");
const querySearch = fs.readFileSync(enginePath("surreal_desktop_library", "search.rs"), "utf8");
const collection = fs.readFileSync(path.join(desktopRoot, "src", "lib", "libraryCollection.ts"), "utf8");
const collectionAdapter = fs.readFileSync(path.join(desktopRoot, "src-tauri", "src", "library_query_rows.rs"), "utf8");

function actualPredicates(overrides: Record<string, unknown> = {}): unknown {
  const parsed = ts.createSourceFile("LibraryPage.tsx", page, ts.ScriptTarget.ES2022, true, ts.ScriptKind.TSX);
  let callback: ts.Expression | undefined;
  function visit(node: ts.Node) {
    if (ts.isVariableDeclaration(node) && ts.isIdentifier(node.name) && node.name.text === "canonicalLibraryPredicates" && node.initializer && ts.isCallExpression(node.initializer)) callback = node.initializer.arguments[0];
    ts.forEachChild(node, visit);
  }
  visit(parsed); assert.ok(callback);
  const context = {
    showMediaLibrary: true, showTiktokArchive: false, mode: "media_library",
    mediaLibraryFileStatus: "available", instagramGallerySearch: "",
    mediaLibrarySearch: " distant title ", mediaLibraryTypeFilter: "all", mediaLibrarySourceFilter: "youtube",
    settledCanonicalQuery: "distant title",
    mediaLibrarySingleVideoOnly: true, looseVideosOnly: false, mediaLibrarySortBy: "title", mediaLibrarySortDirection: "asc",
    instagramGalleryFavoritesOnly: false, mediaFavorites: new Set(["favorite-outside-page"]), instagramGalleryProfileFilter: "profile-id",
    mediaLibrarySubscriptionId: "library-subscription", mediaLibraryAvailability: "missing",
    mediaLibraryDateFrom: "2026-11-01", mediaLibraryDateThrough: "2026-11-10",
    mediaLibraryDateBoundary: (value: string, nextDay = false) => value === "2026-11-01" && !nextDay ? 1000 : value === "2026-11-10" && nextDay ? 2000 : null,
    ...overrides,
  };
  const javascript = ts.transpileModule(`return (${callback.getText(parsed)})();`, { compilerOptions: { target: ts.ScriptTarget.ES2022 } }).outputText;
  return new Function(...Object.keys(context), javascript)(...Object.values(context));
}

test("WP-0286 sends every Media Library predicate to the same full-set snapshot for hydration and selection", () => {
  assert.deepEqual(actualPredicates(), { fileStatus: "available", query: "distant title", mediaType: "all", source: "youtube", singleVideoOnly: true, looseVideosOnly: false, sortBy: "title", direction: "asc", favoriteItemIds: null, sourceSubscriptionId: "library-subscription", availability: "missing", dateFromMs: 1000, dateUntilMs: 2000 });
  assert.deepEqual(actualPredicates({ mediaLibraryTypeFilter: "favorites", looseVideosOnly: true }), { fileStatus: "available", query: "distant title", mediaType: "all", source: "youtube", singleVideoOnly: true, looseVideosOnly: true, sortBy: "title", direction: "asc", favoriteItemIds: ["favorite-outside-page"], sourceSubscriptionId: "library-subscription", availability: "missing", dateFromMs: 1000, dateUntilMs: 2000 });
  assert.match(page, /usesCanonicalLibrary \? canonicalLibraryPredicates/);
  assert.match(page, /libraryCollectionReader\(collectionPredicates, groupingEnabled, showMediaLibrary\)/);
  assert.match(page, /loadPage: collection.loadPage/);
  assert.match(page, /await collection.selectAll\(\)/);
  assert.match(collection, /"library_collection_snapshot", \{ options, includeGrouping, \.\.\.identity\("snapshot"\) \}/);
  assert.match(collection, /result.ids.slice\(offset, offset \+ Math.min\(1000, limit\)\)/);
  assert.match(page, /const filteredMediaItems = items;/);
  assert.doesNotMatch(page, /const filteredMediaItems = useMemo\(\(\) => \{[\s\S]*items\.filter/);
});

test("Instagram and TikTok gallery queries cover canonical sources and favorites before paging", () => {
  assert.deepEqual(actualPredicates({ showMediaLibrary: false, mode: "instagram_archive", instagramGallerySearch: " uploader ", settledCanonicalQuery: "uploader", instagramGalleryFavoritesOnly: true, looseVideosOnly: true }), { fileStatus: "available", query: "uploader", mediaType: "all", source: "instagram", singleVideoOnly: false, looseVideosOnly: false, sortBy: "title", direction: "asc", favoriteItemIds: ["favorite-outside-page"], sourceSubscriptionId: "profile-id" });
  assert.deepEqual(actualPredicates({ showMediaLibrary: false, showTiktokArchive: true, mode: "tiktok_archive", mediaLibraryFileStatus: "all", mediaLibraryTypeFilter: "video", looseVideosOnly: true }), { fileStatus: "all", query: "distant title", mediaType: "video", source: "tiktok", singleVideoOnly: false, looseVideosOnly: false, sortBy: "title", direction: "asc", favoriteItemIds: null, sourceSubscriptionId: null });
  assert.match(page, /label="Complete Instagram gallery"/);
  assert.match(page, /totalCount=\{collectionRows.total\} getItem=\{collectionRows.getItem\}/);
  assert.doesNotMatch(page, /instagramGalleryItems\.slice|<LibraryResultNavigation/);
});

test("WP-0286 host query adapter keeps filtered totals and identities in one canonical read and hydrates exact identities", () => {
  assert.match(library, /pub struct LibraryPage \{[\s\S]*pub filtered_total: usize/);
  // One read-only transaction pulls everything the predicates need; the total and the page
  // identities are both taken from that one evaluated set, never from two separate reads.
  assert.match(queryStore, /fn pull_statement\(&self, columns: Columns, tables: Tables\) -> \(String, Vec<&'static str>\) \{\s*let mut sql = String::from\("BEGIN READ ONLY;\\n"\);/);
  assert.match(queryStore, /\/\/ The pulls are the statements just before the final COMMIT\./);
  assert.match(
    queryStore,
    /pub fn desktop_query_library_items_with_paths\([\s\S]{0,260}let matched = self\.evaluate_library_query\(&scope, false, paths\)\?;\s*let filtered_total = matched\.len\(\);\s*let ids: Vec<String> = matched\.into_iter\(\)\.skip\(offset\)\.take\(limit\.clamp\(1, MAX_LIST_PAGE\)\)/,
  );
  assert.match(queryStore, /const MAX_LIST_PAGE: usize = 1_000;/);
  // Selection and the collection snapshot evaluate the same scope, so "select all" covers
  // exactly the set the page total counts.
  assert.match(queryStore, /pub fn desktop_library_selection_snapshot_with_paths\([\s\S]{0,260}self\.evaluate_library_query\(&scope, false, paths\)\?[\s\S]{0,120}filtered_total: item_ids\.len\(\), item_ids/);
  assert.match(queryStore, /pub fn desktop_library_collection_snapshot_with_paths\([\s\S]{0,300}self\.evaluate_library_query\(&scope, include_grouping, paths\)\?/);
  assert.match(queryStore, /LibraryCollectionSnapshot \{ filtered_total: item_ids\.len\(\), item_ids, grouping_items \}/);
  // Every predicate is evaluated by the store query, before paging.
  for (const predicate of ["DISPLAY_TITLE", "media_source_membership", "favorite_ids", "source_subscription_id", "loose_videos_only"]) {
    assert.ok((queryStore + querySearch).includes(predicate), predicate);
  }
  assert.match(tauri, /async fn library_query\(/);
  assert.match(tauri, /async fn library_selection_snapshot\(/);
  assert.match(tauri, /desktop_query_library_items_with_paths\(limit, offset, &options, Some\(&paths\)\)/);
  assert.match(tauri, /desktop_library_selection_snapshot_with_paths\(&options, Some\(&paths\)\)/);
  assert.match(tauri, /desktop_library_collection_snapshot_with_paths\(&options, include_grouping, Some\(&paths\)\)/);
  // Registered in the SurrealDB desktop's command handler.
  assert.match(tauri, /\n\s*self::library_query,/);
  assert.match(tauri, /self::library_query_rows, self::library_collection_snapshot, self::library_selection_snapshot,/);
  // Rows are hydrated for at most 1,000 exact identities in one request, in the caller's order,
  // and an identity that vanished since the snapshot is an error, not a silently shorter page.
  assert.match(queryHydration, /if ids\.len\(\) > 1_000 \{\s*return Err\("at most 1000 library IDs may be hydrated"\.into\(\)\);/);
  assert.match(queryHydration, /let results = self\.query\(&sql, json!\(\{"item_ids": ids\}\)\)\?;/);
  assert.match(queryHydration, /hydrated\.get\(id\)\.ok_or\("Library changed while loading; reload the collection"\)\?/);
  assert.match(collection, /throw new Error\("Library changed while loading\. Reload the collection\."\)/);
  // One library projection at a time, off the UI thread, each timed with its phases (L3).
  assert.match(collectionAdapter, /pub\(crate\) static LIBRARY_PROJECTION: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new\(1\);/);
  for (const command of ["library_query_rows", "library_collection_snapshot"]) {
    const start = tauri.indexOf(`async fn ${command}(`);
    assert.ok(start >= 0, `missing ${command}`);
    const body = tauri.slice(start, tauri.indexOf("#[tauri::command]", start));
    assert.match(body, new RegExp(`InvokeTimer::start_with_context\\(\\s*paths\\.inner\\(\\)\\.clone\\(\\), "${command}", request_id, span_id,?\\s*\\)`));
    assert.match(body, /measured_store\(&timer, state, "store_request"/);
  }
  assert.match(tauri, /LIBRARY_PROJECTION\.acquire\(\)\.await[\s\S]{0,120}timer\.phase\("projection_permit_wait"/);
  assert.match(tauri, /async fn measured_store<[\s\S]{0,700}tauri::async_runtime::spawn_blocking/);
});
