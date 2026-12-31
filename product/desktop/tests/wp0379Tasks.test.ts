import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test, { afterEach, beforeEach, type TestContext } from "node:test";
import { createElement } from "react";
import { installTauri, setupDom, type Fake } from "./wp0360FakeSourcebook.ts";
import { BRUSSELS, createCalendarFake, hex } from "./wp0362FakeCalendar.ts";

const dom = setupDom();
const fake = createCalendarFake();
const calendar = fake.handle;
const eventId = hex("Yes24 fansign");
let summer: string, hana: string;
let late: Promise<void> | undefined;
const jobs: unknown[] = [];
type WindowArgs = Record<string, unknown>;
const tasks = {
  resume: (_args: WindowArgs): unknown => ({ revision: 0, requirements: [] }),
  amend: (_args: WindowArgs): unknown => { throw new Error("Unexpected requirement"); },
  buckets: (): unknown => ({ buckets: [], items: [], can_undo: false }),
  list: (_args: WindowArgs): unknown => ({ tasks: [], brief_revision: 3 }),
  save: (_args: WindowArgs): unknown => { throw new Error("Unexpected task save"); },
};
installTauri(dom, fake as unknown as Fake, {
  sourcebook_task_list: args => tasks.list(args),
  sourcebook_task_save: args => tasks.save(args),
  sourcebook_buckets: () => tasks.buckets(),
  sourcebook_job_amend: args => tasks.amend(args),
  sourcebook_job_resume: ({ subjectId, taskId }) => {
    if (taskId && taskId !== hex("linked task")) return tasks.resume({ subjectId, taskId });
    jobs.push(subjectId);
    return { revision: 3, requirements: subjectId === summer ? [
      { bucket_id: "first", revision: 3, criterion: "Full length", label: "Stage", target: 20, credited: 3 },
    ] : [] };
  },
});
fake.handle = async (command, input, operationId) => {
  if (command === "sourcebook.calendar.resolve") {
    if (input.subject_id === hana) return { rows: [], next_cursor: null };
    await late;
    const row = { kind: "fansign", timeline_state: "unconfirmed", group_only: true, source_count: 0,
      markets: ["KR"], next_action: "Check notice", evidence_url: null, published_on: null, career_phase: null };
    return input.cursor === "more" ?
      { rows: [{ ...row, event_id: null, name: "Tour lead", day_text: null }], next_cursor: null } :
      { rows: [{ ...row, event_id: eventId, name: "Yes24 fansign", day_text: "6 Dec 2026" }], next_cursor: "more" };
  }
  if (command === "sourcebook.dig.report") return { total: 0, open: 0, accepted_originals: 0, rows: [], next_cursor: null };
  if (command === "sourcebook.sources.list") {
    const key = input.cursor ? "second" : "first";
    return { rows: [{ source_key: key, service: "youtube", link: "youtube:@" + key, subjects: [] }],
      next_cursor: input.cursor ? null : "continue" };
  }
  return calendar(command, input, operationId);
};
Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: class { observe() {} unobserve() {} disconnect() {} } });
const { act, cleanup, fireEvent, render, within } = await import("@testing-library/react");
const { hydrateUiPreferences } = await import("../src/lib/persist.ts");
await hydrateUiPreferences();
const { SourcebookPage } = await import("../src/features/sourcebook/SourcebookPage.tsx");
const { resetCalendarSession } = await import("../src/features/sourcebook/CalendarTab.tsx");
const { setCalendarClock } = await import("../src/features/sourcebook/calendarApi.ts");
setCalendarClock(BRUSSELS);

beforeEach(() => {
  fake.reset();
  resetCalendarSession();
  jobs.length = 0;
  late = undefined;
  summer = fake.subject("person", ["Summer"]);
  hana = fake.subject("person", ["Hana"]);
  fake.seedCalendar(summer);
});
afterEach(cleanup);
const operations = () => fake.calls.filter(call => call.operationId).map(({command, input}) => ({command, input}));

function open(t: TestContext, width = 800) {
  t.mock.getter(dom.window.Element.prototype, "clientHeight", () => 600);
  t.mock.getter(dom.window.Element.prototype, "clientWidth", () => width);
  t.mock.method(console, "log", () => undefined);
  return render(createElement(SourcebookPage, { visible: true }));
}

