import assert from "node:assert/strict";
import test, { afterEach } from "node:test";
import { createElement } from "react";
import { setupDom, undeclaredControls } from "./wp0360FakeSourcebook.ts";
import { buildAgentUiAudit } from "../src/lib/agentUiAudit.ts";

const dom = setupDom();
for (const name of ["HTMLInputElement", "HTMLButtonElement", "HTMLTextAreaElement", "HTMLSelectElement", "HTMLDetailsElement"] as const) {
  Object.defineProperty(globalThis, name, { configurable: true, value: dom.window[name] });
}
const { cleanup, fireEvent, render, waitFor } = await import("@testing-library/react");
const { SubjectDig } = await import("../src/features/sourcebook/SubjectDig.tsx");
const { SearchKeys } = await import("../src/features/sourcebook/SearchKeys.tsx");
afterEach(cleanup);

test("event reports use separate backend cursors and exclude late answers", async () => {
  const second = { phase: "past", sort_day: 20260412, event_id: "one" };
  let release!: () => void;
  const late = new Promise<void>(resolve => { release = resolve; });
  const reads: unknown[] = [];
  Object.assign(dom.window, { __TAURI_INTERNALS__: {
    async invoke(command: string, args: { command: string; input: Record<string, unknown> }) {
      if (command === "sourcebook_job_resume") return { revision: 0, requirements: [] };
      assert.equal(command, "sourcebook_invoke");
      const { input } = args;
      if (args.command === "sourcebook.calendar.event.get") return { source_count: input.event_id === "two" ? 9 : 1 };
      assert.equal(input.subject_id, "subject");
      if (args.command === "sourcebook.calendar.page") {
        if (input.cursor) assert.deepEqual(input.cursor, second);
        const name = input.cursor ? "two" : "one";
        return { rows: [{ name, event_id: name, day_text: "2026-04-12" }], next: input.cursor ? null : second };
      }
      assert.equal(args.command, "sourcebook.dig.report");
      reads.push([input.event_id, input.cursor]);
      if (input.event_id === "one") await late;
      return { total: 26, open: 23, accepted_originals: 8, next_cursor: input.cursor ? null : "continue",
        rows: [{ branch: "x", status: "unsearched", query: input.event_id ?? "subject leads", calls: 0,
          claimed_by: "agent-1", expires_at_ms: Date.now() + (input.cursor ? -60_000 : 60_000),
          pages: 0, pictures_new: 0, pictures_known: 0, next_action: input.cursor ? "second page" : "first page" }] };
    },
  } });
  const ui = render(createElement(SubjectDig, { subjectId: "subject" }));
  await ui.findByText("subject leads");
  assert.ok(ui.getByText(/Claimed by agent-1 until/));
  fireEvent.click(await ui.findByText("More events"));
  await ui.findByText(/· two/);
  const choose = (value: string) => fireEvent.change(ui.getByLabelText("Research for"), { target: { value } });
  choose("one");
  choose("two");
  await ui.findByText("two");
  release();
  fireEvent.click(ui.getByText("Next"));
  await ui.findByText("second page");
  assert.equal(ui.queryByText(/Claimed by/), null);
  assert.ok(ui.getByText("9 sources"));
  assert.ok(ui.getByText("23 open leads · 8 accepted originals"));
  assert.deepEqual(undeclaredControls(ui.container), []);
  fireEvent.click(ui.getByText("Previous"));
  await ui.findByText("first page");
  assert.equal(ui.queryByText("one"), null);
  assert.deepEqual(reads, [[null, null], ["one", null], ["two", null], ["two", "continue"], ["two", null]]);
});

test("subject requirements show credited pictures and refresh independently of leads", async () => {
  const reads: unknown[] = [];
  Object.assign(dom.window, { __TAURI_INTERNALS__: {
    async invoke(command: string, args: { command: string }) {
      if (command === "sourcebook_job_resume") {
        reads.push(args);
        if (reads.length === 2) throw new Error("Offline");
        return { revision: 2, requirements: [
          { revision: 1, criterion: "press", label: "Press", bucket_id: "a", credited: 5, target: 10 },
          { revision: 2, criterion: "fansign", label: "Additional images", bucket_id: "b", credited: 0, target: 500 },
        ] };
      }
      if (args.command === "sourcebook.calendar.page") return { rows: [], next: null };
      return { rows: [], total: 0, open: 0, accepted_originals: 0, next_cursor: null };
    },
  } });
  const ui = render(createElement(SubjectDig, { subjectId: "summer" }));
  await ui.findByText("Requirements · revision 2");
  assert.ok(ui.getByText("Press · 5 of 10 credited"));
  assert.ok(ui.getByText("Additional images (fansign) · 0 of 500 credited"));
  fireEvent.click(ui.getByText("Refresh report"));
  await ui.findByText(/Could not load requirements/);
  assert.equal(ui.queryByText(/5 of 10 credited/), null);
  await ui.findByText(/No leads here/);
  assert.deepEqual(reads, [{ subjectId: "summer" }, { subjectId: "summer" }]);
});

