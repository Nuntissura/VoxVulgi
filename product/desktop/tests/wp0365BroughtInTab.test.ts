import assert from "node:assert/strict";
import test, { afterEach, beforeEach } from "node:test";
import { createElement, useState } from "react";
import { UUID, installTauri, setupDom, undeclaredControls, type Fake } from "./wp0360FakeSourcebook.ts";
import { BATCH, JOB_ROOT, LABEL, bridgeProbe, createAdoptFake } from "./wp0365FakeAdopt.ts";

// WP-0365 MT-05 Brought in tab flow (VV-0365-POLICY-003 to 009, 014, 015, 019 to 024, 042; TD-039, TD-048; A27): the
// empty line, the folder field, Check and its refusals as sentences, the checking line with Stop, the report's ticks only
// when they apply, "Bring in N pictures" with its counts, the bring-in's progress with Stop, the done line, the batch line
// states with Check again, the accounts, and the start button's agent id only on an isolated --agent-headless profile.
const dom = setupDom();
const fake = createAdoptFake();
const dialogs: Array<Record<string, unknown>> = [];
installTauri(dom, fake as unknown as Fake, { "plugin:dialog|open": (args) => { dialogs.push(args); return "D:\\Jobs\\task_picked"; } });

const { cleanup, fireEvent, render, waitFor, within } = await import("@testing-library/react");
const { hydrateUiPreferences } = await import("../src/lib/persist.ts");
await hydrateUiPreferences();
const { useGallery } = await import("../src/features/sourcebook/Gallery.tsx");
const { Viewer } = await import("../src/features/sourcebook/Viewer.tsx");
const { BroughtInTab, resetAdoptSession } = await import("../src/features/sourcebook/BroughtInTab.tsx");
type Probe = ReturnType<typeof bridgeProbe>["probe"];

function Harness({ probe }: { probe: Probe }) {
  const gallery = useGallery(false);
  const [slot, setSlot] = useState<HTMLSpanElement | null>(null);
  return createElement("div", { className: "sb-page" },
    createElement("div", { className: "sb-head" }, createElement("span", { className: "sb-head-slot", ref: setSlot, "data-testid": "head-slot" })),
    createElement(BroughtInTab, {
      gallery, visible: true, headSlot: slot, onShowGallery: () => undefined, probe, pollMs: 5, batchesPollMs: 40,
      renderViewer: (shelf, scope) => createElement(Viewer, { gallery: shelf, scope }),
    }));
}

let summer = "";
beforeEach(() => {
  fake.reset();
  resetAdoptSession();
  dialogs.length = 0;
  const group = fake.subject("group", ["ODD YOUTH"]);
  summer = fake.subject("person", ["Summer"], { groups: [group] });
});
afterEach(cleanup);

const mount = (profile: "surrealdb_installed" | "surrealdb_normal_start_copy" = "surrealdb_installed") => render(createElement(Harness, { probe: bridgeProbe(profile).probe }));
type Ui = ReturnType<typeof mount>;

async function reportFor(ui: Ui, variant: "same" | "other" | "rerun" | "listed" = "same") {
  fake.adopt.variant = variant;
  fireEvent.click(await ui.findByRole("button", { name: "Bring pictures in from an old job…" }));
  fireEvent.change(ui.getByRole("textbox", { name: "Old job folder" }), { target: { value: JOB_ROOT } });
  fireEvent.click(ui.getByRole("button", { name: "Check" }));
  await ui.findByTestId("sb-adopt-report");
  return ui;
}
const startButton = (ui: Ui) => ui.getByTestId("sb-adopt-start") as HTMLButtonElement;

