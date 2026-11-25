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

function functionBlock(source: string, name: string): string {
  const escapedName = name.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const match = new RegExp(`function\\s+${escapedName}\\s*\\(`).exec(source);
  const start = match?.index ?? -1;
  assert.notEqual(start, -1, `${name} must exist`);
  const openBrace = source.indexOf("{", start);
  assert.notEqual(openBrace, -1, `${name} must have a body`);
  let depth = 0;
  for (let index = openBrace; index < source.length; index += 1) {
    const char = source[index];
    if (char === "{") depth += 1;
    if (char === "}") {
      depth -= 1;
      if (depth === 0) return source.slice(start, index + 1);
    }
  }
  assert.fail(`${name} body was not closed`);
}

test("global Instagram subscription heartbeat is gated to the Instagram page", () => {
  const appSource = readRepoFile("src", "App.tsx");

  assert.match(
    appSource,
    /const\s+INSTAGRAM_SUBSCRIPTION_HEARTBEAT_INTERVAL_MS\s*=\s*300_000;/,
    "heartbeat cadence must be slow enough that subscription checks cannot repeatedly contend with visible workflows",
  );
  assert.match(
    appSource,
    /const\s+INSTAGRAM_SUBSCRIPTION_HEARTBEAT_INITIAL_DELAY_MS\s*=\s*60_000;/,
    "heartbeat must not run immediately after app startup or page switch",
  );
  assert.match(
    appSource,
    /enabled:\s*!\s*safeMode\?\.enabled\s*&&\s*desktopActivity\.active\s*&&\s*page\s*===\s*"instagram_archive"/,
    "Instagram auto-queue heartbeat must only run while Instagram Archive is the active page",
  );
});

