import { readDesktopBackendSource, readEngineSource } from "./support/desktopBackendSource.ts";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import {
  optionsSettingById,
  projectOptionsSettingRuntime,
} from "../src/lib/optionsSettingsRegistry.ts";

const desktopRoot = join(dirname(fileURLToPath(import.meta.url)), "..");
const repoRoot = join(desktopRoot, "..", "..");
const readDesktop = (...parts: string[]) => readFileSync(join(desktopRoot, ...parts), "utf8");
const readRepo = (...parts: string[]) => readFileSync(join(repoRoot, ...parts), "utf8");

// WP-0321 S4: one pacing policy per YouTube lane and two protection modes (normal, cooldown).
// The per-field adaptive baseline/effective overlay, the automatic-protection toggle, and the
// 16-row tuning ladder are gone; base_wait_secs/max_wait_secs replace the ladder.
test("YouTube pacing/protection settings surface is simplified to lanes + two modes", () => {
  const options = readDesktop("src", "pages", "OptionsPage.tsx");
  const snapshot = readDesktop("src", "lib", "youtubeProtectionSnapshot.ts");
  const registry = readDesktop("src", "lib", "optionsSettingsRegistry.ts");
  assert.match(options, /loadYoutubeProtectionSnapshot<YoutubeProtectionStatus, YoutubeProtectionHistory>/);
  assert.match(snapshot, /youtube_protection_snapshot_get/);
  assert.match(options, /type YoutubeProtectionMode = "normal" \| "cooldown"/);
  assert.doesNotMatch(options, /"cautious" \| "conservative"/);
  assert.doesNotMatch(options, /downloaderEffectiveById/);
  assert.doesNotMatch(options, /pacingEffectiveById/);
  assert.doesNotMatch(options, /automatic_protection_enabled/);
  assert.doesNotMatch(registry, /video-archiver\.automatic-protection/);
  assert.match(options, /youtube_protection_return_to_baseline[\s\S]*operation: "download"/);
  assert.match(options, /optionsPersistenceAdapterContract\("youtube_protection_tuning"\)\.canonicalReaderRoute/);
  assert.match(registry, /canonicalReaderRoute: "youtube_protection_tuning_get"/);
  assert.match(options, /youtube_protection_tuning_set/);
  assert.match(options, /youtube_protection_tuning_reset/);
  assert.match(options, /youtube_protection_history_export/);
  assert.match(options, /youtube_protection_history_reset/);
  assert.match(options, /nextYoutubeProtectionMutationGeneration/);
  assert.match(options, /voxvulgi\.youtube-protection-mutation-generation\.v1/);
  assert.match(options, /pacingMutationGenerationRef\.current !== mutationGeneration/);
  assert.match(options, /tuningMutationGenerationRef\.current !== mutationGeneration/);
  assert.match(options, /historyMutationGenerationRef\.current !== mutationGeneration/);
  assert.match(options, /window\.confirm\("Reset retained YouTube protection outcomes/);
  assert.match(registry, /video-archiver\.protection-base-wait/);
  assert.match(registry, /video-archiver\.protection-max-wait/);
  assert.match(options, /base_wait_secs: number/);
  assert.match(options, /max_wait_secs: number/);
  assert.match(options, /async function refreshYoutubeProtectionStatuses/);
});

test("cooldown status line and pacing table reflect the two-mode design", () => {
  const options = readDesktop("src", "pages", "OptionsPage.tsx");
  assert.match(options, /When YouTube blocks downloads/);
  assert.match(options, /state\.mode === "cooldown"/);
  assert.match(options, /cooldown_attempt/);
  assert.match(options, /Retry now|Return to normal/);
  assert.match(options, /How often to check subscriptions/);
  assert.match(options, /options-subscription-pacing-heading/);
  assert.match(options, /sleep_jitter_secs/);
});

test("provider transfer lanes carry sleep_jitter_secs and schema_version 2", () => {
  const options = readDesktop("src", "pages", "OptionsPage.tsx");
  const registry = readDesktop("src", "lib", "optionsSettingsRegistry.ts");
  assert.match(options, /sleep_jitter_secs: number/);
  assert.match(options, /schema_version: 2/);
  assert.match(registry, /\$\{prefix\}-sleep-jitter/);
  assert.match(options, /Wait between downloads \(sec\)|Random extra wait \(sec\)/);
});

test("YouTube download pacing profiles write both lanes and never rewrite preset sleep/fragments/cap", () => {
  const options = readDesktop("src", "pages", "OptionsPage.tsx");
  assert.match(options, /DOWNLOADER_PROFILE_LANES/);
  assert.match(options, /fastest: \{ single: \{ sleep_interval_secs: 5, sleep_jitter_secs: 5, sleep_requests_secs: 1 \}/);
  assert.match(options, /concurrent_fragments: 1, \.\.\.lanes\.single/);
  assert.doesNotMatch(options, /yt_dlp_concurrent_fragments: profile\.concurrent_fragments/);
  assert.doesNotMatch(options, /yt_dlp_sleep_interval: profile\.sleep_interval/);
});

test("normal and cooldown projections preserve saved/dirty truth for lane pacing", () => {
  const fragments = optionsSettingById("youtube-archiver.transfer-single-fragments");
  const normal = projectOptionsSettingRuntime(fragments, {
    draftValue: "1",
    savedBaseline: 1,
    effectiveRuntimeValue: 1,
  });
  assert.equal(normal.dirty, false);
  assert.equal(normal.overlaySource, null);

  const limitRate = optionsSettingById("youtube-archiver.transfer-single-limit-rate");
  const unlimited = projectOptionsSettingRuntime(limitRate, {
    draftValue: "",
    savedBaseline: null,
    effectiveRuntimeValue: null,
    savedBaselineAvailable: true,
    effectiveRuntimeAvailable: true,
  });
  assert.equal(unlimited.dirty, false);
  assert.equal(unlimited.savedBaseline, null);
});

test("Diagnostics exposes bounded history replay transition evidence and runtime epochs", () => {
  const diagnostics = readDesktop("src", "pages", "DiagnosticsPage.tsx");
  const snapshot = readDesktop("src", "lib", "youtubeProtectionSnapshot.ts");
  assert.match(diagnostics, /loadYoutubeProtectionSnapshot/);
  assert.match(snapshot, /youtube_protection_snapshot_get/);
  assert.match(diagnostics, /youtube_protection_history_replay/);
  assert.match(diagnostics, /history replay not run automatically/);
  assert.match(diagnostics, /data-testid=\{`youtube-protection-diagnostics-\$\{operation\}`\}/);
  assert.match(diagnostics, /\["download", "enumeration"\] as const/);
  assert.match(diagnostics, /rollup_event_total/);
  assert.match(diagnostics, /unknown_total/);
  assert.match(diagnostics, /runtime_epoch/);
  assert.match(diagnostics, /evidence_ids\.length/);
});

// These assertions describe the engine/tauri surface groups A and B own for WP-0321 S4. They are
// written against the WP's documented backend contract (base_wait_secs/max_wait_secs, two modes,
// one shared cooldown per sign-in identity, kept canary/probe/return_to_baseline/history/Tauri
// routes) and must be reconciled with groups A/B's actual implementation.
test("engine/tauri surfaces implement the WP-0321 S4 backend contract (coordinate with groups A/B)", () => {
  const engine = readRepo("product", "engine", "src", "youtube_protection.rs");
  const jobs = readEngineSource();
  const tauri = readDesktopBackendSource();
  // WP-0354: `claim_cooldown_canary` (a lease row in SQLite) is part of the SurrealDB queue claim
  // (CLAIM in surreal_trial_work_store.rs) and the policy functions of
  // surreal_trial_youtube_policy.surql. During a cooldown nothing is claimed before the probe is
  // due or while a canary job is running; the job that is claimed becomes the one canary; a
  // canary that is no longer running stops holding the lane; its outcome ends or extends the
  // cooldown.
  const policyFunctions = readRepo("product", "engine", "src", "surreal_trial_youtube_policy.surql");
  assert.match(
    jobs,
    /LET \$canary = \$policy\.mode = 'cooldown';\s*LET \$policy_hold = IF \$canary \{\s*\$policy\.due > \$now OR fn::vv_youtube_canary_active\(\$policy\)\s*\} ELSE \{ false \};/,
  );
  assert.match(jobs, /AND \(\$record\.trial_wait_until_ms \?\? 0\) <= \$now AND \$policy_hold = false/);
  assert.match(
    jobs,
    /IF \$canary \{\s*UPDATE \$policy\.id SET trial_canary_job_id=\$id, trial_canary_attempt=\$attempt,\s*trial_canary_nonce=\$claim_nonce RETURN NONE;\s*\};/,
  );
  assert.match(
    policyFunctions,
    /DEFINE FUNCTION OVERWRITE fn::vv_youtube_canary_active\(\$policy: object\) \{[\s\S]{0,260}RETURN \$owner\.status = 'running' AND \$owner\.attempt_no = \$policy\.trial_canary_attempt\s*AND \$owner\.trial_claim_nonce = \$policy\.trial_canary_nonce;/,
  );
  assert.match(
    policyFunctions,
    /IF \$outcome\.canary \{\s*IF \$mode != 'cooldown' OR \$policy\.trial_canary_job_id != \$job_id\s*OR \$policy\.trial_canary_attempt != \$attempt OR \$policy\.trial_canary_nonce != \$nonce \{\s*RETURN NULL;/,
  );
  assert.match(policyFunctions, /LET \$wait = math::min\(\[\$outcome\.max_wait_ms, \$outcome\.base_wait_ms \* <int>math::pow\(2,math::min\(\[\$failed,21\]\)\)\]\);/);
  // K1: the wait belongs to the provider, operation and credential; the runtime epoch is evidence.
  assert.match(
    policyFunctions,
    /LET \$rows = SELECT \* FROM downloader_policy_state WITH INDEX idx_vv_youtube_policy_scope\s*WHERE provider=\$provider AND operation=\$operation AND auth_fingerprint=\$fingerprint;/,
  );
  // K3: only a refusal counts against the canary; any other failure releases it without doubling.
  assert.match(policyFunctions, /IF \$outcome\.result = 'rate_limited' \{\s*LET \$failed/);
  assert.match(policyFunctions, /IF \$outcome\.result = 'failure' \{[\s\S]{0,260}LET \$due = \$now \+ math::min\(\[\$outcome\.base_wait_ms, 300000\]\);/);
  assert.match(policyFunctions, /after_mode='normal', reason='controlled_canary_success'/);
  assert.match(policyFunctions, /after_mode='cooldown', reason='rate_limited_block'/);
  assert.match(engine, /YoutubeCooldownSettings|YoutubeProtectionTuning/);
  // WP-0354: `reset_policy_history` is `SurrealTrial::desktop_youtube_protection_history_reset`.
  assert.match(jobs, /pub fn desktop_youtube_protection_history_reset\([\s\S]{0,1200}self\.query\(HISTORY_RESET, Value::Object\(params\)\)/);
  assert.match(engine, /runtime_epoch/);
  assert.match(jobs, /adaptive_youtube_cooldown/);
  // WP-0354: the gate label `adaptive_youtube_canary_pending` ("waiting", probe due) is not
  // produced by the SurrealDB desktop. A cooldown is one gate state: held, with the time of the
  // next test download and the attempt number; the canary itself is the claim asserted above.
  assert.match(
    jobs,
    /if policy\.mode == "cooldown" \{\s*gate\.hold_reason = Some\("adaptive_youtube_cooldown"\.into\(\)\);\s*gate\.next_eligible_at_ms = policy\.due;\s*gate\.cooldown_attempt = policy\s*\.cooldown_failed_probe_count\s*\.unwrap_or\(0\)\s*\.saturating_add\(1\);/,
  );
  // WP-0354: not re-pointed. These two hold reasons are matched today only by the gate-emission
  // unit test in jobs.rs; no SurrealDB gate code produces them.
  assert.match(jobs, /youtube_auth_circuit_open/);
  assert.match(jobs, /paced_after_youtube_start/);
  assert.match(jobs, /youtube_po_provider_unavailable/);
  assert.match(tauri, /youtube_protection_status_get/);
  assert.match(tauri, /youtube_protection_return_to_baseline/);
  assert.match(tauri, /youtube_protection_history_get/);
  assert.match(tauri, /youtube_protection_snapshot_get/);
  assert.match(tauri, /youtube_protection_history_replay/);
  assert.match(tauri, /youtube_protection_tuning_get/);
  assert.match(tauri, /youtube_protection_tuning_set/);
  assert.match(tauri, /youtube_protection_history_export/);
  assert.match(tauri, /youtube_protection_history_reset/);
  assert.match(tauri, /run_youtube_protection_mutation/);
  assert.doesNotMatch(tauri, /fn download_presets_set\(/);
});
