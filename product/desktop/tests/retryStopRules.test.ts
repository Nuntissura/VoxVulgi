// WP-0354 K1 to K8: what the window and the agent surface say about waits, retries and stops.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

import { subscriptionWaitText } from "../src/components/archiver/SubscriptionWaitLine";
import { subscriptionStopNotice } from "../src/components/archiver/SubscriptionStopButton";
import { jobWaitText } from "../src/lib/jobWaitText";

const root = fileURLToPath(new URL("..", import.meta.url));
const read = (...parts: string[]) => readFileSync(join(root, ...parts), "utf8").replaceAll("\r\n", "\n");

test("a failing or stopped subscription says why it waits and when it is tried again", () => {
  const now = 1_800_000_000_000;
  const sub = { consecutive_failures: 0, next_allowed_refresh_at_ms: null };
  assert.equal(subscriptionWaitText(sub, now), null);
  assert.equal(subscriptionWaitText({ ...sub, consecutive_failures: 1 }, now), "The last check did not finish.");
  const waiting = subscriptionWaitText({ consecutive_failures: 2, attention_reason: "YouTube asks for a sign-in.", next_allowed_refresh_at_ms: now + 60_000 }, now);
  assert.match(waiting ?? "", /^YouTube asks for a sign-in\. Next automatic try: .+\.$/);
  assert.match(subscriptionWaitText({ consecutive_failures: 2, next_allowed_refresh_at_ms: now - 1 }, now) ?? "", /The next automatic try is due\.$/);
  assert.match(subscriptionWaitText({ ...sub, stopped_at_ms: now }, now) ?? "", /^Stopped on .+Videos and records are kept\.$/);
});

test("a queued or failed job says what it waits for, never a code", () => {
  const now = 1_800_000_000_000;
  assert.equal(jobWaitText({ status: "queued" }, now), null);
  assert.equal(jobWaitText({ status: "running", wait_reason: "subscription_stopped" }, now), null);
  for (const reason of ["subscription_stopped", "subscription_paused", "subscription_deleted", "subscription_new_code"]) {
    const text = jobWaitText({ status: "queued", wait_reason: reason }, now) ?? "";
    assert.match(text, /^Waiting/);
    assert.ok(!text.includes("_"), text);
  }
  assert.match(jobWaitText({ status: "failed", auto_retry_not_before_ms: now + 60_000 }, now) ?? "", /^Next automatic try: /);
  assert.equal(jobWaitText({ status: "failed", auto_retry_not_before_ms: now - 1 }, now), "The next automatic try is due.");
  for (const ended of ["removed", "library_record", "restore", "new_code"]) {
    assert.match(jobWaitText({ status: "failed", auto_retry_class: `ended:${ended}` }, now) ?? "", /^Not tried again/);
  }
  assert.equal(jobWaitText({ status: "failed" }, now), null);
  assert.equal(jobWaitText({ status: "canceled", auto_retry_not_before_ms: now }, now), null);
  const jobs = read("src", "pages", "JobsPage.tsx");
  assert.match(jobs, /data-testid=\{`job-wait-\$\{job\.id\}`\}/);
});

test("Stop and Resume are the same visible action on all four lanes", () => {
  const library = read("src", "pages", "LibraryPage.tsx");
  const images = read("src", "components", "archiver", "ImageSubscriptions.tsx");
  for (const lane of ["youtube", "instagram", "tiktok"]) {
    assert.match(library, new RegExp(`<SubscriptionStopButton lane="${lane}" id=\\{sub\\.id\\}[^\\n]*stopped=\\{Boolean\\(sub\\.stopped_at_ms\\)\\}`), lane);
  }
  assert.match(images, /<SubscriptionStopButton lane="image" id=\{row\.id\}[^\n]*stopped=\{Boolean\(row\.stopped_at_ms\)\}/);
  assert.equal((library.match(/<SubscriptionWaitLine sub=\{sub\}/g) ?? []).length, 3);
  assert.match(images, /<SubscriptionWaitLine sub=\{row\}/);
  assert.match(library, /if \(sub\.stopped_at_ms\) return "stopped";/);
  const button = read("src", "components", "archiver", "SubscriptionStopButton.tsx");
  assert.match(button, /invoke<StopReceipt>\("subscription_set_stopped", \{ provider: lane, id, stopped: !stopped \}\)/);
  assert.match(button, /data-agent-effect-class="reversible_state_change"/);
  assert.doesNotMatch(button + read("src", "components", "archiver", "SubscriptionWaitLine.tsx"), /className="card"/);
  assert.equal(subscriptionStopNotice("A", { stopped: true, waiting_jobs: 2, released_jobs: 0 }),
    "Stopped A. 2 queued jobs wait until you resume it. What is running finishes. Videos and records are kept.");
  assert.equal(subscriptionStopNotice("A", { stopped: false, waiting_jobs: 0, released_jobs: 1 }), "Resumed A. 1 waiting job continues.");
});

test("the bridge stops and resumes every lane with the window's own action", () => {
  const bridge = read("src-tauri", "src", "surreal_desktop_bridge.rs");
  const mode = read("src-tauri", "src", "surreal_desktop_mode.rs");
  for (const lane of ["youtube", "instagram", "tiktok", "image"]) {
    for (const action of ["stop", "resume"]) {
      assert.ok(bridge.includes(`"${lane}_subscriptions_${action}"`), `${lane} ${action}`);
    }
  }
  assert.match(bridge, /store\.desktop_set_subscription_stopped\(\s*provider, input\["id"\]\.as_str\(\)\.ok_or\("Provide exact subscription ID"\)\?,\s*command\.ends_with\("_stop"\), "assistant",/);
  assert.match(mode, /store\.desktop_set_subscription_stopped\(&provider, &id, stopped, "operator"\)/);
  assert.match(mode, /self::subscription_set_stopped,/);
});
