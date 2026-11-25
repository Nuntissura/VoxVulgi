import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { join } from "node:path";
import test from "node:test";
import assert from "node:assert/strict";
import { readDesktopBackendSource } from "./support/desktopBackendSource.ts";

const root = fileURLToPath(new URL("..", import.meta.url));

function readRepoFile(...parts: string[]): string {
  return readFileSync(join(root, ...parts), "utf8");
}

test("diagnostics trace storage and writes are bounded", () => {
  const tauri = readDesktopBackendSource();

  assert.match(tauri, /DIAGNOSTICS_TRACE_NORMAL_MAX_BYTES:\s*u64\s*=\s*32\s*\*\s*1024\s*\*\s*1024/);
  assert.match(tauri, /DIAGNOSTICS_TRACE_INCIDENT_MAX_BYTES:\s*u64\s*=\s*64\s*\*\s*1024\s*\*\s*1024/);
  assert.match(tauri, /DIAGNOSTICS_TRACE_QUEUE_CAPACITY:\s*usize\s*=\s*2048/);
  assert.match(
    tauri,
    /sync_channel::<DiagnosticsTraceWriteRequest>\(DIAGNOSTICS_TRACE_QUEUE_CAPACITY\)/,
  );
  assert.match(tauri, /diagnostics_events_dropped/);
  assert.match(tauri, /DIAGNOSTICS_TRACE_ASYNC_WRITE_FAILURES_TOTAL/);
  assert.match(tauri, /async_write_failures_total/);
  const writer = tauri.slice(
    tauri.indexOf("fn diagnostics_trace_queue()"),
    tauri.indexOf("fn append_diagnostics_trace_row_best_effort"),
  );
  assert.match(writer, /record_diagnostics_persistence_failure\(\)/);
  assert.doesNotMatch(writer, /let _ = append_diagnostics_trace_row/);
  assert.match(tauri, /rotate_diagnostics_trace_if_needed/);
  assert.match(tauri, /diagnostics_trace\.1\.jsonl/);
});

