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

test("WP-0284 exposes exact selection actions on both requested screens", () => {
  assert.match(page, /Select loaded/);
  assert.match(page, /aria-label="Subscription video selection actions"/);
  assert.match(page, /aria-label="Media library selection actions"/);
  assert.match(page, /Delete selected \(\{subscriptionSelectedAvailableIds\.length\}\)/);
  assert.match(page, /Redownload selected \(\{subscriptionSelectedDeletedIds\.length\}\)/);
  assert.match(page, /Delete selected \(\{mediaLibrarySelectedAvailableIds\.length\}\)/);
  assert.match(page, /Redownload selected \(\{mediaLibrarySelectedDeletedIds\.length\}\)/);
  assert.match(page, /<option value="trash">Recycle Bin<\/option>/);
  assert.match(page, /<option value="permanent">Permanent<\/option>/);
});

test("WP-0284 keeps deleted media discoverable without mixing it into normal pagination", () => {
  assert.match(page, /<option value="available">Available<\/option>/);
  assert.match(page, /<option value="operator_deleted">Deleted<\/option>/);
  assert.match(page, /<option value="all">All \(deleted last\)<\/option>/);
  assert.match(page, /invoke<LibraryItemsPage>\("library_query"[\s\S]*fileStatus: mediaLibraryFileStatus/);
  assert.match(page, /<section className="sub-video-section" aria-label="Deleted videos">/);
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
  assert.match(files, /\$item\.file_status NOT IN \['operator_deleted', 'delete_pending'\]/);
  assert.match(
    workStore,
    /file_status_change_source='authorized_redownload_completed', file_delete_method=NULL,\s*file_redownload_authorized_job_id=NULL/,
  );
});
