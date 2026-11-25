import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { join } from "node:path";
import test from "node:test";
import assert from "node:assert/strict";

const repoRoot = fileURLToPath(new URL("../..", import.meta.url));
const desktopSource = (name: string) =>
  readFileSync(join(repoRoot, "product", "desktop", "src-tauri", "src", name), "utf8");
const engineSource = (name: string) =>
  readFileSync(join(repoRoot, "product", "engine", "src", name), "utf8");

// WP-0354: the bridge and the hidden launch modes live in surreal_desktop_bridge.rs and
// surreal_desktop_mode.rs; the proof itself runs on the SurrealDB store from
// surreal_parity_installed_sources.rs and keeps the shared checks of localization_offline_proof.rs.
const bridge = () => desktopSource("surreal_desktop_bridge.rs");
const mode = () => desktopSource("surreal_desktop_mode.rs");
const sharedProof = () => engineSource("localization_offline_proof.rs");
const storeProof = () => {
  const source = engineSource("surreal_parity_installed_sources.rs");
  const start = source.indexOf("mod offline_localization_proof {");
  assert.ok(start >= 0, "the SurrealDB offline localization proof module must exist");
  return source.slice(start);
};

test("installed localization proof is an isolated headless-only bridge flight", () => {
  const source = bridge();
  assert.match(source, /endpoint\(BridgeRoute::LocalizationProofStart, "POST", "\/agent\/localization_offline_proof"/);
  assert.match(source, /endpoint\(BridgeRoute::LocalizationProofStatus, "GET", "\/agent\/localization_offline_proof"/);
  // Listed and served only for a hidden session; the start also needs the queue workers.
  assert.match(source, /BridgeRoute::LocalizationProofStart => headless && workers_enabled/);
  assert.match(source, /fn localization_proof_paths\(\)/);
  assert.match(source, /is required for installed-app localization proof; refusing the operator profile/);
  assert.match(source, /does not match the active isolated app-data root/);
  assert.match(source, /an installed-app localization proof is already running/);
  assert.match(source, /std::fs::canonicalize\(request\.media_path\.trim\(\)\)/);
  assert.match(source, /this session was started without queue workers/);
  assert.match(source, /desktop_offline_localization_proof_hold\(\)/);
  const lib = desktopSource("lib.rs");
  assert.match(lib, /const AGENT_HEADLESS_BASE_DIR_ENV: &str = "VOXVULGI_AGENT_HEADLESS_BASE_DIR";/);
  assert.match(lib, /must not resolve to the production app-data root/);
});

// WP-0354: the bridge-free one-shot modes (--offline-localization-proof with --proof-media,
// --proof-root and --proof-asr-lang, and --offline-update-preservation-seed) belonged to the
// SQLite desktop and were removed with it (operator decision of 2026-11-24: SurrealDB-only). The
// SurrealDB app has no launch that ends before its bridge: the only hidden launch of the
// installed layout is the installed-profile proof, on an isolated profile.
test("the only hidden launch of the installed layout is the isolated installed-profile proof", () => {
  const source = mode();
  assert.match(source, /INSTALLED_PROOF_FLAG: &str = "--surreal-installed-profile-proof"/);
  assert.match(source, /Installed-profile proof accepts only its explicit isolated launch flag/);
  assert.match(source, /Installed SurrealDB startup does not accept test-profile options/);
  assert.match(source, /Use the installed-profile proof flag with an isolated profile override/);
  assert.match(source, /Migration profile overlaps installed application data/);
  assert.match(source, /Installed-profile proof runtime resolves outside the copy/);
  assert.match(source, /let local_data = profile\.join\("installed_local_app_data"\);/);
  for (const file of ["lib.rs", "surreal_desktop_mode.rs", "surreal_desktop_bridge.rs", "main.rs"]) {
    assert.doesNotMatch(
      desktopSource(file),
      /offline-localization-proof|offline-update-preservation-seed|--proof-root|--seed-root/,
      `${file} must not keep a removed one-shot mode`,
    );
  }
  const acceptance = readFileSync(
    join(repoRoot, "offline-installer-runtime", "scripts", "test_offline_full_installer_runtime.ps1"),
    "utf8",
  );
  assert.match(acceptance, /ArgumentList\.Add\('--surreal-installed-profile-proof'\)/);
});

// WP-0354: terminal_status.json, the proof-root mutex and the FILE_ID_INFO ownership receipts were
// written by the removed one-shot process. The bridge flight keeps its state in the bridge status
// and publishes the summary and the four artifacts into one new run folder of the profile.
test("proof flight output is one new run folder inside the isolated profile", () => {
  const source = storeProof();
  assert.match(source, /offline proof run id must be exactly 32 hexadecimal characters/);
  assert.match(source, /offline proof start timestamp is invalid/);
  assert.match(source, /\.join\("diagnostics"\)\s*\.join\("offline_localization_proof"\)\s*\.join\(format!\("run_\{\}", now_ms\(\)\)\)/);
  assert.match(source, /offline proof output must stay inside the isolated app-data root/);
  assert.match(source, /std::fs::create_dir\(&proof_dir\)/);
  for (const name of [
    "proof_summary.json",
    "localized_dub.wav",
    "localized_dub.mkv",
    "localization_export.zip",
    "voice_report.json",
  ]) {
    assert.match(source, new RegExp(name.replaceAll(".", "\\.")));
  }
  assert.doesNotMatch(source, /terminal_status\.json/);
  for (const field of [
    "schema_version",
    "outcome",
    "proof_run_id",
    "proof_started_at_ms",
    "proof_batch_ids",
    "engine_version",
    "app_base_dir",
    "media_sha256",
    "proof_summary_path",
  ]) {
    assert.match(source, new RegExp(`\\b${field}\\b`));
  }
  // A proof copy must be byte-identical to the output its job committed.
  assert.match(source, /proof artifact does not match the output job \{\} committed/);
  assert.match(source, /voice proof report does not match the report its job committed/);
  const status = desktopSource("lib.rs");
  assert.match(status, /fn agent_localization_offline_proof_status\(\)/);
});

test("installed localization proof uses local orchestrator stages and refuses dependency installation", () => {
  const source = storeProof();
  assert.match(source, /desktop_import_local_file\(paths, &canonical_media, true, false\)/);
  assert.match(source, /desktop_start_localization_run\(paths, run_request\(\)\)/);
  assert.match(source, /separation_backend: Some\("demucs"\.to_string\(\)\)/);
  assert.match(
    source,
    /const REQUIRED: \[&str; 8\] = \[\s*ASR_JOB_KIND, TRANSLATION_JOB_KIND, DIARIZATION_JOB_KIND, DEMUCS_JOB_KIND,\s*DUB_JOB_KIND, MIX_JOB_KIND, MUX_JOB_KIND, EXPORT_PACK_JOB_KIND,\s*\];/,
  );
  for (const [file, constant, jobType] of [
    ["surreal_desktop_asr.rs", "ASR_JOB_KIND", "asr_local"],
    ["surreal_desktop_translation.rs", "TRANSLATION_JOB_KIND", "translate_local"],
    ["surreal_desktop_diarization.rs", "DIARIZATION_JOB_KIND", "diarize_local_v1"],
    ["surreal_desktop_dub.rs", "DEMUCS_JOB_KIND", "separate_audio_demucs_v1"],
    ["surreal_desktop_dub.rs", "DUB_JOB_KIND", "dub_voice_preserving_v1"],
    ["surreal_desktop_dub.rs", "MIX_JOB_KIND", "mix_dub_preview_v1"],
    ["surreal_desktop_dub.rs", "MUX_JOB_KIND", "mux_dub_preview_v1"],
    ["surreal_desktop_dub.rs", "EXPORT_PACK_JOB_KIND", "export_pack_v1"],
  ]) {
    assert.match(engineSource(file), new RegExp(`const ${constant}: &str = "${jobType}";`));
  }
  assert.match(source, /OfflineEnvironmentGuard::apply\(\)/);
  assert.match(source, /let asr_model_id = preflight\(paths\)\?;/);
  assert.doesNotMatch(source, /install_(ffmpeg|python|demucs|diarization|tts|voice_clone|model)/);
  assert.match(source, /eq_ignore_ascii_case\("mkv"\)/);
  assert.doesNotMatch(source, /eq_ignore_ascii_case\("mp4"\)/);

  const shared = sharedProof();
  assert.match(shared, /HF_HUB_OFFLINE/);
  assert.match(shared, /PIP_NO_INDEX/);
  assert.match(shared, /cosyvoice_pack_status/);
  assert.match(shared, /verify_model_by_id/);
  assert.doesNotMatch(shared, /install_(ffmpeg|python|demucs|diarization|tts|voice_clone|model)/);
  assert.match(shared, /extension\(\)[\s\S]{0,180}eq_ignore_ascii_case\("mkv"\)/);
  assert.doesNotMatch(shared, /eq_ignore_ascii_case\("mp4"\)/);
});

test("proof receipt atomically publishes semantically validated current-flight artifacts", () => {
  const shared = sharedProof();
  assert.match(shared, /proof_summary\.json/);
  assert.match(shared, /sha256_file/);
  assert.match(shared, /fn publish_proof_artifact_atomic/);
  assert.match(shared, /fn publish_proof_json_atomic/);
  assert.match(shared, /create_new\(true\)/);
  assert.match(shared, /sync_all\(\)/);
  assert.match(shared, /fn validate_proof_mkv/);
  assert.match(shared, /fn validate_proof_export_zip/);
  assert.match(shared, /producer_job_id/);
  assert.match(shared, /metadata\.len\(\) == 0/);

  const source = storeProof();
  assert.match(source, /publish_proof_artifact_atomic\(&mux_path, &copied_mux, &proof_run_id, &mux_job\.id/);
  assert.match(source, /validate_proof_mkv\(paths, path\)/);
  assert.match(source, /validate_proof_export_zip\(path\)/);
  assert.match(source, /publish_proof_json_atomic\(&governed_voice_report, &copied_voice_report, &proof_run_id, &voice_job\.id\)/);
  assert.match(source, /proof_batch_ids/);
  assert.match(source, /import job is not bound to the current proof flight/);
  assert.match(source, /offline localization proof stages are not bound to current proof-owned batches/);
  assert.match(source, /proof job lacks current-flight timestamps/);
  assert.match(source, /"import_local"\.to_string\(\)/);
  assert.match(source, /mux: mux_artifact/);
  assert.match(source, /mix: mix_artifact/);
  assert.match(source, /export_pack: export_artifact/);
  assert.match(source, /voice_report: voice_artifact/);
});
