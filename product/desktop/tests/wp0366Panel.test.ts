import assert from "node:assert/strict";
import { randomBytes } from "node:crypto";
import test, { afterEach, beforeEach, type TestContext } from "node:test";
import { createElement } from "react";
import { setupDom } from "./wp0360FakeSourcebook.ts";

// WP-0366 MT-04: the Agent seats section of Options > Diagnostics (decisions options, mockup, ui-ids, no-key-anywhere; A06, A27)
// against a fake of the four window commands that keeps the rules of interface.window_commands (check order, caps, a make at
// 3 enabled starting disabled) and a key per seat that it never answers. jsdom, mocked invoke, node:test fake timers for the
// 5,000 ms poll. Presence checks only; DOM nodes are never compared with assert.equal (WP-0362 D18, D19).
const dom = setupDom();

type Failure = { code: string; message: string };
type FakeSeat = { seat: string; enabled: boolean; created_at_ms: number; last_call_at_ms: number | null; calls_last_minute: number; key: string };
const ROOT = "D:\\VoxVulgi_test";
const MADE_AT = new Date(2026, 11, 9, 9, 30, 0).getTime();
const CALL_AT = new Date(2026, 11, 9, 14, 2, 31).getTime();
const NAME_RULE = /^[a-z][a-z0-9-]{1,30}$/;

const fake = {
  record_state: "ok" as "ok" | "missing" | "unreadable",
  safe_mode: false,
  seats: [] as FakeSeat[],
  failNext: null as Failure | null,
  prefixPaths: false,
  calls: [] as Array<{ command: string; args: Record<string, unknown> }>,
  issuedKeys: [] as string[],
};
const newKey = (seat: string) => {
  const key = `vvseat1.${seat}.${randomBytes(32).toString("hex")}`;
  fake.issuedKeys.push(key);
  return key;
};
const seatOf = (seat: string, enabled: boolean, extra: Partial<FakeSeat> = {}): FakeSeat => ({ seat, enabled, created_at_ms: MADE_AT, last_call_at_ms: null, calls_last_minute: 0, key: newKey(seat), ...extra });
const seatFile = (seat: string) => `${fake.prefixPaths ? "\\\\?\\" : ""}${ROOT}\\agent_seats\\${seat}.json`;
const enabledCount = () => fake.seats.filter((seat) => seat.enabled).length;
function status() {
  return {
    record_state: fake.record_state,
    safe_mode: fake.safe_mode,
    max_seats: 4,
    max_enabled: 3,
    next_name: ["agent-1", "agent-2", "agent-3", "agent-4"].find((name) => !fake.seats.some((seat) => seat.seat === name)) ?? null,
    seats: fake.seats.map(({ seat, enabled, created_at_ms, last_call_at_ms, calls_last_minute }) => ({ seat, enabled, created_at_ms, seat_file: seatFile(seat), last_call_at_ms, calls_last_minute })),
  };
}
const refuse = (code: string): never => { throw { code, message: `backend sentence for ${code}` }; };
const done = (action: string, seat: FakeSeat) => ({ status: status(), done: { action, seat: seat.seat, enabled: seat.enabled, seat_file: seatFile(seat.seat) } });
function change(command: string, args: Record<string, unknown>) {
  if (fake.failNext) { const failure = fake.failNext; fake.failNext = null; throw failure; }
  if (fake.safe_mode) refuse("safe_mode");
  if (fake.record_state === "unreadable") refuse("record_unreadable");
  const name = args.seat as string;
  if (command === "agent_seat_make") {
    if (!NAME_RULE.test(name)) refuse("bad_name");
    if (fake.seats.some((seat) => seat.seat === name)) refuse("name_taken");
    if (fake.seats.length >= 4) refuse("too_many_seats");
    const made = seatOf(name, enabledCount() < 3, { created_at_ms: MADE_AT });
    fake.seats.push(made);
    fake.record_state = "ok";
    return done("made", made);
  }
  const seat = fake.seats.find((candidate) => candidate.seat === name) ?? refuse("unknown_seat");
  if (command === "agent_seat_set_enabled") {
    if (args.enabled === true && !seat.enabled && enabledCount() >= 3) refuse("too_many_enabled");
    seat.enabled = args.enabled === true;
    return done(seat.enabled ? "enabled" : "disabled", seat);
  }
  seat.key = newKey(seat.seat);
  return done("new_key", seat);
}

