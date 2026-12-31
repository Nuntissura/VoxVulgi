import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { join } from "node:path";
import test from "node:test";
import assert from "node:assert/strict";
import {
  OPTIONS_MODULES,
  OPTIONS_SETTINGS_REGISTRY,
  effectiveRecurringPacingInterval,
  executeOptionsModuleReset,
  optionsCredentialDraftValue,
  optionsPersistenceAdapterContract,
  optionsSettingById,
  projectOptionsSettingRuntime,
  previewOptionsModuleReset,
  redactOptionsSettingValue,
  searchOptionsSettings,
  settingsForOptionsModule,
  validateOptionsSettingsRegistry,
} from "../src/lib/optionsSettingsRegistry.ts";

const root = fileURLToPath(new URL("..", import.meta.url));

function readRepoFile(...parts: string[]): string {
  return readFileSync(join(root, ...parts), "utf8");
}

test("Options registry exposes every governed module with stable unique settings", () => {
  assert.deepEqual(OPTIONS_MODULES.map((module) => module.id), [
    "manual",
    "general",
    "localization",
    "video_archiver",
    "instagram_archiver",
    "tiktok_archiver",
    "image_archive",
    "media_library",
    "sourcebook",
    "jobs",
    "diagnostics",
  ]);
  assert.deepEqual(validateOptionsSettingsRegistry(), []);
  assert.equal(new Set(OPTIONS_SETTINGS_REGISTRY.map((setting) => setting.id)).size, OPTIONS_SETTINGS_REGISTRY.length);
  // WP-0321 S4: lanes gained sleep_jitter_secs; protection tuning shrank to base/max wait.
  // WP-0322: added the subscription-export backup-folder setting.
  // WP-0355: the browser and pasted-cookie sign-in settings were removed (sign-in window only).
  assert.equal(settingsForOptionsModule("video_archiver").length, 23);
  assert.equal(settingsForOptionsModule("jobs").length, 10);
  assert.equal(settingsForOptionsModule("diagnostics").length, 7);
  assert.equal(settingsForOptionsModule("sourcebook").length, 1);
  const sourcebookStorage = optionsSettingById("diagnostics.sourcebook-data-root");
  assert.equal(sourcebookStorage.module, "sourcebook");
  assert.equal(sourcebookStorage.section, "Storage");
  assert.equal(sourcebookStorage.persistence.adapter, "sourcebook_data_root");
  assert.equal(settingsForOptionsModule("instagram_archiver").length, 12);
  assert.equal(settingsForOptionsModule("tiktok_archiver").length, 14);
});

test("registry rejects an available module with no governed settings", () => {
  const modules = [{
    id: "jobs" as const,
    label: "Jobs",
    description: "test",
    available: true,
    productId: "jobs",
    testId: "jobs",
  }];
  assert.deepEqual(validateOptionsSettingsRegistry(modules, []), ["available module has no registered settings: jobs"]);
  assert.deepEqual(validateOptionsSettingsRegistry([{ ...modules[0], available: false }], []), []);
});

test("registry consumes writer ownership and restart justification metadata", () => {
  const base = optionsSettingById("general.font-scale");
  const modules = [OPTIONS_MODULES.find((module) => module.id === "general")!];
  assert.deepEqual(validateOptionsSettingsRegistry(modules, [{ ...base, writerSurface: "jobs" }]), [
    "registered setting writer must be Options: general.font-scale",
  ]);
  assert.deepEqual(validateOptionsSettingsRegistry(modules, [{ ...base, restartRequirement: "app_restart" }]), [
    "restart requirement needs a reason: general.font-scale",
  ]);
  assert.deepEqual(validateOptionsSettingsRegistry(modules, [{ ...base, restartRequirement: "app_restart", restartReason: "Loaded only during application startup." }]), []);
});

test("registry owns canonical readers and rejects duplicate persistence routes", () => {
  assert.equal(optionsPersistenceAdapterContract("youtube_auth").canonicalReaderRoute, "config_youtube_auth_get");
  assert.equal(optionsPersistenceAdapterContract("antibot_pacing").canonicalReaderRoute, "antibot_pacing_get");
  const base = optionsSettingById("general.font-scale");
  const duplicate = { ...base, id: "general.font-scale-copy", productId: "copy", testId: "copy" };
  const errors = validateOptionsSettingsRegistry(
    [OPTIONS_MODULES.find((module) => module.id === "general")!],
    [base, duplicate],
  );
  assert.ok(errors.some((error) => error.includes("duplicate persistence route")));
});

