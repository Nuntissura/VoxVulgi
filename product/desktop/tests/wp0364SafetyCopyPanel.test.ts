import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import test, { afterEach, beforeEach } from "node:test";
import { createElement } from "react";
import { JSDOM } from "jsdom";

// WP-0364 MT-03: the Sourcebook safety copy panel (Check now, Upkeep, Restore from a safety copy…, the
// other-library state) and pollRun, against a fake sourcebook_invoke that runs restore and upkeep runs the way
// interface.commands describes them (VV-0364-POLICY-001 to 018, 031; VV-0364-TD-034, TD-038).
registerHooks({ load(url, context, next) { return url.endsWith(".css") ? { format: "module", source: "", shortCircuit: true } : next(url, context); } });
const dom = new JSDOM("<!doctype html><html><body></body></html>", { url: "http://localhost", pretendToBeVisual: true });
for (const [name, value] of Object.entries({ window: dom.window, document: dom.window.document, navigator: dom.window.navigator, HTMLElement: dom.window.HTMLElement })) Object.defineProperty(globalThis, name, { configurable: true, value });

const SOURCE = "F:\\backup_2026_11\\VoxVulgi_data\\safety_copy";
const PICTURES = "F:\\backup_2026_11\\pictures";
const PRIMARY = "E:\\VoxVulgi_data\\safety_copy";
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;
const at0942 = (() => { const d = new Date(); d.setHours(9, 42, 0, 0); return d.getTime(); })();

type Failure = { code: string; message: string };
type Run = { run_id: string; kind: string; reads: number; runningReads: number; cancelled: boolean; report: unknown; error: string | null; failWith: Failure | null };
/** The next run of a kind fails with this {code, message} (the SbError shape of decision d1-d2-f3). */
const failNext: Record<string, Failure> = {};
const counts = (in_copy: number, restored: number, already = 0, kept = 0, not_matched = 0) => ({ in_copy, restored, already, kept, not_matched });
function report(overrides: Record<string, unknown> = {}) {
  return {
    dry_run: true,
    source: { segments: 1, bytes: 9000, lines: 1412, last_good_seq: 1412, head_sha: "ab".repeat(32), damage: null, torn_tail: false, bound_store_id: "store-a", lines_per_kind: { "note.text": 412 } },
    per_kind: { "note.text": counts(412, 398, 0, 0, 14), "item.hidden_everywhere": counts(96, 92, 0, 0, 4), "item.hash": counts(250, 236, 0, 0, 14), "item.removed": counts(1, 1) },
    mapped_by: { item_id: 0, hash: 191, source: 0, path: 47 },
    ambiguous: 0, ladder_disagreements: 0, collided: 0, needs_hashing: 0, hashed: 0, registered: 61, file_missing: 2, hash_mismatch: 0,
    removed_not_registered: 0, busy_chunks: 0, last_seq_used: 1412,
    unmatched_sample: [{ item_id: "old-item-1", hash: "cd".repeat(32), service: null, media_id: null, media_path: null }],
    elapsed_ms: 40,
    ...overrides,
  };
}
const damaged = () => report({ source: { segments: 1, bytes: 9000, lines: 156, last_good_seq: 56, head_sha: "ef".repeat(32), damage: { segment: "sbj_00000001.jsonl", line_in_segment: 57, seq: 57, reason: "a changed byte" }, torn_tail: false, bound_store_id: null, lines_per_kind: { "note.text": 31, "item.hidden_everywhere": 25 } }, per_kind: {} });

let journal: Record<string, unknown>;
let verifyAnswer: Record<string, unknown>;
const runs = new Map<string, Run>();
let nextReport: () => unknown = () => report();
let runningReads = 1;
let dialogAnswers: Array<string | null> = [];
const failures: Record<string, Failure[]> = {};
const calls: Array<{ command: string; input: Record<string, unknown>; operationId: string | null }> = [];
const windowCalls: Array<{ command: string; args: Record<string, unknown> }> = [];
const of = (command: string) => calls.filter((call) => call.command === command);