test("Tasks starts empty, tabs support keyboard navigation and Sources pages across all subjects", async t => {
  fake.reset();
  const ui = open(t);
  await ui.findByText(/No subjects yet/);
  const tabs = ui.getAllByRole("tab");
  assert.deepEqual(tabs.map(tab => tab.textContent), ["Tasks", "Calendar", "Gallery", "Subjects", "Sources"]);
  assert.equal(ui.getByRole("tab", { selected: true }), tabs[0]);
  assert.equal(dom.window.document.activeElement, dom.window.document.body);
  fireEvent.keyDown(tabs[0], { key: "x" });
  assert.equal(dom.window.document.activeElement, dom.window.document.body);
  const manual = JSON.parse(readFileSync(new URL("../src/lib/agentManual.json", import.meta.url), "utf8"));
  const topics = manual.topics.filter((topic: { title: string }) => topic.title === "Sourcebook tasks");
  assert.equal(topics.length, 1);
  for (const id of [...tabs.map(tab => tab.dataset.agentActionId), "sb-task-subject", "sb-task-select", "sb-task-refresh",
    "sb-task-new", "sb-task-adopt", "sb-task-rename", "sb-task-title", "sb-task-save", "sb-task-cancel", "sb-dig-event", "sb-tab-brought-in"]) {
    assert.ok(id && topics[0].body.includes(id), id);
  }
  assert.match(topics[0].body, /Refresh tasks before saving again/);
  assert.match(topics[0].body, /Link brief exposes sb-task-save to the UI bridge only in an isolated test profile/);
  assert.equal(ui.getByRole("button", { name: "Help for this tab" }).dataset.agentActionId, "sb-task-help");
  fireEvent.click(ui.getByRole("button", { name: "Help for this tab" }));
  assert.ok(ui.getByText(/Choose a subject to read its requirements/));
  assert.ok(ui.getByText("vv sourcebook start --person NAME [--group GROUP] [--title TASK]"));
  fireEvent.click(ui.getByRole("button", { name: "Close help" }));
  assert.equal(ui.getByRole("button", { name: "Import", pressed: false }).dataset.agentActionId, "sb-tab-brought-in");
  fireEvent.keyDown(tabs[0], { key: "ArrowLeft" });
  assert.equal(dom.window.document.activeElement, tabs[4]);
  assert.equal(ui.getByRole("button", { name: "Help for this tab" }).dataset.agentActionId, "sb-sources-help");
  fireEvent.click(ui.getByRole("button", { name: "Help for this tab" }));
  assert.ok(ui.getByText(/Browse the sources shared across subjects/));
  fireEvent.click(ui.getByRole("button", { name: "Close help" }));
  await ui.findByText("@first");
  fireEvent.click(ui.getByRole("button", { name: "Next" }));
  await ui.findByText("@second");
  assert.deepEqual(fake.of("sourcebook.sources.list").at(-1)?.input, { cursor: "continue", limit: 25 });
  fireEvent.click(ui.getByRole("button", { name: "Previous" }));
  await ui.findByText("@first");
  fireEvent.keyDown(tabs[4], { key: "Home" });
  await ui.findByText(/No subjects yet/);
  assert.deepEqual(operations(), []);
  assert.deepEqual(jobs, []);
  assert.equal(fake.of("sourcebook.calendar.resolve").length, 0);
});

test("subject timeline keeps uncertainty and undated leads, opens the same pictureless Calendar event and returns to research", async t => {
  const ui = open(t, 1440);
  await ui.findByRole("option", { name: /Summer/ });
  const subject = ui.getByLabelText("Subject") as HTMLSelectElement;
  assert.equal(subject.value, "");
  assert.equal(subject.dataset.agentActionId, "sb-task-subject");
  fireEvent.change(subject, { target: { value: summer } });
  await ui.findByText("Group only · individual attendance unknown");
  assert.deepEqual(jobs, [summer]);
  assert.equal(ui.getAllByRole("region", { name: "Sources and leads" }).length, 1);
  assert.equal(ui.getByRole("button", { name: "Open in Calendar" }).dataset.agentActionId, "sb-task-calendar-" + eventId);
  assert.equal(ui.getByRole("button", { name: "View research" }).dataset.agentActionId, "sb-task-research-" + eventId);
  assert.match(ui.getByTestId("sb-dig-requirements").textContent!, /Stage \(Full length\) · 3 of 20 credited/);
  assert.equal((ui.getByLabelText("Research for") as HTMLSelectElement).value, "timeline");
  fireEvent.click(ui.getByRole("button", { name: "Next" }));
  const lead = (await ui.findByText("Tour lead")).closest("tr")!;
  assert.ok(within(lead).getByText("Undated"));
  assert.equal(within(lead).queryByRole("button"), null);
  assert.deepEqual(fake.of("sourcebook.calendar.resolve").at(-1)?.input, { subject_id: summer, limit: 25, cursor: "more" });
  fireEvent.click(ui.getByRole("button", { name: "Previous" }));
  fireEvent.click(await ui.findByRole("button", { name: "View research" }));
  await ui.findByText(/No leads here/);
  assert.equal(fake.of("sourcebook.dig.report").at(-1)?.input.event_id, eventId);
  const go = ui.getByRole("button", { name: "Open in Calendar" });
  assert.equal(go.dataset.agentActionId, "sb-task-calendar-" + eventId);
  assert.equal(go.dataset.agentEffectClass, "read_only");
  assert.deepEqual(operations(), []);
  fireEvent.click(go);
  assert.equal((await ui.findByTestId("sb-event-head")).querySelector(".sb-evname")?.textContent, "Yes24 fansign");
  assert.equal(ui.getByRole("tab", { selected: true }).textContent, "Calendar");
  fireEvent.click(ui.getByRole("tab", { name: "Tasks" }));
  await ui.findByText(/No leads here/);
  assert.deepEqual(operations(), [{ command: "sourcebook.calendar.notes.refresh", input: { force: false } }]);
  assert.equal((ui.getByLabelText("Subject") as HTMLSelectElement).value, summer);
  assert.equal((ui.getByLabelText("Research for") as HTMLSelectElement).value, eventId);
});