test("Timeline and gaps separates group evidence and undated leads across pages", async () => {
  const reads: unknown[] = [];
  Object.assign(dom.window, { __TAURI_INTERNALS__: {
    async invoke(action: string, { command, input }: { command: string; input: Record<string, unknown> }) {
      if (action === "sourcebook_job_resume") return { revision: 0, requirements: [] };
      if (command === "sourcebook.calendar.page") return { rows: [], next: null };
      if (command === "sourcebook.dig.report") return { rows: [], total: 0, open: 0, accepted_originals: 0, next_cursor: null };
      assert.equal(command, "sourcebook.calendar.resolve");
      reads.push(input);
      const entry = { markets: ["KR", "JP"], next_action: "Research more sources" };
      return input.cursor
        ? { rows: [{ ...entry, name: "Unplaced lead", event_id: null, kind: "query", timeline_state: "undated" }], next_cursor: null }
        : { rows: [{ ...entry, name: "<b>Concert</b>", event_id: "one", group_only: true, source_count: 1, day_text: "2026-04-12",
          kind: "brand_event", career_phase: "Predebut", timeline_state: "verified", published_on: "2026-04-13" }], next_cursor: "more" };
    },
  } });
  const ui = render(createElement(SubjectDig, { subjectId: "subject" }));
  fireEvent.change(ui.getByLabelText("Research for"), { target: { value: "timeline" } });
  await ui.findByText("1 source");
  await ui.findByText("Group only · individual attendance unknown");
  assert.ok(ui.getByText("<b>Concert</b>"));
  assert.ok(ui.getByText("Published 2026-04-13"));
  assert.ok(ui.getByText("2026-04-12"));
  assert.ok(ui.getByText("KR · JP"));
  fireEvent.click(ui.getByText("Next"));
  await ui.findByText("Unplaced lead");
  assert.ok(ui.getByText("Undated"));
  assert.equal(ui.queryByText("2026-04-12"), null);
  assert.deepEqual(undeclaredControls(ui.container), []);
  assert.deepEqual(reads, [null, "more"].map(cursor => ({ subject_id: "subject", limit: 25, cursor })));
});

test("search credentials are redacted during entry and never become agent actions", async t => {
  t.mock.method(dom.window.HTMLElement.prototype, "getClientRects", () => [{}]);
  const calls: unknown[] = [];
  Object.assign(dom.window, { __TAURI_INTERNALS__: {
    async invoke(command: string, args: Record<string, unknown>) {
      if (command === "sourcebook_search_keys_status") return { naver: false, brave: false };
      assert.equal(command, "sourcebook_search_keys_set");
      calls.push(args);
      return { naver: Boolean(args.secret), brave: false };
    },
  } });
  const ui = render(createElement(SearchKeys, { installed: true }));
  fireEvent.click(ui.getByText("Picture search providers"));
  const id = await ui.findByLabelText("Client ID") as HTMLInputElement;
  const secret = ui.getByLabelText("Client secret") as HTMLInputElement;
  fireEvent.change(id, { target: { value: "private-client" } });
  fireEvent.change(secret, { target: { value: "private-value" } });
  const audit = buildAgentUiAudit();
  assert.doesNotMatch(JSON.stringify(audit), /private-client|private-value/);
  const controls = audit.elements.filter(row => ["button", "input"].includes(row.tag));
  assert.equal(controls.length, 5);
  for (const control of controls) {
    assert.ok(control.product_action_id);
    assert.deepEqual(control.safe_actions, ["scroll_into_view"]);
    if (control.tag === "input") assert.equal(control.value_summary, "<redacted>");
  }
  fireEvent.click(ui.getByText("Save Naver key"));
  await waitFor(() => assert.ok(ui.getByText("Naver · Configured")));
  assert.equal(id.value + secret.value, "");
  fireEvent.click(ui.getByText("Remove Naver key"));
  await ui.findByText("Naver · Off");
  assert.deepEqual(calls, [
    { provider: "naver", clientId: "private-client", secret: "private-value" },
    { provider: "naver", clientId: null, secret: null },
  ]);
});

test("the isolated profile shows search setup without accepting credentials", async () => {
  Object.assign(dom.window, { __TAURI_INTERNALS__: {
    async invoke(command: string) {
      assert.equal(command, "sourcebook_search_keys_status");
      return { naver: false, brave: false };
    },
  } });
  const ui = render(createElement(SearchKeys, { installed: false }));
  fireEvent.click(ui.getByText("Picture search providers"));
  await ui.findByText(/isolated profile cannot change credentials/);
  for (const control of ui.container.querySelectorAll("button, input")) assert.ok(control.matches(":disabled"));
});