function startRun(kind: string, runId: string): { run_id: string } {
  runs.set(runId, { run_id: runId, kind, reads: 0, runningReads, cancelled: false, report: kind === "removed" ? { checked: 12, marked_removed: 1, marked_present: 0 } : kind === "hash" ? { hashed: 2, skipped_large: 0, unreadable: 0 } : nextReport(), error: null, failWith: failNext[kind] ?? null });
  delete failNext[kind];
  return { run_id: runId };
}

function sourcebook(command: string, input: Record<string, unknown>, operationId: string | null) {
  const queued = failures[command]?.shift();
  if (queued) throw queued;
  switch (command) {
    case "sourcebook.journal.status": return journal;
    case "sourcebook.journal.verify": return verifyAnswer;
    case "sourcebook.restore.preview": return startRun("restore_preview", `preview-${runs.size + 1}`);
    case "sourcebook.restore.run": return startRun("restore", operationId!);
    case "sourcebook.removed.check": return startRun("removed", operationId!);
    case "sourcebook.pictures.hash": return startRun("hash", operationId!);
    case "sourcebook.run.cancel": {
      const run = runs.get(input.run_id as string)!;
      run.cancelled = true;
      return { cancelled: true, state: "running" };
    }
    case "sourcebook.run.status": {
      if (input.run_id === null) return { runs: [...runs.values()].map((run) => ({ run_id: run.run_id, kind: run.kind, state: "running", phase: "write", progress: { done: 1, total: 2 }, started_at_ms: 1, ended_at_ms: null, report: null, error: null })) };
      const run = runs.get(input.run_id as string);
      if (!run) throw { code: "NOT_FOUND", message: "no such run" };
      run.reads += 1;
      const base = { run_id: run.run_id, kind: run.kind, started_at_ms: 1 };
      if (run.cancelled) return { ...base, state: "cancelled", phase: "write", progress: { done: 600, total: 727 }, ended_at_ms: 2, report: null, error: null };
      if (run.reads <= run.runningReads) return { ...base, state: "running", phase: "write", progress: { done: 600, total: 727 }, ended_at_ms: null, report: null, error: null };
      if (run.failWith) return { ...base, state: "failed", phase: "check", progress: null, ended_at_ms: 2, report: run.report, error: run.failWith };
      return { ...base, state: "done", phase: "report", progress: { done: 727, total: 727 }, ended_at_ms: 2, report: run.report, error: null };
    }
    default: throw new Error(`unexpected sourcebook command ${command}`);
  }
}

Object.assign(dom.window, {
  __TAURI_INTERNALS__: {
    transformCallback: () => 1,
    invoke: async (command: string, args: Record<string, unknown>) => {
      switch (command) {
        case "sourcebook_invoke": {
          const call = { command: args.command as string, input: args.input as Record<string, unknown>, operationId: (args.operationId as string | null) ?? null };
          calls.push(call);
          return sourcebook(call.command, call.input, call.operationId);
        }
        case "plugin:dialog|open": windowCalls.push({ command, args }); return dialogAnswers.shift() ?? null;
        case "sourcebook_data_dir_start_new": {
          windowCalls.push({ command, args });
          return { current_dir: args.path, default_dir: "C:\\app\\sourcebook", using_default: false, exists: true, mirror_dir: "C:\\app\\sourcebook\\safety_copy_mirror_2", same_volume: false, last_seq: 0, saves_enabled: true, reason: null };
        }
        default: throw new Error(`unexpected command ${command}`);
      }
    },
  },
});

const { cleanup, fireEvent, render, waitFor, within } = await import("@testing-library/react");
const { SafetyCopyPanel, FOREIGN_SENTENCE, sameOnScreen } = await import("../src/features/sourcebook/SafetyCopyPanel.tsx");
const { pollRun } = await import("../src/features/sourcebook/sourcebookApi.ts");
const { AGENT_ACTION_ID_PATTERN } = await import("../src/features/sourcebook/galleryModel.ts");