test("before any bring-in the tab shows one line; it opens the folder field, Browse…, Check and Cancel with the fixed hint; every control but Browse… is declared", async () => {
  const ui = mount();
  const open = await ui.findByRole("button", { name: "Bring pictures in from an old job…" });
  assert.equal(open.getAttribute("data-agent-action-id"), "sb-adopt-open");
  assert.equal(open.getAttribute("data-agent-effect-class"), "read_only");
  assert.ok(ui.getByTestId("sb-adopt-empty").contains(open), "the one line of the empty tab");
  assert.equal(ui.getByTestId("head-slot").childElementCount, 0, "no second start point in the head while nothing was brought in");
  assert.deepEqual(fake.of("sourcebook.adopt.batches").map((call) => call.input), [{}]);
  fireEvent.click(open);
  const field = ui.getByRole("textbox", { name: "Old job folder" }) as HTMLInputElement;
  assert.deepEqual([field.getAttribute("data-agent-action-id"), field.getAttribute("data-agent-effect-class"), field.getAttribute("data-agent-input-kind")], ["sb-adopt-folder", "read_only", "text"]);
  const ids = (name: string) => ui.getByRole("button", { name }).getAttribute("data-agent-action-id");
  assert.deepEqual(["Browse…", "Check", "Cancel"].map(ids), [null, "sb-adopt-check", "sb-adopt-cancel"], "Browse… opens the native picker: no agent id (decision mt05-points 4)");
  assert.equal((ui.getByRole("button", { name: "Check" }) as HTMLButtonElement).disabled, true, "Check waits for a folder");
  assert.equal(ui.container.querySelector(".sb-flowhint")?.textContent, "Choose the old job’s task folder (the one holding intake and logs) or the folder above it. Check reads its lists and three folders and writes nothing.");
  assert.deepEqual(undeclaredControls(ui.container), [ui.getByRole("button", { name: "Browse…" })], "agents fill sb-adopt-folder with set_value instead");
  assert.equal(ui.container.querySelector("[role='dialog']"), null, "no modal");
  fireEvent.click(ui.getByRole("button", { name: "Cancel" }));
  assert.ok(await ui.findByTestId("sb-adopt-empty"));
  assert.equal(fake.of("sourcebook.adopt.preview").length, 0);
});

test("Check: a refusal arrives as the backend's sentence with its code, before anything runs; the field stays for another try", async () => {
  fake.adopt.previewFailure = { code: "INVALID_INPUT", message: "That folder holds no intake/accepted; choose the old job’s task folder or the folder above it." };
  const ui = mount();
  fireEvent.click(await ui.findByRole("button", { name: "Bring pictures in from an old job…" }));
  fireEvent.change(ui.getByRole("textbox", { name: "Old job folder" }), { target: { value: "  D:\\Nothing here  " } });
  fireEvent.click(ui.getByRole("button", { name: "Check" }));
  const refused = await ui.findByTestId("sb-adopt-refused");
  assert.equal(refused.textContent, "That folder holds no intake/accepted; choose the old job’s task folder or the folder above it.");
  assert.equal(refused.getAttribute("data-error-code"), "INVALID_INPUT");
  assert.equal(refused.getAttribute("role"), "alert");
  assert.deepEqual(fake.adopt.previewInputs, [{ job_root: "D:\\Nothing here", include_unlisted: false }], "the trimmed folder; Check never asks for files no list names");
  assert.equal(fake.of("sourcebook.run.status").length, 0);
  assert.equal((ui.getByRole("textbox", { name: "Old job folder" }) as HTMLInputElement).disabled, false);
});