test("a late report from the previous subject cannot replace an empty timeline", async t => {
  const ui = open(t);
  await ui.findByRole("option", { name: /Hana/ });
  let release!: () => void;
  late = new Promise(resolve => { release = resolve; });
  const subject = ui.getByLabelText("Subject");
  fireEvent.change(subject, { target: { value: summer } });
  await ui.findByTestId("sb-dig-requirements");
  fireEvent.change(subject, { target: { value: hana } });
  await ui.findByText(/No requirements recorded/);
  await act(async () => { release(); await late; });
  assert.deepEqual(operations(), []);
  assert.deepEqual(fake.of("sourcebook.calendar.resolve").map(call => call.input.subject_id), [summer, hana]);
  assert.ok(ui.getByText(/No events or undated leads/));
  assert.equal(ui.queryByTestId("sb-dig-requirements"), null);
  assert.equal(ui.queryByRole("button", { name: "Open in Calendar" }), null);
});

test("WP-0380 creates an independent task, retries the same operation and selects same-title tasks by ID", async t => {
  const first = { subject_id: summer, task_id: "12345678-0000-4000-8000-000000000001", title: "여름", revision: 3, adopted: false };
  const second = { ...first, task_id: "12345678-0000-4000-8000-000000000002", revision: 1 };
  let saved = false;
  const numbered = { ...first, task_id: hex("numbered"), title: "여름 (1)" };
  t.mock.method(tasks, "list", () => ({ tasks: saved ? [first, second, numbered] : [first, numbered], brief_revision: 3 }));
  const save = t.mock.method(tasks, "save", () => {
    if (!saved) { saved = true; throw new Error("Response interrupted"); }
    return second;
  });
  const ui = open(t);
  await ui.findByRole("option", { name: /Summer/ });
  fireEvent.change(ui.getByLabelText("Subject"), { target: { value: summer } });
  fireEvent.click(await ui.findByRole("button", { name: "New task" }));
  assert.equal((ui.getByText("Create task") as HTMLButtonElement).disabled, true);
  fireEvent.change(ui.getByLabelText("Task name"), { target: { value: "여름" } });
  fireEvent.click(ui.getByText("Create task"));
  assert.equal((ui.getByLabelText("Subject") as HTMLSelectElement).disabled, true);
  await ui.findByText(/Response interrupted/);
  fireEvent.click(ui.getByText("Create task"));
  await ui.findByText(/No requirements for this task/);
  assert.equal(save.mock.calls.length, 2);
  const request = save.mock.calls[0].arguments[0];
  assert.ok(request.operationId);
  assert.deepEqual(request, save.mock.calls[1].arguments[0]);
  assert.deepEqual(request.input, { action: "create", subject_id: summer, title: "여름", revision: 0 });
  const field = ui.getByLabelText("Task") as HTMLSelectElement;
  assert.equal(field.value, second.task_id);
  assert.equal(new Set([...field.options].map(option => option.text)).size, 4);
  assert.equal(ui.queryByTestId("sb-dig-requirements"), null);
  fireEvent.click(await ui.findByRole("button", { name: "Open in Calendar" }));
  await ui.findByTestId("sb-event-head");
  fireEvent.click(ui.getByRole("tab", { name: "Tasks" }));
  await ui.findByText(/No requirements for this task/);
  const reopened = ui.getByLabelText("Task") as HTMLSelectElement;
  assert.equal(reopened.value, second.task_id);
  fireEvent.change(reopened, { target: { value: first.task_id } });
  assert.equal(reopened.value, first.task_id);
  assert.equal(ui.queryByTestId("sb-dig-requirements"), null);
  fireEvent.change(reopened, { target: { value: "" } });
  await ui.findByTestId("sb-dig-requirements");
  assert.ok(ui.getByText("Use existing brief"));
});

test("WP-0380 linking requires confirmation, preserves credits and rejects a stale rename", async t => {
  const linked = { subject_id: summer, task_id: hex("linked task"), title: "Fansigns", revision: 1, adopted: true };
  const save = t.mock.method(tasks, "save", ({ input }: WindowArgs) => {
    if ((input as { action: string }).action === "rename") throw { code: "REV_CONFLICT", message: "Another agent renamed it." };
    return linked;
  });
  const ui = open(t);
  await ui.findByRole("option", { name: /Summer/ });
  fireEvent.change(ui.getByLabelText("Subject"), { target: { value: summer } });
  fireEvent.click(await ui.findByText("Use existing brief"));
  assert.equal(save.mock.calls.length, 0);
  assert.equal(ui.getByText("Link brief").dataset.agentActionId, undefined);
  fireEvent.change(ui.getByLabelText("Task name"), { target: { value: "Fansigns" } });
  fireEvent.click(ui.getByText("Link brief"));
  await ui.findByText("Rename");
  assert.equal(ui.queryByText("Use existing brief"), null);
  assert.deepEqual(save.mock.calls[0].arguments[0].input, {
    action: "adopt", subject_id: summer, title: "Fansigns", revision: 0, brief_revision: 3,
  });
  assert.match((await ui.findByTestId("sb-dig-requirements")).textContent!, /3 of 20 credited/);
  fireEvent.click(ui.getByText("Rename"));
  fireEvent.change(ui.getByLabelText("Task name"), { target: { value: "팬사인회" } });
  fireEvent.click(ui.getByText("Save name"));
  await ui.findByText(/Another agent renamed it/);
  assert.deepEqual(save.mock.calls[1].arguments[0].input, {
    action: "rename", subject_id: summer, title: "팬사인회", revision: 1, task_id: linked.task_id,
  });
  fireEvent.click(ui.getByText("Cancel"));
  const field = ui.getByLabelText("Task") as HTMLSelectElement;
  assert.equal(field.value, linked.task_id);
  assert.match(field.selectedOptions[0].text, /Fansigns/);
});