Object.assign(dom.window, {
  __TAURI_INTERNALS__: {
    transformCallback: () => 1,
    invoke: async (command: string, args: Record<string, unknown> = {}) => {
      fake.calls.push({ command, args });
      switch (command) {
        case "agent_seats_status": return status();
        case "agent_seat_make":
        case "agent_seat_set_enabled":
        case "agent_seat_new_key": return change(command, args);
        default: throw new Error(`unexpected command ${command}`);
      }
    },
  },
});

const { act, cleanup, fireEvent, render, waitFor } = await import("@testing-library/react");
const { AgentSeatsPanel } = await import("../src/features/agentSeats/AgentSeatsPanel.tsx");
const { SEAT_WORDS, SEAT_ERRORS, fillWords, plainSeatPath } = await import("../src/features/agentSeats/agentSeatsApi.ts");

let probeCalls = 0;
const probeOf = (isolated: boolean) => ({
  port: async () => { probeCalls += 1; return 4242; },
  fetch: async () => ({ ok: true, json: async () => (isolated ? { profile: "surrealdb_normal_start_copy", agent_headless: true } : { profile: "surrealdb_installed", agent_headless: false }) }),
});

beforeEach(() => {
  fake.record_state = "ok";
  fake.safe_mode = false;
  fake.seats = [];
  fake.failNext = null;
  fake.prefixPaths = false;
  fake.calls.length = 0;
  fake.issuedKeys.length = 0;
  probeCalls = 0;
});
afterEach(cleanup);

const of = (command: string) => fake.calls.filter((call) => call.command === command);
const flush = () => act(async () => { for (let round = 0; round < 6; round += 1) await new Promise((resolve) => setImmediate(resolve)); });

async function renderPanel(isolated = false) {
  const ui = render(createElement(AgentSeatsPanel, { probe: probeOf(isolated) }));
  await waitFor(() => assert.ok(ui.container.querySelector(".as-empty, [data-testid='agent-seats-list']"), "the status was read"));
  await waitFor(() => assert.ok(probeCalls > 0));
  await flush();
  return ui;
}
type Ui = Awaited<ReturnType<typeof renderPanel>>;
const byId = (ui: Ui, id: string) => ui.getByTestId(id) as HTMLButtonElement & HTMLInputElement;
const statusLine = (ui: Ui) => ui.queryByTestId("agent-seats-status");
const notes = (ui: Ui) => [...ui.container.querySelectorAll(".as-note")].map((note) => note.textContent);
const changeControls = (ui: Ui) => [...ui.container.querySelectorAll<HTMLButtonElement | HTMLInputElement>("[data-testid^='agent-seats-toggle.'], [data-testid^='agent-seats-new-key.'], [data-testid='agent-seats-make'], [data-testid='agent-seats-name']")];
function noStyleNoKey(ui: Ui) {
  assert.ok(ui.container.querySelector("[style]") === null, "no style attribute");
  const html = document.body.innerHTML;
  for (const key of fake.issuedKeys) {
    assert.ok(!html.includes(key), "no seat key in the DOM");
    assert.ok(!html.includes(key.slice(-64)), "no key secret in the DOM");
  }
  assert.doesNotMatch(html, /vvseat1/);
}
async function click(element: Element) {
  fireEvent.click(element);
  await flush();
}

test("empty: the words, no list, the name field holds agent-1 and Make a seat is on", async () => {
  fake.record_state = "missing";
  const ui = await renderPanel();
  const section = ui.getByTestId("agent-seats-section");
  assert.ok(section.classList.contains("options-setting-section"));
  for (const words of [SEAT_WORDS.heading, SEAT_WORDS.intro, SEAT_WORDS.limits_line, SEAT_WORDS.help_line, SEAT_WORDS.empty, SEAT_WORDS.name_label, SEAT_WORDS.make_button]) {
    assert.ok(section.textContent!.includes(words), words);
  }
  assert.ok(ui.queryByTestId("agent-seats-list") === null);
  assert.equal(byId(ui, "agent-seats-name").value, "agent-1");
  assert.equal(byId(ui, "agent-seats-make").disabled, false);
  assert.equal(byId(ui, "agent-seats-help").getAttribute("aria-label"), SEAT_WORDS.help_button_label);
  assert.ok(statusLine(ui) === null);
  assert.deepEqual(notes(ui), []);
  assert.equal(of("agent_seats_status").length, 1);
  noStyleNoKey(ui);
});