test("registry preserves existing persistence keys and command boundaries", () => {
  const persistenceKeys = new Set(OPTIONS_SETTINGS_REGISTRY.map((setting) => setting.persistence.key));
  for (const key of [
    "voxvulgi.v1.ui.font_scale_pct",
    "voxvulgi.v1.library.legacy_archive_root",
    "voxvulgi.v1.library.legacy_archive_max_depth",
    "voxvulgi.v1.library.legacy_archive_max_files",
    "voxvulgi.v1.library.cleanup_root",
    "voxvulgi.v1.library.cleanup_quarantine_root",
    "voxvulgi.v1.library.cleanup_run_id",
    "downloads_dir_status",
    "download_presets_default_safety_patch:yt_dlp_retries",
    "antibot_pacing_set:recurring_min_interval_secs",
  ]) {
    assert.ok(persistenceKeys.has(key), `missing existing persistence route: ${key}`);
  }
});

test("settings search uses registry metadata without mounting every module", () => {
  const youtubeTest = searchOptionsSettings("youtube preflight");
  assert.ok(youtubeTest.length >= 1);
  assert.ok(youtubeTest.every((match) => match.module.id === "video_archiver"));

  const quarantine = searchOptionsSettings("quarantine rollback");
  assert.equal(quarantine[0]?.setting.id, "media-library.cleanup-quarantine-root");
  assert.deepEqual(searchOptionsSettings("   "), []);
});

test("module reset receipt is allowlisted and never claims product-data deletion", () => {
  const receipt = previewOptionsModuleReset("media_library");
  assert.equal(receipt.deletesProductData, false);
  assert.ok(receipt.settingIds.includes("media-library.legacy-root"));
  assert.ok(receipt.excludedSettingIds.includes("media-library.cleanup-run"));
  assert.ok(receipt.settingIds.every((id) => id.startsWith("media-library.")));
});

test("runtime projection is authoritative for validation, dirty state, effective overlays, and redaction", () => {
  const integerDescriptor = optionsSettingById("youtube-archiver.transfer-single-fragments");
  const invalid = projectOptionsSettingRuntime(integerDescriptor, {
    draftValue: "33",
    savedBaseline: 4,
    effectiveRuntimeValue: 4,
    overlaySource: "saved default preset",
    overlayReason: "Draft is not saved yet.",
  });
  assert.equal(invalid.dirty, true);
  assert.equal(invalid.invalid, true);
  assert.match(invalid.validationMessage ?? "", /at most 32/);
  assert.equal(invalid.effectiveRuntimeValue, 4);
  assert.equal(invalid.overlaySource, "saved default preset");

  const equivalent = projectOptionsSettingRuntime(integerDescriptor, { draftValue: "4", savedBaseline: 4 });
  assert.equal(equivalent.dirty, false, "numeric form input and numeric baseline are equivalent");

  const unavailable = projectOptionsSettingRuntime(integerDescriptor, {
    draftValue: "",
    savedBaseline: null,
    effectiveRuntimeValue: null,
    savedBaselineAvailable: false,
    effectiveRuntimeAvailable: false,
  });
  assert.equal(unavailable.savedBaselineAvailable, false);
  assert.equal(unavailable.effectiveRuntimeAvailable, false);
  assert.equal(unavailable.dirty, false, "unknown persistence state must not be invented as a clean saved default");
  assert.equal(unavailable.invalid, true);

  // No registered setting holds a credential any more (sign-in window only); the redaction
  // contract still holds for a credential descriptor.
  const secret = { ...optionsSettingById("video-archiver.youtube-test-url"), valueType: "secret" as const, secretClass: "credential" as const };
  assert.equal(redactOptionsSettingValue(secret, "secret-cookie-value"), "[credential configured]");
  const secretProjection = projectOptionsSettingRuntime(secret, { draftValue: true, savedBaseline: false });
  assert.equal(secretProjection.savedBaseline, null);
  assert.equal(secretProjection.effectiveRuntimeValue, "[credential configured]");
  assert.doesNotMatch(JSON.stringify(secretProjection), /secret-cookie-value/);

  for (const descriptorId of ["youtube", "instagram"]) {
    const descriptor = secret;
    const replacement = projectOptionsSettingRuntime(descriptor, {
      draftValue: optionsCredentialDraftValue(true, true),
      savedBaseline: true,
      effectiveRuntimeValue: true,
      overlaySource: "unsaved credential draft",
    });
    assert.equal(replacement.dirty, true, `${descriptorId} replacement must be dirty`);
    assert.equal(replacement.savedBaseline, "[credential configured]");
    assert.equal(replacement.effectiveRuntimeValue, "[credential configured]");
    assert.equal(
      redactOptionsSettingValue(descriptor, optionsCredentialDraftValue(true, true)),
      "[credential configured]",
    );
    assert.doesNotMatch(JSON.stringify(replacement), /never-render-this|super-secret-value/i);
  }

  for (const removed of [
    "video-archiver.youtube-browser-session",
    "video-archiver.youtube-manual-cookies",
    "instagram-archiver.browser-session",
    "instagram-archiver.manual-cookies",
    "tiktok-archiver.browser-cookie-source",
  ]) {
    assert.ok(!OPTIONS_SETTINGS_REGISTRY.some(({ id }) => id === removed), `${removed} must stay removed`);
  }
});