test("Check runs: 'Checking 1,240 of 5,303 pictures…' with Stop while the folder controls wait; then the report and its Bring in bar", async () => {
  fake.adopt.runningReads = 1_000;
  const ui = mount();
  fireEvent.click(await ui.findByRole("button", { name: "Bring pictures in from an old job…" }));
  const field = ui.getByRole("textbox", { name: "Old job folder" });
  fireEvent.change(field, { target: { value: JOB_ROOT } });
  fireEvent.keyDown(field, { key: "Enter" });
  const line = await ui.findByTestId("sb-adopt-checking");
  await waitFor(() => assert.ok(within(line).getByText("Checking 1,240 of 5,303 pictures…")));
  const stop = within(line).getByRole("button", { name: "Stop" });
  assert.equal(stop.getAttribute("data-agent-action-id"), "sb-adopt-stop");
  assert.equal((field as HTMLInputElement).disabled, true);
  assert.equal((ui.getByRole("button", { name: "Check" }) as HTMLButtonElement).disabled, true);
  assert.equal(ui.queryByRole("button", { name: "Cancel" }), null, "Stop is the way out while checking");
  assert.ok(fake.of("sourcebook.run.status").every((call) => call.input.run_id === "preview-1"), "the {run_id} answer is polled");
  fake.adopt.runningReads = 0;
  const report = await ui.findByTestId("sb-adopt-report");
  assert.equal(report.getAttribute("data-agent-scroll-region"), "true");
  assert.ok(ui.getByTestId("sb-adopt-approve"));
  assert.equal(ui.queryByTestId("sb-adopt-checking"), null);
});

test("Stop during Check cancels the preview run and goes back to the folder field; nothing was written", async () => {
  fake.adopt.runningReads = 1_000;
  const ui = mount();
  fireEvent.click(await ui.findByRole("button", { name: "Bring pictures in from an old job…" }));
  fireEvent.change(ui.getByRole("textbox", { name: "Old job folder" }), { target: { value: JOB_ROOT } });
  fireEvent.click(ui.getByRole("button", { name: "Check" }));
  const line = await ui.findByTestId("sb-adopt-checking");
  await waitFor(() => assert.equal((within(line).getByRole("button", { name: "Stop" }) as HTMLButtonElement).disabled, false));
  fireEvent.click(within(line).getByRole("button", { name: "Stop" }));
  await waitFor(() => assert.deepEqual(fake.of("sourcebook.run.cancel").map((call) => call.input), [{ run_id: "preview-1" }]));
  await waitFor(() => assert.ok(ui.container.querySelector(".sb-flowhint")));
  assert.equal(fake.of("sourcebook.adopt.start").length, 0);
});

test("one disk: no Copy instead; 'Also bring in 2 files no list names' only because there are some; the button and its counts follow the tick", async () => {
  const ui = await reportFor(mount(), "same");
  assert.equal(ui.queryByRole("checkbox", { name: /Copy instead/ }), null, "Copy instead only when not on one disk");
  assert.equal(ui.queryByTestId("sb-adopt-other-disk"), null);
  const unlisted = ui.getByRole("checkbox", { name: "Also bring in 2 files no list names" }) as HTMLInputElement;
  assert.deepEqual([unlisted.checked, unlisted.getAttribute("data-agent-action-id"), unlisted.getAttribute("data-agent-effect-class")], [false, "sb-adopt-unlisted", "read_only"]);
  assert.equal(startButton(ui).textContent, "Bring in 5,301 pictures");
  assert.equal(startButton(ui).disabled, false);
  assert.equal(ui.getByTestId("sb-adopt-counts").textContent, "4,104 kept · 543 your rejects arrive hidden · 654 small · hard links on D:", "as the mock-up, from to_register_by_lane (decision mt05-points 3)");
  fireEvent.click(unlisted);
  assert.equal(startButton(ui).textContent, "Bring in 5,303 pictures", "N includes the files no list names when ticked (VV-0365-POLICY-042 a)");
  assert.equal(ui.getByTestId("sb-adopt-counts").textContent, "4,105 kept · 543 your rejects arrive hidden · 655 small · hard links on D:", "the two files no list names counted by their folder (kept, small)");
  const book = ui.getByRole("combobox", { name: "Also add to the book of" }) as HTMLSelectElement;
  assert.deepEqual([book.value, book.getAttribute("data-agent-action-id"), book.getAttribute("data-agent-input-kind")], ["", "sb-adopt-book", "select"]);
  await waitFor(() => assert.deepEqual([...book.options].map((option) => option.textContent), ["No book", "ODD YOUTH", "Summer (ODD YOUTH)"]));
});

