import test from "node:test";
import assert from "node:assert/strict";
import { youtubeGateText, youtubeHoldText, type YoutubeGateSnapshot } from "../src/lib/youtubeGateText";

function gate(overrides: Partial<YoutubeGateSnapshot>): YoutubeGateSnapshot {
  return {
    state: "ready",
    next_eligible_at_ms: null,
    hold_reason: null,
    mode: null,
    cooldown_attempt: 0,
    entered_at_ms: null,
    ...overrides,
  };
}

test("ready gate with no policy pause returns null", () => {
  assert.equal(youtubeGateText(null), null);
  assert.equal(youtubeGateText(undefined), null);
  assert.equal(youtubeGateText(gate({ state: "ready", mode: "normal" })), null);
});

test("cooldown mode reports attempt count and next test download time", () => {
  const next = Date.UTC(2026, 8, 23, 14, 30);
  const entered = Date.UTC(2026, 8, 23, 13, 0);
  const text = youtubeGateText(gate({
    state: "held",
    mode: "cooldown",
    cooldown_attempt: 2,
    entered_at_ms: entered,
    next_eligible_at_ms: next,
  })) ?? "";
  assert.match(text, /^YouTube blocked downloads \(cooldown, attempt 2\) since /);
  assert.match(text, / — one test download at .+; the wait doubles after each failed test, up to the longest wait\.$/);
});

test("cooldown hold reasons (adaptive_youtube_cooldown, adaptive_youtube_canary_pending) read as cooldown text", () => {
  for (const holdReason of ["adaptive_youtube_cooldown", "adaptive_youtube_canary_pending"]) {
    const text = youtubeGateText(gate({ state: "held", mode: null, hold_reason: holdReason, cooldown_attempt: 0 }));
    assert.match(text ?? "", /^YouTube blocked downloads \(cooldown\)\.$/);
  }
});

test("youtube_auth_circuit_open reports the sign-in breaker text", () => {
  const next = Date.UTC(2026, 8, 23, 15, 0);
  const text = youtubeGateText(gate({
    state: "held",
    mode: null,
    hold_reason: "youtube_auth_circuit_open",
    next_eligible_at_ms: next,
  }));
  assert.match(text ?? "", /^YouTube rejected the sign-in; downloads paused until .+ or until you reconnect \(Options → YouTube sign-in\)\.$/);
});

test("waiting state without a policy pause reports the safe-start window", () => {
  const next = Date.UTC(2026, 8, 23, 10, 0, 5);
  const text = youtubeGateText(gate({ state: "waiting", mode: null, next_eligible_at_ms: next }));
  assert.match(text ?? "", /^Waiting for the safe-start window \(next start .+\)\.$/);

  const textWithoutTime = youtubeGateText(gate({ state: "waiting", mode: null }));
  assert.equal(textWithoutTime, "Waiting for the safe-start window.");
});

test("the YouTube helper hold explains why downloads are waiting", () => {
  const text = youtubeGateText(gate({ state: "held", mode: null, hold_reason: "youtube_po_provider_unavailable" }));
  assert.equal(text, "YouTube downloads are held: VoxVulgi's local download helper is not available (not installed in this runtime, or not answering). Open the latest failed YouTube job for the reason.");
  const withCooldown = youtubeGateText(gate({ state: "held", mode: "cooldown", hold_reason: "youtube_po_provider_unavailable", next_eligible_at_ms: 1794400000000 }));
  assert.match(withCooldown ?? "", /local download helper.*cooldown.*one test download/);
});

test("the overall queue pause is said in plain words, never as the raw reason code", () => {
  for (const state of ["held", "ready-but-held", "waiting"]) {
    const text = youtubeGateText(gate({ state, mode: null, hold_reason: "queue_paused" }));
    assert.equal(text, "The queue is paused. Queued YouTube downloads wait until you resume it.");
    assert.doesNotMatch(text ?? "", /queue_paused/);
  }
  // A cooldown outranks the pause: the operator must still see that YouTube blocked downloads.
  const cooldown = youtubeGateText(gate({ state: "held", mode: "cooldown", hold_reason: "queue_paused" }));
  assert.match(cooldown ?? "", /^YouTube blocked downloads \(cooldown/);
});

test("every hold reason is a sentence, never an engine code", () => {
  const text = (hold_reason: string | null, state = "held") => youtubeGateText(gate({ state, mode: null, hold_reason })) ?? "";
  assert.match(text("paced_after_youtube_start"), /safe-start window/);
  assert.match(text("worker_unavailable"), /do not run in this session/);
  assert.match(text("youtube_auth_profile_unreadable"), /sign-in could not be read/);
  assert.match(text("youtube_startup_verification"), /after the start/);
  assert.equal(text("some_new_code"), "YouTube downloads wait for now.");
  assert.equal(text("some_new_code", "unknown"), "YouTube downloads wait for now.");
  assert.equal(text(null), "YouTube downloads wait for now.");
  for (const code of ["worker_unavailable", "youtube_auth_profile_unreadable", "paced_after_youtube_start", "queue_paused", "x_y_z"]) {
    assert.ok(!text(code).includes("_"), code);
    assert.ok(!youtubeHoldText(code).includes("_"), code);
  }
  assert.match(youtubeHoldText("adaptive_youtube_cooldown"), /^YouTube blocked downloads/);
});

test("ready state hides a stale hold reason once the policy pause clears", () => {
  assert.equal(youtubeGateText(gate({ state: "ready", mode: "normal", hold_reason: "adaptive_youtube_cooldown" })), null);
});