test("WP-0381 resumes the exact task, adds a target once after interruption and opens its own filing destination", async t => {
  const task = { subject_id: summer, task_id: hex("extra"), title: "Fan events", revision: 8, adopted: false };
  const old = { bucket_id: "missing", revision: 1, label: "Stage", criterion: "Stage", target: 20, credited: 0, missing: true };
  const next = { bucket_id: "selected", revision: 2, label: "Fansigns", criterion: "Signing", target: 500, credited: 4, missing: false };
  t.mock.method(tasks, "list", () => ({ tasks: [task], brief_revision: 3 }));
  const resume = t.mock.method(tasks, "resume", () => ({ revision: 1, requirements: [old],
    sources: { rows: [{ service: "youtube", link: "youtube:@festival" }] } }));
  let attempt = 0;
  const amend = t.mock.method(tasks, "amend", () => {
    if (!attempt++) throw new Error("Interrupted");
    return { revision: 2, requirements: [old, next] };
  });
  t.mock.method(tasks, "buckets", () => ({ items: [], can_undo: false, buckets: ["other", "selected"].map(id =>
    ({ ...next, id, subject_id: summer, count: 4 })) }));
  const ui = open(t);
  await ui.findByRole("option", { name: /Summer/ });
  fireEvent.change(ui.getByLabelText("Subject"), { target: { value: summer } });
  await ui.findByText("Fan events");
  assert.equal(ui.queryByText("Add requirement"), null);
  fireEvent.change(ui.getByLabelText("Task"), { target: { value: task.task_id } });
  await ui.findByText(/Known sources .*@festival/);
  assert.deepEqual(resume.mock.calls[0].arguments[0], { subjectId: summer, taskId: task.task_id });
  assert.match(ui.getByTestId("sb-dig-requirements").textContent!, /Bucket unavailable/);
  assert.equal(ui.queryByText(/0 of 20 credited/), null);
  assert.equal(ui.queryByText("Open bucket"), null);
  fireEvent.click(ui.getByText("View shared leads"));
  await ui.findByText(/No leads here/);
  fireEvent.click(ui.getByText("Add requirement"));
  for (const [label, value] of [["Bucket name", "Fansigns"], ["Criterion", "Signing"], ["Additional images", "0"]]) {
    fireEvent.change(ui.getByLabelText(label), { target: { value } });
  }
  const submit = ui.getByText("Add requirement") as HTMLButtonElement;
  assert.equal(submit.dataset.agentActionId, undefined);
  assert.equal(submit.disabled, true);
  fireEvent.change(ui.getByLabelText("Additional images"), { target: { value: "500" } });
  fireEvent.click(submit);
  await ui.findByText(/Interrupted/);
  fireEvent.click(submit);
  await ui.findByText(/4 of 500 credited .*496 remaining/);
  const request = amend.mock.calls[0].arguments[0];
  assert.ok(request.operationId);
  assert.deepEqual(request, amend.mock.calls[1].arguments[0]);
  assert.deepEqual(request.input, { task_id: task.task_id, subject_id: summer, revision: 1, label: "Fansigns", criterion: "Signing", target: 500 });
  fireEvent.click(ui.getByText("Earlier requirements (1)"));
  assert.ok(ui.getByText(/Stage .*Bucket unavailable/));
  fireEvent.click(ui.getByText("Open bucket"));
  const bucket = await ui.findByLabelText("Bucket") as HTMLSelectElement;
  assert.equal(bucket.value, "selected");
  assert.notEqual(bucket.options[0].text, bucket.options[1].text);
  fireEvent.change(bucket, { target: { value: "other" } });
  fireEvent.click(ui.getByRole("button", { name: "View research" }));
  await ui.findByText(/No leads here/);
  assert.equal((ui.getByLabelText("Task") as HTMLSelectElement).value, task.task_id);
  fireEvent.click(ui.getByRole("tab", { name: "Gallery" }));
  await ui.findByText(/4 filed/);
  assert.equal((ui.getByLabelText("Bucket") as HTMLSelectElement).value, "other");
});

