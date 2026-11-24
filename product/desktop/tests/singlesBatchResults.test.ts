import assert from "node:assert/strict";
import test from "node:test";
import {
  reconcileSinglesBatchResults,
  unfinishedSinglesBatchResults,
  type SinglesBatchPreflightRow,
} from "../src/lib/singlesBatchResults.ts";

function row(
  input_index: number,
  url: string,
  status: SinglesBatchPreflightRow["status"] = "ready",
  active_job_id: string | null = null,
  library_item_id: string | null = null,
): SinglesBatchPreflightRow {
  return { input_index, url, status, active_job_id, library_item_id };
}

function job(id: string, url: string, attempt_no: number = 1) {
  return { id, params_json: JSON.stringify({ url }), attempt_no };
}

test("Singles reports exact accepted attempts and preserves duplicate and skipped inputs in original order", () => {
  const url = "https://youtu.be/AbCDefghIJK";
  const results = reconcileSinglesBatchResults([
    row(3, "https://example.com/active", "active", "earlier-job"),
    row(0, ` ${url} `),
    row(4, "bad input", "invalid"),
    row(1, url, "duplicate_input"),
    row(2, "https://example.com/saved", "present", null, "saved-item"),
  ], { kind: "reported", jobs: [job("same-job", url, 4)] });

  assert.deepEqual(results.map(({ input_index, disposition, job_id, attempt_no }) => (
    [input_index, disposition, job_id, attempt_no]
  )), [
    [0, "queued", "same-job", 4],
    [1, "duplicate_input", null, null],
    [2, "already_saved", null, null],
    [3, "already_active", "earlier-job", null],
    [4, "invalid", null, null],
  ]);
  assert.equal(results[0].url, ` ${url} `);
  assert.equal(results[2].library_item_id, "saved-item");
});

test("a receipt only proves its exact URL and positive attempt, with ambiguous receipts left unconfirmed", () => {
  const ambiguous = "https://example.com/ambiguous";
  const malformed = "https://example.com/malformed";
  const results = reconcileSinglesBatchResults([
    row(0, "https://www.youtube.com/watch?v=AbCDefghIJK"),
    row(1, ambiguous),
    row(2, malformed),
    row(3, "https://example.com/no-receipt"),
    row(4, "https://example.com/conflict-one"),
    row(5, "https://example.com/conflict-two"),
  ], {
    kind: "reported",
    jobs: [
      job("alias", "https://youtu.be/AbCDefghIJK"),
      job("ambiguous-first", ambiguous),
      job("ambiguous-second", ambiguous),
      job("unknown-attempt", malformed, 0),
      { id: "wrong-params", params_json: "{", attempt_no: 1 },
      job("same-job", "https://example.com/conflict-one"),
      job("same-job", "https://example.com/conflict-two"),
    ],
  });
  assert.ok(results.every((result) => result.disposition === "unconfirmed" && result.job_id === null));
});

test("a narrow recheck supplies current blockers without replacing accepted IDs or original indices", () => {
  const accepted = "https://example.com/accepted";
  const active = "https://example.com/active";
  const slow = "https://example.com/slow";
  const excluded = "https://example.com/excluded";
  const ready = "https://example.com/ready";
  const results = reconcileSinglesBatchResults([
    row(0, accepted), row(1, active), row(2, slow), row(3, excluded), row(4, ready),
  ], {
    kind: "reported",
    jobs: [job("accepted-job", accepted, 2)],
    rechecked: [
      row(0, active, "active", "other-job"),
      row(1, slow, "storage_slow", null, "slow-item"),
      row(2, excluded, "playlist_excluded"),
      row(3, ready),
      row(4, accepted, "active", "accepted-job"),
    ],
  });
  assert.deepEqual(results.map(({ input_index, disposition, job_id, attempt_no }) => (
    [input_index, disposition, job_id, attempt_no]
  )), [
    [0, "queued", "accepted-job", 2],
    [1, "already_active", "other-job", null],
    [2, "storage_slow", null, null],
    [3, "playlist_excluded", null, null],
    [4, "unconfirmed", null, null],
  ]);
  assert.equal(results[2].library_item_id, "slow-item");
});

test("cancellation, a pre-enqueue failure, and a missing receipt stay distinct", () => {
  const rows = [row(0, "https://example.com/ready"), row(1, "https://example.com/missing", "missing")];
  assert.deepEqual(reconcileSinglesBatchResults(rows, { kind: "canceled" }).map((r) => r.disposition), ["canceled", "missing"]);
  assert.deepEqual(reconcileSinglesBatchResults(rows, { kind: "not_submitted" }).map((r) => r.disposition), ["not_submitted", "missing"]);
  assert.deepEqual(reconcileSinglesBatchResults(rows, { kind: "unconfirmed" }).map((r) => r.disposition), ["unconfirmed", "missing"]);

  const duplicateUrls = [rows[0].url, rows[0].url];
  assert.deepEqual(unfinishedSinglesBatchResults(duplicateUrls, "unconfirmed").map(({ input_index, url }) => [input_index, url]), [
    [0, duplicateUrls[0]],
    [1, duplicateUrls[1]],
  ]);
  assert.ok(unfinishedSinglesBatchResults(duplicateUrls, "not_submitted").every((r) => r.disposition === "not_submitted"));
});

test("the full 468 inputs remain represented when receipts cover only a subset", () => {
  const preflight = Array.from({ length: 468 }, (_, index) => row(index, `https://example.com/${index}`));
  const jobs = preflight.filter((row) => row.input_index % 2 === 0).map((row) => job(`job-${row.input_index}`, row.url));
  const results = reconcileSinglesBatchResults(preflight, { kind: "reported", jobs });
  assert.equal(results.length, 468);
  assert.equal(results.filter((row) => row.disposition === "queued").length, 234);
  assert.equal(results.filter((row) => row.disposition === "unconfirmed").length, 234);
  assert.equal(results.at(-1)?.input_index, 467);
});
