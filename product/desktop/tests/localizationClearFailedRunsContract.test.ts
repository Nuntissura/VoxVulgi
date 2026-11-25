import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { join } from "node:path";
import test from "node:test";
import assert from "node:assert/strict";
import { readDesktopBackendSource, readEngineSource } from "./support/desktopBackendSource.ts";

const desktopRoot = fileURLToPath(new URL("..", import.meta.url));
const app = readFileSync(join(desktopRoot, "src", "App.tsx"), "utf8");
const styles = readFileSync(join(desktopRoot, "src", "App.css"), "utf8");
const tauri = readDesktopBackendSource();
const jobs = readEngineSource();

test("WP-0206 keeps failed-run deletion item-scoped and conservative by default", () => {
  // WP-0354: `jobs::clear_failed_jobs_for_item` is now
  // `SurrealTrial::desktop_clear_failed_jobs_for_item` (surreal_parity_jobs_write.rs).
  const start = jobs.indexOf("pub fn desktop_clear_failed_jobs_for_item(");
  const end = jobs.indexOf("fn desktop_terminal_jobs_for_cleanup(", start);
  assert.ok(start >= 0 && end > start, "desktop_clear_failed_jobs_for_item must exist");
  const clear = jobs.slice(start, end);
  // Item-scoped: only this item's failed jobs are selected (was `WHERE item_id=?1 AND status=?2`).
  assert.match(clear, /SELECT vv_id AS id, logs_path FROM job WHERE item_id = \$item AND status = 'failed';/);
  assert.doesNotMatch(clear, /FROM job(?! WHERE item_id = \$item AND status = 'failed';)/);
  // Conservative default: logs go, orphan artifacts stay unless the caller opts in.
  assert.match(clear, /options\.unwrap_or\(ClearFailedJobsForItemOptions \{\s*remove_log_files: true,\s*purge_orphan_artifacts: false,\s*\}\)/);
  // WP-0354: the two SQLite unit tests named here before (only failed jobs of that item removed;
  // artifacts purged only on opt-in) were deleted with jobs_sqlite.rs and have no store test yet.
  // The same two facts are asserted on the statement path instead: the delete is restricted to
  // status `failed` again inside the transaction, files are removed only for rows the store
  // really removed, and the artifact purge is driven by the opt-in flag alone.
  assert.match(clear, /self\.desktop_delete_terminal_jobs\(paths, &ids, &\["failed"\]\)\?/);
  assert.match(jobs, /LET \$deleted = DELETE \$removable\.map\(\|\$id\| type::record\('job', \$id\)\) WHERE status IN \$statuses RETURN BEFORE;/);
  assert.match(clear, /for row in failed\.iter\(\)\.filter\(\|row\| removed\.contains\(row\.id\.as_str\(\)\)\) \{/);
  assert.match(
    clear,
    /remove_job_files\(\s*paths,\s*&row\.id,\s*row\.logs_path\.as_deref\(\),\s*options\.remove_log_files,\s*options\.purge_orphan_artifacts,\s*&mut failed_paths,\s*\)/,
  );
  assert.match(
    jobs,
    /fn remove_job_files\([\s\S]{0,160}remove_logs: bool,\s*remove_artifacts: bool,[\s\S]{0,500}if remove_artifacts \{\s*let artifacts_dir = paths\.job_artifacts_dir\(job_id\);/,
  );
  assert.match(tauri, /fn jobs_clear_failed_for_item/);
  assert.match(tauri, /store\.desktop_clear_failed_jobs_for_item\(&paths, &item_id, options\)/);
});

test("WP-0206 exposes the failed count and clear action on the default setup-first home", () => {
  const setupFirst = app.slice(app.indexOf("if (setupFirstHome)"), app.indexOf("function App()"));
  assert.match(setupFirst, /loc-setup-recent-row/);
  assert.match(setupFirst, /failed_jobs_count/);
  assert.match(setupFirst, /Clear failed runs/);
  assert.match(setupFirst, /clearFailedRunsForItem/);
  assert.match(setupFirst, /status\.failed_jobs_count <= 0/);
  assert.match(app, /purge_orphan_artifacts: purgeArtifacts/);
  assert.match(app, /Successful runs and deliverables are never touched/);
  assert.match(styles, /\.loc-setup-recent-row/);
});