test("WP-0387 saves independent goal stages and retries the same task revision without touching bucket credits", async t => {
  type Goal = { label: string; criterion: string; target: number; kind: string; additional: boolean; fps?: number };
  type BriefEdit = { instructions?: string; goals?: Goal[]; revision: number };
  let task = { subject_id: summer, task_id: hex("goal stages"), title: "Photo sourcing", revision: 1, adopted: false,
    instructions: "Verify the subject in each original.", goals: [] as Goal[] };
  const bucket = { bucket_id: "old", revision: 3, label: "Stage", criterion: "Stage", target: 20, credited: 3, missing: false };
  t.mock.method(tasks, "list", () => ({ tasks: [task], brief_revision: 3, default_instructions: task.instructions }));
  t.mock.method(tasks, "resume", () => ({ revision: 3, requirements: [bucket] }));
  const amend = t.mock.method(tasks, "amend", () => { throw new Error("Brief editing must not amend buckets"); });
  let lastOperation: unknown;
  const save = t.mock.method(tasks, "save", ({ input, operationId }: WindowArgs) => {
    if (lastOperation === operationId) return task;
    const change = input as BriefEdit;
    assert.equal(change.revision, task.revision);
    lastOperation = operationId;
    task = { ...task, revision: task.revision + 1, instructions: change.instructions ?? task.instructions,
      goals: change.goals ?? task.goals };
    if (task.revision === 4) throw new Error("Response interrupted");
    return task;
  });
  const ui = open(t);
  await ui.findByRole("option", { name: /Summer/ });
  fireEvent.change(ui.getByLabelText("Subject"), { target: { value: summer } });
  await ui.findByRole("option", { name: "Photo sourcing" });
  fireEvent.change(ui.getByLabelText("Task"), { target: { value: task.task_id } });
  assert.match((await ui.findByTestId("sb-dig-requirements")).textContent!, /3 of 20 credited/);
  const start = () => fireEvent.click(ui.getByRole("button", { name: "Edit instructions and goals" }));
  const target = () => ui.getByRole("button", { name: "Save task brief" }) as HTMLButtonElement;
  const addGoal = (index: number, label: string, criterion: string, quantity: string) => {
    fireEvent.click(ui.getByRole("button", { name: "Add goal" }));
    assert.equal(target().disabled, true);
    const row = within(ui.getByRole("group", { name: `Goal ${index}` }));
    fireEvent.change(row.getByLabelText("Goal name"), { target: { value: label } });
    fireEvent.change(row.getByLabelText("Criterion"), { target: { value: criterion } });
    fireEvent.change(row.getByLabelText("Target count"), { target: { value: quantity } });
    return row;
  };
  start();
  assert.equal(target().disabled, true);
  const instruction = "Verify the subject in each original.\nRecord sources with each result.";
  fireEvent.change(ui.getByLabelText("Task instructions"), { target: { value: instruction } });
  addGoal(1, "Originals", "Unique and visually confirmed", "500000");
  fireEvent.click(target());
  await ui.findByText("Task brief · revision 2");
  const brief = ui.getByRole("region", { name: "Task brief" });
  assert.ok(brief.textContent!.includes(`${(500000).toLocaleString()} verified original photos`), brief.textContent!);
  assert.equal(ui.getByText(/Record sources with each result/).textContent, instruction);
  assert.deepEqual(save.mock.calls[0].arguments[0].input, { action: "edit", subject_id: summer, task_id: task.task_id,
    revision: 1, instructions: instruction,
    goals: [{ label: "Originals", criterion: "Unique and visually confirmed", target: 500000, kind: "originals", additional: false }] });

  start();
  const brand = addGoal(2, "Brand", "Advertising and brand originals", "20000");
  fireEvent.change(brand.getByLabelText("Target type"), { target: { value: "additional" } });
  fireEvent.click(target());
  await ui.findByText("Task brief · revision 3");
  const brandBrief = ui.getByRole("region", { name: "Task brief" });
  assert.ok(brandBrief.textContent!.includes(`Additional target · ${(20000).toLocaleString()} verified original photos`), brandBrief.textContent!);
  assert.equal("instructions" in (save.mock.calls[1].arguments[0].input as object), false);

  start();
  const frames = addGoal(3, "Frames", "Derived from distinct qualifying videos", "2000000");
  fireEvent.change(frames.getByLabelText("Target type"), { target: { value: "additional" } });
  fireEvent.change(frames.getByLabelText("Media"), { target: { value: "frames" } });
  const rate = frames.getByLabelText("Sampling rate") as HTMLSelectElement;
  assert.equal(rate.value, "4");
  fireEvent.change(rate, { target: { value: "0.5" } });
  fireEvent.change(rate, { target: { value: "4" } });
  assert.ok(frames.getByText(/Check configured local and NAS videos first/));
  fireEvent.click(target());
  await ui.findByText(/Response interrupted/);
  fireEvent.click(target());
  await ui.findByText("Task brief · revision 4");
  const frameBrief = ui.getByRole("region", { name: "Task brief" });
  assert.ok(frameBrief.textContent!.includes(`Additional target · ${(2000000).toLocaleString()} video frames at 4 fps`), frameBrief.textContent!);
  assert.ok(save.mock.calls[2].arguments[0].operationId);
  assert.deepEqual(save.mock.calls[2].arguments[0], save.mock.calls[3].arguments[0]);
  assert.deepEqual(task.goals.at(-1), { label: "Frames", criterion: "Derived from distinct qualifying videos", target: 2000000,
    kind: "frames", additional: true, fps: 4 });
  assert.match(ui.getByTestId("sb-dig-requirements").textContent!, /3 of 20 credited/);
  assert.equal(amend.mock.calls.length, 0);
  assert.deepEqual(operations(), []);
});

