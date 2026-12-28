import assert from "node:assert/strict";
import test, { afterEach, beforeEach } from "node:test";
import { createElement } from "react";
import type { StillRun } from "../src/features/sourcebook/faceStillsApi";
import { createFake, installTauri, setupDom, UUID, type Call } from "./wp0360FakeSourcebook.ts";

const dom = setupDom();
const route = "sourcebook.facial.stills";
const calls: Call[] = [];
let run: StillRun | null;
let rejectStart: boolean;
let loseStartReply: boolean;
let loseCancelReply: boolean;

function makeRun(id: string): StillRun {
  return {
    run_id: id, job_id: "scheduler-job-a", state: "enumerating", manifest_complete: false, revision: 1,
    counts: { included: 4, settled: 1, analyzed: 0, reused: 1, unavailable: 0, changed: 0, unverified: 0, failed: 0 },
    actions: ["pause", "cancel"],
  };
}

installTauri(dom, createFake(), {
  sourcebook_invoke(args) {
    const call = args as unknown as Call;
    const { command, input, operationId } = call;
    calls.push(call);
    if (command === `${route}.status`) return { run: input.run_id && input.run_id !== run?.run_id ? null : run };
    if (command === `${route}.start`) {
      assert.match(operationId!, UUID);
      if (rejectStart) {
        rejectStart = false;
        throw { code: "STORE_SLOW", message: "The start request was interrupted." };
      }
      run = makeRun(operationId!);
      if (loseStartReply) throw { code: "STORE_SLOW", message: "The start reply was interrupted." };
      return { run };
    }
    if (command === `${route}.control`) {
      assert.match(operationId!, UUID);
      assert.equal(input.run_id, run!.run_id);
      if (input.action === "cancel" && run?.state === "canceled") return { run };
      assert.equal(input.expected_revision, run!.revision);
      switch (input.action) {
        case "pause":
          run = { ...run!, state: "paused", actions: ["resume", "cancel"], revision: run!.revision + 1 };
          break;
        case "resume":
          run = { ...run!, state: "running", actions: ["pause", "cancel"], revision: run!.revision + 1 };
          break;
        case "cancel":
          run = { ...run!, state: "canceled", actions: [], revision: run!.revision + 1 };
          if (loseCancelReply) throw { code: "STORE_SLOW", message: "Cancellation reply was interrupted." };
          break;
        default: throw new Error(`Unexpected control ${String(input.action)}`);
      }
      return { run };
    }
    throw new Error(`Unexpected ${command}`);
  },
});

const { cleanup, fireEvent, render, waitFor } = await import("@testing-library/react");
const { FaceStillsPanel } = await import("../src/features/sourcebook/FaceStillsPanel.tsx");
const panel = (visible = true) => createElement(FaceStillsPanel, { visible });
const mutatingCalls = () => calls.filter(call => call.operationId !== null);
beforeEach(() => {
  calls.length = 0;
  run = null;
  rejectStart = loseStartReply = loseCancelReply = false;
});
afterEach(cleanup);

test("reopening a held run restores its frozen acquisition scope", async () => {
  run = { ...makeRun(crypto.randomUUID()), state: "held", actions: ["resume", "cancel"],
    scope: { kind: "acquisition_jobs", job_ids: ["a", "b"] } };
  const ui = render(panel());
  const jobs = await ui.findByLabelText<HTMLInputElement>("Job IDs");
  assert.equal(jobs.value, "a, b");
  assert.equal(jobs.disabled, true);
  assert.equal(ui.getByRole<HTMLButtonElement>("button", { name: "Resume" }).disabled, false);
  assert.equal(mutatingCalls().length, 0);
});

