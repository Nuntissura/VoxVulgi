import assert from "node:assert/strict";
import test from "node:test";
import { observeDesktopBootstrap, type DesktopBootstrapStatus } from "../src/lib/desktopBootstrap";

test("application readiness waits through runtime and database stages with one status read at a time", async () => {
  const stages: DesktopBootstrapStatus[] = [
    { phase: "verifying_runtime", error: null },
    { phase: "initializing_database", error: null },
    { phase: "ready", error: null },
  ];
  const observed: string[] = [];
  let inFlight = 0;
  await observeDesktopBootstrap(async () => {
    assert.equal(++inFlight, 1);
    await Promise.resolve();
    inFlight--;
    return stages.shift()!;
  }, (status) => observed.push(status.phase), () => false, async () => {});
  assert.deepEqual(observed, ["verifying_runtime", "initializing_database", "ready"]);
});

test("unmount discards a late ready response and failed startup never becomes ready", async () => {
  let cancelled = false;
  const observed: string[] = [];
  await observeDesktopBootstrap(async () => {
    cancelled = true;
    return { phase: "ready", error: null };
  }, (status) => observed.push(status.phase), () => cancelled, async () => {});
  assert.deepEqual(observed, []);
  await observeDesktopBootstrap(async () => ({ phase: "failed", error: "Required file hash mismatch" }),
    (status) => observed.push(status.phase), () => false, async () => { assert.fail("terminal failure must stop polling"); });
  assert.deepEqual(observed, ["failed"]);
});

test("transient IPC readiness errors retry, while unknown status cannot mount the application", async () => {
  let reads = 0;
  const observed: string[] = [];
  await observeDesktopBootstrap(async () => {
    if (++reads === 1) throw new Error("IPC is starting");
    return { phase: "untrusted" } as unknown as DesktopBootstrapStatus;
  }, (status) => observed.push(status.phase), () => false, async () => {});
  assert.equal(reads, 2);
  assert.deepEqual(observed, ["failed"]);
});