test("WP-0387 separates authoritative per-goal counts from unbound or unavailable credit and retains frame goal identity", async t => {
  const originals = { label: "Stage", criterion: "Verified stage originals", target: 20, kind: "originals", additional: false };
  const unbound = { ...originals, label: "Brands", criterion: "Ad campaign", additional: true };
  const frames = { label: "Clips", criterion: "Local source videos", target: 80, kind: "frames", additional: true, fps: 4, goal_id: "frame-goal-1" };
  const unavailable = { ...frames, label: "Other footage", goal_id: "frame-goal-2" };
  const task = { subject_id: summer, task_id: hex("goal credits"), title: "Credit report", revision: 4, adopted: false,
    instructions: "Confirm the subject.", goals: [originals, unbound, frames, unavailable] };
  t.mock.method(tasks, "list", () => ({ tasks: [task], brief_revision: 0 }));
  t.mock.method(tasks, "resume", () => ({ revision: 0, requirements: [], task_id: task.task_id, task_revision: 4,
    goals: [
      { ...originals, credited: 3, credit_status: "tracked" }, { ...unbound, credited: null, credit_status: "unbound" },
      { ...frames, credited: 0, credit_status: "tracked" }, { ...unavailable, credited: null, credit_status: "unavailable" },
    ] }));
  const save = t.mock.method(tasks, "save", () => ({ ...task, revision: 5 }));
  const ui = open(t);
  await ui.findByRole("option", { name: /Summer/ });
  fireEvent.change(ui.getByLabelText("Subject"), { target: { value: summer } });
  await ui.findByRole("option", { name: "Credit report" });
  fireEvent.change(ui.getByLabelText("Task"), { target: { value: task.task_id } });
  const brief = within(await ui.findByRole("region", { name: "Task brief" }));
  assert.ok(await brief.findByText("3 of 20 original photos credited"));
  assert.ok(brief.getByText(/No linked bucket.*Add requirement.*exact name and criterion/));
  assert.ok(brief.getByText("0 of 80 frames credited"));
  assert.ok(brief.getByText("Credit count unavailable for these frames."));
  fireEvent.click(brief.getByRole("button", { name: "Edit instructions and goals" }));
  fireEvent.change(within(ui.getByRole("group", { name: "Goal 3" })).getByLabelText("Target count"), { target: { value: "90" } });
  fireEvent.click(ui.getByRole("button", { name: "Save task brief" }));
  await ui.findByText("Task brief · revision 5");
  assert.deepEqual(save.mock.calls[0].arguments[0].input, { action: "edit", subject_id: summer, task_id: task.task_id,
    revision: 4, goals: [originals, unbound, { ...frames, target: 90 }, unavailable] });
  assert.equal(ui.queryByText("3 of 20 original photos credited"), null);
});

test("WP-0387 leaves the selected task unchanged on a stale brief save and refreshes the saved version", async t => {
  let task = { subject_id: summer, task_id: hex("stale brief"), title: "Archive", revision: 7, adopted: false,
    instructions: "Check the existing library first.", goals: [] };
  t.mock.method(tasks, "list", () => ({ tasks: [task], brief_revision: 0, default_instructions: "Default instructions" }));
  const save = t.mock.method(tasks, "save", () => {
    task = { ...task, revision: 8, instructions: "The latest instructions." };
    throw new Error("Refresh the task before editing it.");
  });
  const ui = open(t);
  await ui.findByRole("option", { name: /Summer/ });
  fireEvent.change(ui.getByLabelText("Subject"), { target: { value: summer } });
  await ui.findByRole("option", { name: "Archive" });
  fireEvent.change(ui.getByLabelText("Task"), { target: { value: task.task_id } });
  fireEvent.click(await ui.findByRole("button", { name: "Edit instructions and goals" }));
  const field = ui.getByLabelText("Task instructions") as HTMLTextAreaElement;
  fireEvent.change(field, { target: { value: "A draft based on revision seven." } });
  fireEvent.click(ui.getByRole("button", { name: "Save task brief" }));
  await ui.findByRole("alert");
  assert.match(ui.getByRole("alert").textContent!, /Refresh the task before editing it/);
  assert.equal(field.value, "A draft based on revision seven.");
  assert.deepEqual(save.mock.calls[0].arguments[0].input, { action: "edit", subject_id: summer,
    task_id: task.task_id, revision: 7, instructions: field.value });
  fireEvent.click(ui.getByRole("button", { name: "Refresh tasks" }));
  await ui.findByText("The latest instructions.");
  assert.ok(ui.getByText("Task brief · revision 8"));
  assert.equal((ui.getByLabelText("Task") as HTMLSelectElement).value, task.task_id);
});

test("WP-0388 distinguishes plans, app visits, external reports, blocked attempts and review gaps", async t => {
  const prior = fake.handle;
  t.mock.method(fake, "handle", (command: string, input: Record<string, unknown>, op: string | null) => {
    if (command !== "sourcebook.dig.report") return prior(command, input, op);
    const pending = { locale: "ko-KR", query: "여름 팬사인회", status: "unsearched" };
    const base = { status: "open", calls: 0, pages: 0, pictures_new: 0, pictures_known: 0 };
    return { total: 6, open: 6, accepted_originals: 0, next_cursor: null, rows: [
      { ...base, branch: "plan", ...pending, activity: "planned" },
      { ...base, branch: "source", activity: "source", account: "@photographer" },
      { ...base, branch: "visit", activity: "visit", calls: 1, pages: 1, last_outcome: "thumbnails_only" },
      { ...pending, ...base, branch: "external", provider: "Search provider", activity: "external", attempt: "no_results", actor: "latest-editor",
        reported_by: "source-seat", reported_at_ms: Date.UTC(2026, 11, 6), evidence: "Korean gallery search notes", next_action: "Open the photographer’s archive",
        continuation: "next-page-7", history: [pending] },
      { ...base, branch: "blocked", activity: "blocked", attempt: "unsupported" },
      { ...base, branch: "review", activity: "review", attempt: "review_gap", actor: "reviewer-seat", next_action: "Check the 2019 archive" },
    ] };
  });
  const ui = open(t);
  await ui.findByRole("option", { name: /Summer/ });
  fireEvent.change(ui.getByLabelText("Subject"), { target: { value: summer } });
  fireEvent.change(ui.getByLabelText("Research for"), { target: { value: "" } });
  const leads = within(await ui.findByRole("table", { name: "Research leads" }));
  for (const activity of ["Planned query", "Source reference", "App visit", "Blocked attempt · Unsupported provider or method", "Review finding · Coverage gap"]) {
    assert.ok(leads.getByText(activity));
  }
  assert.ok(leads.getByText(/Only thumbnails found/));
  assert.ok(leads.getByText("Check the 2019 archive"));
  const external = within(leads.getByText("External attempt reported by agent · No results").closest("tbody")!);
  assert.ok(external.getByText("0 calls · 0 pages"));
  assert.ok(external.getByText("Search provider · ko-KR"));
  assert.ok(external.getByText("여름 팬사인회"));
  assert.ok(external.getByText(/source-seat/));
  assert.ok(external.getByText("Korean gallery search notes"));
  assert.ok(external.getByText("Open the photographer’s archive"));
  assert.ok(external.getByText("next-page-7"));
  fireEvent.click(external.getByRole("button", { name: "History" }));
  assert.ok(within(external.getByRole("region", { name: "Research history" })).getByText("Planned query"));
});

