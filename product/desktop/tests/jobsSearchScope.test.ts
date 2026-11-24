import test from "node:test";
import assert from "node:assert/strict";
import { jobsSearchScope, SINGLE_VIDEO_SUMMARY_ID } from "../src/lib/jobsSearchScope";

test("Singles source uses the canonical track, without sending a display sentinel as a source ID", () => {
  assert.deepEqual(jobsSearchScope("all", SINGLE_VIDEO_SUMMARY_ID), { track: "youtube_single", subscriptionId: null });
  assert.deepEqual(jobsSearchScope("youtube_single", SINGLE_VIDEO_SUMMARY_ID), { track: "youtube_single", subscriptionId: null });
});

test("Real source IDs and unrestricted scope retain their exact canonical predicates", () => {
  assert.deepEqual(jobsSearchScope("youtube_recurring", "source-42"), { track: "youtube_recurring", subscriptionId: "source-42" });
  assert.deepEqual(jobsSearchScope("all", null), { track: "all", subscriptionId: null });
});