beforeEach(() => {
  journal = { primary_dir: PRIMARY, mirror_dir: "C:\\app\\sourcebook\\safety_copy_mirror", last_seq: 1412, saves_enabled: true, reason: null, binding: "bound", store_id: "store-b", upkeep: { removed_last_run_ms: at0942, hash_last_run_ms: at0942, pictures_hashed: 248, pictures_total: 250 } };
  verifyAnswer = { lines: 1412, chain_ok: true, folded_fields: 1284, rows_checked: 1284, equal: true, mismatches: [] };
  runs.clear();
  nextReport = () => report();
  runningReads = 1;
  dialogAnswers = [];
  calls.length = 0;
  windowCalls.length = 0;
  for (const key of Object.keys(failures)) delete failures[key];
  for (const key of Object.keys(failNext)) delete failNext[key];
});
afterEach(cleanup);

async function renderPanel(props: Record<string, unknown> = {}) {
  const ui = render(createElement(SafetyCopyPanel, { pollMs: 10, ...props }));
  await waitFor(() => assert.notEqual(ui.getByTestId("sb-safety-panel").getAttribute("data-binding"), "unknown"));
  // WP-0360 follow-up: the panel's idle-time pickup of a running restore reads sourcebook.run.status {run_id: null}
  // once after mount; tests start their runs only after that read was answered, so the pickup never adopts them.
  await waitFor(() => assert.ok(of("sourcebook.run.status").some((call) => call.input.run_id === null)));
  await new Promise((resolve) => setTimeout(resolve, 0));
  return ui;
}
const panel = (ui: Awaited<ReturnType<typeof renderPanel>>) => ui.getByTestId("sb-safety-panel");
const button = (ui: Awaited<ReturnType<typeof renderPanel>>, name: string | RegExp) => ui.getByRole("button", { name }) as HTMLButtonElement;

async function openForm(ui: Awaited<ReturnType<typeof renderPanel>>, pictures = false) {
  fireEvent.click(button(ui, /Restore from a safety copy…/));
  dialogAnswers.push(SOURCE);
  fireEvent.click(button(ui, "Choose folder…"));
  await waitFor(() => assert.equal(ui.getByTestId("sb-safety-source").textContent, SOURCE));
  if (pictures) {
    dialogAnswers.push(PICTURES);
    fireEvent.click(button(ui, "Pictures folder…"));
    await waitFor(() => assert.equal(ui.getByTestId("sb-safety-pictures").textContent, PICTURES));
  }
}

test("idle: Check now, the Upkeep line and the closed disclosure carry the contract ids; folder pickers carry none", async () => {
  const ui = await renderPanel();
  const expected: Record<string, [string, string]> = {
    "Check now": ["sb-safety-check", "read_only"],
    "Run now": ["sb-safety-upkeep-run", "reversible_state_change"],
    "▸ Restore from a safety copy…": ["sb-safety-restore-open", "read_only"],
  };
  for (const [name, [id, effect]] of Object.entries(expected)) {
    const control = button(ui, name);
    assert.equal(control.getAttribute("data-agent-action-id"), id, name);
    assert.equal(control.getAttribute("data-agent-effect-class"), effect, name);
    assert.match(id, AGENT_ACTION_ID_PATTERN);
  }
  assert.equal(button(ui, /Restore from a safety copy…/).getAttribute("aria-expanded"), "false");
  assert.equal(ui.getByTestId("sb-safety-upkeep").textContent?.includes("Removed items last checked today 09:42. Pictures with a scrape id: 248 of 250."), true);
  assert.equal(ui.queryByTestId("sb-safety-foreign"), null);
  assert.equal(ui.queryByRole("button", { name: "Start new safety copy…" }), null);
  assert.equal(panel(ui).querySelectorAll("[class*='card']").length, 0);

  fireEvent.click(button(ui, "Check now"));
  await waitFor(() => assert.equal(ui.getByTestId("sb-safety-check-result").textContent, "Safety copy matches the records: 1,284 facts."));
  assert.equal(of("sourcebook.journal.verify").length, 1);
  assert.equal(of("sourcebook.journal.verify")[0].operationId, null, "Check now is a read");

  verifyAnswer = { lines: 9, chain_ok: true, folded_fields: 9, rows_checked: 8, equal: false, mismatches: [{ kind: "note.text", item_id: "item-a", field: "text", journal_after: "x", row_value: null }] };
  fireEvent.click(button(ui, "Check now"));
  await waitFor(() => assert.equal(ui.getByTestId("sb-safety-check-result").textContent, "1 differences, first: note.text on item item-a."));

  fireEvent.click(button(ui, /Restore from a safety copy…/));
  for (const name of ["Choose folder…", "Pictures folder…"]) assert.equal(button(ui, name).hasAttribute("data-agent-action-id"), false, name);
  const more = button(ui, /More: path changes/);
  assert.equal(more.getAttribute("data-agent-action-id"), "sb-safety-restore-more");
  assert.equal(more.getAttribute("data-agent-effect-class"), "read_only");
  assert.equal(button(ui, "Preview").disabled, true, "no source chosen yet");
  assert.equal(button(ui, "Restore").disabled, true);
});