test("Jobs active polling refreshes only the lightweight job snapshot", () => {
  const jobsSource = readRepoFile("src", "pages", "JobsPage.tsx");
  const engineSource = readEngineSource();

  // WP-0354: `jobs::jobs_overview_snapshot` is now `SurrealTrial::desktop_jobs_overview`
  // (surreal_desktop_jobs.rs). The preview bounds are module constants, the "now" view reads only
  // the running and queued previews, and every preview statement carries its LIMIT.
  assert.match(
    engineSource,
    /const RUNNING_PREVIEW_LIMIT:\s*usize\s*=\s*100;\s*const QUEUED_PREVIEW_LIMIT:\s*usize\s*=\s*200;/,
    "Jobs polling must use explicit bounded current-work previews",
  );
  assert.match(
    engineSource,
    /_ => \(\s*"now",\s*&\[\s*\("running", RUNNING_PREVIEW_LIMIT\),\s*\("queued", QUEUED_PREVIEW_LIMIT\),\s*\],\s*\),/,
    "the default Jobs overview must preview only bounded running and queued work",
  );
  assert.match(
    engineSource,
    /pub fn desktop_jobs_overview\([\s\S]{0,1400}for \(status, limit\) in preview \{[\s\S]{0,200}SELECT \{JOB_COLUMNS\} FROM job WHERE status = '\{status\}'\{track_clause\}\s*ORDER BY created_at_ms DESC, id DESC LIMIT \{limit\};/,
    "every Jobs overview preview statement must be bounded by its preview limit",
  );
  assert.match(
    jobsSource,
    /const\s+ACTIVE_JOBS_OVERVIEW_POLL_INTERVAL_MS\s*=\s*5_000;/,
    "the heavyweight Jobs overview must remain on a conservative cadence",
  );
  assert.match(
    jobsSource,
    /const\s+refreshJobsSnapshot\s*=\s*useCallback/,
    "Jobs page needs a lightweight polling refresh separate from full metadata refresh",
  );
  assert.match(
    jobsSource,
    /invoke<JobRow\[]>\("jobs_progress_many"[\s\S]{0,1600}ACTIVE_JOB_PROGRESS_POLL_INTERVAL_MS/s,
    "lively progress must use the bounded element-level projection",
  );
  assert.match(
    jobsSource,
    /usePollingLoop\([\s\S]{0,240}refreshJobsSnapshot\(\)\.catch\(\(\)\s*=>\s*undefined\)[\s\S]{0,260}ACTIVE_JOBS_OVERVIEW_POLL_INTERVAL_MS/s,
    "canonical overview refresh must remain separate from progress ticks",
  );
  assert.match(
    jobsSource,
    /setError\(\(current\)\s*=>\s*\(current\?\.includes\("database is locked"\)\s*\?\s*null\s*:\s*current\)\)/,
    "a successful Jobs snapshot must clear stale transient database-lock banners",
  );
  assert.equal(
    jobsSource.includes("await refresh().catch(() => undefined);"),
    false,
    "active polling must not call full refresh because it also polls controls/subscriptions",
  );
});

test("Jobs landing view is bounded, current-work-first, and receipt-linked", () => {
  const jobsSource = readRepoFile("src", "pages", "JobsPage.tsx");
  const librarySource = readRepoFile("src", "pages", "LibraryPage.tsx");
  const tauriSource = readDesktopBackendSource();
  const engineSource = readEngineSource();
  const refreshStart = jobsSource.indexOf("const refreshJobsSnapshot = useCallback");
  const refreshEnd = jobsSource.indexOf("const refreshQueueControls", refreshStart);
  const refreshBlock = jobsSource.slice(refreshStart, refreshEnd);
  // WP-0354: `jobs::jobs_overview_snapshot` is now `SurrealTrial::desktop_jobs_overview`; the
  // next method of that impl is `desktop_job_detail`.
  const overviewStart = engineSource.indexOf("pub fn desktop_jobs_overview(");
  const overviewEnd = engineSource.indexOf("pub fn desktop_job_detail(", overviewStart);
  const overviewBlock = engineSource.slice(overviewStart, overviewEnd);

  assert.match(
    refreshBlock,
    /invoke<JobsOverviewSnapshot>\("jobs_overview",\s*\{\s*view:\s*primaryView,\s*track:\s*selectedTrack,\s*requestId,\s*spanId:\s*requestId,?\s*\}\)/,
  );
  assert.doesNotMatch(
    refreshBlock,
    /jobs_list_live/,
    "the Jobs landing page must not load and hydrate the durable history",
  );
  assert.match(jobsSource, /Now\s+<span>/);
  assert.match(jobsSource, /Needs attention\s+<span>/);
  assert.match(jobsSource, /History\s+<span>/);
  assert.doesNotMatch(jobsSource, /No jobs yet/);
  assert.match(jobsSource, /<th>Work<\/th>[\s\S]*<th>Timing<\/th>/);
  assert.doesNotMatch(jobsSource, /<th>Created<\/th>[\s\S]*<th>Started<\/th>[\s\S]*<th>Finished<\/th>/);

  assert.match(tauriSource, /async fn jobs_overview/);
  assert.match(
    tauriSource,
    /async fn jobs_overview\([\s\S]{0,700}store\.desktop_jobs_overview\(view\.as_deref\(\), track\.as_deref\(\)\)/,
  );
  assert.ok(overviewStart > 0 && overviewEnd > overviewStart, "bounded jobs overview must exist in the engine");
  assert.doesNotMatch(
    overviewBlock,
    /hydrate_job_target_titles|desktop_hydrate_job_titles/,
    "bounded overview must not perform per-row fallback title hydration",
  );
  // WP-0354: the five SQLite `SELECT COUNT(*) ... WHERE status=...` statements are one SurrealDB
  // aggregate per scope, grouped by the indexed `status` field; the totals are computed in the
  // store and no job row is loaded to count it.
  assert.match(
    engineSource,
    /const OVERVIEW_COUNTS: &str = "SELECT status, count\(\) AS total FROM job";/,
    "canonical totals must be a status aggregate, not loaded job rows",
  );
  assert.match(overviewBlock, /let mut query = format!\("\{OVERVIEW_COUNTS\} GROUP BY status;"\);/);
  assert.match(overviewBlock, /"\{OVERVIEW_COUNTS\} WHERE \{filter\} GROUP BY status;"/);
  assert.match(
    engineSource,
    /\("idx_vv_job_status", "job", "status"\)/,
    "the job status field the totals and previews select on must stay indexed",
  );
  assert.doesNotMatch(
    overviewBlock,
    /SELECT \{JOB_COLUMNS\} FROM job(?! WHERE status = '\{status\}'\{track_clause\}\s*ORDER BY created_at_ms DESC, id DESC LIMIT \{limit\};)/,
    "the overview must not read job rows outside the bounded per-status previews",
  );
  assert.match(
    jobsSource,
    /visibleGroupedJobs\s*\.filter\([\s\S]{0,220}expandedGroups\[group\.key\]\s*===\s*true[\s\S]{0,320}\.flatMap\(\(group\) => group\.batchIds/,
    "collapsed overview rows must not fan out canonical batch-detail commands",
  );
  assert.match(
    jobsSource,
    /jobsLoaded[\s\S]{0,120}"Loading current work…"/,
    "the Jobs header must show an explicit loading state instead of false zero counts",
  );
  assert.match(
    librarySource,
    /const\s+visibleJobIds\s*=\s*queued[\s\S]{0,500}Job \$\{visibleJobIds\.join/,
    "single-video enqueue must return durable job IDs in its receipt",
  );
  assert.match(librarySource, /id="youtube-single-live-queue"/);
  assert.match(librarySource, /youtubeSingleActivityPage\s*\?\s*`\$\{youtubeSingleActivityPage\.running\} downloading · \$\{youtubeSingleActivityPage\.queued\} queued`\s*:\s*"Loading active single videos…"/);
});

test("Jobs context hydration is page-visible and fan-out bounded", () => {
  const jobsSource = readRepoFile("src", "pages", "JobsPage.tsx");

  assert.match(
    jobsSource,
    /const\s+JOB_CONTEXT_HYDRATION_LIMIT\s*=\s*25;/,
    "Jobs page must cap per-refresh library_get/item_outputs fan-out",
  );
  assert.match(jobsSource, /batchSize: JOB_CONTEXT_HYDRATION_LIMIT/);
  assert.match(jobsSource, /enabled: shouldPoll, requests: contextRequests/);
  assert.match(jobsSource, /visibleJobContextRequests\(visibleRows\)/);
  const hydration = readRepoFile("src", "lib", "useVisibleJobContext.ts");
  assert.match(hydration, /!options.enabled/);
  assert.match(hydration, /flight.current/);
  assert.match(hydration, /slice\(0, Math.max\(1, options.batchSize\)\)/);

});

test("Jobs context hydration uses batched IPC commands (WP-0245)", () => {
  const jobsSource = readRepoFile("src", "pages", "JobsPage.tsx");
  const tauriSource = readDesktopBackendSource();

  assert.match(
    jobsSource,
    /invoke<LibraryItem\[\]>\("library_get_many"/,
    "Jobs page must hydrate library items via batched library_get_many",
  );
  assert.match(
    jobsSource,
    /invoke<ItemOutputs\[\]>\("item_outputs_many"/,
    "Jobs page must hydrate item outputs via batched item_outputs_many",
  );
  assert.doesNotMatch(
    jobsSource,
    /Promise\.all\([\s\S]{0,400}invoke<LibraryItem>\("library_get"/,
    "Jobs page must not Promise.all fan out library_get per item",
  );
  assert.doesNotMatch(
    jobsSource,
    /Promise\.all\([\s\S]{0,400}invoke<ItemOutputs>\("item_outputs"/,
    "Jobs page must not Promise.all fan out item_outputs per item",
  );
  assert.match(
    tauriSource,
    /async fn library_get_many/,
    "Tauri must expose library_get_many",
  );
  assert.match(
    tauriSource,
    /async fn item_outputs_many/,
    "Tauri must expose item_outputs_many",
  );
});

test("Localization Studio surfaces a paused-queue banner (WP-0245)", () => {
  const appSource = readRepoFile("src", "App.tsx");

  assert.match(
    appSource,
    /data-testid="loc-queue-paused-banner"/,
    "Localization Studio must render a paused-queue banner so the operator cannot be silently blocked",
  );
  assert.match(
    appSource,
    /Job queue is paused/,
    "Banner must clearly state that the queue is paused",
  );
  assert.match(
    appSource,
    /jobs_queue_control_get/,
    "Localization Studio must read queue control state",
  );
  assert.match(
    appSource,
    /jobs_queue_control_set/,
    "Localization Studio must expose a one-click resume",
  );
});

test("voice pack install commands are traced (WP-0245)", () => {
  const tauriSource = readDesktopBackendSource();

  for (const cmd of [
    "tools_spleeter_install",
    "tools_demucs_install",
    "tools_diarization_install",
    "tools_tts_preview_install",
    "tools_tts_neural_local_v1_install",
    "tools_tts_voice_preserving_local_v1_install",
  ]) {
    const declaration = new RegExp(`async fn ${cmd}\\b`);
    assert.match(
      tauriSource,
      declaration,
      `${cmd} must be async so blocking pip work runs on spawn_blocking, not the IPC dispatcher`,
    );
    const timed = new RegExp(`InvokeTimer::start\\([\\s\\S]{0,120}"${cmd}"`);
    assert.match(
      tauriSource,
      timed,
      `${cmd} must be wrapped in InvokeTimer so freeze tooling sees install lifecycle rows`,
    );
  }
});

test("browser-session preflights cannot block the Tauri command dispatcher", () => {
  const tauriSource = readDesktopBackendSource();

  for (const command of [
    "config_youtube_auth_preflight",
    "config_instagram_auth_preflight",
  ]) {
    const start = tauriSource.indexOf(`async fn ${command}`);
    const end = tauriSource.indexOf("#[tauri::command]", start + 1);
    const block = tauriSource.slice(start, end);
    assert.ok(start >= 0, `${command} must be asynchronous`);
    assert.match(
      block,
      /tauri::async_runtime::spawn_blocking/,
      `${command} must run browser-cookie and network work off the command dispatcher`,
    );
    assert.match(
      block,
      new RegExp(`InvokeTimer::start\\([^;]+"${command}"`),
      `${command} must emit timing evidence for freeze diagnostics`,
    );
  }
});

test("Localization home status hydration avoids duplicate per-item job fan-out", () => {
  const appSource = readRepoFile("src", "App.tsx");
  const tauriSource = readDesktopBackendSource();
  const refreshStart = appSource.indexOf("const refreshRecentItemStatuses");
  const refreshEnd = appSource.indexOf("useEffect(() =>", refreshStart);
  const refreshBlock = appSource.slice(refreshStart, refreshEnd);

  assert.ok(refreshStart > 0, "Localization home status refresh must exist");
  assert.match(
    appSource,
    /recent_jobs\?:\s*HomeJobRow\[\]/,
    "item_outputs must carry recent job rows so the home page does not need a second jobs_list_for_item query",
  );
  assert.match(
    refreshBlock,
    /localization_home_item_outputs/,
    "Localization home status hydration should use the batched outputs command",
  );
  assert.doesNotMatch(
    refreshBlock,
    /jobs_list_for_item/,
    "Localization home must not launch a separate jobs_list_for_item request per recent item",
  );
  assert.match(
    tauriSource,
    /async fn localization_home_item_outputs/,
    "Tauri must expose a batched Localization home output command",
  );
  assert.match(
    tauriSource,
    /recent_jobs:\s*Vec<jobs::JobRow>/,
    "ItemOutputs must serialize recent jobs with the already-computed terminal state",
  );
  const commandStart = tauriSource.indexOf("async fn localization_home_item_outputs");
  const commandEnd = tauriSource.indexOf("#[tauri::command]", commandStart + 1);
  const commandBlock = tauriSource.slice(commandStart, commandEnd);
  assert.match(
    commandBlock,
    /\.take\(40\)[\s\S]{0,200}query_store\(state, move \|store\| copied_localization_outputs\(store, &paths, &ids\)\)/,
    "The batched command must hydrate a bounded id list through the store reader",
  );
  assert.match(
    tauriSource,
    /async fn query_store<T: Send \+ 'static>\([\s\S]{0,300}tauri::async_runtime::spawn_blocking\(move \|\| query\(&store\)\)/,
    "The store reader must run status hydration off the command thread",
  );
  const hydrateStart = tauriSource.indexOf("fn copied_localization_outputs(");
  const hydrateBlock = tauriSource.slice(hydrateStart, commandStart);
  assert.match(
    hydrateBlock,
    /store\.desktop_localization_home_rows\(item_ids\)\?/,
    "The home command should read every requested item in one batched store query",
  );
  assert.doesNotMatch(
    commandBlock + hydrateBlock,
    /build_item_outputs\(|desktop_list_jobs|jobs_list_for_item/,
    "The home command must not loop through the full item_outputs builder or a per-item jobs query",
  );
});

test("Diagnostics can reproduce every WP-0226 read timing without mutating state", () => {
  const source = readRepoFile("src", "pages", "DiagnosticsPage.tsx");
  const start = source.indexOf("async function runReadOnlyUiReadSweep");
  const end = source.indexOf("async function", start + 1);
  const block = source.slice(start, end);
  const commands = [
    "jobs_list",
    "library_list",
    "jobs_list_for_item",
    "jobs_queue_control_get",
    "jobs_runtime_settings_get",
    "library_get",
  ];

  assert.ok(start > 0, "WP-0226 read-only diagnostics check must exist");
  let prior = -1;
  for (const command of commands) {
    const position = block.indexOf(`\"${command}\"`);
    assert.ok(position > prior, `${command} must run sequentially after its predecessor`);
    prior = position;
  }
  assert.doesNotMatch(block, /Promise\.all/, "the timing check must not create its own DB contention");
  assert.match(
    source,
    /data-testid="diagnostics-readonly-ui-sweep"[\s\S]{0,120}data-agent-safe-action="true"/,
    "the non-mutating timing check must be reachable through the headless semantic bridge",
  );
});

test("Jobs page retry and progress stay operator-readable under batches", () => {
  const jobsSource = readRepoFile("src", "pages", "JobsPage.tsx");
  const retryStart = jobsSource.indexOf("async function retryGroup");
  const retryEnd = jobsSource.indexOf("async function openLogFile", retryStart);
  const retryBlock = jobsSource.slice(retryStart, retryEnd);

  assert.ok(retryStart > 0, "retryGroup must exist");
  assert.doesNotMatch(
    retryBlock,
    /Promise\.all/,
    "Retrying a failed batch must not blast many jobs_retry writes at the database in parallel.",
  );
  assert.match(
    retryBlock,
    /for \(const jobId of retryableIds\)/,
    "Retrying a failed batch should enqueue retries sequentially so older work is not starved by write contention.",
  );
  assert.match(
    jobsSource,
    /terminal_stage_label/,
    "Jobs progress must surface stage labels from item output summaries.",
  );
  assert.match(
    jobsSource,
    /renderJobProgress/,
    "Jobs progress should be rendered through a dedicated helper instead of a bare percentage.",
  );
  assert.match(
    jobsSource,
    /function\s+batchTargetHealthText\([\s\S]{0,220}videos:[\s\S]{0,120}downloaded[\s\S]{0,120}unresolved/,
    "Batch rows must lead with canonical video target health, not raw attempt-row status.",
  );
  assert.match(
    jobsSource,
    /function\s+batchAttemptHealthText\([\s\S]{0,220}attempts:[\s\S]{0,120}failed/,
    "Batch rows may show failed rows only as attempt history counts.",
  );
  assert.match(
    jobsSource,
    /Retryable unresolved videos:/,
    "Batch retry affordance must be tied to unresolved canonical videos.",
  );
  assert.match(
    jobsSource,
    /Retry unfinished \(\$\{batchRetryableCount\}\)/,
    "Batch retry button should not imply that historical failed attempts are current failed videos.",
  );
  assert.doesNotMatch(
    jobsSource,
    /canonical jobs \/ \$\{health\.canonical_targets\} targets/,
    "Jobs UI must not label raw attempt rows as canonical jobs.",
  );
});

test("Jobs page keeps list refresh usable when non-critical queue-control reads hit DB contention", () => {
  const jobsSource = readRepoFile("src", "pages", "JobsPage.tsx");
  const refreshControls = functionBlock(jobsSource, "refreshQueueControls");
  const refreshBlock = functionBlock(jobsSource, "refresh");

  assert.match(
    refreshControls,
    /jobs_queue_control_get"[\s\S]{0,220}\.catch/,
    "queue paused state is advisory and must not make the whole Jobs page show a database error under read contention",
  );
  assert.match(
    jobsSource,
    /function\s+refreshTrackRuntime[\s\S]{0,300}jobs_track_runtime_get"[\s\S]{0,900}catch\s*\(err\)[\s\S]{0,320}setTrackRuntimeState/,
    "canonical track runtime failures must remain contained while visibly changing the runtime-state surface",
  );
  assert.match(
    refreshBlock,
    /refreshJobsSnapshot\(\)[\s\S]{0,260}refreshQueueControls\(\)/,
    "Jobs refresh must still prioritize the actual job list while queue controls recover independently",
  );
  assert.match(
    jobsSource,
    /function\s+isTransientDatabaseLock\(error:\s*unknown\):\s*boolean/,
    "Jobs refresh should classify transient database locks explicitly",
  );
  assert.match(
    refreshBlock,
    /catch \(e\)[\s\S]{0,160}isTransientDatabaseLock\(e\)[\s\S]{0,180}sleep\(1_500\)[\s\S]{0,180}refreshJobsSnapshot\(\)/,
    "Jobs refresh should retry one transient DB-lock snapshot before surfacing a terminal banner",
  );
});

test("Jobs tracks use persisted scheduler truth rather than a global concurrency guess", () => {
  const jobsSource = readRepoFile("src", "pages", "JobsPage.tsx");
  const optionsSource = readRepoFile("src", "pages", "OptionsPage.tsx");
  const librarySource = readRepoFile("src", "pages", "LibraryPage.tsx");
  const runtimeSource = readRepoFile("src", "lib", "archiverRuntime.ts");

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
    assert.match(jobsSource, new RegExp(`"${track}"`));
  }
  assert.match(jobsSource, /jobs-track-summary-\$\{track\.track\}/);
  assert.match(jobsSource, /jobs-track-control-\$\{track\.track\}/);
  assert.match(jobsSource, /jobs-youtube-gate/);
  assert.match(jobsSource, /data-testid="jobs-track-filter"/);
  assert.match(jobsSource, /selected_counts/);
  assert.match(jobsSource, /jobs_track_runtime_get/);
  assert.doesNotMatch(
    jobsSource,
    /jobs_track_runtime_set/,
    "Jobs must remain a read-only scheduler projection; Options owns persistent budget writes",
  );
  assert.match(optionsSource, /jobs_track_runtime_set/);
  assert.match(
    jobsSource,
    /track\.track === "youtube_recurring"[\s\S]{0,180}Direct transfers/,
    "the recurring budget must be labeled as a direct-transfer budget because enumeration is paced separately",
  );
  assert.match(jobsSource, /subscription checks and transfers/);
  assert.doesNotMatch(jobsSource, /jobs_runtime_settings_get/);
  assert.doesNotMatch(jobsSource, /Apply concurrency/);
  assert.match(
    jobsSource,
    /setOverviewCounts\(overview\.counts\)[\s\S]{0,220}refreshGroups\(\{ preserveRange: true \}\)/,
    "canonical totals and complete group ranges must refresh independently of the rendered subset",
  );
  assert.match(
    jobsSource,
    /jobs-track-filter/,
    "the source selector must show backend-filtered canonical counts rather than loaded-row guesses",
  );
  assert.match(jobsSource, /countForJobsView\(selectedOverviewCounts, primaryView\)/);
  assert.match(jobsSource, /jobTrackLabel\(job\.track\)/);
  assert.match(runtimeSource, /case "instagram_single":[\s\S]{0,80}return "Instagram single"/);
  assert.match(runtimeSource, /case "instagram_recurring":[\s\S]{0,80}return "Instagram background"/);
  assert.match(runtimeSource, /case "tiktok_single":[\s\S]{0,80}return "TikTok single"/);
  assert.match(runtimeSource, /case "tiktok_recurring":[\s\S]{0,80}return "TikTok background"/);
  assert.match(runtimeSource, /case "other_video":[\s\S]{0,80}return "Other video"/);
  assert.match(librarySource, /type EnqueuedJobReceipt[\s\S]{0,180}track\?:/);
  assert.match(librarySource, /summarizeEnqueuedTracks\(queued\)/);
});

test("Jobs track runtime distinguishes loading, stale, error, and canonical state", () => {
  const jobsSource = readRepoFile("src", "pages", "JobsPage.tsx");

  assert.match(
    jobsSource,
    /useState<"loading"\s*\|\s*"ready"\s*\|\s*"stale"\s*\|\s*"error">\("loading"\)/,
    "track runtime must begin explicitly loading rather than as fabricated zero canonical state",
  );
  assert.match(
    jobsSource,
    /function\s+canonicalTrackRows[\s\S]{0,180}if\s*\(!snapshot\)\s*return\s*\[\];/,
    "missing runtime state must not synthesize canonical track rows",
  );
  assert.doesNotMatch(
    jobsSource,
    /DEFAULT_TRACK_SETTINGS/,
    "missing runtime state must not synthesize default budgets",
  );
  assert.match(jobsSource, /Loading canonical track status and scheduler budgets…/);
  assert.match(jobsSource, /Canonical track status is unavailable\. No track totals or budgets are shown until it loads\./);
  assert.match(jobsSource, /showing the last confirmed state/);
  // WP-0354: plainTrackHoldReason gained two hold codes (publication index, copied queue) and
  // outgrew the 1,200-character window, so the contract now reads the function body itself: every
  // return is fixed operator copy, the last one is the generic fallback, and the raw code is
  // never returned.
  const holdReason = functionBlock(jobsSource, "plainTrackHoldReason");
  assert.match(
    holdReason,
    /return "The scheduler is temporarily holding new starts for this track\.";\s*\}$/,
    "raw scheduler hold codes must be translated to operator copy",
  );
  const holdReturns = holdReason.match(/\breturn\b[^;]*;/g) ?? [];
  assert.ok(holdReturns.length >= 9, "hold-reason translation must keep its specific operator messages");
  for (const statement of holdReturns) {
    assert.match(statement, /^return (null|"[^"$]+");$/, `hold-reason translation must return fixed copy, got: ${statement}`);
  }
  assert.match(
    jobsSource,
    /plainTrackHoldReason\(track\.hold_reason, track\.next_eligible_at_ms\)/,
    "track strip must render translated hold copy rather than the raw code",
  );
  assert.match(
    jobsSource,
    /plainTrackHoldReason\(youtubeGate\.hold_reason\)/,
    "gate strip must render translated hold copy rather than the raw code",
  );
});

test("Diagnostics app-state snapshot preserves and exports the canonical scheduler tracks", () => {
  const diagnosticsSource = readRepoFile("src", "pages", "DiagnosticsPage.tsx");
  const tauriSource = readDesktopBackendSource();

  assert.match(
    diagnosticsSource,
    /type\s+DiagnosticsJobsTracksSnapshot\s*=\s*\{[\s\S]{0,320}tracks:\s*DiagnosticsJobTrackRuntimeRow\[\];[\s\S]{0,240}unclassified:[\s\S]{0,160}youtube_gate:/,
    "Diagnostics must consume the exact captured canonical tracks, unclassified totals, and shared gate state",
  );
  assert.match(
    diagnosticsSource,
    /jobs_tracks:\s*DiagnosticsJobsTracksSnapshot;/,
    "Diagnostics app-state DTO must retain the backend jobs_tracks field",
  );
  assert.match(
    tauriSource,
    /## Scheduler tracks[\s\S]{0,5000}unclassified[\s\S]{0,1400}### Shared YouTube start gate/,
    "operator-readable app-state Markdown must include six track rows, unclassified totals, and the shared YouTube gate",
  );
  for (const track of [
    "youtube_single",
    "youtube_recurring",
    "instagram",
    "other_video",
    "image_archive",
    "localization",
  ]) {
    assert.match(tauriSource, new RegExp(`"${track}"`));
  }
  assert.match(tauriSource, /Next eligible start:/);
  assert.match(tauriSource, /Hold reason:/);
});

test("visual debugger snapshots capture a bounded app viewport under load", () => {
  const appSource = readRepoFile("src", "App.tsx");
  const tauriSource = readDesktopBackendSource();

  assert.match(
    appSource,
    /const\s+VISUAL_DEBUGGER_CAPTURE_TIMEOUT_MS\s*=\s*25_000;/,
    "frontend snapshot capture should fail before the bridge's 30s timeout so agents receive a controlled result",
  );
  assert.match(
    appSource,
    /function\s+getVisualDebuggerCaptureTarget\(\)[\s\S]{0,300}querySelector<HTMLElement>\("\.app-shell"\)/,
    "snapshot capture should target the visible app shell instead of asking html2canvas to infer the whole document body",
  );
  assert.match(
    appSource,
    /function\s+captureVisualDebuggerCanvas\(\)[\s\S]{0,900}html2canvas\(target,\s*\{/,
    "all snapshot entrypoints should use one bounded html2canvas helper",
  );
  assert.match(
    appSource,
    /imageTimeout:\s*3_000/,
    "html2canvas image loading should be bounded so slow assets do not consume the entire bridge timeout",
  );
  assert.match(
    appSource,
    /windowWidth:\s*Math\.max\(width,\s*window\.innerWidth\)/,
    "snapshot capture should pin the rendering viewport width from the visible shell",
  );
  assert.match(
    appSource,
    /windowHeight:\s*Math\.max\(height,\s*window\.innerHeight\)/,
    "snapshot capture should pin the rendering viewport height from the visible shell",
  );
  assert.doesNotMatch(
    appSource,
    /html2canvas\(document\.body\)/,
    "direct document.body capture is too expensive and has timed out under build/memory pressure",
  );
  assert.match(
    tauriSource,
    /fn\s+try_native_agent_snapshot/,
    "agent snapshots need a backend capture path so a blocked WebView main thread cannot starve visual proof",
  );
  assert.match(
    tauriSource,
    /window_handle\(\)/,
    "native snapshot capture should use Tauri's raw window handle rather than focus-stealing keyboard or mouse automation",
  );
  assert.match(
    tauriSource,
    /PrintWindow/,
    "Windows native capture should use PrintWindow so agents can capture the app without foreground interaction",
  );
  assert.match(
    tauriSource,
    /fn\s+native_snapshot_has_visual_content/,
    "native snapshot capture must reject blank minimized-window captures instead of returning unusable black PNGs",
  );
  assert.match(
    tauriSource,
    /native_snapshot_has_visual_content\(&rgba\)/,
    "native snapshot capture should validate decoded pixels before writing a successful PNG result",
  );
  assert.match(
    tauriSource,
    /native snapshot was blank/,
    "blank native captures should be reported as a normal fallback condition for the frontend renderer",
  );
  assert.match(
    tauriSource,
    /fn\s+emit_agent_snapshot_request/,
    "frontend snapshot fallback should use a reusable emitter so startup races can retry the request",
  );
  assert.match(
    tauriSource,
    /recv_timeout\(Duration::from_secs\(5\)\)/,
    "frontend snapshot fallback should retry periodically instead of losing an event emitted before listeners are registered",
  );
  // WP-0354: agent_handle_snapshot gained the explicit `mode: "viewport"` branch ahead of the
  // default path and outgrew the 900-character window, so the order is now read from the handler
  // body: the native capture is attempted, and returns its path, before the first frontend emit.
  const snapshotHandlerStart = tauriSource.search(/fn\s+agent_handle_snapshot\(/);
  const snapshotHandlerEnd = tauriSource.indexOf("fn agent_handle_dump(", snapshotHandlerStart);
  assert.ok(snapshotHandlerStart >= 0 && snapshotHandlerEnd > snapshotHandlerStart, "agent_handle_snapshot must exist");
  const snapshotHandler = tauriSource.slice(snapshotHandlerStart, snapshotHandlerEnd);
  const nativeAttempt = snapshotHandler.search(
    /if let Ok\(path\) = try_native_agent_snapshot\(&subfolder, &label\) \{\s*return \(\s*"200 OK",/,
  );
  const frontendEmit = snapshotHandler.indexOf("emit_agent_snapshot_request(");
  assert.ok(
    nativeAttempt >= 0 && frontendEmit > nativeAttempt,
    "the bridge snapshot endpoint should try backend capture before asking the frontend to run html2canvas",
  );
  assert.match(
    tauriSource,
    /fn\s+emit_agent_snapshot_request[\s\S]{0,700}agent-snapshot-request/,
    "the existing frontend snapshot path should remain as a fallback when native capture is unavailable",
  );
  assert.match(
    tauriSource,
    /fn\s+agent_handle_snapshot[\s\S]{0,2600}emit_agent_snapshot_request/,
    "agent snapshot handling should call the frontend fallback emitter after native capture is unavailable or rejected",
  );
});

test("main window disables WebView2 native occlusion/background renderer freeze (WP-0250)", () => {
  const config = JSON.parse(readRepoFile("src-tauri", "tauri.conf.json")) as {
    app?: { windows?: Array<{ additionalBrowserArgs?: string }> };
  };
  const windows = config.app?.windows ?? [];
  assert.ok(windows.length > 0, "tauri config must declare at least one window");
  const args = windows[0]?.additionalBrowserArgs ?? "";

  // Overriding additionalBrowserArgs replaces wry's defaults, so they must be re-included.
  for (const preserved of ["msWebOOUI", "msPdfOOUI", "msSmartScreenProtection"]) {
    assert.ok(
      args.includes(preserved),
      `additionalBrowserArgs must re-include wry default feature "${preserved}" because setting the field overrides wry's defaults`,
    );
  }
  // Occlusion/background renderer-freeze mitigations (the WP-0250 idle-in-background freeze).
  assert.match(
    args,
    /--disable-features=[^\s]*CalculateNativeWinOcclusion/,
    "must disable Chromium native window occlusion so a backgrounded/occluded window does not freeze the WebView2 renderer",
  );
  for (const flag of [
    "--disable-backgrounding-occluded-windows",
    "--disable-renderer-backgrounding",
    "--disable-background-timer-throttling",
  ]) {
    assert.ok(
      args.includes(flag),
      `additionalBrowserArgs must include ${flag} so an idle background window keeps its main thread + Worker alive`,
    );
  }
});

test("freeze detector keeps one ping outstanding and exposes a reproducible self-test", () => {
  const workerSource = readRepoFile("src", "lib", "freezeDetector.worker.ts");
  const diagnosticsSource = readRepoFile("src", "pages", "DiagnosticsPage.tsx");
  const tauriSource = readDesktopBackendSource();

  assert.match(
    workerSource,
    /const\s+pingOutstanding\s*=\s*lastSentPingId\s*>\s*lastReceivedPongId/,
    "the Worker must name and retain an unanswered ping",
  );
  assert.match(
    workerSource,
    /if\s*\(!pingOutstanding\)\s*\{[\s\S]{0,240}lastSentAt\s*=\s*now[\s\S]{0,180}postMessage/,
    "a new ping timestamp may only be written after the prior ping was answered",
  );
  assert.match(
    tauriSource,
    /DIAGNOSTICS_SKEW_SELF_TEST_REQUESTED\.swap\(false,\s*Ordering::SeqCst\)[\s\S]{0,220}SKEW_SELF_TEST_DELAY_MS/,
    "the real OS-thread heartbeat must consume the one-shot skew self-test request",
  );
  assert.match(
    tauriSource,
    /fn\s+enrich_freeze_event_invoke_context[\s\S]{0,2200}"in_flight_invoke_count"[\s\S]{0,600}"last_invoke"/,
    "freeze rows must carry backend invoke count and last-invoke context",
  );
  assert.match(diagnosticsSource, /data-testid="diagnostics-freeze-self-test"/);
  assert.match(diagnosticsSource, /data-agent-safe-action="true"/);
  assert.match(
    diagnosticsSource,
    /while\s*\(performance\.now\(\)\s*-\s*blockStartedAt\s*<\s*750\)/,
    "the self-test must use a fixed bounded main-thread block long enough to cross the detector threshold",
  );
});
