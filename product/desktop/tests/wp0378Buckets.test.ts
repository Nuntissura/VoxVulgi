import assert from "node:assert/strict";
import test, { afterEach } from "node:test";
import { createElement } from "react";
import { buildAgentUiAudit } from "../src/lib/agentUiAudit.ts";
import { createFake, installTauri, setupDom, undeclaredControls, UUID } from "./wp0360FakeSourcebook.ts";

const dom = setupDom();
for (const name of ["HTMLInputElement", "HTMLButtonElement", "HTMLTextAreaElement", "HTMLSelectElement", "HTMLDetailsElement"] as const) {
  Object.defineProperty(globalThis, name, { configurable: true, value: dom.window[name] });
}
const fake = createFake();
const calls: Record<string, unknown>[] = [];
const buckets = ["Baseline", "Fansign"].map((label, index) => ({
  label, id: String(index), criterion: label, subject_id: null, target: 500, credited: index ? 0 : 1, count: index ? 0 : 2,
}));
const items = ["item-000", "item-119"].map(item_id => ({ item_id, bucket_id: "0", revision: 3 }));
installTauri(dom, fake, {
  sourcebook_buckets({ input }) {
    calls.push(input as Record<string, unknown>);
    return { buckets, items, can_undo: true };
  },
});
const { cleanup, render, fireEvent, waitFor, within } = await import("@testing-library/react");
const { hydrateUiPreferences } = await import("../src/lib/persist.ts");
await hydrateUiPreferences();
const { SourcebookPage } = await import("../src/features/sourcebook/SourcebookPage.tsx");
const { BucketBar } = await import("../src/features/sourcebook/BucketBar.tsx");
afterEach(() => { cleanup(); calls.length = 0; });

test("Gallery tags the full bucket, including offscreen images, with confirmation, cancellation and Undo", async t => {
  fake.reset();
  const tag = fake.seed("tag", "Stage", []);
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 600);
  t.mock.getter(dom.window.Element.prototype, "clientWidth", () => 900);
  const ui = render(createElement(SourcebookPage, { visible: true }));
  fireEvent.click(ui.getByRole("tab", { name: "Gallery" }));
  await ui.findByRole("button", { name: /^Open picture 1:/ });
  assert.equal(ui.queryByRole("button", { name: /^Open picture 120:/ }), null);
  assert.deepEqual(calls, []);
  fireEvent.click(ui.getByText("Buckets"));
  const tagAll = await ui.findByText("Tag bucket…");
  fireEvent.click(tagAll);
  const line = () => within(ui.getByTestId("sb-gallery-run-line"));
  assert.ok(line().getByText("Tag all 2 items in “Baseline” with"));
  fireEvent.click(line().getByText("Cancel"));
  assert.equal(fake.of("sourcebook.bulk.apply").length, 0);
  fireEvent.click(tagAll);
  fireEvent.click(line().getByText("Confirm"));
  fireEvent.click(await line().findByText("Undo", {}, { timeout: 3000 }));
  assert.deepEqual(fake.of("sourcebook.bulk.apply")[0].input, {
    action: "link", tag_id: tag, target: { item_ids: ["item-000", "item-119"] },
  });
  await ui.findByText("Undone: 2 items put back.", {}, { timeout: 3000 });
});

test("bucket edits use audited controls, explicit destinations and the complete revisioned selection", async t => {
  t.mock.method(dom.window.HTMLElement.prototype, "getClientRects", () => [{}]);
  const ui = render(createElement(BucketBar, {
    picked: new Set(items.map(i => i.item_id)), subjects: { subjects: [], loaded: true, version: 1, error: null },
    busy: false, subjectId: null, onChange() {}, onTag() {},
  }));
  const click = (name: string) => fireEvent.click(ui.getByText(name));
  const change = (name: string, value: string) => fireEvent.change(ui.getByLabelText(name), { target: { value } });
  await ui.findByText("New bucket");
  assert.deepEqual(undeclaredControls(ui.container), []);
  const actions = (id: string) => buildAgentUiAudit().elements.find(e => e.product_action_id === "sourcebook.buckets." + id)?.safe_actions;
  assert.ok(actions("pick")?.includes("select_option"));
  assert.deepEqual(actions("open"), ["scroll_into_view"]);
  click("Remove…");
  assert.equal((ui.getByText("Confirm removal") as HTMLButtonElement).disabled, true);
  change("Move all 2 images to", "1");
  click("Cancel");
  assert.deepEqual(calls, [{ action: "list" }]);
  change("Bucket", "1");
  click("Move 2 here");
  await waitFor(() => assert.equal(calls.length, 2));
  assert.match(String(calls[1].operation_id), UUID);
  assert.deepEqual(calls[1].items, items.map(({ item_id, revision }) => ({ item_id, revision })));
  assert.equal(calls[1].bucket_id, "1");
  click("New bucket");
  assert.ok(actions("label")?.includes("set_value"));
  change("Name", "Concerts");
  change("Criterion", "Tour");
  change("Target", "500");
  click("Create");
  await ui.findByText("New bucket");
  assert.deepEqual(calls[2], { action: "create", operation_id: calls[2].operation_id, label: "Concerts", criterion: "Tour", subject_id: null, target: 500 });
});

test("WP-0381 a removed requirement destination cannot fall back to the first gallery bucket", async () => {
  const ui = render(createElement(BucketBar, {
    initialBucketId: "removed", picked: new Set(["item-000"]),
    subjects: { subjects: [], loaded: true, version: 1, error: null },
    busy: false, subjectId: null, onChange() {}, onTag() {},
  }));
  await ui.findByText(/Bucket unavailable/);
  const picker = ui.getByLabelText("Bucket") as HTMLSelectElement;
  assert.equal(picker.value, "");
  assert.equal(ui.queryByText("Move 1 here"), null);
  assert.equal(ui.queryByText("Open folder"), null);
  fireEvent.change(picker, { target: { value: "1" } });
  assert.ok(ui.getByText("Move 1 here"));
  assert.deepEqual(calls, [{ action: "list" }]);
});