test("Preview sends the form as RestoreInput without an operation id, shows the progress line, then the report table and writes nothing", async () => {
  runningReads = 1_000;
  const ui = await renderPanel();
  await openForm(ui, true);
  fireEvent.click(button(ui, /More: path changes/));
  const rows = within(ui.getByTestId("sb-safety-prefixes"));
  fireEvent.change(rows.getByRole("textbox", { name: "Path change 1 from" }), { target: { value: "D:\\Media" } });
  assert.ok(ui.getByText("Fill both From and To of each path change, or remove the row."));
  assert.equal(button(ui, "Preview").disabled, true, "half a path change blocks the start");
  fireEvent.change(rows.getByRole("textbox", { name: "Path change 1 to" }), { target: { value: "\\\\nas\\media" } });
  assert.ok(rows.getByRole("textbox", { name: "Path change 2 from" }), "a blank row follows, up to 8");
  const preview = button(ui, "Preview");
  assert.equal(preview.getAttribute("data-agent-action-id"), "sb-safety-restore-preview");
  assert.equal(preview.getAttribute("data-agent-effect-class"), "read_only");
  fireEvent.click(preview);
  await waitFor(() => assert.ok(ui.getByTestId("sb-safety-progress")));
  assert.match(ui.getByTestId("sb-safety-progress").textContent ?? "", /Previewing.*Step 6 of 7, writing facts: 600 of 727/);
  const cancel = button(ui, "Cancel");
  assert.equal(cancel.getAttribute("data-agent-action-id"), "sb-safety-restore-cancel");
  assert.equal(button(ui, "Run now").disabled, true, "Upkeep waits while a restore runs");
  assert.ok(ui.getByText("Waits while a restore runs."));
  const [call] = of("sourcebook.restore.preview");
  assert.deepEqual(call.input, { source_dir: SOURCE, pictures_dir: PICTURES, path_prefixes: [{ from: "D:\\Media", to: "\\\\nas\\media" }], allow_partial: false });
  assert.equal(call.operationId, null);
  for (const run of runs.values()) run.runningReads = 0;
  await waitFor(() => assert.equal(panel(ui).getAttribute("data-restore-state"), "preview"));
  assert.equal(ui.getByTestId("sb-safety-outcome").textContent, "Preview: nothing was written. Restore would write the Restored column. Saves read: 1,412 of 1,412; the copy is intact.");
  const cells = (kind: string) => [...ui.getByTestId(`sb-safety-report-${kind}`).querySelectorAll("th, td")].map((cell) => cell.textContent);
  assert.deepEqual(cells("note.text"), ["Note", "412", "398", "0", "0", "14"]);
  assert.deepEqual(cells("item.hidden_everywhere"), ["Hidden", "96", "92", "0", "0", "4"]);
  assert.deepEqual(cells("item.hash"), ["Scrape id", "250", "236", "0", "0", "14"]);
  assert.deepEqual(cells("item.removed"), ["Removed", "1", "1", "0", "0", "0"]);
  assert.match(ui.getByTestId("sb-safety-report").querySelector("caption")?.textContent ?? "", /^Preview of the safety copy from F:\\backup_2026_11/);
  assert.match(ui.getByTestId("sb-safety-report-summary").textContent ?? "", /Found by: same item 0 · scrape id 191 · source 0 · path 47\. Pictures the pictures folder would add: 61; files missing: 2; files that do not match their name: 0\./);
  fireEvent.click(button(ui, "Show not found (1)"));
  assert.equal(ui.getByRole("list", { name: "Not found (first 50, by their keys)" }).textContent, `item old-item-1; scrape id ${"cd".repeat(32)}`);
  for (const write of ["sourcebook.restore.run", "sourcebook.removed.check", "sourcebook.pictures.hash"]) assert.equal(of(write).length, 0, write);
  assert.equal(button(ui, "Run now").disabled, false);
});