test("no files outside the lists: no tick at all", async () => {
  const ui = await reportFor(mount(), "listed");
  assert.equal(ui.queryByRole("checkbox"), null);
  assert.equal(startButton(ui).textContent, "Bring in 5,301 pictures");
});

test("another disk: the warning word for word with Copy instead (off); the button stays off until it is ticked; the start sends copy_allowed", async () => {
  const ui = await reportFor(mount(), "other");
  const warning = ui.getByTestId("sb-adopt-other-disk");
  assert.equal(warning.querySelector("span")?.textContent, "Not on one disk (job D:, data folder C:): no hard links. Move the data folder to D: in Options > Diagnostics and check again, or");
  const copy = within(warning).getByRole("checkbox", { name: "Copy instead (3.52 GB onto C:)" }) as HTMLInputElement;
  assert.deepEqual([copy.checked, copy.getAttribute("data-agent-action-id")], [false, "sb-adopt-copy"]);
  assert.equal(within(ui.getByTestId("sb-adopt-disk")).getByText("Not on one disk").className, "sb-warn");
  assert.equal(ui.getByTestId("sb-adopt-counts").textContent, "4,104 kept · 543 your rejects arrive hidden · 654 small · copied onto C:");
  assert.equal(startButton(ui).disabled, true, "VV-0365-POLICY-042 h");
  fireEvent.click(startButton(ui));
  assert.equal(fake.of("sourcebook.adopt.start").length, 0);
  fireEvent.click(copy);
  assert.equal(startButton(ui).disabled, false);
  fake.adopt.runningReads = 1_000;
  fireEvent.click(startButton(ui));
  await waitFor(() => assert.equal(fake.adopt.startInputs.length, 1));
  assert.equal(fake.adopt.startInputs[0].input.copy_allowed, true);
});

test("a rerun with nothing new: the fixed sentence, 'Bring in 0 pictures' off, and the counts say a second bring-in adds nothing", async () => {
  const ui = await reportFor(mount(), "rerun");
  assert.equal(ui.getByTestId("sb-adopt-nothing-new").textContent, "Nothing new: all 5,303 pictures of this job are already in VoxVulgi; bringing it in again adds nothing.");
  assert.equal(startButton(ui).textContent, "Bring in 0 pictures");
  assert.equal(startButton(ui).disabled, true);
  assert.equal(ui.getByTestId("sb-adopt-counts").textContent, "0 to register · 5,303 already in VoxVulgi · a second bring-in adds nothing");
  fireEvent.click(ui.getByRole("checkbox", { name: "Also bring in 2 files no list names" }));
  assert.equal(startButton(ui).textContent, "Bring in 2 pictures", "with the tick the two files would come in");
  assert.equal(startButton(ui).disabled, false);
});