test("make: the made sentence names the seat file without \\\\?\\, the row appears, no key anywhere; the name moves on to agent-2", async () => {
  fake.record_state = "missing";
  const ui = await renderPanel();
  await click(byId(ui, "agent-seats-make"));
  assert.deepEqual(of("agent_seat_make").map((call) => call.args), [{ seat: "agent-1" }]);
  const path = `${ROOT}\\agent_seats\\agent-1.json`;
  const line = statusLine(ui);
  assert.ok(line);
  assert.equal(line.getAttribute("role"), "status");
  assert.equal(line.textContent, fillWords(SEAT_WORDS.made, { seat: "agent-1", seat_file: path }));
  const row = ui.getByTestId("agent-seats-row.agent-1");
  assert.ok(row.textContent!.includes(SEAT_WORDS.row_enabled));
  assert.ok(row.textContent!.includes("Made 2026-12-09"));
  assert.ok(row.textContent!.includes(SEAT_WORDS.row_no_call));
  assert.ok(row.textContent!.includes("0 calls in the last minute"));
  assert.ok(row.textContent!.includes(`Seat file: ${path}`));
  assert.equal(byId(ui, "agent-seats-name").value, "agent-2");
  assert.ok(of("agent_seats_status").length >= 2, "the status is read again after the change");
  assert.equal(fake.issuedKeys.length, 1);
  noStyleNoKey(ui);

  // A path that came with the \\?\ prefix is still shown as a plain path.
  fake.prefixPaths = true;
  await click(byId(ui, "agent-seats-make"));
  const second = `${ROOT}\\agent_seats\\agent-2.json`;
  assert.equal(statusLine(ui)!.textContent, fillWords(SEAT_WORDS.made, { seat: "agent-2", seat_file: second }));
  assert.ok(ui.getByTestId("agent-seats-row.agent-2").textContent!.includes(`Seat file: ${second}`));
  assert.ok(!document.body.innerHTML.includes("\\\\?\\"));
  assert.equal(plainSeatPath("\\\\?\\UNC\\nas\\share\\agent_seats\\agent-3.json"), "\\\\nas\\share\\agent_seats\\agent-3.json");
  noStyleNoKey(ui);
});

test("made_disabled: a seat made while 3 are enabled starts disabled; then Enable is off with note_three_enabled and Make is off with note_four_seats", async () => {
  fake.seats = [seatOf("agent-1", true, { last_call_at_ms: CALL_AT, calls_last_minute: 12 }), seatOf("agent-2", true), seatOf("agent-3", true)];
  const ui = await renderPanel();
  assert.equal(byId(ui, "agent-seats-name").value, "agent-4");
  const first = ui.getByTestId("agent-seats-row.agent-1").textContent!;
  assert.ok(first.includes("Last call 14:02:31") && first.includes("12 calls in the last minute"), first);
  await click(byId(ui, "agent-seats-make"));
  assert.equal(statusLine(ui)!.textContent, fillWords(SEAT_WORDS.made_disabled, { seat: "agent-4", seat_file: `${ROOT}\\agent_seats\\agent-4.json` }));
  assert.ok(ui.getByTestId("agent-seats-row.agent-4").textContent!.includes(SEAT_WORDS.row_disabled));
  assert.equal(byId(ui, "agent-seats-toggle.agent-4").textContent, SEAT_WORDS.enable_button);
  assert.equal(byId(ui, "agent-seats-toggle.agent-4").disabled, true);
  assert.equal(byId(ui, "agent-seats-make").disabled, true);
  assert.deepEqual(notes(ui), [SEAT_WORDS.note_three_enabled, SEAT_WORDS.note_four_seats]);
  noStyleNoKey(ui);
});

