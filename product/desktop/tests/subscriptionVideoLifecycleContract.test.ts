import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const desktopRoot = path.resolve(here, "..");
const repoRoot = path.resolve(desktopRoot, "..", "..");

const page = fs.readFileSync(path.join(desktopRoot, "src", "pages", "LibraryPage.tsx"), "utf8");
// WP-0354: the commands, the library reads and the tombstone gates live in the SurrealDB modules.
const engine = (...parts: string[]) => fs.readFileSync(path.join(repoRoot, "product", "engine", "src", ...parts), "utf8");
const tauri = fs.readFileSync(path.join(desktopRoot, "src-tauri", "src", "surreal_desktop_mode.rs"), "utf8");
const library = engine("surreal_desktop_library.rs");
const files = engine("surreal_desktop_library", "files.rs");
const workStore = engine("surreal_trial_work_store.rs");
const settings = engine("surreal_parity_runtime_settings.rs");
const itemFields = engine("library.rs");

// WP-0354: the WP-0340 rework moved the subscription video list out of LibraryPage.tsx into
// components/archiver/SubscriptionMedia.tsx and the library read into lib/libraryCollection.ts.
const subscriptionMedia = fs.readFileSync(path.join(desktopRoot, "src", "components", "archiver", "SubscriptionMedia.tsx"), "utf8");
const libraryCollection = fs.readFileSync(path.join(desktopRoot, "src", "lib", "libraryCollection.ts"), "utf8");