test("Bring in: the exact start input with a fresh operation id; the progress line with the measured rate and Stop; the done line; the batch line with Check again", async () => {
  const ui = await reportFor(mount(), "same");
  fireEvent.change(ui.getByRole("combobox", { name: "Also add to the book of" }), { target: { value: summer } });
  fake.adopt.runningReads = 1_000;
  fireEvent.click(startButton(ui));
  await waitFor(() => assert.equal(fake.adopt.startInputs.length, 1));
  const [{ input, operationId }] = fake.adopt.startInputs;
  assert.deepEqual(input, { preview_run_id: "preview-1", report_hash: "f0".repeat(32), copy_allowed: false, include_unlisted: false, book_subject_id: summer });
  assert.match(operationId ?? "", UUID);
  const progress = await ui.findByTestId("sb-adopt-progress");
  await waitFor(() => assert.ok(within(progress).getByText("Bringing in 2,140 of 5,303 · 1.1 s each · about 58 min left")));
  assert.equal(within(progress).getByRole("button", { name: "Stop" }).getAttribute("data-agent-action-id"), "sb-adopt-stop");
  assert.equal(ui.queryByTestId("sb-adopt-report"), null, "the flow closed");
  assert.ok(fake.of("sourcebook.run.status").some((call) => call.input.run_id === operationId), "the run answering {run_id, batch_id} is polled");
  assert.equal(ui.getByTestId("head-slot").childElementCount, 0, "no new start while a bring-in runs");
  await waitFor(() => assert.equal(ui.getByTestId(`sb-adopt-batch-${BATCH}`).querySelector("[data-testid='sb-adopt-batch-state']")?.textContent, "Running"));
  assert.equal(within(ui.getByTestId(`sb-adopt-batch-${BATCH}`)).queryByRole("button", { name: /Check again/ }), null, "no Check again while it runs");
  fake.adopt.runningReads = 0;
  const done = await ui.findByTestId("sb-adopt-done");
  assert.equal(done.textContent, `Brought in 4,760 pictures and 543 of your rejects (hidden) from ${LABEL}`);
  assert.equal(within(done).queryByRole("button"), null, "Check again sits on the batch line only (VV-0365-POLICY-042 b)");
  const batch = ui.getByTestId(`sb-adopt-batch-${BATCH}`);
  await waitFor(() => assert.equal(batch.querySelector("[data-testid='sb-adopt-batch-state']")?.textContent, "Done"));
  const again = within(batch).getByRole("button", { name: "Check again" });
  assert.equal(again.getAttribute("data-agent-action-id"), `sb-adopt-batch-check.${BATCH}`);
  assert.ok(ui.getByTestId("sb-shelf"), "the No event yet shelf sits under the batch line");
  // Check again checks the folder of this session at once.
  fake.adopt.runningReads = 1_000;
  fireEvent.click(again);
  await waitFor(() => assert.equal(fake.adopt.previewInputs.length, 2));
  assert.deepEqual(fake.adopt.previewInputs[1], { job_root: JOB_ROOT, include_unlisted: false });
  assert.ok(await ui.findByTestId("sb-adopt-checking"));
});

test("Stop during a bring-in cancels its run; the line says Stopped and the batch line 'Stopped at 2,140 of 5,303 · Check again and continue'", async () => {
  const ui = await reportFor(mount(), "same");
  fake.adopt.runningReads = 1_000;
  fireEvent.click(startButton(ui));
  const progress = await ui.findByTestId("sb-adopt-progress");
  fireEvent.click(within(progress).getByRole("button", { name: "Stop" }));
  await waitFor(() => assert.equal(fake.of("sourcebook.run.cancel").length, 1));
  assert.equal(fake.of("sourcebook.run.cancel")[0].input.run_id, fake.adopt.startInputs[0].operationId);
  const done = await ui.findByTestId("sb-adopt-done");
  assert.equal(done.textContent, `Stopped. Brought in 2,140 pictures and 0 of your rejects (hidden) from ${LABEL}`);
  const batch = ui.getByTestId(`sb-adopt-batch-${BATCH}`);
  await waitFor(() => assert.equal(batch.querySelector("[data-testid='sb-adopt-batch-state']")?.textContent, "Stopped at 2,140 of 5,303"));
  assert.ok(within(batch).getByRole("button", { name: "Check again and continue" }));
});

test("a refused start shows its sentence with its code and keeps the report; nothing runs", async () => {
  for (const failure of [
    { code: "INVALID_INPUT", message: "The folder changed since the check; check again." },
    { code: "NOT_READY", message: "Bringing in needs normal mode; preview works in Safe Mode." },
  ]) {
    fake.reset();
    resetAdoptSession();
    const ui = await reportFor(mount(), "same");
    fake.adopt.startFailure = failure;
    fireEvent.click(startButton(ui));
    const error = await ui.findByTestId("sb-adopt-start-error");
    assert.equal(error.textContent, failure.message);
    assert.equal(error.getAttribute("data-error-code"), failure.code);
    assert.ok(ui.getByTestId("sb-adopt-report"));
    assert.equal(ui.queryByTestId("sb-adopt-progress"), null);
    assert.equal(fake.of("sourcebook.run.status").filter((call) => String(call.input.run_id).startsWith("preview") === false).length, 0);
    cleanup();
  }
});

