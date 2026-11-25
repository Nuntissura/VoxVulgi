import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { join } from "node:path";
import test from "node:test";
import assert from "node:assert/strict";
import { classifyFailure } from "../src/lib/failureStates.ts";
import { readDesktopBackendSource } from "./support/desktopBackendSource.ts";

const root = fileURLToPath(new URL("..", import.meta.url));

function readRepoFile(...parts: string[]): string {
  return readFileSync(join(root, ...parts), "utf8");
}

test("HTTP 404 is presented as unavailable without claiming channel deletion", () => {
  // WP-0322 Scope C: 404 and "channel does not exist" both classify as source_gone / "Source is gone".
  const failure = classifyFailure("Unable to download API page: HTTP Error 404: Not Found");
  assert.equal(failure.kind, "source_gone");
  assert.equal(failure.label, "Source is gone");

  const network = classifyFailure("network connection timed out");
  assert.notEqual(network.label, "Source is gone");

  const searchResult = classifyFailure("YouTube said: This channel does not exist.");
  assert.equal(searchResult.kind, "source_gone");
  assert.equal(searchResult.label, "Source is gone");
});

test("subscription manager uses preserved manual status instead of destructive Delete", () => {
  const source = readRepoFile("src", "pages", "LibraryPage.tsx");
  assert.match(source, /youtube_subscriptions_set_manual_status/);
  assert.match(
    source,
    /"Restore subscription"[\s\S]*?: "Mark subscription deleted"/,
  );
  assert.match(source, /saved videos, subtitles, source memberships, metadata, and job history will be kept/i);
  assert.match(source, /This does not prove its hosting channel was deleted/i);
  assert.doesNotMatch(source, /onClick=\{\(\) => deleteSubscription\(sub\.id\)\}/);
});

test("assistant status endpoint is headless-only and actor-attributed", () => {
  const source = readDesktopBackendSource();
  assert.match(source, /endpoint\(BridgeRoute::SubscriptionStatus, "POST", "\/agent\/subscription_status", false,/);
  assert.match(source, /fn bridge_subscription_status\(body: &str\)[\s\S]{0,200}if !bridge_headless\(\)/);
  assert.match(source, /subscription status changes require --agent-headless/);
  assert.match(source, /YOUTUBE_SUBSCRIPTION_STATUS_ACTOR_ASSISTANT/);
  assert.match(source, /subscription_manual_status_changed/);
});

test("engine keeps deleted manual-only and unavailable exact-404-only", () => {
  const source = readRepoFile("..", "engine", "src", "subscriptions.rs");
  assert.match(source, /manual subscription status must be normal or deleted/);
  assert.match(source, /manual subscription status actor must be operator or assistant/);
  assert.match(source, /is_confirmed_http_404_refresh_error/);
  assert.match(source, /source_status <> 'deleted'/);
  assert.match(source, /automatic refresh outcomes cannot change deleted/);
});