test("WP-0284 exposes exact selection actions on both requested screens", () => {
  // Media Library screen (LibraryPage.tsx).
  const libraryToolbar = page.slice(page.indexOf('aria-label="Media library selection actions"'));
  assert.match(page, /className="library-selection-toolbar media-collection-selection" aria-label="Media library selection actions">/);
  assert.match(libraryToolbar, /Select loaded/);
  assert.match(libraryToolbar, /Delete selected \(\{mediaLibrarySelectedAvailableIds\.length\}\)/);
  // WP-0354: relabelled "Redownload selected YouTube videos"; still the exact deleted selection.
  assert.match(libraryToolbar, /Redownload selected YouTube videos \(\{mediaLibrarySelectedDeletedIds\.length\}\)/);
  assert.match(libraryToolbar, /<option value="trash">Recycle Bin \(empty it to free space\)<\/option>/);
  assert.match(libraryToolbar, /<option value="permanent">Permanent \(free space now\)<\/option>/);

  // Subscription screen (SubscriptionMedia.tsx). WP-0354: its selection is per lifecycle view, so
  // the "Downloaded" view deletes exactly the selected files and the "Deleted files" view
  // restores exactly the selected ones; "Select loaded" became "Select all N matches" here.
  const subscriptionToolbar = subscriptionMedia.slice(
    subscriptionMedia.indexOf('aria-label="Subscription video selection actions"'),
    subscriptionMedia.indexOf('aria-label="Playlist cleanup selection"'),
  );
  assert.match(subscriptionMedia, /const selectionView = view === "available" \|\| view === "operator_deleted";/);
  assert.match(subscriptionMedia, /\{selectionView && <div className="library-selection-toolbar media-collection-selection" aria-label="Subscription video selection actions">/);
  assert.match(subscriptionToolbar, /<span>\{selected\.size\} selected<\/span>/);
  assert.match(subscriptionToolbar, /onClick=\{\(\) => void selectAll\(\)\}>\{loading && !total \? "Select all matches" : `Select all \$\{total\} matches`\}/);
  assert.match(subscriptionToolbar, /\{view === "available" \? <>[\s\S]*?onClick=\{\(\) => void mutateSelected\(false\)\}>Delete selected files \(\{selected\.size\}\)<\/button>/);
  assert.match(subscriptionToolbar, /<\/> : <button type="button" disabled=\{busy \|\| !selected\.size\} onClick=\{\(\) => void mutateSelected\(true\)\}>Restore and redownload \(\{selected\.size\}\)<\/button>\}/);
  assert.match(subscriptionToolbar, /<option value="trash">Recycle Bin \(empty it to free space\)<\/option><option value="permanent">Permanent \(free space now\)<\/option>/);
  assert.match(subscriptionMedia, /await \(restore \? onRestore\(Array\.from\(selected\)\) : onDelete\(Array\.from\(selected\)\)\)/);
});

test("WP-0284 keeps deleted media discoverable without mixing it into normal pagination", () => {
  assert.match(page, /<option value="available">Available<\/option>/);
  assert.match(page, /<option value="operator_deleted">Deleted<\/option>/);
  assert.match(page, /<option value="all">All \(deleted last\)<\/option>/);
  // WP-0354: the page no longer invokes `library_query` itself. The selected file status is one
  // of the collection predicates, and the collection reader sends the predicates as the query
  // options of `library_collection_snapshot`.
  assert.match(page, /const canonicalLibraryPredicates = useMemo\(\(\) => \(\{\s*fileStatus: showMediaLibrary \|\| showTiktokArchive \? mediaLibraryFileStatus : "available",/);
  assert.match(page, /createLibraryCollection\(libraryCollectionReader\(collectionPredicates, groupingEnabled, showMediaLibrary\)/);
  assert.match(
    libraryCollection,
    /const options = Object\.fromEntries\(Object\.entries\(predicates\)\.map\(\(\[key, value\]\) => \[key\.replace\(\/\[A-Z\]\/g, \(letter\) => `_\$\{letter\.toLowerCase\(\)\}`\), value\]\)\);[\s\S]{0,320}invoke<LibraryCollectionSnapshot>\("library_collection_snapshot", \{ options, includeGrouping, \.\.\.identity\("snapshot"\) \}\)/,
  );
  // WP-0354: the subscription's "Deleted videos" section is now the "Deleted files" lifecycle
  // view of SubscriptionMedia; the "Downloaded" view only ever reads available files.
  assert.match(subscriptionMedia, /<select aria-label="Subscription media lifecycle"[\s\S]{0,400}<option value="available">Downloaded<\/option>[\s\S]{0,400}<option value="operator_deleted">Deleted files<\/option>/);
  assert.match(subscriptionMedia, /libraryCollectionReader\(\{ fileStatus: view === "operator_deleted" \? view : "available",[\s\S]{0,260}sourceSubscriptionId: subscriptionId \}\)/);
  assert.match(library, /&\["available", "operator_deleted", "deleted", "all"\], "file status filter"/);
  assert.match(library, /WHERE file_status IN \['operator_deleted', 'delete_pending'\]/);
  assert.match(library, /FROM media_source_membership WHERE source_subscription_id = \$subscription_id/);
});

test("WP-0284 destructive commands are registered but never agent-safe actions", () => {
  for (const command of ["library_file_delete", "library_operator_deleted_redownload"]) {
    assert.match(tauri, new RegExp(`async fn ${command}`));
    assert.match(tauri, new RegExp(`self::${command}[,\\s]`));
  }
  assert.doesNotMatch(
    page,
    /data-agent-safe-action="true"[^>]*>\s*(?:Delete selected|Redownload selected)/,
  );
});

test("WP-0284 tombstone and exact-job capability gate every generic path", () => {
  for (const field of [
    "file_status",
    "file_status_changed_at_ms",
    "file_status_change_source",
    "file_delete_method",
    "file_redownload_authorized_job_id",
  ]) {
    assert.match(itemFields, new RegExp(`\\b${field}\\b`));
  }
  assert.match(files, /UPDATE \$item SET file_status = 'operator_deleted', file_status_changed_at_ms = \$now/);
  assert.match(settings, /Some\("operator_deleted" \| "delete_pending"\)\) \{\s*return Err\("operator-deleted media requires an explicit selected-item redownload"/);
  assert.match(files, /\[operator-delete-wp0284\] selected canonical media was deleted by the operator/);
  assert.match(files, /\$item\.file_status != 'operator_deleted'[\s\S]{0,320}THROW 'Deleted item, source identity or playlist exclusion changed before redownload'/);
  assert.match(files, /Some\(item\) if item\.file_status == "delete_pending" => \{\s*return Err/);
  assert.match(
    workStore,
    /file_status_change_source='authorized_redownload_completed', file_delete_method=NULL,\s*file_redownload_authorized_job_id=NULL/,
  );
});