test("batch lines: Stopped (also a running state with no live run) and Done (Running is shown during a bring-in above); counts; the accounts disclosure with the fixed hint; Check again re-checks root_display after a restart", async () => {
  fake.seedBatch("done");
  fake.seedBatch("running", null, "c3".repeat(32), "task_crashed");
  const ui = mount();
  const done = await ui.findByTestId(`sb-adopt-batch-${BATCH}`);
  const crashed = ui.getByTestId(`sb-adopt-batch-${"c3".repeat(32)}`);
  assert.equal(done.getAttribute("role"), "group");
  assert.equal(within(done).getByRole("button", { name: LABEL }).getAttribute("data-agent-action-id"), `sb-adopt-batch.${BATCH}`);
  assert.equal(done.querySelector("[data-testid='sb-adopt-batch-state']")?.textContent, "Done");
  assert.equal(done.querySelector(".sb-bcounts")?.textContent, "kept 40 · your rejects hidden 10 · small 10 · known before 0 · failed 0");
  assert.equal(crashed.querySelector("[data-testid='sb-adopt-batch-state']")?.textContent, "Stopped at 60 of 5,303", "running with no live run reads Stopped");
  assert.ok(within(crashed).getByRole("button", { name: "Check again and continue" }));
  const summary = done.querySelector("summary")!;
  assert.equal(summary.textContent, "Accounts named in the old job: 21 (out of reach in this version)");
  assert.equal(summary.getAttribute("data-agent-action-id"), "sb-adopt-accounts");
  fireEvent.click(summary);
  const list = ui.getByTestId("sb-adopt-accounts-list");
  assert.equal(list.querySelector(".sb-acchint")?.textContent, "Sources of service X from the old job’s roster: linked to no subject, never read. VoxVulgi makes no request to X in this version.");
  assert.equal(list.querySelectorAll("li").length, 21);
  assert.equal(list.querySelector("li")?.textContent, "@fansite_afansiteOut of reach");
  fireEvent.click(summary);
  assert.equal(ui.queryByTestId("sb-adopt-accounts-list"), null);
  // The head holds the one start point once old jobs are listed.
  const head = ui.getByTestId("head-slot");
  await waitFor(() => assert.ok(within(head).getByRole("button", { name: "Bring pictures in from an old job…" })));
  assert.equal(ui.queryByTestId("sb-adopt-empty"), null);
  fake.adopt.runningReads = 1_000;
  fireEvent.click(within(crashed).getByRole("button", { name: "Check again and continue" }));
  // No folder known in this session: the batch's root_display is checked at once (decision mt05-points 3).
  await waitFor(() => assert.deepEqual(fake.adopt.previewInputs, [{ job_root: "D:\\Old\\task_crashed", include_unlisted: false }]));
  assert.equal((ui.getByRole("textbox", { name: "Old job folder" }) as HTMLInputElement).value, "D:\\Old\\task_crashed");
  assert.ok(await ui.findByTestId("sb-adopt-checking"));
  assert.equal(head.childElementCount, 0, "the head button leaves while the flow is open");
});

test("Check again with no folder known (no root_display) opens the folder field and checks nothing", async () => {
  fake.seedBatch("done");
  fake.adopt.batches = fake.adopt.batches.map((batch) => ({ ...batch, root_display: "" }));
  const ui = mount();
  const done = await ui.findByTestId(`sb-adopt-batch-${BATCH}`);
  fireEvent.click(within(done).getByRole("button", { name: "Check again" }));
  assert.equal((ui.getByRole("textbox", { name: "Old job folder" }) as HTMLInputElement).value, "");
  assert.ok(ui.container.querySelector(".sb-flowhint"));
  assert.equal(fake.of("sourcebook.adopt.preview").length, 0);
});