test("WP-0388 shows linked and undated local video evidence with separate depicted and upload dates", async t => {
  const prior = fake.handle;
  t.mock.method(fake, "handle", (command: string, input: Record<string, unknown>, op: string | null) => {
    if (command !== "sourcebook.calendar.resolve") return prior(command, input, op);
    const known = { evidence_id: "known", video_id: "original-video", video_title: "Library stage video", offset_ms: 1250,
      evidence_url: "https://example.com/fixture/local-video", evidence_note: "Stage banner matches the announcement",
      published_on: "2026-12-07", depicted_when: { start: { value: "2026-12-06", precision: "date" }, end: null },
      depicted_place: { venue: "Yes24 Live Hall", city: "Seoul", precision: "venue" }, state: "linked", actor: "source-seat" };
    const unresolved = { evidence_id: "gap", video_id: "undated-video", video_title: "Unplaced footage", state: "unresolved",
      published_on: "2026-12-08", evidence_url: "https://example.com/fixture/unplaced-video", next_action: "Find the venue from the backdrop" };
    const common = { markets: [], group_only: false, career_phase: null, next_action: "" };
    return { next_cursor: null, rows: [
      { ...common, event_id: eventId, kind: "stage", civil_day: "2026-12-06", name: "Stage appearance", timeline_state: "confirmed", video_evidence: [known] },
      { ...common, event_id: null, kind: "video", day_text: null, name: unresolved.video_title, timeline_state: "undated",
        published_on: unresolved.published_on, evidence_url: unresolved.evidence_url, next_action: unresolved.next_action, video_evidence: [unresolved] },
    ] };
  });
  const ui = open(t);
  await ui.findByRole("option", { name: /Summer/ });
  fireEvent.change(ui.getByLabelText("Subject"), { target: { value: summer } });
  const timeline = within(await ui.findByRole("table", { name: "Timeline and gaps" }));
  assert.ok(timeline.getByText("1 linked local video"));
  assert.ok(timeline.getByText("Unresolved local video"));
  assert.ok(timeline.getByText("Depicted date unknown"));
  assert.ok(timeline.getByText("Uploaded 2026-12-08"));
  assert.ok(timeline.getByText("Unplaced footage"));
  assert.ok(timeline.getByText("Find the venue from the backdrop"));
  assert.equal(timeline.queryByText("Library stage video"), null);
  fireEvent.click(timeline.getByRole("button", { name: "Evidence and next steps" }));
  assert.ok(timeline.getByText("Library stage video"));
  assert.ok(timeline.getByText("Library video ID original-video"));
  assert.ok(timeline.getByText("Depicted date 2026-12-06 (date)"));
  assert.ok(timeline.getByText("Depicted place Yes24 Live Hall, Seoul (venue)"));
  assert.ok(timeline.getByText("Uploaded 2026-12-07"));
  assert.ok(timeline.getByText("Playback offset 1250 ms"));
  assert.equal(timeline.getByRole("button", { name: /Open video evidence.*local-video/ }).dataset.agentActionId, "sb-task-video-evidence-known");
});

