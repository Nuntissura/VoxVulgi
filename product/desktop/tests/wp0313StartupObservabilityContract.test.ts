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

test("startup status is revisioned event-first with a bounded adaptive snapshot fallback", () => {
  const app = readRepoFile("src", "App.tsx");
  const eventListen = app.indexOf('listen<StartupStatus>("voxvulgi://startup-status"');
  const snapshotRead = app.indexOf('invoke<StartupStatus>("startup_status")', eventListen);
  assert.ok(eventListen >= 0, "startup status must subscribe to the governed Tauri event");
  assert.ok(snapshotRead > eventListen, "subscribe must precede the canonical snapshot handshake");
  assert.match(app, /status\.revision\s*<\s*startupRevisionRef\.current/);
  assert.match(app, /Math\.min\(fallbackDelayMs \* 2, 30_000\)/);
  assert.doesNotMatch(
    app.slice(eventListen, snapshotRead + 1000),
    /intervalMs:\s*1200/,
    "the fixed 1.2 second startup poll must not return as the primary transport",
  );
});

test("the headless provider verification route admits one bounded worker flight", () => {
  const tauri = readDesktopBackendSource();
  // WP-0354: the route is served by surreal_desktop_provider_probe.rs. One mutex-guarded flight
  // owns at most one worker; every other request joins it.
  const probe = readRepoFile("src-tauri", "src", "surreal_desktop_provider_probe.rs");
  assert.match(tauri, /endpoint\(BridgeRoute::ProviderVerifyStart, "POST", "\/agent\/provider_verify", true,/);
  assert.match(probe, /static FLIGHT: OnceLock<Mutex<VerificationFlight>>/);
  assert.match(probe, /worker: Option<JoinHandle<Result<\(\), String>>>/);
  assert.match(
    probe,
    /let status = if flight\.worker\.is_some\(\) \{\s*"joined_flight"\s*\} else \{[\s\S]{0,700}flight\.worker = Some\(worker\);\s*"verification_requested"/,
  );
  assert.match(probe, /flight\.request_count = flight\.request_count\.saturating_add\(1\)/);
  assert.match(probe, /Provider verification is headless-only/);
  assert.match(probe, /worker\.join\(\)\.unwrap_or_else\(\|_\| Err\(/, "a panicked worker must end the flight with an error");
  assert.match(probe, /pub\(super\) fn shutdown\(\)[\s\S]{0,300}flight\.closing = true/);
});

test("foreground Diagnostics and Options demand reduces provider verification checkpoints", () => {
  const app = readRepoFile("src", "App.tsx");
  const tauri = readDesktopBackendSource();
  const engine = readRepoFile("..", "engine", "src", "tools.rs");
  assert.match(app, /page !== "diagnostics" && page !== "options"/);
  assert.match(app, /invoke\("provider_verification_foreground_demand"/);
  assert.match(app, /setPressure\(false\)/);
  assert.match(tauri, /fn provider_verification_foreground_demand/);
  assert.match(tauri, /"held_reason": receipt\.held_reason/);
  assert.match(tauri, /"resource_policy": receipt\.resource_policy/);
  assert.match(engine, /PROVIDER_VERIFICATION_FOREGROUND_LEASE_MS: i64 = 5_000/);
  assert.match(engine, /files_completed % 4 == 0/);
  assert.match(engine, /files_completed % 16 == 0/);
  assert.match(engine, /foreground_navigation_job_or_probe_demand/);
  assert.match(engine, /stale generation cannot clear a newer lease/);
});

test("main and Worker heartbeats preserve emitted receive persist and source-ack boundaries", () => {
  const main = readRepoFile("src", "lib", "freezeDetector.ts");
  const worker = readRepoFile("src", "lib", "freezeDetector.worker.ts");
  const tauri = readRepoFile("src-tauri", "src", "lib.rs");
  for (const source of [main, worker]) {
    assert.match(source, /emitted_at_ms/);
    assert.match(source, /source_acknowledged_at_ms/);
    assert.match(source, /acknowledgement_stage/);
    assert.match(source, /queue_dwell_ms/);
    assert.match(source, /queue_overflow/);
    assert.match(source, /sequence_gap/);
  }
  assert.match(tauri, /"persistence_started_at_ms"\.to_string\(\)/);
  assert.match(tauri, /let persisted_at_ms = now_epoch_ms_i64\(\);/);
  assert.match(tauri, /flush_diagnostics_trace_queue/);
  assert.match(tauri, /source_instance/);
  assert.match(tauri, /HEARTBEAT_DUPLICATES_TOTAL/);
  assert.match(tauri, /HEARTBEAT_LATE_TOTAL/);
  assert.match(tauri, /recv_timeout\(Duration::from_secs\(2\)\)/);
});

test("provider verification progress reaches startup revisions during the single flight", () => {
  // WP-0354 R4: restored on the SurrealDB startup (startup_background.rs).
  const tauri = readDesktopBackendSource();
  assert.match(tauri, /const STARTUP_STATUS_EVENT: &str = "voxvulgi:\/\/startup-status"/);
  assert.match(tauri, /tools::youtube_po_provider_verification_progress/);
  assert.match(tauri, /last_provider_revision != Some\(progress\.revision\)/);
  assert.match(tauri, /publish_provider_verification_progress/);
  assert.match(tauri, /files_completed\s*=\s*Some\(progress\.files_completed\)/);
  assert.match(tauri, /bytes_completed\s*=\s*Some\(progress\.bytes_completed\)/);
  assert.match(tauri, /single_flight_32_file_yield_256_file_1ms_checkpoint/);
  assert.match(tauri, /tools::verify_trial_youtube_po_provider_installation\(&verification_paths, &store\)/);
});
