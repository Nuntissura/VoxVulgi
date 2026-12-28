import assert from "node:assert/strict";
import test, { afterEach, beforeEach } from "node:test";
import { createElement } from "react";
import { createFake, installTauri, setupDom, UUID } from "./wp0360FakeSourcebook.ts";
import type { FaceBatchAction, FaceBatchItem, FaceBatchPage } from "../src/features/sourcebook/faceBatchApi";

const dom = setupDom();
const route = "sourcebook.facial.batch";
const previewId = "74679f79-c62f-4e31-8955-cba317cc518e";
const ids = Array.from({ length: 31 }, (_, i) => `picture-${i + 1}`);
const calls: { command: string; input: Record<string, unknown>; operationId: string | null }[] = [];
const catalog = { tags: [{ tag_id: "tag-a", name: "Reviewed", kind: "tag" as const, rev: 1,
  state: "active" as const, merged_into: null, count: 0 }], loaded: true, error: null, version: 1 };
const buckets = [{ id: "bucket-a", label: "Research", subject_id: null }];
const subjects = { subjects: [], loaded: true, error: null, version: 1 };
let action: FaceBatchAction;
let itemIds: string[];
let applyOp: string | null;
let applyAttempts: number;
let undoAttempts: number;
let undoResume: FaceBatchPage["undo_resume"];

function result(offset: number): FaceBatchPage {
  const count = itemIds.length;
  const applied = applyAttempts === 0 ? 0 : applyAttempts === 1 ? 1 : count;
  const failed = applyAttempts === 1 ? 1 : 0;
  const undone = undoAttempts > 1 ? 1 : 0;
  const items = itemIds.slice(offset, offset + 30).map((id, local): FaceBatchItem => {
    const index = local + offset;
    const state = ["target_only", "target_with_others", "rival", "insufficient_evidence"][index % 4];
    const effect = action.kind === "tag" ? { kind: "tag" as const, target: { tag_id: action.tag_id }, before: { linked: false }, linked: true }
      : { kind: "filing" as const, preview: { filing: { from_bucket: null, to_bucket: "bucket-a", links: [] } } };
    return {
      item_id: id, state, reason: "Review available evidence.", effect,
      result: { state: index < applied ? "committed" : index === 1 && applyAttempts === 1 ? "failed" : "pending" },
      undo: index === count - 1 && undoAttempts > 0 ? { state: undoAttempts === 1 ? "unacknowledged" : "undone" } : null,
    };
  });
  return { preview_id: previewId, manifest_revision: "manifest-123", target_person_id: "person-a", total: count,
    offset, next_offset: offset + 30 < count ? offset + 30 : null, operation_id: applyOp, action, items, undo_resume: undoResume,
    progress: { pending: count - applied - failed, committed: applied - undone, unchanged: 0, deferred: 0, stale: 0,
      refused: 0, failed, unacknowledged: 0, undone,
      resumable: count - applied },
  };
}

installTauri(dom, createFake(), {
  sourcebook_invoke(args) {
    const { command, input, operationId } = args as typeof calls[number];
    calls.push({ command, input, operationId });
    if (command === "sourcebook.facial.review.get") return { people: [{ person_id: "person-a", label: "Ada" }] };
    switch (command) {
      case `${route}.preview`:
        action = input.action as FaceBatchAction;
        itemIds = (input.target as { item_ids: string[] }).item_ids;
        return result(0);
      case `${route}.confirm`:
        applyOp = operationId;
        applyAttempts++;
        return result(0);
      case `${route}.page`:
      case `${route}.status`:
        return result(input.offset as number);
      case `${route}.undo`:
        undoAttempts++;
        undoResume = undoAttempts === 1 ? { operation_id: operationId!, item_ids: input.item_ids as string[], remaining: 1 } : null;
        return { ...result(0), undo_operation_id: operationId, undo_resumable: undoAttempts === 1 ? 1 : 0 };
      default: throw new Error(`Unexpected ${command}`);
    }
  },
});

const { cleanup, fireEvent, render, waitFor } = await import("@testing-library/react");
const { FaceBatchReview } = await import("../src/features/sourcebook/FaceBatchReview.tsx");
function review(itemIds: string[]) {
  return createElement(FaceBatchReview, { itemIds, catalog, buckets, subjects, selectionChanged: false,
    otherRun: false, onChanged() {}, close() {} });
}
beforeEach(() => {
  calls.length = 0;
  action = { kind: "tag", tag_id: "tag-a", linked: true };
  itemIds = [];
  applyOp = null;
  applyAttempts = undoAttempts = 0;
  undoResume = null;
});
afterEach(cleanup);

