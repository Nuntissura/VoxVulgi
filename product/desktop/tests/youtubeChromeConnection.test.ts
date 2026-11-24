import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { execFileSync } from "node:child_process";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { reconcileYoutubeAuthStatus, projectYoutubeBrowserStatus } from "../src/lib/youtubeAuthStatus.ts";

const desktop = fileURLToPath(new URL("..", import.meta.url));
const options = readFileSync(new URL("../src/pages/OptionsPage.tsx", import.meta.url), "utf8");

test("Chrome import keeps setup selection while canonical source remains manual", () => {
  const saved = reconcileYoutubeAuthStatus({ manual_cookie_configured: true, browser_cookie_source: null, last_verified_at_ms: null }, "chrome");
  assert.equal(saved.browserDraftSource, "chrome");
  assert.equal(saved.browserEffectiveSource, null);
  assert.equal(saved.browserBaselineSource, null);
  assert.equal(saved.lastVerifiedAtMs, null);
  assert.equal(projectYoutubeBrowserStatus(saved, false).effectiveRuntimeValue, null);
  const disconnected = reconcileYoutubeAuthStatus({ manual_cookie_configured: false, browser_cookie_source: null }, "chrome");
  assert.equal(disconnected.browserDraftSource, "firefox");
});

test("Firefox canonical connection and manual fallback selection retain existing behavior", () => {
  for (const previous of ["firefox", "chrome"]) {
    const connected = reconcileYoutubeAuthStatus({ manual_cookie_configured: false, browser_cookie_source: "firefox", last_verified_at_ms: 12 }, previous);
    assert.equal(connected.browserDraftSource, "firefox");
    assert.equal(connected.browserEffectiveSource, "firefox");
    assert.equal(connected.lastVerifiedAtMs, 12);
  }
  assert.equal(reconcileYoutubeAuthStatus({ manual_cookie_configured: true, browser_cookie_source: null }, "firefox").browserDraftSource, "firefox");
  const baseline = execFileSync("git", ["show", "HEAD:product/desktop/src/pages/OptionsPage.tsx"], { cwd: desktop, encoding: "utf8" }).replace(/\r\n/g, "\n");
  const functionBody = (source: string) => source.slice(source.indexOf("  async function connectYoutubeBrowser()"), source.indexOf("  async function clearYoutubeAuth()"));
  assert.equal(functionBody(options.replace(/\r\n/g, "\n")), functionBody(baseline));
});

test("Chrome primary apply uses explicit saved-and-tested credential path; drafts cannot enable saved-session testing", () => {
  const primary = options.slice(options.indexOf('<ol className="youtube-auth-steps">'), options.indexOf('data-testid="youtube-chrome-connector"'));
  assert.match(primary, /data-testid="youtube-chrome-save-test"[\s\S]*?!authJson\.trim\(\)[\s\S]*?onClick=\{saveYoutubeAuth\}/);
  assert.match(primary, /data-testid="youtube-chrome-choose-export"[\s\S]*?onClick=\{chooseYoutubeCookieFile\}/);
  assert.match(options, /const authHasConfiguredSession = Boolean\(authConnectedSource \|\| authManualConfigured\);/);
  assert.match(options, /applyYoutubeAuthPreflightResult\(result, target, importedSourceLabel\)/);
  assert.match(options, /applyYoutubeAuthPreflightResult\(result, target, testedSourceLabel\)/);
  assert.doesNotMatch(primary, /data-agent-action-id="youtube-chrome-save-test"/);
});
