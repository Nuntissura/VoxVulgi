import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { join } from "node:path";
import test from "node:test";
import assert from "node:assert/strict";

const root = fileURLToPath(new URL("..", import.meta.url));

function readRepoFile(...parts: string[]): string {
  return readFileSync(join(root, ...parts), "utf8");
}

// WP-0355: the operator signs in to YouTube, Instagram and TikTok only in the sign-in window.
test("Options signs in to every service only through the sign-in window", () => {
  const source = readRepoFile("src", "pages", "OptionsPage.tsx");
  for (const provider of ["youtube", "instagram", "tiktok"]) {
    assert.match(source, new RegExp(`renderSignIn\\("${provider}", ${provider}SignInView\\)`));
  }
  assert.match(source, /invoke\("sign_in_window_open", \{ provider \}\)/);
  assert.match(source, /"sign_in_window_save"/);
  assert.match(source, /"sign-in-window-closed"/);
  assert.match(source, /Sign in again/);
  assert.match(source, /Test did not finish/);
  for (const removed of [
    /youtube_auth_open_sign_in|instagram_auth_open_sign_in/,
    /config_youtube_auth_set|config_instagram_auth_set/,
    /youtube_chrome_connector_export|tiktok_auth_import_cookie_file/,
    /Manual cookie import|Save and test manual cookies|Browser session/,
    /<textarea/,
  ]) {
    assert.doesNotMatch(source, removed);
  }
});

test("YouTube connection truth persists verification and reconnect timestamps", () => {
  const optionsSource = readRepoFile("src", "pages", "OptionsPage.tsx");
  const authStatusSource = readRepoFile("src", "lib", "youtubeAuthStatus.ts");
  const configSource = readRepoFile("..", "engine", "src", "config.rs");
  const jobsSource = readRepoFile("..", "engine", "src", "jobs.rs");

  assert.match(authStatusSource, /last_verified_at_ms\?: number \| null/);
  assert.match(authStatusSource, /reconnect_required_at_ms\?: number \| null/);
  assert.match(optionsSource, /applyYoutubeAuthStatusReceipt\(saved\)/);
  assert.match(configSource, /pub last_verified_at_ms: Option<i64>/);
  assert.match(configSource, /pub reconnect_required_at_ms: Option<i64>/);
  assert.match(jobsSource, /mark_youtube_auth_verified\(paths, checked_at_ms\)/);
  assert.match(jobsSource, /mark_youtube_auth_reconnect_required\(paths, checked_at_ms\)/);
  assert.match(jobsSource, /save_youtube_auth_block\(paths, &state\)\?;[\s\S]{0,120}mark_youtube_auth_reconnect_required\(paths, now\)/);
});

test("the desktop backend serves no other way to sign in", () => {
  const tauriSource = readRepoFile("src-tauri", "src", "lib.rs");
  const modeSource = readRepoFile("src-tauri", "src", "surreal_desktop_mode.rs");
  assert.doesNotMatch(tauriSource, /fn youtube_auth_open_sign_in|fn instagram_auth_open_sign_in|launch_sign_in_in_browser|mod chrome_connector/);
  assert.doesNotMatch(modeSource, /fn config_youtube_auth_set|fn config_instagram_auth_set|fn tiktok_auth_import_cookie_file|fn youtube_chrome_connector_export/);
  assert.match(modeSource, /fn config_youtube_auth_clear\(/);
  assert.match(modeSource, /fn config_instagram_auth_clear\(/);
  assert.match(modeSource, /fn config_tiktok_auth_clear\(/);
  assert.match(modeSource, /A sign-in for one request is not supported\. Sign in from Options instead\./);
});

// 2026-11-28: TikTok has a Test sign-in like YouTube and Instagram (VV-0355-TD-034).
test("TikTok's sign-in can be tested and its status says what TikTok answered", () => {
  const options = readRepoFile("src", "pages", "OptionsPage.tsx");
  const modeSource = readRepoFile("src-tauri", "src", "surreal_desktop_mode.rs");
  const tiktokSource = readRepoFile("..", "engine", "src", "jobs", "surreal_tiktok.rs");
  assert.match(modeSource, /fn config_tiktok_auth_preflight\(/);
  assert.match(modeSource, /self::config_tiktok_auth_preflight/);
  assert.match(tiktokSource, /passport\/web\/account\/info\//);
  assert.match(options, /invoke<\{ ok: boolean; session_rejected: boolean; message: string \}>\("config_tiktok_auth_preflight"\)/);
  const view = options.slice(options.indexOf("const tiktokSignInView: SignInView = {"));
  const body = view.slice(0, view.indexOf("\n  };"));
  for (const text of ["Testing the sign-in", "Not signed in", "Sign in again", "Test did not finish", "Signed in, not tested", "TikTok accepted the sign-in on"]) {
    assert.ok(body.includes(text), text);
  }
  assert.match(body, /onTest: \(\) => void testTiktokAuth\(\)/);
  // A TikTok sign-in saved from the window is tested right away, as for YouTube and Instagram.
  assert.equal((options.match(/await testTiktokAuth\(\);/g) ?? []).length, 2);
});