test("a bring-in still running after a window reload is followed again from its batch line's run id", async () => {
  fake.seedBatch("running", "run-live");
  fake.adoptRuns.set("run-live", { run_id: "run-live", kind: "adopt", reads: 0, cancelled: false, input: {} });
  fake.adopt.runningReads = 1_000;
  const ui = mount();
  const progress = await ui.findByTestId("sb-adopt-progress");
  await waitFor(() => assert.ok(within(progress).getByText("Bringing in 2,140 of 5,303 · 1.1 s each · about 58 min left")));
  assert.ok(fake.of("sourcebook.run.status").some((call) => call.input.run_id === "run-live"));
});

test("the start button's agent id: none on the installed app (the one undeclared control), reversible_state_change on an isolated --agent-headless profile", async () => {
  const installed = await reportFor(mount("surrealdb_installed"), "same");
  await new Promise((resolve) => setTimeout(resolve, 20));
  assert.equal(startButton(installed).getAttribute("data-agent-action-id"), null);
  assert.equal(startButton(installed).getAttribute("data-agent-effect-class"), null);
  assert.deepEqual(undeclaredControls(installed.container), [installed.getByRole("button", { name: "Browse…" }), startButton(installed)], "ui_audit never offers the start on the installed app (nor the native picker)");
  cleanup();
  resetAdoptSession();
  const { probe, asked } = bridgeProbe("surrealdb_normal_start_copy");
  const isolated = render(createElement(Harness, { probe }));
  await reportFor(isolated, "same");
  await waitFor(() => assert.equal(startButton(isolated).getAttribute("data-agent-action-id"), "sb-adopt-start"));
  assert.equal(startButton(isolated).getAttribute("data-agent-effect-class"), "reversible_state_change");
  assert.deepEqual(undeclaredControls(isolated.container), [isolated.getByRole("button", { name: "Browse…" })]);
  assert.deepEqual(asked, ["http://127.0.0.1:51234/agent/capabilities"]);
});

test("the profile probe: the bridge port, then GET /agent/capabilities; true only for the isolated copy profile with agent_headless", async () => {
  const { readIsolatedHeadless } = await import("../src/features/sourcebook/adoptApi.ts");
  const answer = (body: unknown, ok = true) => ({ port: async () => 51234, fetch: async () => ({ ok, json: async () => body }) });
  assert.equal(await readIsolatedHeadless(answer({ profile: "surrealdb_normal_start_copy", agent_headless: true })), true);
  assert.equal(await readIsolatedHeadless(answer({ profile: "surrealdb_installed", agent_headless: false })), false);
  assert.equal(await readIsolatedHeadless(answer({ profile: "surrealdb_installed_profile_proof", agent_headless: true })), false, "the installed-profile proof is not the isolated copy");
  assert.equal(await readIsolatedHeadless(answer({ profile: "surrealdb_normal_start_copy", agent_headless: true }, false)), false, "a refused request");
  assert.equal(await readIsolatedHeadless({ port: async () => null, fetch: async () => { throw new Error("not asked"); } }), null, "the bridge is not up yet: ask again");
  assert.equal(await readIsolatedHeadless({ port: async () => { throw new Error("no such command"); }, fetch: async () => { throw new Error("not asked"); } }), false);
  assert.equal(await readIsolatedHeadless({ port: async () => 51234, fetch: async () => { throw new Error("timeout"); } }), null);
});

test("Browse… fills the folder field from the folder picker", async () => {
  const ui = mount();
  fireEvent.click(await ui.findByRole("button", { name: "Bring pictures in from an old job…" }));
  fireEvent.click(ui.getByRole("button", { name: "Browse…" }));
  await waitFor(() => assert.equal((ui.getByRole("textbox", { name: "Old job folder" }) as HTMLInputElement).value, "D:\\Jobs\\task_picked"));
  const options = dialogs[0].options as Record<string, unknown>;
  assert.deepEqual([options.directory, options.multiple], [true, false]);
  assert.equal(fake.of("sourcebook.adopt.preview").length, 0, "picking a folder does not check it");
});