test("module reset executes only declared adapters and returns truthful failure receipts", async () => {
  const called: string[] = [];
  const receipt = await executeOptionsModuleReset("media_library", async (adapter, descriptors) => {
    called.push(`${adapter}:${descriptors.map(({ id }) => id).join(",")}`);
    if (adapter === "local_storage") throw new Error("blocked reset");
  });
  assert.equal(receipt.status, "failure");
  assert.equal(receipt.deletesProductData, false);
  assert.ok(receipt.excludedSettingIds.includes("media-library.cleanup-run"));
  assert.ok(called.every((entry) => !entry.includes("cleanup-run")));
  assert.equal(receipt.adapterReceipts.length, 5);
  assert.ok(receipt.adapterReceipts.every(({ settingIds }) => settingIds.length === 1));
  assert.equal(receipt.adapterReceipts.filter(({ status }) => status === "failure").length, 1);
  assert.equal(receipt.adapterReceipts.filter(({ status }) => status === "not_attempted").length, 4);
  assert.equal(called.length, 1, "module reset must fail-stop after the first adapter failure");

  const videoAdapters: string[] = [];
  const videoReceipt = await executeOptionsModuleReset("video_archiver", async (adapter) => {
    videoAdapters.push(adapter);
  });
  assert.equal(videoReceipt.status, "success");
  assert.ok(videoAdapters.includes("feature_root"));
  assert.ok(!videoAdapters.includes("youtube_auth"), "sign-in is not a resettable setting");
  assert.ok(videoAdapters.includes("download_preset"));
  assert.ok(videoAdapters.includes("antibot_pacing"));
  assert.ok(videoReceipt.excludedSettingIds.includes("video-archiver.youtube-test-url"));
  assert.ok(videoReceipt.excludedSettingIds.includes("video-archiver.downloader-profile"));
  assert.ok(!videoAdapters.includes("transient"));
  assert.ok(!videoAdapters.includes("download_preset_profile"));
});

test("local storage reset receipts identify each applied and failed setting exactly", async () => {
  const rolledBack: string[] = [];
  const receipt = await executeOptionsModuleReset("media_library", async (adapter, descriptors) => {
    assert.equal(adapter, "local_storage");
    assert.equal(descriptors.length, 1);
    if (descriptors[0].id === "media-library.legacy-max-depth") {
      throw new Error("quota after another key succeeded");
    }
    return `${descriptors[0].id} verified`;
  }, async (_adapter, descriptors) => {
    rolledBack.push(...descriptors.map(({ id }) => id));
    return "previous value restored";
  });
  const bySetting = new Map(receipt.adapterReceipts.filter((entry) => entry.settingIds.length > 0).map((entry) => [entry.settingIds[0], entry]));
  assert.equal(bySetting.get("media-library.legacy-root")?.status, "rolled_back");
  assert.equal(bySetting.get("media-library.legacy-max-depth")?.status, "failure");
  assert.match(bySetting.get("media-library.legacy-max-depth")?.message ?? "", /quota/);
  assert.equal(receipt.status, "failure");
  assert.equal(receipt.rollbackAttempted, true);
  assert.equal(receipt.rollbackSucceeded, true);
  assert.deepEqual(rolledBack, ["media-library.legacy-root"]);
});

