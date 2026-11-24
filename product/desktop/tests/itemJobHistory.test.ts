import assert from "node:assert/strict";
import test from "node:test";
import { loadCompleteItemJobs } from "../src/lib/itemJobHistory";

test("item job context includes records beyond the old 1000 limit", async () => {
  const all = Array.from({ length: 1207 }, (_, index) => ({ id: `job-${index}`, index }));
  const requests: number[] = [];
  const result = await loadCompleteItemJobs(async (offset, limit) => {
    requests.push(offset);
    return all.slice(offset, offset + limit);
  }, () => true);
  assert.deepEqual(result, all);
  assert.deepEqual(requests, [0, 500, 1000]);
});

test("changing editor item while a page is pending discards the old context", async () => {
  let current = true;
  const result = await loadCompleteItemJobs(async () => {
    current = false;
    return [{ id: "old-item-job" }];
  }, () => current);
  assert.equal(result, null);
});

test("moving history boundaries cannot return duplicate job identities", async () => {
  const first = Array.from({ length: 500 }, (_, index) => ({ id: `job-${index}` }));
  const result = await loadCompleteItemJobs(async (offset) => offset === 0
    ? first : [{ id: "job-499" }, { id: "job-500" }], () => true);
  assert.equal(result?.length, 501);
  assert.equal(new Set(result?.map((row) => row.id)).size, 501);
});

test("failed and repeated ranges do not masquerade as a complete history", async () => {
  await assert.rejects(loadCompleteItemJobs(async () => { throw new Error("Database busy"); }, () => true), /Database busy/);
  const repeated = Array.from({ length: 500 }, (_, index) => ({ id: `job-${index}` }));
  await assert.rejects(loadCompleteItemJobs(async () => repeated, () => true), /changed while loading/);
});