test("Restore starts a run with a fresh operation id; Cancel calls sourcebook.run.cancel and the run ends cancelled with what was written kept", async () => {
  runningReads = 1_000;
  nextReport = () => report({ dry_run: false });
  const ui = await renderPanel();
  await openForm(ui);
  const restore = button(ui, "Restore");
  assert.equal(restore.getAttribute("data-agent-action-id"), "sb-safety-restore-run");
  assert.equal(restore.getAttribute("data-agent-effect-class"), "reversible_state_change");
  fireEvent.click(restore);
  await waitFor(() => assert.ok(ui.getByTestId("sb-safety-progress")));
  const [call] = of("sourcebook.restore.run");
  assert.match(call.operationId ?? "", UUID);
  assert.deepEqual(call.input, { source_dir: SOURCE, pictures_dir: null, path_prefixes: [], allow_partial: false });
  assert.equal(button(ui, "Preview").disabled, true);
  assert.equal(button(ui, "Restore").disabled, true);
  assert.equal(button(ui, /More: path changes/).disabled, true);
  assert.equal(panel(ui).getAttribute("data-restore-state"), "restoring");
  fireEvent.click(button(ui, "Cancel"));
  await waitFor(() => assert.equal(panel(ui).getAttribute("data-restore-state"), "cancelled"));
  assert.deepEqual(of("sourcebook.run.cancel")[0].input, { run_id: call.operationId });
  assert.equal(of("sourcebook.run.cancel")[0].operationId, null);
  assert.equal(ui.getByTestId("sb-safety-outcome").textContent, "Restore cancelled. What was written stays; Restore again completes the rest.");
  assert.equal(ui.queryByTestId("sb-safety-progress"), null);
});

test("a finished restore names its totals; a second identical run starts with another operation id", async () => {
  nextReport = () => report({ dry_run: false });
  const ui = await renderPanel();
  await openForm(ui);
  fireEvent.click(button(ui, "Restore"));
  await waitFor(() => assert.equal(panel(ui).getAttribute("data-restore-state"), "done"));
  assert.equal(ui.getByTestId("sb-safety-outcome").textContent, "Restore finished: 727 facts restored, 0 already there, 0 kept, 32 not found. 61 pictures added from the pictures folder. Running it again changes nothing.");
  assert.match(ui.getByTestId("sb-safety-report").querySelector("caption")?.textContent ?? "", /^Restored from F:\\backup_2026_11/);
  assert.match(ui.getByTestId("sb-safety-report-summary").textContent ?? "", /Pictures added: 61; files missing: 2; files that did not match their name: 0\./);
  nextReport = () => report({ dry_run: false, per_kind: { "note.text": counts(412, 0, 398, 0, 14) } });
  fireEvent.click(button(ui, "Restore"));
  await waitFor(() => assert.equal(of("sourcebook.restore.run").length, 2));
  await waitFor(() => assert.match(ui.getByTestId("sb-safety-outcome").textContent ?? "", /^Restore finished: 0 facts restored, 398 already there/));
  const [first, second] = of("sourcebook.restore.run");
  assert.notEqual(first.operationId, second.operationId);
  await waitFor(() => assert.ok(of("sourcebook.journal.status").length >= 3, "the status line refreshes after each run"));
});

