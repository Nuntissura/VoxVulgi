import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { readEngineSource } from "./support/desktopBackendSource.ts";

const jobsSource = readEngineSource();
const appSource = readFileSync(new URL("../src/App.tsx", import.meta.url), "utf8");
const editorSource = readFileSync(
  new URL("../src/pages/SubtitleEditorPage.tsx", import.meta.url),
  "utf8",
);

test("WP-0216 generates and applies missing source references before pausing", () => {
  // WP-0354: the localization run lives in the SurrealDB engine modules.
  const run = readFileSync(new URL("../../engine/src/surreal_desktop_localization_run.rs", import.meta.url), "utf8");
  const references = readFileSync(new URL("../../engine/src/surreal_desktop_voice_references.rs", import.meta.url), "utf8");
  assert.match(
    run,
    /if !missing\.is_empty\(\) \{\s*if generate_references \{\s*return Ok\(NextStage::VoiceReferences \{[\s\S]{0,200}\}\s*return Ok\(NextStage::VoicePlan\(/,
    "missing speakers get generated source references before the run pauses for a voice plan",
  );
  assert.match(run, /NextStage::VoiceReferences \{ track_id, speaker_keys \} =>\s*self\.desktop_enqueue_source_voice_references\(/);
  assert.match(run, /Self::VoicePlan\(_\) => "voice_plan"/);
  assert.match(references, /VOICE_REFERENCE_JOB_KIND: &str = "generate_source_voice_references_v1"/);
  assert.match(references, /applied_speakers:\$applied/);
  assert.match(run, /Ok\(NextStage::Dub\(track\.id\.clone\(\)\)\)/);
});

test("WP-0218 queues tracked setup with the original request and resumes it", () => {
  assert.match(jobsSource, /queue_voice_setup_for_localization/);
  assert.match(jobsSource, /resume_localization_run: Some\(localization_resume_request_for_dub/);
  assert.match(jobsSource, /stage: "voice_setup"\.to_string\(\)/);
  assert.match(jobsSource, /if let Some\(resume_request\) = p\.resume_localization_run/);
  assert.match(jobsSource, /enqueue_localization_run_v1/);
});

test("WP-0218 keeps setup and repair actions inside Localization", () => {
  assert.match(appSource, /jobs_enqueue_install_phase2_packs_v1/);
  assert.match(appSource, /Set up voice cloning|Repair voice cloning/);
  assert.match(appSource, /Set up now/);
  assert.match(appSource, /Set up later/);
  assert.match(editorSource, /summary\.stage === "voice_setup"/);
});
