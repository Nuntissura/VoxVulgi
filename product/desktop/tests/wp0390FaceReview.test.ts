import assert from "node:assert/strict";
import test, { afterEach, beforeEach } from "node:test";
import { createElement } from "react";
import { createFake, installTauri, setupDom, UUID } from "./wp0360FakeSourcebook.ts";
import type { FaceItem } from "../src/features/sourcebook/faceReviewApi.ts";

const dom = setupDom();
const calls: { command: string; input: Record<string, unknown>; operationId: string | null }[] = [];
const route = "sourcebook.facial.review";
const people = [{ person_id: "person-a", label: "Ada" }, { person_id: "person-b", label: "Bea" }];
const source = (): FaceItem => ({
  item_id: "photo-12", item_revision: 10, source_revision: "hash",
  analysis: { state: "no_model", reason: "You can still review faces by hand." },
  people, groups: [], operations: [],
  faces: [
    { face_id: "face-a", face_revision: 8, region: [.25, .25, .25, .25],
      proposal: { state: "suggested", person_id: "person-a" } },
    { face_id: "face-b", face_revision: 9, region: [.5, .25, .25, .25],
      assignment: { person_id: "person-b" } },
  ],
  held_faces: [{ face_id: "face-held", face_revision: 21, source_revision: "old-hash", reason: "source_changed" }],
});
let item: FaceItem;
let failApply: boolean;
let groupsIncomplete: boolean;
installTauri(dom, createFake(), {
  sourcebook_invoke(args) {
    const { command, input, operationId } = args as typeof calls[number];
    calls.push({ command, input, operationId });
    if (command === `${route}.get`) {
      if (input.people) return { people };
      if (input.job_id) return { job_id: input.job_id, expected_person: people[0], items: [
        { item_id: item.item_id, title: "Backstage photo", state: "rival", reason: "Check the original." },
      ] };
      if (input.person_id) return { items: [{ item_id: item.item_id, title: "Group photo" }] };
      return item;
    }
    if (command === `${route}.groups`) {
      const [first, second, third] = input.item_ids as string[];
      return groupsIncomplete ? {
        status: "incomplete", item_count: 3, evaluated_items: 2, groups: [],
        excluded: [{ item_id: third, reason: "analysis_stale_or_incomplete" }],
      } : {
        status: "ready", item_count: 3, evaluated_items: 3, excluded: [],
        groups: [{ group_id: "group-a", members: [first, second, third].map((item_id, index) => ({
          item_id, face_id: `face-${index}`, source_revision: "before", region: [.25, .25, .25, .25],
        })) }],
      };
    }
    if (command === "sourcebook.gallery.rows") return {
      rows: [{ id: (input.item_ids as string[])[0], media_path: "D:\\fixture\\picture.jpg", kind: "image", scrape_id: "after" }],
      missing: [], elapsed_ms: 0,
    };
    if (command === `${route}.preview`) return { preview_id: "preview-1", affected: [
      { kind: "placement", id: "face-a", summary: "Confirm the selected face for Ada." },
    ] };
    if (command === `${route}.apply`) {
      if (failApply) {
        failApply = false;
        throw new Error("The save reply was interrupted.");
      }
      item.faces[0].assignment = { person_id: "person-a" };
      return { operation_id: operationId };
    }
    throw new Error(`Unexpected command: ${command}`);
  },
});

const { cleanup, fireEvent, render, waitFor } = await import("@testing-library/react");
const { FaceGroupReview } = await import("../src/features/sourcebook/FaceGroupReview.tsx");
const { FaceReview } = await import("../src/features/sourcebook/FaceReview.tsx");
const { GalleryPeopleSearch, JobFaceReview } = await import("../src/features/sourcebook/FaceReviewSearch.tsx");

beforeEach(() => {
  item = source();
  calls.length = 0;
  failApply = false;
  groupsIncomplete = false;
});
afterEach(cleanup);