test("WP-0383 same-day rows preserve event identity, evidence, selection and scroll through Calendar and research", async t => {
  const prior = fake.handle;
  const task = { task_id: hex("timeline"), subject_id: summer, title: "Fan events", revision: 1, adopted: false };
  t.mock.method(tasks, "list", () => ({ tasks: [task], brief_revision: 0 }));
  t.mock.method(fake, "handle", (command: string, input: Record<string, unknown>, op: string | null) => {
    if (command !== "sourcebook.calendar.resolve" || !input.cursor) return prior(command, input, op);
    const shared = { civil_day: "2026-12-06", day_text: "6 Dec 2026", timeline_state: "unconfirmed",
      source_count: 2, markets: ["KR"], next_action: "Read original", group_only: false };
    return { rows: [
      { ...shared, event_id: eventId, name: "Signing", kind: "fansign", media_count: 3, evidence_url: "https://example.com/fixture/press" },
      { ...shared, event_id: hex("post"), name: "Recap", kind: "social_post", media_count: 0, published_on: "2026-12-07" },
      { ...shared, event_id: hex("partial"), civil_day: null, day_text: "December 2026", name: "Tour", kind: "concert",
        timeline_state: "planned", evidence_url: "file:///example" },
    ], next_cursor: null };
  });
  const ui = open(t);
  await ui.findByRole("option", { name: /Summer/ });
  fireEvent.change(ui.getByLabelText("Subject"), { target: { value: summer } });
  await ui.findByText("Fan events");
  fireEvent.change(ui.getByLabelText("Task"), { target: { value: task.task_id } });
  fireEvent.click(await ui.findByText("Next"));
  await ui.findByText("Published 2026-12-07");
  assert.equal(ui.getAllByText("2026-12-06").length, 1);
  assert.ok(ui.getByText("Social post"));
  assert.ok(ui.getByText("No media"));
  assert.ok(ui.getByText("December 2026"));
  const row = (title: string) => within(ui.getByText(title).closest("tbody")!);
  fireEvent.click(row("Tour").getByText("Evidence and next steps"));
  assert.equal(ui.queryByText(/Open evidence/), null);
  fireEvent.click(row("Signing").getByText("Evidence and next steps"));
  assert.equal(ui.getByText(/Open evidence/).dataset.agentEffectClass, "external_open");
  const area = () => ui.getByRole("region", { name: "Task research" });
  let contentTop = 256;
  let resize: (() => void) | undefined;
  class Observer {
    constructor(private callback: () => void) {}
    observe(node: HTMLElement) { if (node.tagName === "SECTION") resize = this.callback; }
    disconnect() { if (resize === this.callback) resize = undefined; }
  }
  Object.defineProperty(dom.window, "ResizeObserver", { configurable: true, value: Observer });
  t.after(() => Reflect.deleteProperty(dom.window, "ResizeObserver"));
  t.mock.method(dom.window.HTMLButtonElement.prototype, "getBoundingClientRect", function(this: HTMLButtonElement) {
    return { top: contentTop - (this.closest(".sb-research")?.scrollTop ?? 0), height: 26 };
  });
  area().scrollTop = 137;
  fireEvent.click(ui.getByText("View media (3)"));
  await ui.findByTestId("sb-event-head");
  contentTop -= 84;
  fireEvent.click(ui.getByRole("tab", { name: "Tasks" }));
  await ui.findByText(/Open evidence/);
  assert.equal(area().scrollTop, 53);
  contentTop += 84;
  assert.ok(resize);
  resize();
  assert.equal(ui.getByText("View media (3)").getBoundingClientRect().top, 119);
  assert.equal(area().scrollTop, 137);
  assert.equal((ui.getByLabelText("Task") as HTMLSelectElement).value, task.task_id);
  fireEvent.click(row("Signing").getByText("View research"));
  await ui.findByText(/No leads here/);
  fireEvent.click(ui.getByText("Back to timeline"));
  await ui.findByText(/Open evidence/);
  assert.equal(area().scrollTop, 137);
  assert.equal(fake.of("sourcebook.calendar.resolve").at(-1)?.input.cursor, "more");
});

test("WP-0386 keeps source, identity and task scopes distinct while sharing one research route", async t => {
  const ui = open(t);
  const tab = (name: string) => ui.getByRole("tab", { name });
  const button = (name: string) => ui.findByRole("button", { name });
  const subject = () => (ui.getByLabelText("Subject") as HTMLSelectElement);
  await ui.findByRole("option", { name: /Summer/ });
  fireEvent.change(subject(), { target: { value: summer } });
  await ui.findByText("Yes24 fansign");
  fireEvent.click(await button("Next"));
  await ui.findByText("Tour lead");
  fireEvent.click(await button("Manage sources"));
  assert.equal(subject().value, summer);
  assert.equal(subject().dataset.agentActionId, "sb-sources-subject");
  await button("Add a source…");
  assert.equal(ui.queryByLabelText("Research for"), null);
  fireEvent.click(await button("View subject"));
  await button("Edit");
  assert.equal(ui.queryByText("Add a source…"), null);
  assert.equal(ui.queryByLabelText("Research for"), null);
  fireEvent.keyDown(tab("Subjects"), { key: "ArrowRight" });
  assert.equal(dom.window.document.activeElement, tab("Sources"));
  assert.equal(subject().value, summer);
  fireEvent.change(subject(), { target: { value: hana } });
  await button("Add a source…");
  assert.equal(dom.window.document.activeElement, tab("Sources"));
  fireEvent.click(tab("Subjects"));
  await ui.findByRole("heading", { name: "Summer" });
  fireEvent.click(await button("Sources and leads"));
  await ui.findByText(/No leads here/);
  assert.equal(subject().value, summer);
  assert.equal(ui.getAllByLabelText("Research for").length, 1);
  fireEvent.click(await button("Back to timeline"));
  await ui.findByText("Tour lead");
  fireEvent.click(tab("Sources"));
  assert.equal(subject().value, hana);
  fireEvent.click(await button("Sources and leads"));
  await ui.findByText(/No leads here/);
  assert.equal(subject().value, hana);
  fireEvent.click(await button("Back to timeline"));
  await ui.findByText(/No events or undated leads/);
  fireEvent.click(tab("Sources"));
  fireEvent.change(subject(), { target: { value: "" } });
  await ui.findByText("@first");
  fireEvent.click(await button("Next"));
  await ui.findByText("@second");
  fireEvent.click(await button("Open in Gallery"));
  assert.equal(tab("Gallery").getAttribute("aria-selected"), "true");
  fireEvent.click(tab("Sources"));
  await ui.findByText("@second");
  assert.deepEqual(operations(), []);
});
