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
  // WP-0354: on SurrealDB the voice pack install is the `voice_setup` stage of the run that
  // reached dubbing without its pack. The job carries the request to restart with, and the run
  // continues from the item's newest subtitles when the install has finished.
  const run = readFileSync(new URL("../../engine/src/surreal_desktop_localization_run.rs", import.meta.url), "utf8");
  const jobTypes = readFileSync(new URL("../../engine/src/surreal_parity_job_types.rs", import.meta.url), "utf8");
  const install = readFileSync(new URL("../../engine/src/surreal_parity_job_types/phase2.rs", import.meta.url), "utf8");
  // The run asks the renderer's own backend selection, and only where the dub would start.
  assert.match(
    run,
    /if !crate::jobs::dub_render::managed_voice_backend_installed\(paths, plan\.as_ref\(\)\) \{\s*return Ok\(NextStage::VoiceSetup\);\s*\}\s*Ok\(NextStage::Dub\(track\.id\.clone\(\)\)\)/,
  );
  assert.match(run, /pub\(crate\) const VOICE_SETUP_STAGE: &str = "voice_setup";/);
  assert.match(run, /Self::VoiceSetup => VOICE_SETUP_STAGE/);
  assert.match(
    run,
    /NextStage::VoiceSetup => self\.desktop_enqueue_voice_setup_for_localization\(\s*&item, localization_resume_request_for_dub\(&context\.request\), context,/,
  );
  assert.match(run, /fn localization_resume_request_for_dub\([\s\S]{0,400}output_mode: Some\("dub"\.to_string\(\)\)/);
  // Queued as a tracked job of the run's own batch, in the same transaction as the stage.
  assert.match(jobTypes, /pub\(crate\) fn desktop_enqueue_voice_setup_for_localization\(/);
  assert.match(jobTypes, /InstallPhase2Params \{ resume_localization_run: Some\(resume\), force: false \}/);
  assert.match(jobTypes, /batch_id: Some\(context\.batch_id\.as_str\(\)\), params, followup: None,\s*\}, Some\(\(VOICE_SETUP_STAGE, context\)\)\)/);
  // The install restarts the request it carries, and the run goes on after it.
  assert.match(install, /if let Some\(request\) = params\.resume_localization_run \{[\s\S]{0,500}self\.desktop_start_localization_run\(paths, request\)/);
  assert.match(run, /VOICE_SETUP_STAGE => self\.desktop_stage_after_voice_setup\(paths, &context\.request\),/);
  // A pack that is still missing afterwards ends the run with the reason instead of looping.
  assert.match(run, /NextStage::VoiceSetup => Err\(\s*"Voice cloning setup finished, but its voice pack is still not installed/);
  assert.match(jobsSource, /Voice cloning needs a one-time setup\. VoxVulgi queued it and will continue this localization run automatically when setup finishes\./);
});

test("WP-0218 keeps setup and repair actions inside Localization", () => {
  assert.match(appSource, /jobs_enqueue_install_phase2_packs_v1/);
  assert.match(appSource, /Set up voice cloning|Repair voice cloning/);
  assert.match(appSource, /Set up now/);
  assert.match(appSource, /Set up later/);
  assert.match(editorSource, /summary\.stage === "voice_setup"/);
});