test("incident captures correlate panels and expose quiet operator controls", () => {
  const tauri = readDesktopBackendSource();
  const app = readRepoFile("src", "App.tsx");
  const diagnostics = readRepoFile("src", "pages", "DiagnosticsPage.tsx");

  for (const command of [
    "diagnostics_capture_status",
    "diagnostics_capture_panel_transition",
    "diagnostics_capture_panel_transition_cancel",
    "diagnostics_capture_arm",
    "diagnostics_capture_disarm",
  ]) {
    assert.match(tauri, new RegExp(command));
  }
  assert.match(tauri, /incidents["\)]/);
  assert.match(tauri, /manifest\.json/);
  assert.match(app, /const panelSpanId = `panel-\$\{transitionId\}`/);
  assert.match(app, /await invoke\("diagnostics_capture_panel_transition"/);
  assert.match(app, /receipt\.activated_armed_capture[\s\S]*?await invoke\("diagnostics_capture_panel_transition_cancel"/);
  assert.match(app, /if \(panelTransitionSequenceRef\.current !== transitionId\) return;[\s\S]*?beforeCommit\?\.\(\);[\s\S]*?setPage\(next\)/);
  assert.match(tauri, /activate_panel_capture_before_navigation[\s\S]*?diagnostics_capture_envelope\(paths, "panel_switch", &details\)/);
  assert.match(tauri, /root_span_id[\s\S]*?parent_span_id/);
  assert.match(tauri, /panel_activation_precedes_first_destination_command_and_preserves_parent_span/);
  assert.match(app, /mounted_table_rows/);
  assert.match(app, /mounted_controls/);
  assert.match(diagnostics, /Arm next panel switch/);
  assert.match(diagnostics, /Arm next job start/);
  assert.match(diagnostics, /Capture budget/);
});

test("frontend long tasks and watcher WebView correlation remain machine readable", () => {
  const trace = readRepoFile("src", "lib", "diagnosticsTrace.ts");
  const watch = readRepoFile("..", "..", "governance", "scripts", "vv_watch.ps1");

  assert.match(trace, /PerformanceObserver\.supportedEntryTypes/);
  assert.match(trace, /frontend_long_task/);
  assert.match(watch, /webview_descendants/);
  assert.match(watch, /incident_event_count/);
  assert.match(watch, /function Get-WprCapability/);
  assert.match(watch, /capture_started = \$false/);
});

test("request span and invocation identity survive every measured command phase", () => {
  const tauri = readDesktopBackendSource();
  const library = readRepoFile("src", "pages", "LibraryPage.tsx");
  const jobs = readRepoFile("src", "pages", "JobsPage.tsx");

  assert.match(tauri, /"invocation_id": self\.invocation_id,[\s\S]*?"span_id": self\.span_id,[\s\S]*?"request_id": self\.request_id/);
  assert.doesNotMatch(tauri, /"span_id":\s*format!\("invoke-/);
  assert.match(tauri, /struct InvokePhaseRecorder[\s\S]*?invocation_id:\s*u64[\s\S]*?request_id:\s*Option<String>[\s\S]*?span_id:\s*Option<String>/);
  assert.match(tauri, /fn phase_recorder\(&self\)[\s\S]*?invocation_id:\s*self\.invocation_id[\s\S]*?request_id:\s*self\.request_id\.clone\(\)[\s\S]*?span_id:\s*self\.span_id\.clone\(\)/);
  // WP-0354: the measured SurrealDB commands share one helper. It copies the timer's exact
  // invocation context to the blocking thread and records where the time went: the wait for that
  // thread, the store work (named by the command; `db_open_prepare_step_map` and `db_storage`
  // were SQLite phases and no longer describe anything), and the serialization of the answer.
  const helperStart = tauri.indexOf("async fn measured_store<");
  assert.ok(helperStart >= 0, "missing measured_store");
  const helper = tauri.slice(helperStart, tauri.indexOf("#[tauri::command]", helperStart));
  assert.match(helper, /let phase_recorder = timer\.phase_recorder\(\);/, "the helper must copy the exact timer invocation context");
  assert.match(helper, /spawn_blocking\(move \|\| \{\s*phase_recorder\.phase\("dispatch_queue_wait", queued_at\.elapsed\(\)\);/);
  assert.match(helper, /let result = query\(&store\);\s*phase_recorder\.phase\(store_phase, store_started\.elapsed\(\)\);/);
  assert.match(helper, /timer\.phase\("serialization", serialization_started\.elapsed\(\)\);/);
  for (const [command, phase] of Object.entries({
    library_query: "store_request",
    library_query_rows: "store_request",
    library_collection_snapshot: "store_request",
    youtube_subscriptions_archive_stats: "store_request",
    subscription_download_activity: "store_request",
    jobs_overview: "store_request",
    library_download_preflight: "store_and_storage_observation",
    subscription_projections_rebuild: "rebuild_reconciliation",
  })) {
    const start = tauri.indexOf(`async fn ${command}(`);
    assert.ok(start >= 0, `missing ${command}`);
    const next = tauri.indexOf("#[tauri::command]", start + 1);
    const body = tauri.slice(start, next < 0 ? undefined : next);
    assert.match(body, new RegExp(`measured_store\\(&timer, state, "${phase}"`), `${command} missing ${phase}`);
    if (command !== "subscription_projections_rebuild") {
      // The caller's request and span identity reach the timer unchanged.
      assert.match(body, /request_id: Option<String>,\s*span_id: Option<String>,/, `${command} must accept the caller's identity`);
      assert.match(
        body,
        new RegExp(`InvokeTimer::start_with_context\\(\\s*paths(?:\\.inner\\(\\))?\\.clone\\(\\), "${command}", request_id, span_id,?\\s*\\)`),
        `${command} must time with the caller's identity`,
      );
    }
  }
  // The single-flight library projection records its wait for the permit as its own phase.
  assert.match(tauri, /timer\.phase\("projection_permit_wait", permit_requested\.elapsed\(\)\);/);
  // Every completed command is a `command_completed` row; a slow one also a `command_slow` row.
  assert.match(tauri, /impl Drop for InvokeTimer \{[\s\S]*?"command_completed"[\s\S]*?if elapsed_ms >= 500 \{[\s\S]*?"command_slow"/);
  for (const source of [library, jobs]) {
    for (const command of ["library_query", "library_download_preflight", "jobs_overview", "subscription_download_activity"]) {
      const calls = source.match(new RegExp(`invoke<[^>]+>\\("${command}"[\\s\\S]{0,700}?\\}`, "g")) ?? [];
      for (const call of calls) {
        assert.match(call, /requestId/);
        assert.match(call, /spanId/);
      }
    }
  }
});

test("YouTube protection diagnostics keep download and enumeration causally distinct", () => {
  const diagnostics = readRepoFile("src", "pages", "DiagnosticsPage.tsx");
  const snapshot = readRepoFile("src", "lib", "youtubeProtectionSnapshot.ts");
  assert.match(diagnostics, /loadYoutubeProtectionSnapshot<YoutubeProtectionDiagnosticsStatus, YoutubeProtectionDiagnosticsHistory>\("diagnostics", 100\)/);
  assert.match(
    snapshot,
    /requestId: `\$\{owner\}-youtube-protection-download-\$\{suffix\}`,[\s\S]*?spanId: `\$\{owner\}-youtube-protection-download`[\s\S]*?requestId: `\$\{owner\}-youtube-protection-enumeration-\$\{suffix\}`,[\s\S]*?spanId: `\$\{owner\}-youtube-protection-enumeration`/,
  );
  assert.equal((snapshot.match(/contexts\.download/g) ?? []).length, 2);
  assert.equal((snapshot.match(/contexts\.enumeration/g) ?? []).length, 2);
  assert.match(snapshot, /downloadRequestId: contexts\.download\.requestId/);
  assert.match(snapshot, /enumerationRequestId: contexts\.enumeration\.requestId/);
});