test("damage: preview names file, line and save; Restore is off; Restore the part before the damage runs with allow_partial", async () => {
  nextReport = damaged;
  const ui = await renderPanel();
  await openForm(ui);
  assert.equal(ui.queryByRole("button", { name: "Restore the part before the damage" }), null, "only after damage was reported");
  fireEvent.click(button(ui, "Preview"));
  await waitFor(() => assert.equal(panel(ui).getAttribute("data-restore-state"), "damaged"));
  assert.equal(ui.getByTestId("sb-safety-outcome").textContent, "This safety copy is damaged at save 57: file sbj_00000001.jsonl, line 57 (a changed byte). Restore stops at the first damage and writes nothing. Choose another copy, such as the mirror, or restore only the part before the damage.");
  assert.equal(ui.getByTestId("sb-safety-report").querySelector("caption")?.textContent, "Saves read before the damage: 56");
  const cells = [...ui.getByTestId("sb-safety-report-note.text").querySelectorAll("td")].map((cell) => cell.textContent);
  assert.deepEqual(cells, ["31", "–", "–", "–", "–"]);
  assert.equal(button(ui, "Restore").disabled, true);
  const partial = button(ui, "Restore the part before the damage");
  assert.equal(partial.getAttribute("data-agent-action-id"), "sb-safety-restore-partial");
  assert.equal(partial.getAttribute("data-agent-effect-class"), "reversible_state_change");
  const order = [...ui.getByTestId("sb-safety-restore").querySelectorAll("button, [data-testid='sb-safety-outcome']")];
  assert.ok(order.indexOf(partial) < order.indexOf(ui.getByTestId("sb-safety-outcome")), "the button comes before the damage line");
  nextReport = () => report({ dry_run: false, last_seq_used: 56, per_kind: { "note.text": counts(31, 31) } });
  fireEvent.click(partial);
  await waitFor(() => assert.equal(panel(ui).getAttribute("data-restore-state"), "done"));
  const [call] = of("sourcebook.restore.run");
  assert.equal(call.input.allow_partial, true);
  assert.match(call.operationId ?? "", UUID);
  assert.match(ui.getByTestId("sb-safety-outcome").textContent ?? "", /^Restored the part before the damage \(saves up to 56\): 31 facts restored/);
  assert.equal(ui.queryByRole("button", { name: "Restore the part before the damage" }), null);
});

test("a restore that fails shows its plain sentence; BUSY and INVALID_INPUT at start show theirs and nothing runs", async () => {
  const ui = await renderPanel();
  await openForm(ui);
  failures["sourcebook.restore.preview"] = [{ code: "INVALID_INPUT", message: "This is this profile's own safety copy; choose another copy." }];
  fireEvent.click(button(ui, "Preview"));
  await waitFor(() => assert.equal(ui.getByRole("alert").textContent, "This is this profile's own safety copy; choose another copy."));
  failures["sourcebook.restore.run"] = [{ code: "BUSY", message: "run 7f2 (facial) is running" }];
  fireEvent.click(button(ui, "Restore"));
  await waitFor(() => assert.equal(ui.getByRole("alert").textContent, "Another restore, preview or Facial folder run is running: run 7f2 (facial) is running"));
  assert.equal(ui.queryByTestId("sb-safety-progress"), null);
  nextReport = () => report({ dry_run: false });
  fireEvent.click(button(ui, "Restore"));
  await waitFor(() => assert.equal(panel(ui).getAttribute("data-restore-state"), "done"));
  assert.equal(ui.queryByRole("alert"), null, "a new start clears the old message");
});