test("3 enabled plus 1 disabled: Enable is off with note_three_enabled; Disable and New key stay on; 4 seats: Make a seat and the name are off with note_four_seats", async () => {
  fake.seats = [seatOf("agent-1", true), seatOf("agent-2", true), seatOf("agent-3", true), seatOf("agent-4", false)];
  const ui = await renderPanel();
  for (const seat of ["agent-1", "agent-2", "agent-3"]) {
    assert.equal(byId(ui, `agent-seats-toggle.${seat}`).textContent, SEAT_WORDS.disable_button);
    assert.equal(byId(ui, `agent-seats-toggle.${seat}`).disabled, false, seat);
  }
  assert.equal(byId(ui, "agent-seats-toggle.agent-4").disabled, true);
  for (const seat of ["agent-1", "agent-2", "agent-3", "agent-4"]) assert.equal(byId(ui, `agent-seats-new-key.${seat}`).disabled, false, seat);
  assert.equal(byId(ui, "agent-seats-make").disabled, true);
  assert.equal(byId(ui, "agent-seats-name").disabled, true);
  assert.equal(byId(ui, "agent-seats-name").value, "");
  assert.deepEqual(notes(ui), [SEAT_WORDS.note_three_enabled, SEAT_WORDS.note_four_seats]);
  // Disabling one turns Enable back on and its note off.
  await click(byId(ui, "agent-seats-toggle.agent-2"));
  assert.deepEqual(of("agent_seat_set_enabled").map((call) => call.args), [{ seat: "agent-2", enabled: false }]);
  assert.equal(statusLine(ui)!.textContent, fillWords(SEAT_WORDS.disabled_done, { seat: "agent-2" }));
  assert.equal(byId(ui, "agent-seats-toggle.agent-4").disabled, false);
  assert.deepEqual(notes(ui), [SEAT_WORDS.note_four_seats]);
  await click(byId(ui, "agent-seats-toggle.agent-4"));
  assert.deepEqual(of("agent_seat_set_enabled").at(-1)!.args, { seat: "agent-4", enabled: true });
  assert.equal(statusLine(ui)!.textContent, fillWords(SEAT_WORDS.enabled_done, { seat: "agent-4" }));
  noStyleNoKey(ui);
});

test("New key asks once: Keep the old key closes the question without a call; Make a new key calls agent_seat_new_key and says so", async () => {
  fake.seats = [seatOf("agent-1", true), seatOf("agent-2", true)];
  const ui = await renderPanel();
  await click(byId(ui, "agent-seats-new-key.agent-2"));
  const group = ui.getByRole("group", { name: SEAT_WORDS.new_key_button });
  assert.ok(group.textContent!.includes(SEAT_WORDS.new_key_confirm));
  assert.ok(ui.getByTestId("agent-seats-row.agent-2").contains(group), "the question sits on the seat's row");
  assert.equal(byId(ui, "agent-seats-new-key-confirm").textContent, SEAT_WORDS.new_key_confirm_yes);
  assert.equal(byId(ui, "agent-seats-new-key-cancel").textContent, SEAT_WORDS.new_key_confirm_no);
  await click(byId(ui, "agent-seats-new-key-cancel"));
  assert.ok(ui.queryByTestId("agent-seats-new-key-confirm") === null);
  assert.deepEqual(of("agent_seat_new_key"), []);
  const oldKey = fake.seats[1].key;
  await click(byId(ui, "agent-seats-new-key.agent-2"));
  await click(byId(ui, "agent-seats-new-key-confirm"));
  assert.deepEqual(of("agent_seat_new_key").map((call) => call.args), [{ seat: "agent-2" }]);
  assert.notEqual(fake.seats[1].key, oldKey);
  assert.equal(statusLine(ui)!.textContent, fillWords(SEAT_WORDS.new_key_done, { seat: "agent-2" }));
  assert.ok(ui.queryByTestId("agent-seats-new-key-confirm") === null);
  noStyleNoKey(ui);
});