test("batch review freezes a cross-page selection and resumes apply and selected undo by operation ID", async () => {
  const ui = render(review(ids));
  await ui.findByRole("option", { name: "Ada" });
  fireEvent.change(ui.getByLabelText("Target Person"), { target: { value: "person-a" } });
  fireEvent.change(ui.getByLabelText("Tag"), { target: { value: "tag-a" } });
  fireEvent.click(ui.getByRole("button", { name: "Preview batch" }));
  const confirm = await ui.findByRole("button", { name: "Confirm batch" });
  assert.equal(confirm.hasAttribute("data-agent-action-id"), false);
  assert.deepEqual(calls[1].input, {
    target: { item_ids: ids }, target_person_id: "person-a", action: { kind: "tag", tag_id: "tag-a", linked: true }, limit: 30,
  });
  assert.ok(ui.getAllByText("Possible wrong person").length);
  assert.ok(ui.getAllByText("Insufficient evidence").length);
  assert.ok(ui.getAllByText("Possible match: expected person with others").length);
  fireEvent.click(ui.getByRole("button", { name: "Next page" }));
  await ui.findByText("picture-31");
  assert.equal(calls.some(call => call.command === `${route}.confirm`), false);
  assert.deepEqual(calls.at(-1)?.input, { preview_id: previewId, offset: 30, limit: 30 });

  fireEvent.click(ui.getByRole("button", { name: "Confirm batch" }));
  await waitFor(() => assert.match(ui.getByTestId("sb-face-batch-progress").textContent ?? "", /1 of 31 applied.*1 failed/));
  fireEvent.click(ui.getByRole("button", { name: "Resume batch" }));
  await waitFor(() => assert.match(ui.getByTestId("sb-face-batch-progress").textContent ?? "", /31 of 31 applied/));
  const attempts = calls.filter(call => call.command === `${route}.confirm`);
  assert.equal(attempts.length, 2);
  assert.match(attempts[0].operationId ?? "", UUID);
  assert.deepEqual(attempts[1], attempts[0]);

  fireEvent.click(ui.getByRole("button", { name: "Next page" }));
  fireEvent.click(await ui.findByRole("button", { name: "Select to undo" }));
  fireEvent.click(ui.getByRole("button", { name: "Review undo (1)" }));
  const undo = ui.getByRole("button", { name: "Confirm undo" });
  assert.equal(undo.hasAttribute("data-agent-action-id"), false);
  fireEvent.click(undo);
  await ui.findByTestId("sb-face-batch-undo-receipt");
  ui.unmount();

  const reopened = render(review([]));
  fireEvent.change(reopened.getByLabelText("Saved batch ID"), { target: { value: previewId } });
  fireEvent.click(reopened.getByRole("button", { name: "Open saved batch" }));
  fireEvent.click(await reopened.findByRole("button", { name: "Retry undo" }));
  await waitFor(() => assert.equal(Boolean(reopened.queryByRole("button", { name: "Retry undo" })), false));
  const undoCalls = calls.filter(call => call.command === `${route}.undo`);
  assert.equal(undoCalls.length, 2);
  assert.equal(undoCalls[0].input.preview_id, previewId);
  assert.deepEqual(undoCalls[0].input.item_ids, [ids[30]]);
  assert.match(undoCalls[0].operationId ?? "", UUID);
  assert.deepEqual(undoCalls[0], undoCalls[1]);
  assert.notEqual(undoCalls[0].operationId, attempts[0].operationId);
  fireEvent.click(reopened.getByRole("button", { name: "Next page" }));
  assert.ok(await reopened.findByText("Undone"));
});

test("opening a compact batch preview resets its scroll and reveals it in Gallery", async () => {
  const ui = render(createElement("div", { className: "sb-panel", "data-testid": "compact-gallery" }, review(["picture-a"])));
  const gallery = ui.getByTestId("compact-gallery");
  const batch = ui.getByTestId("sb-face-batch-panel");
  Object.defineProperties(gallery, { clientHeight: { value: 260 }, scrollHeight: { value: 665 } });
  gallery.getBoundingClientRect = () => ({ top: 310, bottom: 570 }) as DOMRect;
  batch.getBoundingClientRect = () => ({ top: 521, bottom: 803 }) as DOMRect;
  batch.scrollTop = 163;

  await ui.findByRole("option", { name: "Ada" });
  fireEvent.change(ui.getByLabelText("Target Person"), { target: { value: "person-a" } });
  fireEvent.change(ui.getByLabelText("Tag"), { target: { value: "tag-a" } });
  fireEvent.click(ui.getByRole("button", { name: "Preview batch" }));
  await ui.findByRole("button", { name: "Confirm batch" });

  assert.equal(batch.scrollTop, 0);
  assert.equal(gallery.scrollTop, 211);
  assert.equal(calls.some(call => call.command === `${route}.confirm`), false);
});

test("filing preview shows both physical homes and leaves the move for explicit confirmation", async () => {
  const ui = render(review(["picture-a"]));
  await ui.findByRole("option", { name: "Ada" });
  fireEvent.change(ui.getByLabelText("Target Person"), { target: { value: "person-a" } });
  fireEvent.change(ui.getByLabelText("Batch action"), { target: { value: "filing" } });
  fireEvent.change(ui.getByLabelText("Destination bucket"), { target: { value: "bucket-a" } });
  fireEvent.click(ui.getByRole("button", { name: "Preview batch" }));
  assert.ok(await ui.findByText("Home Unfiled → Research (bucket-a)"));
  assert.deepEqual(calls[1].input, { target: { item_ids: ["picture-a"] }, target_person_id: "person-a",
    action: { kind: "filing", destination_bucket_id: "bucket-a" }, limit: 30 });
  assert.equal(calls.some(call => call.command === `${route}.confirm`), false);
});