test("another library: the WP-0364 sentence, Start new safety copy… through the window command, saves-off controls, and the old folder offered as the source", async () => {
  journal = { ...journal, saves_enabled: false, reason: "This safety copy belongs to another library.", binding: "foreign" };
  const changed: unknown[] = [];
  const ui = await renderPanel({ onDataDirChanged: (status: unknown) => changed.push(status) });
  assert.equal(panel(ui).getAttribute("data-binding"), "foreign");
  assert.equal(ui.getByTestId("sb-safety-foreign").textContent, FOREIGN_SENTENCE);
  assert.equal(FOREIGN_SENTENCE, "This safety copy belongs to another library. Start a new safety copy; then you can restore from the old folder.");
  const runNow = button(ui, "Run now");
  assert.equal(runNow.disabled, true);
  assert.ok(ui.getByText("Off while saves are off."));
  const startNew = button(ui, "Start new safety copy…");
  assert.equal(startNew.hasAttribute("data-agent-action-id"), false);
  fireEvent.click(button(ui, /Restore from a safety copy…/));
  dialogAnswers.push("F:\\other");
  fireEvent.click(button(ui, "Choose folder…"));
  await waitFor(() => assert.equal(ui.getByTestId("sb-safety-source").textContent, "F:\\other"));
  assert.equal(button(ui, "Preview").disabled, true, "nothing restores into a profile whose saves are off");
  assert.equal(button(ui, "Restore").disabled, true);
  assert.ok(ui.getByText(`Restore needs saves on: start a new safety copy first, then restore from ${PRIMARY}.`));

  dialogAnswers.push("G:\\new_safety");
  journal = { ...journal, saves_enabled: true, reason: null, binding: "bound", primary_dir: "G:\\new_safety\\safety_copy" };
  fireEvent.click(startNew);
  await waitFor(() => assert.equal(changed.length, 1));
  const start = windowCalls.find((call) => call.command === "sourcebook_data_dir_start_new")!;
  assert.deepEqual(start.args, { path: "G:\\new_safety", createIfMissing: true });
  await waitFor(() => assert.equal(panel(ui).getAttribute("data-binding"), "bound"));
  assert.equal(ui.getByTestId("sb-safety-source").textContent, PRIMARY, "the old folder becomes the copy to restore from");
  assert.equal(ui.queryByTestId("sb-safety-foreign"), null);
  assert.equal(button(ui, "Restore").disabled, false);
  assert.equal(button(ui, "Run now").disabled, false);
  assert.equal(of("sourcebook.restore.run").length + of("sourcebook.restore.preview").length, 0, "starting a new copy restores nothing by itself");
});

test("Upkeep Run now starts the removal check, waits for it, then the picture run, each with its own operation id", async () => {
  const ui = await renderPanel();
  const runNow = button(ui, "Run now");
  fireEvent.click(runNow);
  await waitFor(() => assert.match(ui.getByTestId("sb-safety-upkeep-message").textContent ?? "", /^Upkeep done/));
  assert.equal(ui.getByTestId("sb-safety-upkeep-message").textContent, "Upkeep done: 12 items checked, 1 marked removed, 0 present again; 2 pictures got their scrape id.");
  const order = calls.filter((call) => /removed\.check|pictures\.hash/.test(call.command));
  assert.deepEqual(order.map((call) => call.command), ["sourcebook.removed.check", "sourcebook.pictures.hash"]);
  for (const call of order) assert.match(call.operationId ?? "", UUID);
  assert.notEqual(order[0].operationId, order[1].operationId);
  const removedRun = order[0].operationId!;
  const hashStart = calls.indexOf(order[1]);
  const lastRemovedRead = calls.map((call, index) => (call.command === "sourcebook.run.status" && call.input.run_id === removedRun ? index : -1)).filter((index) => index >= 0).at(-1)!;
  assert.ok(lastRemovedRead < hashStart, "the picture run starts after the removal check ended");
  assert.equal(runNow.disabled, false);
});

test("a restore already running (started by an agent) shows its progress line when the panel opens", async () => {
  runningReads = 1_000;
  startRun("restore", "agent-run-1");
  const ui = await renderPanel();
  await waitFor(() => assert.equal(panel(ui).getAttribute("data-restore-state"), "restoring"));
  assert.equal(button(ui, "Run now").disabled, true);
  fireEvent.click(button(ui, /Restore from a safety copy…/));
  assert.match(ui.getByTestId("sb-safety-progress").textContent ?? "", /Restoring/);
  fireEvent.click(button(ui, "Cancel"));
  await waitFor(() => assert.equal(panel(ui).getAttribute("data-restore-state"), "cancelled"));
  assert.deepEqual(of("sourcebook.run.cancel")[0].input, { run_id: "agent-run-1" });
});

