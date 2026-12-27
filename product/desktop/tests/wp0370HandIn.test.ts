import assert from "node:assert/strict";
import test, { afterEach } from "node:test";
import { createElement } from "react";
import { setupDom, undeclaredControls } from "./wp0360FakeSourcebook.ts";

const dom = setupDom();
const { cleanup, render, fireEvent } = await import("@testing-library/react");
const { EventHandIn } = await import("../src/features/sourcebook/EventAttachments.tsx");
afterEach(cleanup);

test("hand-in targets one subject and reports new and known separately across retries", async () => {
  const page = "https://example.org/article";
  const picture = "https://cdn.example.org/photo.jpg";
  let queued = 0, polls = 0, filed = 0;
  Object.assign(dom.window, { __TAURI_INTERNALS__: {
    async invoke(_: string, { command, input, operationId }: { command: string; input: Record<string, unknown>; operationId: string }) {
      if (command === "sourcebook.dig.report") {
        assert.deepEqual(input, { event_id: "e", subject_id: "s", limit: 1 });
        return { operator_week_new: Math.min(filed, 1), total: 99 };
      }
      if (command === "sourcebook.pictures.get") {
        assert.ok(operationId);
        assert.deepEqual(input, { event_id: "e", subject_id: "s", items: [{ page_link: page, picture_link: picture }] });
        if (++queued === 1) throw { code: "NOT_PERMITTED", message: "Live access is disabled." };
        return { run_id: "run_" + queued };
      }
      assert.equal(command, "sourcebook.run.status");
      assert.deepEqual(input, { run_id: "run_" + queued });
      if (++polls === 1) throw { code: "STORE_BUSY", message: "Could not read status." };
      if (polls === 2) return { state: "queued", items: [{ status: "waiting" }] };
      if (polls === 3) return { state: "running", items: [{ status: "waiting" }] };
      return { state: "complete", items: [{ status: queued === 2 ? "new" : "known" }] };
    },
  } });
  const ui = render(createElement(EventHandIn, { active: true, eventId: "e", onFiled: () => { filed++; },
    subjects: [{ subject_id: "g", name: "Group", listed: true }, { subject_id: "s", name: "Person", listed: true }] }));
  const change = (label: string, value: string) => fireEvent.change(ui.getByLabelText(label), { target: { value } });
  fireEvent.click(ui.getByText("I found one you missed…"));
  const submit = ui.getByText("Fetch picture") as HTMLButtonElement;
  assert.ok(submit.disabled);
  change("Hand-in subject", "s");
  await ui.findByText(/0 since Monday/);
  change("Source page", page);
  fireEvent.click(submit);
  assert.equal(queued, 0);
  change("Original picture URL", picture);
  fireEvent.click(submit);
  await ui.findByText("Live access is disabled.");
  fireEvent.click(submit);
  await ui.findByText("Could not read status.");
  fireEvent.click(ui.getByText("Check status"));
  await ui.findByText("Queued…");
  await ui.findByText("Fetching picture…");
  await ui.findByText("New picture filed.");
  await ui.findByText(/1 since Monday/);
  assert.equal(queued, 2);
  change("Original picture URL", picture);
  fireEvent.click(submit);
  await ui.findByText("Already known. No new credit.");
  await ui.findByText(/1 since Monday/);
  assert.equal(filed, 2);
  assert.deepEqual(undeclaredControls(ui.container), []);
});