test("per-face suggestion and confirmed state stay distinct until explicit reviewed Apply", async () => {
  const ui = render(createElement(FaceReview, { itemId: item.item_id, stage: null }));
  assert.ok(await ui.findByText("Confirmed: Bea"));
  assert.ok(ui.getAllByText("Suggestion: Ada").length);
  assert.ok(ui.getByText("Prior face decisions held for review (1)"));
  assert.deepEqual(calls.map(call => call.command), [`${route}.get`]);

  fireEvent.click(ui.getByRole("button", { name: "Same" }));
  const apply = await ui.findByRole("button", { name: "Apply face review" });
  assert.equal(apply.hasAttribute("data-agent-action-id"), false);
  assert.deepEqual(calls[1].input, {
    item_id: item.item_id, expected_item_revision: 10,
    action: { kind: "same", face_id: "face-a", face_revision: 8, person_id: "person-a" },
  });
  assert.equal(calls.some(call => call.command.endsWith(".apply")), false);

  failApply = true;
  fireEvent.click(apply);
  assert.ok(await ui.findByRole("alert"));
  fireEvent.click(ui.getByRole("button", { name: "Retry save" }));
  await waitFor(() => assert.ok(ui.getAllByText("Confirmed: Ada").length));
  const attempts = calls.filter(call => call.command.endsWith(".apply"));
  assert.equal(attempts.length, 2);
  assert.match(attempts[0].operationId ?? "", UUID);
  assert.deepEqual(attempts[0], attempts[1]);
  assert.deepEqual(attempts[0].input, { preview_id: "preview-1" });
});

test("manual geometry is previewable with a missing model and invalid bounds cannot publish", async () => {
  const ui = render(createElement(FaceReview, { itemId: item.item_id, stage: null }));
  fireEvent.click(await ui.findByRole("button", { name: "Add manual face" }));
  assert.ok(ui.getByText(/Face model unavailable/));
  for (const [label, value] of [["Left", "25"], ["Top", "25"], ["Width", "90"], ["Height", "25"]]) {
    fireEvent.change(ui.getByLabelText(`${label} (%)`), { target: { value } });
  }
  const preview = ui.getByRole("button", { name: "Preview region" }) as HTMLButtonElement;
  assert.equal(preview.disabled, true);
  fireEvent.change(ui.getByLabelText("Width (%)"), { target: { value: "25" } });
  assert.equal(preview.disabled, false);
  fireEvent.click(preview);
  await ui.findByTestId("sb-face-preview");
  assert.deepEqual(calls[1].input, {
    item_id: item.item_id, expected_item_revision: 10, action: { kind: "manual_face", region: [.25, .25, .25, .25] },
  });
  assert.equal(calls.some(call => call.command.endsWith(".apply")), false);
});

test("selective undo previews the chosen current facts and excludes later edits", async () => {
  item.operations = [{ operation_id: "saved-op", facts: [
    { key: "face.face-a", rev: 8, summary: "Face region", current: true },
    { key: "placement.face-a", rev: 11, summary: "Confirmed assignment", current: false },
    { key: "trusted.face-a", rev: 14, summary: "Exemplar authorization", current: true },
  ] }];
  const ui = render(createElement(FaceReview, { itemId: item.item_id, stage: null }));
  assert.ok(await ui.findByText("Face review history"));
  const stale = ui.getByText("Confirmed assignment · Changed since") as HTMLButtonElement;
  assert.equal(stale.disabled, true);
  fireEvent.click(ui.getByText("Exemplar authorization"));
  fireEvent.click(ui.getByText("Preview undo"));
  await ui.findByTestId("sb-face-preview");
  assert.deepEqual(calls[1].input, {
    item_id: item.item_id, expected_item_revision: 10,
    action: { kind: "undo", operation_id: "saved-op", facts: ["face.face-a"] },
  });
  assert.equal(calls.some(call => call.command.endsWith(".apply")), false);
});