test("pollRun reads until a terminal state, stop() ends it, and NOT_FOUND stops at once with an error", async () => {
  runningReads = 2;
  startRun("restore", "poll-1");
  const updates: string[] = [];
  const done = await pollRun("poll-1", { onUpdate: (status) => updates.push(status.state) }, { intervalMs: 5 }).finished;
  assert.deepEqual(updates, ["running", "running", "done"]);
  assert.equal(done?.state, "done");

  runningReads = 1_000;
  startRun("restore", "poll-2");
  const poll = pollRun("poll-2", { onUpdate: () => undefined }, { intervalMs: 5 });
  await new Promise((resolve) => setTimeout(resolve, 30));
  poll.stop();
  assert.equal(await poll.finished, null);
  const reads = runs.get("poll-2")!.reads;
  await new Promise((resolve) => setTimeout(resolve, 30));
  assert.equal(runs.get("poll-2")!.reads, reads, "no read after stop");

  const errors: string[] = [];
  const gone = await pollRun("missing", { onUpdate: () => undefined, onError: (error) => errors.push(error.code) }, { intervalMs: 5 }).finished;
  assert.equal(gone, null);
  assert.deepEqual(errors, ["NOT_FOUND"]);
  assert.equal(of("sourcebook.run.status").filter((call) => call.input.run_id === "missing").length, 1);
});

test("D2: a failed run's {code, message} shows its message, never [object Object], with the code in data-error-code", async () => {
  failNext.restore = { code: "DAMAGED", message: "The safety copy is damaged at save 57; nothing was written." };
  const ui = await renderPanel();
  await openForm(ui);
  fireEvent.click(button(ui, "Restore"));
  await waitFor(() => assert.equal(panel(ui).getAttribute("data-restore-state"), "failed"));
  const outcome = ui.getByTestId("sb-safety-outcome");
  assert.equal(outcome.textContent, "Restore stopped: The safety copy is damaged at save 57; nothing was written.");
  assert.equal(outcome.getAttribute("data-error-code"), "DAMAGED");
  assert.doesNotMatch(panel(ui).textContent ?? "", /\[object Object\]/);

  failNext.removed = { code: "STORE_UNAVAILABLE", message: "The database is not answering." };
  fireEvent.click(button(ui, "Run now"));
  await waitFor(() => assert.match(ui.getByTestId("sb-safety-upkeep-message").textContent ?? "", /^Upkeep stopped/));
  assert.equal(ui.getByTestId("sb-safety-upkeep-message").textContent, "Upkeep stopped: The database is not answering.");
  assert.equal(ui.getByTestId("sb-safety-upkeep-message").getAttribute("data-error-code"), "STORE_UNAVAILABLE");
  assert.equal(of("sourcebook.pictures.hash").length, 0, "the picture run does not start after a failed removal check");
  assert.doesNotMatch(panel(ui).textContent ?? "", /\[object Object\]/);
});

test("F3: the panel reads nothing in the mount task; the status follows the first paint and the run pickup an idle moment", async () => {
  const ui = render(createElement(SafetyCopyPanel, { pollMs: 10 }));
  assert.equal(calls.length, 0, "no sourcebook_invoke during the mount task");
  assert.equal(panel(ui).getAttribute("data-binding"), "unknown");
  assert.match(ui.getByTestId("sb-safety-upkeep").textContent ?? "", /Reading the safety copy status…/);
  await waitFor(() => assert.equal(panel(ui).getAttribute("data-binding"), "bound"));
  await waitFor(() => assert.equal(of("sourcebook.run.status").length, 1));
  assert.ok(calls.indexOf(of("sourcebook.journal.status")[0]) < calls.indexOf(of("sourcebook.run.status")[0]), "status first, pickup later");
  cleanup();
  const before = calls.length;
  render(createElement(SafetyCopyPanel, { pollMs: 10 }));
  cleanup();
  await new Promise((resolve) => setTimeout(resolve, 400));
  assert.equal(calls.length, before, "a panel closed before the first paint reads nothing");
});

test("F3: polls that change nothing on screen keep the same state", () => {
  const running = { run_id: "r", kind: "restore", state: "running" as const, phase: "write", progress: { done: 1, total: 2 }, started_at_ms: 1, ended_at_ms: null, report: null, error: null };
  assert.equal(sameOnScreen(running, { ...running }), true);
  assert.equal(sameOnScreen(running, { ...running, progress: { done: 2, total: 2 } }), false);
  assert.equal(sameOnScreen(running, { ...running, phase: "report" }), false);
  assert.equal(sameOnScreen(running, { ...running, state: "done" }), false);
  assert.equal(sameOnScreen(null, running), false);
});
