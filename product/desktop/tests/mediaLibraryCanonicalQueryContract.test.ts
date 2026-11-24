import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import ts from "typescript";

const here = path.dirname(fileURLToPath(import.meta.url));
const desktopRoot = path.resolve(here, "..");
const repoRoot = path.resolve(desktopRoot, "..", "..");
const page = fs.readFileSync(path.join(desktopRoot, "src", "pages", "LibraryPage.tsx"), "utf8");
const tauri = fs.readFileSync(path.join(desktopRoot, "src-tauri", "src", "lib.rs"), "utf8");
const library = fs.readFileSync(path.join(repoRoot, "product", "engine", "src", "library.rs"), "utf8");

const queryAdapter = fs.readFileSync(path.join(repoRoot, "product", "engine", "src", "library_query.rs"), "utf8");
const queryCore = fs.readFileSync(path.join(repoRoot, "product", "library-query", "src", "lib.rs"), "utf8");
const querySql = fs.readFileSync(path.join(repoRoot, "product", "library-query", "src", "query.sql"), "utf8");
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
    mediaLibrarySingleVideoOnly: true, mediaLibrarySortBy: "title", mediaLibrarySortDirection: "asc",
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
  assert.deepEqual(actualPredicates(), { fileStatus: "available", query: "distant title", mediaType: "all", source: "youtube", singleVideoOnly: true, sortBy: "title", direction: "asc", favoriteItemIds: null, sourceSubscriptionId: "library-subscription", availability: "missing", dateFromMs: 1000, dateUntilMs: 2000 });
  assert.deepEqual(actualPredicates({ mediaLibraryTypeFilter: "favorites" }), { fileStatus: "available", query: "distant title", mediaType: "all", source: "youtube", singleVideoOnly: true, sortBy: "title", direction: "asc", favoriteItemIds: ["favorite-outside-page"], sourceSubscriptionId: "library-subscription", availability: "missing", dateFromMs: 1000, dateUntilMs: 2000 });
  assert.match(page, /usesCanonicalLibrary \? canonicalLibraryPredicates/);
  assert.match(page, /libraryCollectionReader\(collectionPredicates, groupingEnabled, showMediaLibrary\)/);
  assert.match(page, /loadPage: collection.loadPage/);
  assert.match(page, /await collection.selectAll\(\)/);
  assert.match(collection, /"library_collection_snapshot", \{ options, includeGrouping \}/);
  assert.match(collection, /result.ids.slice\(offset, offset \+ Math.min\(1000, limit\)\)/);
  assert.match(page, /const filteredMediaItems = items;/);
  assert.doesNotMatch(page, /const filteredMediaItems = useMemo\(\(\) => \{[\s\S]*items\.filter/);
});

test("Instagram and TikTok gallery queries cover canonical sources and favorites before paging", () => {
  assert.deepEqual(actualPredicates({ showMediaLibrary: false, mode: "instagram_archive", instagramGallerySearch: " uploader ", settledCanonicalQuery: "uploader", instagramGalleryFavoritesOnly: true }), { fileStatus: "available", query: "uploader", mediaType: "all", source: "instagram", singleVideoOnly: false, sortBy: "title", direction: "asc", favoriteItemIds: ["favorite-outside-page"], sourceSubscriptionId: "profile-id" });
  assert.deepEqual(actualPredicates({ showMediaLibrary: false, showTiktokArchive: true, mode: "tiktok_archive", mediaLibraryFileStatus: "all", mediaLibraryTypeFilter: "video" }), { fileStatus: "all", query: "distant title", mediaType: "video", source: "tiktok", singleVideoOnly: false, sortBy: "title", direction: "asc", favoriteItemIds: null, sourceSubscriptionId: null });
  assert.match(page, /label="Complete Instagram gallery"/);
  assert.match(page, /totalCount=\{collectionRows.total\} getItem=\{collectionRows.getItem\}/);
  assert.doesNotMatch(page, /instagramGalleryItems\.slice|<LibraryResultNavigation/);
});

test("WP-0286 host query adapter keeps filtered totals, identities and hydration in one canonical transaction", () => {
  assert.match(library, /pub struct LibraryPage \{[\s\S]*pub filtered_total: usize/);
  assert.match(queryAdapter, /let tx = conn.unchecked_transaction\(\)\?;[\s\S]*query_items_page_in_read_snapshot\(&tx, limit, offset, options\)\?;[\s\S]*tx.commit\(\)/);
  assert.match(queryAdapter, /voxvulgi_library_query::query_page\(conn, limit, offset, options\)/);
  assert.match(queryAdapter, /voxvulgi_library_query::query_ids_snapshot\(&tx, options\)/);
  assert.match(queryAdapter, /hydrate_library_display_titles_conn\(conn/);
  assert.match(queryCore, /total AS \(SELECT COUNT\(\*\) AS total FROM matching\)/);
  assert.match(queryCore, /SELECT total.total,page.id,page.canonical_service FROM total LEFT JOIN page/);
  assert.match(queryCore, /FROM matching ORDER BY \{\} LIMIT \?\d+ OFFSET \?\d+/);
  assert.match(queryCore, /limit.clamp\(1, 1_000\)/);
  for (const predicate of ["display_title", "media_source_membership", "favorite", "source_subscription_id"]) assert.ok((queryCore + querySql).includes(predicate), predicate);
  assert.match(tauri, /async fn library_query\(/);
  assert.match(tauri, /async fn library_selection_snapshot\(/);
  assert.match(tauri, /\n\s*library_query,/);
  assert.match(queryAdapter, /ids.len\(\) > 1000/);
  assert.match(queryAdapter, /Library changed while loading/);
  assert.match(collectionAdapter, /InvokeTimer::start\(state.paths.clone\(\), "library_query_rows"\)/);
  assert.match(collectionAdapter, /InvokeTimer::start\(state.paths.clone\(\), "library_collection_snapshot"\)/);
  assert.match(collectionAdapter, /spawn_blocking/);
});