test("still analysis discloses explicit scope and follows canonical progress and controls", async () => {
  const ui = render(panel());
  await ui.findByText("No still analysis run yet.");
  const start = ui.getByRole<HTMLButtonElement>("button", { name: "Start analysis" });
  assert.equal(start.getAttribute("data-agent-action-id"), "sb-face-stills-start");
  assert.match(ui.getByText(/registered Sourcebook stills/).textContent!, /across Gallery filters and selections/);
  fireEvent.change(ui.getByLabelText("Scope"), { target: { value: "acquisition_jobs" } });
  const jobs = ui.getByLabelText("Job IDs");
  fireEvent.change(jobs, { target: { value: "job-a, job-a" } });
  assert.equal(start.disabled, true);
  fireEvent.change(jobs, { target: { value: "job-a, job_b" } });
  fireEvent.click(start);
  assert.deepEqual(mutatingCalls()[0].input, { scope: { kind: "acquisition_jobs", job_ids: ["job-a", "job_b"] } });
  await ui.findByText("Finding stills · 4 included so far · 1 checked");
  assert.equal(ui.queryByText(/remaining/), null);
  fireEvent.click(ui.getByRole("button", { name: "Pause" }));
  await ui.findByText("Paused · 4 included so far · 1 checked");
  assert.deepEqual(mutatingCalls()[1].input, { run_id: run!.run_id, action: "pause", expected_revision: 1 });
  fireEvent.click(ui.getByRole("button", { name: "Resume" }));
  await ui.findByText("Analyzing · 4 included so far · 1 checked");
  assert.deepEqual(mutatingCalls()[2].input, { run_id: run!.run_id, action: "resume", expected_revision: 2 });
  run = { ...run!, state: "held", manifest_complete: true, revision: 4, actions: ["cancel"],
    message: "Make the image root available, then refresh status.",
    counts: { ...run!.counts, included: 7, settled: 5, analyzed: 1, unavailable: 1, changed: 1, unverified: 1 } };
  fireEvent.click(ui.getByRole("button", { name: "Refresh status" }));
  await ui.findByText("On hold · 5 of 7 checked · 2 remaining");
  assert.equal(ui.getByRole("alert").textContent, "Make the image root available, then refresh status.");
  assert.match(ui.getByText(/1 analyzed/).textContent!, /1 unavailable.*1 changed.*1 unverified/);
  assert.equal(ui.queryByRole("button", { name: "Resume" }), null);
  fireEvent.click(ui.getByRole("button", { name: "Cancel run…" }));
  assert.equal(mutatingCalls().length, 3);
  loseCancelReply = true;
  fireEvent.click(ui.getByRole("button", { name: "Confirm cancellation" }));
  await ui.findByText("Canceled · 5 of 7 checked · 2 remaining");
  const firstCancel = mutatingCalls()[3];
  assert.deepEqual(firstCancel.input, { run_id: run!.run_id, action: "cancel", expected_revision: 4 });
  fireEvent.click(ui.getByRole("button", { name: "Retry request" }));
  await waitFor(() => assert.equal(ui.queryAllByRole("button", { name: "Retry request" }).length, 0));
  const cancelRetry = mutatingCalls()[4];
  assert.deepEqual(cancelRetry.input, firstCancel.input);
  assert.equal(cancelRetry.operationId, firstCancel.operationId);
  assert.equal(new Set(mutatingCalls().map(call => call.operationId)).size, 4);
});

test("an unresolved start retries the same scope and a lost acknowledgement reopens by the exact run ID", async () => {
  const ui = render(panel());
  await ui.findByText("No still analysis run yet.");
  rejectStart = true;
  fireEvent.click(ui.getByRole("button", { name: "Start analysis" }));
  const retry = await ui.findByRole("button", { name: "Retry request" });
  const initial = mutatingCalls()[0];
  assert.deepEqual(initial.input, { scope: { kind: "sourcebook" } });
  await waitFor(() => assert.ok(calls.some(call => call.command === `${route}.status` && call.input.run_id === initial.operationId)));
  loseStartReply = true;
  fireEvent.click(retry);
  await ui.findByText("Finding stills · 4 included so far · 1 checked");
  await waitFor(() => assert.equal(ui.queryAllByRole("button", { name: "Retry request" }).length, 0));
  assert.equal(mutatingCalls().length, 2);
  assert.equal(mutatingCalls()[1].operationId, initial.operationId);
  assert.deepEqual(mutatingCalls()[1].input, initial.input);
  const id = run!.run_id;
  ui.rerender(panel(false));
  assert.equal(ui.queryByRole("region", { name: "Still analysis" }), null);
  ui.rerender(panel());
  await ui.findByText(id);
  fireEvent.change(ui.getByLabelText("Saved run ID"), { target: { value: id } });
  fireEvent.click(ui.getByRole("button", { name: "Open saved run" }));
  await ui.findByText(id);
  assert.deepEqual(calls.at(-1)?.input, { run_id: id });
  fireEvent.click(ui.getByRole("button", { name: "Latest run" }));
  await ui.findByText(id);
  assert.deepEqual(calls.at(-1)?.input, {});
});
