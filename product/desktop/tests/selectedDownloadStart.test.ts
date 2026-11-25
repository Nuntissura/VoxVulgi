import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { shouldOfferSelectedDownloadStart, selectedDownloadStartMessage } from "../src/lib/selectedDownloadStart.ts";
import type { YoutubeGateSnapshot } from "../src/lib/youtubeGateText.ts";
import { readDesktopBackendSource } from "./support/desktopBackendSource.ts";

const normal: YoutubeGateSnapshot = { state: "ready", mode: "normal", hold_reason: null, next_eligible_at_ms: null, cooldown_attempt: 0, entered_at_ms: null };

test("ordinary pacing does not ask to change pause scope, while explicit pause and protection do", () => {
  assert.equal(shouldOfferSelectedDownloadStart(false, normal), false);
  assert.equal(shouldOfferSelectedDownloadStart(false, { ...normal, state: "waiting", hold_reason: "paced_after_youtube_start" }), false);
  assert.equal(shouldOfferSelectedDownloadStart(true, normal), true);
  assert.equal(shouldOfferSelectedDownloadStart(false, { ...normal, mode: "cooldown", state: "waiting" }), true);
  assert.equal(shouldOfferSelectedDownloadStart(false, { ...normal, state: "held", hold_reason: "youtube_auth_circuit_open" }), true);
  assert.equal(shouldOfferSelectedDownloadStart(false, { ...normal, mode: "cooldown", state: "waiting" }, false), false);
  assert.equal(shouldOfferSelectedDownloadStart(true, normal, false), true);
});

test("selection receipts preserve pause scope and never turn held into a download success", () => {
  assert.match(selectedDownloadStartMessage({ rest_paused: true, held: true, hold_reason: "adaptive_youtube_cooldown" }), /other queued work stays paused.*still waiting\. YouTube blocked downloads/);
  assert.match(selectedDownloadStartMessage({ rest_paused: false, held: false, hold_reason: null }), /queue resumes with this selection first.*pacing still applies/);
  assert.match(selectedDownloadStartMessage({ rest_paused: true, held: true, hold_reason: null, next_eligible_at_ms: 1791030621743 }), /still waiting\. YouTube downloads wait for now\..*Next eligible check:/);
});

test("semantic UI and backend explicit selected decisions share hidden runner activation", () => {
  // WP-0354: the queue workers exist or do not (safe mode); an explicit start wakes them. The
  // window command and the agent bridge command reach the same store decision and the same wake.
  const desktop = readDesktopBackendSource();
  const bridge = readFileSync(new URL("../src-tauri/src/surreal_desktop_bridge.rs", import.meta.url), "utf8");
  const body = (name: string) => desktop.slice(desktop.indexOf(`fn ${name}(`)).split("#[tauri::command]")[0];
  assert.match(
    body("jobs_start_selected_downloads"),
    /app\.try_state::<DesktopQueue>\(\)\.ok_or\("Queue workers are disabled in safe mode"\)\?;[\s\S]*store\.desktop_start_selected_downloads\(&paths, &job_ids, &mode\)[\s\S]*queue\.workers\.wake\(\);/,
  );
  assert.match(body("jobs_enqueue_selected_download_batch"), /workers\.enqueue_(?:installed|desktop)_selected_videos\(&paths, urls, &mode/);
  assert.doesNotMatch(body("jobs_enqueue_download_batch"), /desktop_start_selected_downloads|selected_videos/);
  assert.match(bridge, /"jobs_start_selected_downloads" => serde_json::to_value\(store\.desktop_start_selected_downloads\(/);
  const queueCommand = bridge.slice(bridge.indexOf("fn bridge_queue_command("));
  assert.match(queueCommand, /_ => return Err\([\s\S]{0,200}\),\s*\};\s*queue\.workers\.wake\(\);/);
});