test("every refusal code: role alert, data-error-code, the text 'Refused: ' and the contract sentence", async () => {
  fake.seats = [seatOf("agent-1", true)];
  const ui = await renderPanel();
  const codes = Object.keys(SEAT_ERRORS);
  assert.deepEqual(codes, ["safe_mode", "bad_name", "name_taken", "too_many_seats", "too_many_enabled", "unknown_seat", "record_unreadable", "write_failed", "seat_not_made", "key_not_saved"]);
  for (const code of codes) {
    fake.failNext = { code, message: `backend sentence for ${code}` };
    if (code === "key_not_saved") {
      await click(byId(ui, "agent-seats-new-key.agent-1"));
      await click(byId(ui, "agent-seats-new-key-confirm"));
    } else if (code === "too_many_enabled" || code === "unknown_seat") {
      await click(byId(ui, "agent-seats-toggle.agent-1"));
    } else {
      await click(byId(ui, "agent-seats-make"));
    }
    const line = statusLine(ui);
    assert.ok(line, code);
    assert.equal(line.getAttribute("role"), "alert", code);
    assert.equal(line.getAttribute("data-error-code"), code);
    assert.equal(line.querySelector(".as-prefix")?.textContent, SEAT_WORDS.refused_prefix, code);
    assert.equal(line.textContent, `${SEAT_WORDS.refused_prefix}${SEAT_ERRORS[code as keyof typeof SEAT_ERRORS]}`, code);
    assert.equal(fake.failNext, null, `${code} was answered`);
  }
  // The real backend rule too: a name that breaks the rule is refused with bad_name.
  fireEvent.change(byId(ui, "agent-seats-name"), { target: { value: "Agent 9" } });
  await click(byId(ui, "agent-seats-make"));
  assert.equal(statusLine(ui)!.getAttribute("data-error-code"), "bad_name");
  assert.equal(byId(ui, "agent-seats-name").value, "Agent 9", "the typed name stays for a fix");
  noStyleNoKey(ui);
});

test("an error without a known code is still a refusal: role alert, the text 'Refused: ' and the backend's words, no data-error-code", async () => {
  fake.seats = [seatOf("agent-1", true)];
  const ui = await renderPanel();
  fake.failNext = { code: "not_in_the_contract", message: "The backend said something new." };
  await click(byId(ui, "agent-seats-make"));
  const line = statusLine(ui);
  assert.ok(line);
  assert.equal(line.getAttribute("role"), "alert");
  assert.ok(!line.hasAttribute("data-error-code"));
  assert.equal(line.querySelector(".as-prefix")?.textContent, SEAT_WORDS.refused_prefix);
  assert.equal(line.textContent, `${SEAT_WORDS.refused_prefix}The backend said something new.`);
  noStyleNoKey(ui);
});

test("record_unreadable: every change control is off with note_unreadable; moving the file aside recovers on the next poll", async (t: TestContext) => {
  t.mock.timers.enable({ apis: ["setInterval"] });
  fake.record_state = "unreadable";
  fake.seats = [seatOf("agent-1", true)];
  const ui = await renderPanel();
  const controls = changeControls(ui);
  assert.equal(controls.length, 4);
  for (const control of controls) assert.equal(control.disabled, true, control.getAttribute("data-testid")!);
  assert.deepEqual(notes(ui), [SEAT_WORDS.note_unreadable]);
  assert.ok(ui.container.querySelector(".as-empty") === null);
  fake.record_state = "missing";
  fake.seats = [];
  t.mock.timers.tick(5_000);
  await flush();
  assert.ok(ui.container.querySelector(".as-empty"));
  assert.deepEqual(notes(ui), []);
  assert.equal(byId(ui, "agent-seats-make").disabled, false);
  noStyleNoKey(ui);
});

test("safe_mode: every change control is off with note_safe_mode and the list still shows", async () => {
  fake.safe_mode = true;
  fake.seats = [seatOf("agent-1", true, { last_call_at_ms: CALL_AT, calls_last_minute: 3 }), seatOf("agent-2", false), seatOf("agent-3", true), seatOf("agent-4", true)];
  const ui = await renderPanel();
  assert.ok(ui.getByTestId("agent-seats-row.agent-1").textContent!.includes("3 calls in the last minute"));
  const controls = changeControls(ui);
  assert.equal(controls.length, 10);
  for (const control of controls) assert.equal(control.disabled, true, control.getAttribute("data-testid")!);
  assert.deepEqual(notes(ui), [SEAT_WORDS.note_safe_mode], "only the reason that applies");
  assert.equal(byId(ui, "agent-seats-help").disabled, false);
  noStyleNoKey(ui);
});

