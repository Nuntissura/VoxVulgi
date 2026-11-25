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

test("Localization Studio entry checks voice-cloning pack readiness before dub runs", () => {
  const appSource = readRepoFile("src", "App.tsx");

  assert.match(
    appSource,
    /tools_tts_neural_local_v1_status/,
    "Localization entry must read the Kokoro/Neural TTS status directly, not rely on Diagnostics.",
  );
  assert.match(
    appSource,
    /tools_tts_voice_preserving_local_v1_status/,
    "Localization entry must read the voice-preserving pack status directly, not rely on Diagnostics.",
  );
  assert.match(
    appSource,
    /voiceSetupBlocksDubRun/,
    "Localization start controls must block English dub runs while required voice-cloning packs need install or repair.",
  );
  assert.match(
    appSource,
    /Set up voice cloning|Repair voice cloning/,
    "Localization entry must show a non-technical setup or repair action instead of letting voice cloning fail downstream.",
  );
  assert.match(
    appSource,
    /jobs_enqueue_install_phase2_packs_v1/,
    "Localization entry must queue the durable Phase 2 install job so setup and repair have progress and recovery records.",
  );
  assert.match(
    appSource,
    /voiceSetupJob/,
    "Localization entry must track the queued setup job so users can see setup progress from the page.",
  );
  assert.doesNotMatch(
    appSource,
    /Set up voice cloning now\?|Repair voice cloning now\?|tools_tts_voice_preserving_local_v1_install/,
    "Localization setup must not rely on a foreground confirmation dialog or untracked direct repair command.",
  );
});

test("WP-0235 setup gate is explicit, session-scoped, keyboard dismissible, and manifest-estimated", () => {
  const appSource = readRepoFile("src", "App.tsx");
  const persistSource = readRepoFile("src", "lib", "persist.ts");
  const tauriSource = readDesktopBackendSource();
  const manifestSource = readRepoFile(
    "..",
    "engine",
    "resources",
    "tooling",
    "phase2_setup_estimate.json",
  );

  assert.match(appSource, /tools_phase2_packs_setup_estimate/);
  assert.match(tauriSource, /fn tools_phase2_packs_setup_estimate/);
  assert.match(manifestSource, /"schema_version": 1[\s\S]{0,120}"download_bytes": 3000000000/);
  assert.doesNotMatch(appSource, /About 3 GB download/);
  assert.match(persistSource, /safeSessionStorageGet[\s\S]*safeSessionStorageSet[\s\S]*safeSessionStorageRemove/);
  assert.match(appSource, /VOICE_SETUP_LATER_SESSION_KEY/);
  assert.match(appSource, /event\.key !== "Escape"[\s\S]{0,180}deferVoiceCloningSetup/);
  assert.match(appSource, /Set up later/);
  assert.match(appSource, /data-testid="localization-voice-setup-deferred"[\s\S]*?Set up now/);
  assert.match(appSource, /data-agent-safe-action="true"[\s\S]*?Set up now/);
  assert.match(appSource, /data-agent-safe-action="true"[\s\S]*?deferVoiceCloningSetup/);
  assert.match(appSource, /role="region"[\s\S]{0,120}aria-labelledby="localization-voice-setup-title"/);
  assert.match(appSource, /What to try next[\s\S]{0,500}Repair voice cloning/);
  assert.match(appSource, /onClick=\{onOpenDiagnostics\}>Advanced setup options<\/button>/);
});

test("Localization Studio readiness loads when page is visible even without window focus", () => {
  const appSource = readRepoFile("src", "App.tsx");

  assert.match(
    appSource,
    /const pageVisible = visible !== false/,
    "Localization needs a focus-independent pageVisible flag for headless agent and background-window startup.",
  );
  assert.match(
    appSource,
    /if \(!pageVisible\) return;[\s\S]{0,120}refreshVoiceSetupStatus/,
    "voice cloning readiness must load for the visible Localization page even when document focus is false.",
  );
});

