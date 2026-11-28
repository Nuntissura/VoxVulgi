import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { reconcileYoutubeAuthStatus, youtubeAuthTestProgressText } from "../src/lib/youtubeAuthStatus.ts";
import { reconcileInstagramAuthStatus } from "../src/lib/instagramAuthStatus.ts";
import { readDesktopBackendSource } from "./support/desktopBackendSource.ts";

const desktopRoot = join(dirname(fileURLToPath(import.meta.url)), "..");

test("the canonical status says only whether a sign-in-window session is saved", () => {
  const signedIn = reconcileYoutubeAuthStatus({
    manual_cookie_configured: true,
    last_verified_at_ms: 100,
    reconnect_required_at_ms: null,
    credential_generation: 7,
    credential_fingerprint: "fingerprint-7",
  });
  assert.deepEqual(signedIn, {
    signedIn: true, lastVerifiedAtMs: 100, reconnectRequiredAtMs: null,
    credentialGeneration: 7, credentialFingerprint: "fingerprint-7",
  });
  // A status from an earlier version that still names a browser is not signed in.
  const earlier = reconcileYoutubeAuthStatus({ manual_cookie_configured: false, browser_cookie_source: "chrome" } as never);
  assert.equal(earlier.signedIn, false);
  assert.equal(earlier.credentialGeneration, null);
  assert.equal(reconcileInstagramAuthStatus({ configured: true, manual_cookie_configured: false }).signedIn, false);
  assert.equal(reconcileInstagramAuthStatus({ manual_cookie_configured: true }).signedIn, true);
});

test("Options sends the last canonical credential revision with every sign-out", () => {
  const options = readFileSync(join(desktopRoot, "src", "pages", "OptionsPage.tsx"), "utf8");
  const tauri = readDesktopBackendSource();
  const config = readFileSync(join(desktopRoot, "..", "engine", "src", "config.rs"), "utf8");
  assert.match(options, /authRevisionRef/);
  assert.match(options, /if \(!authRevisionHydrated \|\| !expected\)[\s\S]*?YouTube sign-in status has not loaded; reload Options before changing sign-in/);
  assert.match(options, /expectedCredentialGeneration: expected\.generation/);
  assert.match(options, /expectedCredentialFingerprint: expected\.fingerprint/);
  assert.match(options, /async function clearYoutubeSignIn/);
  assert.equal((options.match(/config_youtube_auth_clear/g) ?? []).length, 1);
  assert.match(tauri, /YOUTUBE_AUTH_OPERATION_LOCK/);
  assert.match(tauri, /expected_credential_generation/);
  assert.match(tauri, /expected_credential_fingerprint/);
  assert.match(config, /OBSERVED_YOUTUBE_AUTH_REVISIONS/);
  assert.match(config, /youtube_auth_public_mark_rejects_result_for_replaced_observed_credential/);
});

test("YouTube sign-out commits CAS before qualified runtime-block cleanup", () => {
  const tauri = readDesktopBackendSource();
  const jobs = readFileSync(join(desktopRoot, "..", "engine", "src", "jobs.rs"), "utf8");
  const clearStart = tauri.indexOf("fn config_youtube_auth_clear(");
  const clearCommand = tauri.slice(clearStart, tauri.indexOf("#[tauri::command]", clearStart));
  assert.ok(clearStart >= 0);
  assert.match(clearCommand, /super::save_normalized_youtube_auth_locked\(/);
  const commandStart = tauri.indexOf("fn save_normalized_youtube_auth_locked(");
  const commandEnd = tauri.indexOf("// ---- WP-0263", commandStart);
  assert.ok(commandStart >= 0 && commandEnd > commandStart);
  const command = tauri.slice(commandStart, commandEnd) + clearCommand;
  assert.match(command, /replace_youtube_auth_config_and_clear_previous_block/);
  assert.doesNotMatch(command, /clear_youtube_auth_block\(&state\.paths\)/);

  const publicHelperStart = jobs.indexOf("pub fn replace_youtube_auth_config_and_clear_previous_block(");
  const helperStart = jobs.indexOf("fn replace_youtube_auth_config_with_cleanup<F>(", publicHelperStart);
  const helperEnd = jobs.indexOf("fn active_youtube_auth_block(", helperStart);
  const publicHelper = jobs.slice(publicHelperStart, helperStart);
  const helper = jobs.slice(helperStart, helperEnd);
  const casIndex = helper.indexOf("config::replace_youtube_auth_config(");
  const cleanupIndex = helper.indexOf("cleanup(paths, &previous_auth_key)");
  assert.match(publicHelper, /clear_youtube_auth_block_for_key/);
  assert.ok(casIndex >= 0 && cleanupIndex > casIndex, "CAS must complete before runtime cleanup");
  assert.match(helper, /previous_auth_key\.and_then/);
  assert.match(helper, /cleanup_warning/);
});

test("the running test says what it waits for and how long it has run", () => {
  assert.equal(youtubeAuthTestProgressText(null, 1_000, 4_500), "Testing… 3 s");
  assert.equal(
    youtubeAuthTestProgressText({ started_at_ms: 900, phase: "starting_helper", phase_started_at_ms: 950 }, 1_000, 13_000),
    "Starting the YouTube helper… 12 s",
  );
  assert.equal(
    youtubeAuthTestProgressText({ started_at_ms: 0, phase: "asking_youtube", phase_started_at_ms: 5_000 }, 0, 61_999),
    "Waiting for YouTube's answer… 61 s",
  );
  assert.equal(youtubeAuthTestProgressText({ started_at_ms: 0, phase: "later", phase_started_at_ms: 0 }, 0, 2_000), "Testing… 2 s");
  const options = readFileSync(join(desktopRoot, "src", "pages", "OptionsPage.tsx"), "utf8");
  assert.match(options, /invoke<YoutubeAuthTestProgress \| null>\("config_youtube_auth_preflight_progress"\)/);
  assert.match(readDesktopBackendSource(), /self::config_youtube_auth_preflight_progress/);
});

test("a test run clears its own Testing state even when the tab was left during the test", () => {
  const options = readFileSync(join(desktopRoot, "src", "pages", "OptionsPage.tsx"), "utf8").replace(/\r\n/g, "\n");
  for (const [fn, ref, setter, provider] of [
    ["async function testCurrentYoutubeAuth()", "youtubeTestRunRef", "setAuthPreflightBusy(false);", "youtube"],
    ["async function runInstagramAuthPreflight()", "instagramTestRunRef", "setIgAuthPreflightBusy(false);", "instagram"],
  ]) {
    const start = options.indexOf(fn);
    assert.ok(start >= 0, fn);
    const body = options.slice(start, options.indexOf("\n  }\n", start));
    assert.match(body, new RegExp(`const run = \\+\\+${ref}\\.current;`));
    const tail = body.slice(body.lastIndexOf("} finally {"));
    // Leaving the tab changes the capability epoch, so the epoch must not decide whether Testing ends.
    assert.match(tail, new RegExp(`if \\(${ref}\\.current === run\\) \\{\\n\\s+${setter.replace(/[()]/g, "\\$&")}`));
    assert.match(tail, new RegExp(`settleRunningReceipt\\("${provider}"\\)`));
  }
});