test("the poll: agent_seats_status every 5,000 ms while mounted, once after every change, never after unmount", async (t: TestContext) => {
  t.mock.timers.enable({ apis: ["setInterval"] });
  fake.seats = [seatOf("agent-1", true)];
  const ui = render(createElement(AgentSeatsPanel, { probe: probeOf(false) }));
  await flush();
  assert.equal(of("agent_seats_status").length, 1);
  t.mock.timers.tick(4_999);
  await flush();
  assert.equal(of("agent_seats_status").length, 1);
  t.mock.timers.tick(1);
  await flush();
  assert.equal(of("agent_seats_status").length, 2);
  fake.seats[0].calls_last_minute = 7;
  t.mock.timers.tick(5_000);
  await flush();
  assert.equal(of("agent_seats_status").length, 3);
  assert.ok(ui.getByTestId("agent-seats-row.agent-1").textContent!.includes("7 calls in the last minute"));
  fireEvent.click(ui.getByTestId("agent-seats-toggle.agent-1"));
  await flush();
  assert.equal(of("agent_seat_set_enabled").length, 1);
  assert.equal(of("agent_seats_status").length, 4, "once after the change");
  ui.unmount();
  t.mock.timers.tick(20_000);
  await flush();
  assert.equal(of("agent_seats_status").length, 4);
});

test("agent action ids exist only when the probe says isolated, with the effect classes of interface.ui_ids; test ids on both", async () => {
  fake.seats = [seatOf("agent-1", true)];
  const expected: Record<string, string> = {
    "agent-seats-name": "read_only",
    "agent-seats-make": "reversible_state_change",
    "agent-seats-toggle.agent-1": "reversible_state_change",
    "agent-seats-new-key.agent-1": "reversible_state_change",
    "agent-seats-new-key-confirm": "reversible_state_change",
    "agent-seats-new-key-cancel": "read_only",
    "agent-seats-help": "read_only",
  };
  const installed = await renderPanel(false);
  await click(byId(installed, "agent-seats-new-key.agent-1"));
  for (const id of Object.keys(expected)) assert.ok(installed.getByTestId(id), id);
  assert.ok(installed.container.querySelector("[data-agent-action-id], [data-agent-effect-class], [data-agent-input-kind]") === null, "the installed app carries no agent ids");
  cleanup();

  const isolated = await renderPanel(true);
  await waitFor(() => assert.ok(isolated.container.querySelector("[data-agent-action-id]")));
  await click(byId(isolated, "agent-seats-new-key.agent-1"));
  for (const [id, effect] of Object.entries(expected)) {
    const control = isolated.getByTestId(id);
    assert.equal(control.getAttribute("data-agent-action-id"), id);
    assert.equal(control.getAttribute("data-agent-effect-class"), effect, id);
  }
  assert.equal(byId(isolated, "agent-seats-name").getAttribute("data-agent-input-kind"), "text");
  assert.equal(isolated.container.querySelectorAll("[data-agent-action-id]").length, Object.keys(expected).length);
  for (const control of isolated.container.querySelectorAll("button, input")) {
    const words = `${control.id} ${control.getAttribute("name") ?? ""} ${control.getAttribute("aria-label") ?? ""} ${control.getAttribute("placeholder") ?? ""}`;
    assert.doesNotMatch(words, /cookie|token|password|secret|credential/i);
  }
  noStyleNoKey(isolated);
});

test("the help button opens the manual through voxvulgi-open-manual", async (t: TestContext) => {
  // The panel builds a plain Event, as App.tsx does; under jsdom that must be the window's Event class.
  t.mock.property(globalThis, "Event", dom.window.Event);
  const ui = await renderPanel();
  let opened = 0;
  const listener = () => { opened += 1; };
  window.addEventListener("voxvulgi-open-manual", listener);
  try {
    await click(byId(ui, "agent-seats-help"));
  } finally {
    window.removeEventListener("voxvulgi-open-manual", listener);
  }
  assert.equal(opened, 1);
});