test("Localization item bootstrap does not refetch base data when deferred context changes", () => {
  const editorSource = readRepoFile("src", "pages", "SubtitleEditorPage.tsx");

  assert.match(
    editorSource,
    /const loadDeferredContextRef = useRef\(loadDeferredContext\);[\s\S]{0,180}loadDeferredContextRef\.current = loadDeferredContext/,
    "The item bootstrap must call the latest deferred loader without depending on its data-sensitive callback identity.",
  );
  assert.match(
    editorSource,
    /deferredTimer = window\.setTimeout\(\(\) => \{\s*void loadDeferredContextRef\.current\(\)/,
    "Deferred item context must be scheduled through the stable ref.",
  );
  assert.doesNotMatch(
    editorSource,
    /refreshItemJobs,\s*loadDeferredContext,\s*loadTrack/,
    "Changing tracks or speaker settings must not restart base item loading and fan out item_outputs/jobs_list_for_item calls.",
  );
});

test("Localization item bootstrap establishes Jobs projection before read fan-out", () => {
  const editorSource = readRepoFile("src", "pages", "SubtitleEditorPage.tsx");
  const bootstrapStart = editorSource.indexOf("setBusy(true);");
  const jobsRead = editorSource.indexOf("refreshItemJobs()", bootstrapStart);
  const fanOut = editorSource.indexOf("Promise.all([", bootstrapStart);
  const fanOutEnd = editorSource.indexOf(".then(async ([nextItem, nextTracks])", fanOut);

  assert.ok(bootstrapStart > 0 && jobsRead > bootstrapStart, "item bootstrap Jobs read must exist");
  assert.ok(
    jobsRead < fanOut,
    "jobs_list_for_item must settle before the remaining editor reads fan out under host load",
  );
  assert.doesNotMatch(
    editorSource.slice(fanOut, fanOutEnd),
    /refreshItemJobs\(\)/,
    "the protected Jobs read must not be reintroduced into the concurrent bootstrap fan-out",
  );
});

test("Localization Studio does not render stale failed dub progress as active progress", () => {
  const appSource = readRepoFile("src", "App.tsx");
  const tauriSource = readDesktopBackendSource();

  assert.match(
    appSource,
    /if \(status\.last_error\) return "Retry needed";/,
    "A failed historic localization job should ask for a retry, not imply the item or voice setup needs repair.",
  );
  assert.doesNotMatch(
    tauriSource,
    /Some\(job\.progress\.clamp\(0\.0,\s*1\.0\)\),\s*Some\(detail\)/,
    "Failed localization jobs must not return their old progress value to the home meter; stale 5% failures look like active work.",
  );
});

test("Localization Studio output actions open actual generated artifacts", () => {
  const appSource = readRepoFile("src", "App.tsx");

  assert.match(
    appSource,
    /recentItemOutputsById/,
    "Localization home must retain item output details instead of reducing them to a status label.",
  );
  assert.match(
    appSource,
    /latest_translated_en_track_path/,
    "Open sub location must use the actual translated subtitle track path when it exists.",
  );
  assert.match(
    appSource,
    /mux_dub_preview_v1_mp4_path/,
    "Open dub must use the actual muxed preview path when it exists.",
  );
  assert.match(
    appSource,
    /openLocalizationPath/,
    "Localization open actions must surface shell-open failures instead of swallowing them.",
  );
  assert.doesNotMatch(
    appSource,
    /onClick=\{\(\) => revealPath\(subtitlePath\)\.catch\(\(\) => undefined\)\}/,
    "Open sub location must not silently reveal a computed export path that may not exist.",
  );
  assert.doesNotMatch(
    appSource,
    /onClick=\{\(\) => openPathBestEffort\(dubPath\)\.catch\(\(\) => undefined\)\}/,
    "Open dub must not silently open a computed export path that may not exist.",
  );
});

test("Localization home does not mark source-audio fallback dub mixes as ready", () => {
  const appSource = readRepoFile("src", "App.tsx");
  const tauriSource = readDesktopBackendSource();

  assert.match(
    tauriSource,
    /latest_mix_job_used_source_audio_fallback/,
    "Tauri output summaries must inspect mix logs for source_audio_fallback.",
  );
  assert.match(
    tauriSource,
    /dub_needs_separation/,
    "A dub mixed over original source audio must be reported as needing separation, not preview-ready.",
  );
  assert.match(
    appSource,
    /outputs\.deliverable_exists/,
    "Localization home must only expose preview actions when the backend says the deliverable is valid.",
  );
  assert.match(
    appSource,
    /outputs\.mux_dub_preview_v1_mkv_exists/,
    "Localization home must prefer the managed MKV deliverable while legacy MP4 remains readable.",
  );
});

test("Item voice plans select a native managed backend and preserve comparable manifests", () => {
  const editorSource = readRepoFile("src", "pages", "SubtitleEditorPage.tsx");
  const jobsSource = readEngineSource();
  const tauriSource = readDesktopBackendSource();
  const fullInstallerScript = readRepoFile(
    "..",
    "..",
    "offline-installer-runtime",
    "scripts",
    "build_offline_full_installer.ps1",
  );
  const fullInstallerDefinition = readRepoFile(
    "..",
    "..",
    "offline-installer-runtime",
    "installer",
    "VoxVulgi_offline_full.iss",
  );

  assert.match(
    editorSource,
    /aria-label="Preferred managed voice backend"/,
    "The item voice plan must expose a direct managed backend selector.",
  );
  assert.match(
    editorSource,
    /className=\{`loc-workspace-rail-stage\$\{isSelected \? " is-selected" : ""\}`\}[\s\S]{0,160}aria-pressed=\{isSelected\}/,
    "Workspace stages must expose semantic pressed state so the headless agent bridge can safely select Voice plan.",
  );
  assert.match(
    editorSource,
    /trimOrNull\(itemVoicePlanBackendId\)/,
    "Saving the item plan must persist the operator's selected backend.",
  );
  assert.match(
    editorSource,
    /itemVoicePlan && \(!itemVoicePlanBackendDirty \|\| existingPreferredIsExperimental\)[\s\S]*itemVoicePlan\.preferred_backend_id/,
    "Saving unrelated plan fields must preserve an unchanged experimental preference.",
  );
  assert.match(
    editorSource,
    /itemVoicePlanBackendDirty && existingPreferredIsExperimental[\s\S]*selectedManagedBackend/,
    "Changing the managed selector must update an experimental plan's managed fallback without replacing its preference.",
  );
  // WP-0354: `resolve_managed_dub_backend_id` is now `isolated_managed_backend`
  // (jobs_dub_render.rs), the first step of the SurrealDB dub render. Same order: the explicit
  // pipeline backend, else the saved item plan's preferred, else its fallback backend, and only
  // then the pack-readiness checks.
  assert.match(
    jobsSource,
    /let plan = self\.desktop_localization_voice_plan\(item_id\)[\s\S]{0,200}dub_render::render_isolated_voice\(paths, dub_render::IsolatedVoiceRender \{\s*item_id, track_id, document:&document, settings, plan, pipeline:&params\.pipeline,/,
    "The dub render must receive the saved item plan and the job's pipeline options.",
  );
  assert.match(
    jobsSource,
    /fn render_isolated_voice\([\s\S]{0,160}\{\s*let backend = isolated_managed_backend\(paths, render\.plan\.as_ref\(\), render\.pipeline\)\?;/,
    "The dub render must resolve its backend before any other work.",
  );
  const backendStart = jobsSource.indexOf("fn isolated_managed_backend(");
  const backendEnd = jobsSource.indexOf("pub(crate) fn owned_voice_output(", backendStart);
  assert.ok(backendStart >= 0 && backendEnd > backendStart, "isolated_managed_backend must exist");
  const backendBlock = jobsSource.slice(backendStart, backendEnd);
  assert.match(
    backendBlock,
    /let explicit = pipeline\.tts_backend_id\.as_deref\(\)\.map\(\|raw\| \{\s*canonical_managed_dub_backend_id\(raw\)\.ok_or_else\([\s\S]{0,200}\}\)\.transpose\(\)\?;\s*let requested = explicit\.or_else\(\|\| plan\.and_then\(\|plan\| \{\s*plan\.preferred_backend_id\.as_deref\(\)\.and_then\(canonical_managed_dub_backend_id\)\s*\.or_else\(\|\| plan\.fallback_backend_id\.as_deref\(\)\.and_then\(canonical_managed_dub_backend_id\)\)/,
    "Dub rendering must resolve the saved item plan before checking pack readiness.",
  );
  const requestedAt = backendBlock.indexOf("let requested = explicit.or_else(");
  for (const readiness of ["tools::cosyvoice_pack_status(paths)", "tools::tts_voice_preserving_local_v1_pack_status(paths)"]) {
    assert.ok(backendBlock.indexOf(readiness) > requestedAt, `${readiness} must be checked after the plan is resolved`);
  }
  // WP-0354: the per-backend `tts_preview/<backend>/manifest.json` directory became one
  // `native_dub/<uuid>/manifest.json` directory per render, published as a dub artifact that
  // carries its backend; the item's outputs and the mix keep one current render per backend and
  // variant, so renders of different managed backends stay side by side for comparison.
  assert.match(
    jobsSource,
    /localization_owned_directory\(paths, &\["derived", "items", item_id, "native_dub"\]\)[\s\S]{0,120}let directory = parent\.join\(Uuid::new_v4\(\)\.to_string\(\)\);/,
  );
  assert.match(jobsSource, /let manifest_path = render\.directory\.join\("manifest\.json"\);/);
  assert.match(
    jobsSource,
    /let backend = matches!\(artifact\.kind\.as_str\(\), "background" \| "render"\)\s*\.then\(\|\| artifact\.backend\.clone\(\)\)\.flatten\(\);[\s\S]{0,160}if !seen\.insert\(\(artifact\.kind\.clone\(\), artifact\.variant_key\.clone\(\), backend, track\)\) \{/,
    "Each managed backend must retain a separate render manifest for benchmark comparison.",
  );
  assert.match(
    jobsSource,
    /let backend = jobs::canonical_tts_backend_id\(artifact\.backend\.as_deref\(\)\.unwrap_or\(""\)\);[\s\S]{0,260}if !seen\.insert\(\(backend\.clone\(\), variant\.clone\(\)\)\) \{ continue; \}/,
  );
  // WP-0354: the follow-up stages no longer re-read a pipeline backend id; they take the exact
  // render artifact as input and carry its backend forward (render -> mix -> mux). A mix that
  // must choose between renders prefers the pipeline's backend, else the item plan's.
  assert.match(
    jobsSource,
    /let backend = rendered\.manifest\["backend"\]\.as_str\(\)\.map\(ToOwned::to_owned\);[\s\S]{0,900}\("render", rendered\.manifest_path, backend\)/,
  );
  assert.match(jobsSource, /\("mix", result\.mixed, render\.backend\)/, "Dub follow-ups must retain the exact backend resolved for the render.");
  assert.match(jobsSource, /\("mux", path, mix\.backend\)/, "Dub follow-ups must retain the exact backend resolved for the render.");
  const mixInputStart = jobsSource.indexOf("fn mix_render_input(");
  const mixInputEnd = jobsSource.indexOf("fn mix_item_artifacts(", mixInputStart);
  assert.ok(mixInputStart >= 0 && mixInputEnd > mixInputStart, "mix_render_input must exist");
  const mixInput = jobsSource.slice(mixInputStart, mixInputEnd);
  assert.match(
    mixInput,
    /let preferred = params\.pipeline\.tts_backend_id\.as_deref\(\)[\s\S]{0,260}\.and_then\(\|plan\| plan\.preferred_backend_id\)/,
  );
  assert.match(mixInput, /Some\(preferred\) if candidate\.backend == preferred => 1000,/);
  assert.match(
    jobsSource,
    /let manifest = build_voice_manifest\(render\.document, &settings, &segments, &report,\s*&backend, render\.item_id, render\.track_id\);/,
    "The manifest must identify the backend that actually rendered the audio.",
  );
  assert.match(jobsSource, /TtsManifest \{\s*schema_version: 1,\s*backend: backend\.to_owned\(\),/);
  // WP-0354: the inventory is built from the item's dub artifacts (`copied_dub_artifacts`); a
  // render whose backend is cosyvoice keeps its own id and the managed dub rerun path.
  assert.match(
    tauriSource,
    /"render" => match artifact\.backend\.clone\(\)\.as_deref\(\) \{\s*Some\("cosyvoice"\) => push\(\s*"tts_cosyvoice_manifest", "TTS manifest \(CosyVoice 2\)", "TTS", ArtifactKind::TtsManifest,\s*"dub_voice_preserving_v1", ArtifactRerunKind::DubVoicePreservingV1, artifact\.path, None, artifact\.backend,\s*\),/,
    "CosyVoice artifacts must remain in the managed dub inventory and rerun path.",
  );
  assert.match(
    fullInstallerScript,
    /cosyvoice\\wetext\\en\\tn\\tagger\.fst[\s\S]*cosyvoice\\wetext\\zh\\tn\\verbalizer\.fst/,
    "The full-offline installer gate must verify the exact app-local wetext graph.",
  );
  assert.doesNotMatch(
    fullInstallerDefinition,
    /\.cache\\modelscope|wetext_offline\.py/,
    "The public installer must not depend on an external user-profile cache or a site-packages overlay.",
  );
  // WP-0354: the SQLite desktop listed experimental backends through a separate scanner ("TTS
  // experiments", ArtifactRerunKind::ExperimentalVoiceBackendRenderV1) that skipped the managed
  // directories (`"dub_voice_preserving_v1" | "cosyvoice"`), so managed and experimental outputs
  // were never mixed up. On SurrealDB an experimental render is a `render` dub artifact like the
  // managed ones; the artifact inventory keeps them apart by the artifact's backend.
  assert.match(
    tauriSource,
    /Some\(backend\) if !matches!\(backend, "openvoice_v2" \| "pyttsx3_v1" \| "tts_neural_local_v1"\) => push\(\s*&format!\("tts_manifest_backend_\{backend\}"\), &format!\("TTS manifest \(\{backend\}\)"\), "TTS experiments",\s*ArtifactKind::TtsManifest, "experimental_voice_backend_render_v1",\s*ArtifactRerunKind::ExperimentalVoiceBackendRenderV1,/,
    "The artifact inventory must list an experimental backend's render as an experiment, not as a managed OpenVoice or CosyVoice manifest.",
  );
  assert.match(
    tauriSource,
    /Some\("cosyvoice"\) => push\(\s*"tts_cosyvoice_manifest", "TTS manifest \(CosyVoice 2\)", "TTS", ArtifactKind::TtsManifest,\s*"dub_voice_preserving_v1", ArtifactRerunKind::DubVoicePreservingV1,/,
  );
});