test("recurring pacing effective value follows the engine aggregate gate without rewriting baseline", () => {
  assert.equal(effectiveRecurringPacingInterval(60, true, 120), 120);
  assert.equal(effectiveRecurringPacingInterval(180, true, 120), 180);
  assert.equal(effectiveRecurringPacingInterval(60, false, 120), 60);
  assert.equal(effectiveRecurringPacingInterval(60, true, Number.NaN), 60);
});

test("Options page provides responsive semantic navigation and removes card mounting", () => {
  const source = readRepoFile("src", "pages", "OptionsPage.tsx");
  assert.match(source, /role="tablist"[\s\S]*?aria-label="Options modules"/);
  assert.match(source, /role="tabpanel"/);
  assert.match(source, /id="options-module-select"/);
  assert.match(source, /activeModule === "video_archiver"/);
  assert.match(source, /activeModule === "instagram_archiver"/);
  assert.match(source, /activeModule === "media_library"/);
  assert.match(source, /data-agent-safe-action="true"/);
  assert.match(source, /projectOptionsSettingRuntime/);
  assert.match(source, /executeOptionsModuleReset/);
  assert.match(source, /options-reset-setting-list/);
  assert.match(source, /resetLabels = preview\.settingIds\.map/);
  assert.match(source, /resetLabels\.join\("\\n"\)/);
  assert.match(source, /Subscriptions, library metadata, media, and cleanup history will not be deleted/);
  assert.match(source, /window\.confirm/);
  assert.match(source, /moduleNavigationStateRef/);
  assert.match(source, /remembered\?\.focusId/);
  assert.match(source, /remembered\?\.scrollTop/);
  assert.match(source, /scrollIntoView/);
  assert.match(source, /aria-activedescendant/);
  assert.match(source, /aria-invalid/);
  assert.match(source, /status: "running"/);
  assert.match(source, /data-testid="options-setting-media-library\.cleanup-run"/);
  // WP-0321 S4: the per-field adaptive overlay for subscription pacing is gone; the pacing table
  // projects the saved baseline directly.
  assert.match(source, /"video-archiver\.pacing-recurring-interval", pacingRecurringSecs, pacingBaseline\?\.recurring_min_interval_secs/);
  assert.match(source, /markCapabilityReceiptStale\("instagram", "Test target changed after this result\."\)/);
  assert.match(source, /markCapabilityReceiptStale\("instagram", "VoxVulgi signed out of Instagram after this test\."\)/);
  assert.doesNotMatch(source, /useEffect\(\(\) => \{\s*persistLocalPreferenceDraft/);
  assert.match(source, /pacingHydrationState !== "ready"/);
  assert.match(source, /youtubeProtectionTuningHydrationState !== "ready"/);
  assert.match(source, /igAuthHydrationState !== "ready"/);
  assert.match(source, /videoModuleLoadGenerationRef\.current !== moduleGeneration/);
  assert.match(source, /executeOptionsModuleReset\(activeModule, executeResetAdapter, rollbackAdapter\)/);
  assert.match(source, /before \{projection\?\.savedBaselineAvailable/);
  assert.match(source, /markCapabilityReceiptStale\("instagram", "Instagram credentials were reset after this test\."\)/);
  assert.match(source, /status: "stale"/);
  assert.match(source, /applyYoutubeAuthStatusReceipt\(saved\)/);
  assert.doesNotMatch(source, /setAuthJson\(cfg\.netscape_cookie_json/);
  const tauriSource = readRepoFile("src-tauri", "src", "lib.rs");
  assert.match(tauriSource, /struct YoutubeAuthStatus/);
  assert.match(tauriSource, /manual_cookie_configured/);
  assert.doesNotMatch(tauriSource, /fn config_youtube_auth_get\([\s\S]{0,140}Result<config::YoutubeAuthConfig/);
  assert.doesNotMatch(source, /className="card"/);
});

test("desktop font scale exposes a stable accessible control name and value", () => {
  const source = readFileSync(new URL("../src/pages/OptionsPage.tsx", import.meta.url), "utf8");
  assert.match(source, /aria-label="Desktop font scale"/);
  assert.match(source, /aria-valuetext=\{`\$\{fontScalePct\}%`\}/);
  for (const id of ["100", "110", "120", "reset"]) {
    assert.match(
      source,
      new RegExp(`data-testid="options-font-scale-${id}"[\\s\\S]{0,120}data-agent-safe-action="true"`),
    );
  }
});

test("module reset proves fresh rollback baselines before invoking the first adapter", () => {
  const source = readRepoFile("src", "pages", "OptionsPage.tsx");
  const resetStart = source.indexOf("async function resetActiveOptionsModule()");
  const resetEnd = source.indexOf("function handleModuleNavigationKeyDown", resetStart);
  const reset = source.slice(resetStart, resetEnd);
  const preflightStart = reset.indexOf("const needsStorage");
  const executionStart = reset.indexOf("executeOptionsModuleReset(activeModule");
  assert.ok(preflightStart >= 0 && executionStart > preflightStart);
  for (const reader of [
    "refreshSharedDownloadDirStatus()",
    'invoke<DownloadPresetsConfig>("download_presets_get")',
    'invoke<AntiBotPacing>("antibot_pacing_get")',
    'invoke<YoutubeProtectionTuning>("youtube_protection_tuning_get")',
    'invoke<YoutubeAuthStatusReceipt>("config_youtube_auth_get")',
    'invoke<InstagramAuthStatusReceipt>("config_instagram_auth_get")',
    "loadOptionsLocalPreferenceBaselines()",
    'invoke<JobsTrackRuntimeSnapshot>("jobs_track_runtime_get")',
    'invoke<BatchOnImportRules>("config_batch_on_import_get")',
    'invoke<DiagnosticsTraceDirStatus>("diagnostics_trace_dir_status")',
  ]) {
    const readerIndex = reset.indexOf(reader);
    assert.ok(readerIndex >= preflightStart && readerIndex < executionStart, `${reader} must precede mutation`);
  }
  assert.match(reset, /Reset preflight refused all mutations/);
  assert.match(reset, /rollbackAttempted: false/);
});

test("YouTube hydration failure invalidates every previously authoritative auth projection", () => {
  const source = readRepoFile("src", "pages", "OptionsPage.tsx");
  const hydrationStart = source.indexOf('invoke<YoutubeAuthStatusReceipt>(optionsPersistenceAdapterContract("youtube_auth").canonicalReaderRoute!)');
  const hydrationEnd = source.indexOf("}, [activeModule]);", hydrationStart);
  const hydration = source.slice(hydrationStart, hydrationEnd);
  assert.match(hydration, /setAuthSignedIn\(false\)/);
  assert.match(hydration, /setAuthLastVerifiedAtMs\(null\)/);
  assert.match(hydration, /setAuthReconnectRequiredAtMs\(null\)/);
  assert.match(hydration, /setAuthRevisionHydrated\(false\)/);
});

test("cleanup inventory uses backend identity and treats localStorage as a projection", () => {
  const source = readRepoFile("src", "pages", "OptionsPage.tsx");
  const start = source.indexOf("async function startCleanupInventory()");
  const end = source.indexOf("async function continueCleanupRun()", start);
  const body = source.slice(start, end);
  const backendCreate = body.indexOf('invoke<MediaCleanupRun>("media_cleanup_create"');
  const projectionWrite = body.indexOf('persistOptionsLocalPreference("voxvulgi.v1.library.cleanup_run_id", run.id)');
  assert.ok(backendCreate >= 0);
  assert.ok(projectionWrite > backendCreate, "browser projection must follow canonical backend creation");
  assert.doesNotMatch(body, /verifyOptionsLocalPreferencePersistence/);
  assert.match(body, /durably recoverable from the canonical backend/);
  assert.match(source, /invoke<MediaCleanupRun \| null>\("media_cleanup_latest"\)/);
  assert.match(source, /disabled=\{cleanupBusy\}/);
});

// WP-0321 S4: DownloadPresetSafetyPatch drops its 4 pacing fields (concurrent_fragments,
// limit_rate, sleep_interval, sleep_requests); it now carries only throttled_rate + 3 retry
// fields. YouTube pacing (including limit_rate) moved to provider_transfer_settings lanes.
// The engine/tauri assertions below describe groups A/B's owned surface per the WP contract and
// must be reconciled with their actual implementation.
test("Options is the only frontend writer of effective downloader safety fields", () => {
  const optionsSource = readRepoFile("src", "pages", "OptionsPage.tsx");
  const librarySource = readRepoFile("src", "pages", "LibraryPage.tsx");
  const tauriSource = readRepoFile("src-tauri", "src", "lib.rs");
  assert.match(optionsSource, /invoke<DownloadPresetsConfig>\("download_presets_default_safety_patch"/);
  assert.doesNotMatch(optionsSource, /invoke<DownloadPresetsConfig>\("download_presets_set"/);
  assert.doesNotMatch(librarySource, /invoke<DownloadPresetsConfig>\("download_presets_set"/);
  assert.match(librarySource, /download_presets_catalog_set/);
  assert.match(tauriSource, /download_presets_catalog_set/);
  assert.match(tauriSource, /download_presets_default_safety_patch/);
  assert.doesNotMatch(tauriSource, /fn download_presets_set\(/);
  assert.doesNotMatch(optionsSource, /yt_dlp_limit_rate: preset\.yt_dlp_limit_rate/);
  assert.doesNotMatch(optionsSource, /yt_dlp_concurrent_fragments: profile\.concurrent_fragments/);
  assert.match(optionsSource, /patch = \{\s*yt_dlp_throttled_rate/);
  assert.match(optionsSource, /youtube_single: \{ \.\.\.providerTransferSettings\.youtube_single, concurrent_fragments: 1, \.\.\.lanes\.single \}/);
});

test("Options is the sole frontend writer for every registry-owned command family", () => {
  const optionsSource = readRepoFile("src", "pages", "OptionsPage.tsx");
  const jobsSource = readRepoFile("src", "pages", "JobsPage.tsx");
  const diagnosticsSource = readRepoFile("src", "pages", "DiagnosticsPage.tsx");
  const appSource = readRepoFile("src", "App.tsx");
  for (const command of ["jobs_track_runtime_set", "config_batch_on_import_set", "diagnostics_trace_dir_set", "diagnostics_trace_dir_use_default", "sourcebook_tile_cache_dir_set", "sourcebook_tile_cache_dir_use_default", "sourcebook_data_dir_set", "sourcebook_data_dir_use_default"]) {
    assert.match(optionsSource, new RegExp(command));
    assert.doesNotMatch(jobsSource, new RegExp(command));
    assert.doesNotMatch(diagnosticsSource, new RegExp(command));
    assert.doesNotMatch(appSource, new RegExp(command));
  }
});

test("Sourcebook storage refreshes managed usage and handles unavailable free space", () => {
  const options = readRepoFile("src", "pages", "OptionsPage.tsx");
  const sourcebook = options.indexOf('{activeModule === "sourcebook" ? (');
  const diagnostics = options.indexOf('{activeModule === "diagnostics" ? (');
  const section = options.slice(sourcebook, diagnostics);
  assert.match(section, /Storage/);
  assert.match(section, /Refresh usage/);
  assert.match(section, /sourcebookUsage\?\.free_bytes == null \? "Unknown"/);
  assert.match(section, /SHA-256 before switching/);
  assert.match(section, /originals remain in the old folder/);
  assert.match(options, /invoke<\{ files: number; bytes: number; free_bytes: number \| null \}>\("sourcebook_storage_usage"\)/);
  assert.match(options, /\[activeModule, sourcebookData\?\.current_dir, sourcebookUsageRefresh\]/);
  assert.match(options, /Error reading Sourcebook storage usage/);
});