test("unnamed grouping reads the frozen pictures and leaves incomplete evidence for review", async () => {
  const itemIds = ["page-1-picture", "page-2-picture", "page-3-picture"];
  const ui = render(createElement(FaceGroupReview, { itemIds, selectionChanged: true, close() {} }));
  assert.ok(await ui.findByText("3 of 3 pictures evaluated."));
  assert.ok(ui.getByText("3 similar faces"));
  assert.ok(ui.getByText(/Gallery selection changed/));
  assert.deepEqual(calls.map(call => call.input), [{ item_ids: itemIds }]);

  fireEvent.click(ui.getByRole("button", { name: "Picture 1" }));
  assert.ok(await ui.findByText("The original changed. Refresh the group results."));
  assert.deepEqual(calls[1].input, { item_ids: [itemIds[0]], query: null, subject_id: null, source_key: null });

  groupsIncomplete = true;
  fireEvent.click(ui.getByRole("button", { name: "Refresh results" }));
  assert.ok(await ui.findByText(/2 of 3 pictures evaluated/));
  assert.ok(ui.getByText(/Picture 3 · Review or refresh/));
  assert.equal(ui.queryByText("3 similar faces"), null);
  assert.deepEqual(calls.map(call => call.command), [`${route}.groups`, "sourcebook.gallery.rows", `${route}.groups`]);
  assert.deepEqual(calls[2].input, { item_ids: itemIds });
});

test("identity review reads the named job only after opening and labels a possible wrong person", async () => {
  const ui = render(createElement(JobFaceReview, { subjectId: "subject-a", jobId: "job-a" }));
  assert.deepEqual(calls, []);
  fireEvent.click(ui.getByRole("button", { name: "Review identity in this job" }));
  assert.ok(await ui.findByText("Possible wrong person"));
  assert.ok(ui.getByText("Expected person: Ada"));
  assert.ok(ui.getByText("Check the original."));
  assert.deepEqual(calls.map(call => call.input), [{ subject_id: "subject-a", job_id: "job-a" }]);
});

test("Gallery People search reveals its form and results within the compact panel", async () => {
  const ui = render(createElement("div", { className: "sb-panel", "data-testid": "compact-gallery" }, createElement(GalleryPeopleSearch)));
  const gallery = ui.getByTestId("compact-gallery");
  const peoplePanel = ui.getByRole("region", { name: "Gallery People search" });
  Object.defineProperties(gallery, { clientHeight: { value: 250 }, scrollHeight: { value: 430 } });
  gallery.getBoundingClientRect = () => ({ top: 310, bottom: 560 }) as DOMRect;
  peoplePanel.getBoundingClientRect = () => ({ top: 444, bottom: 580 }) as DOMRect;
  peoplePanel.scrollTop = 42;

  await ui.findByRole("button", { name: "Ada" });
  fireEvent.change(ui.getByRole("searchbox", { name: "Person name" }), { target: { value: "Ada" } });
  fireEvent.click(ui.getByRole("button", { name: "Find People" }));
  await ui.findByRole("button", { name: "Ada" });

  assert.equal(peoplePanel.scrollTop, 0);
  assert.equal(gallery.scrollTop, 20);
  assert.deepEqual(calls.map(call => call.input), [{ people: true }, { people: true, query: "Ada" }]);
  assert.ok(calls.every(call => call.command === `${route}.get`));
});

test("People search reads independently and the same picture can appear for two confirmed People", async () => {
  const ui = render(createElement(GalleryPeopleSearch));
  fireEvent.click(await ui.findByRole("button", { name: "Ada" }));
  assert.ok(await ui.findByText("Group photo"));
  fireEvent.click(ui.getByRole("button", { name: "Bea" }));
  assert.ok(await ui.findByText("Group photo"));
  assert.deepEqual(calls.map(call => call.input), [{ people: true }, { person_id: "person-a" }, { person_id: "person-b" }]);
  assert.equal(calls.every(call => call.command === `${route}.get`), true);
});
