import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

// WP-0366 MT-04 source contract (decisions options, ui-ids, interface-answers, no-key-anywhere, earlier-tests; A06, A27, A30,
// A39): the words of interface.options and interface.window_commands.errors in agentSeatsApi.ts word for word, the four window
// commands and their inputs, every field the panel reads listed by interface.window_commands, the agent ids and their effect
// classes, no sensitive word on a seat control, no key or hash field, and OptionsPage.tsx gaining one import and one element.
const desktop = fileURLToPath(new URL("..", import.meta.url));
const read = (...parts: string[]) => readFileSync(join(desktop, ...parts), "utf8");
const seats = (name: string) => read("src", "features", "agentSeats", name);
const contract = JSON.parse(read("..", "..", "governance", "workflow", "work_packets", "WP-0366_SOURCEBOOK_SEATS_v1.json"));
const api = seats("agentSeatsApi.ts");
const panel = seats("AgentSeatsPanel.tsx");
const css = seats("agentSeats.css");
const windowCommands = contract.interface.window_commands;

/** Field names in an interface type text such as "{seat: string, enabled: bool}" (nested objects included). */
const interfaceFields = (text: string) => [...text.matchAll(/([a-z_]+):/g)].map((match) => match[1]);
/** Field names of an exported object type of agentSeatsApi.ts (one level). */
function typeFields(name: string): string[] {
  const start = api.indexOf(`export type ${name} = {`);
  assert.ok(start >= 0, name);
  const body = api.slice(api.indexOf("{", start) + 1, api.indexOf("};", start));
  return [...body.matchAll(/([a-z_]+)\??:/g)].map((match) => match[1]);
}
const sorted = (values: string[]) => [...new Set(values)].sort();

test("A27: every string of interface.options (including the WP-0373 seat intro) and interface.window_commands.errors is in agentSeatsApi.ts word for word", async () => {
  const { SEAT_WORDS, SEAT_ERRORS } = await import("../src/features/agentSeats/agentSeatsApi.ts");
  const toolbox = JSON.parse(read("..", "..", "governance", "workflow", "work_packets", "WP-0373_SOURCEBOOK_AGENT_TOOLBOX_v1.json"));
  const options = { ...contract.interface.options, intro: toolbox.interface.seat_intro };
  assert.deepEqual({ ...SEAT_WORDS }, options);
  const errors = Object.fromEntries(windowCommands.errors.map((entry: { code: string; message: string }) => [entry.code, entry.message]));
  assert.deepEqual({ ...SEAT_ERRORS }, errors);
  for (const [key, value] of Object.entries(options as Record<string, string>)) assert.ok(api.includes(`${key}: ${JSON.stringify(value)},`), key);
  for (const [code, message] of Object.entries(errors)) assert.ok(api.includes(`${code}: ${JSON.stringify(message)},`), code);
  assert.match(api, /export const AGENT_SEATS_POLL_MS = 5_000;/);
  assert.match(contract.interface.options_note, /every 5000 ms while mounted/);
});

test("A06, A30: the four window commands with the inputs of interface.window_commands, and nothing else is invoked", () => {
  const names = windowCommands.commands.map((command: { name: string }) => command.name);
  assert.deepEqual(names, ["agent_seats_status", "agent_seat_make", "agent_seat_set_enabled", "agent_seat_new_key"]);
  assert.match(api, /invoke<SeatsStatus>\("agent_seats_status"\)/);
  assert.match(api, /invoke<SeatChange>\("agent_seat_make", \{ seat \}\)/);
  assert.match(api, /invoke<SeatChange>\("agent_seat_set_enabled", \{ seat, enabled \}\)/);
  assert.match(api, /invoke<SeatChange>\("agent_seat_new_key", \{ seat \}\)/);
  assert.deepEqual(sorted([...api.matchAll(/invoke<\w+>\("([a-z_]+)"/g)].map((match) => match[1])), sorted(names));
  assert.doesNotMatch(panel, /\binvoke\b|sourcebook_invoke|fetch\(/, "the panel reaches the backend only through agentSeatsApi.ts (and the probe)");
});

test("A30: every field the panel reads is a field of interface.window_commands", () => {
  const status = interfaceFields(windowCommands.SeatsStatus);
  const row = interfaceFields(windowCommands.SeatRow);
  const change = interfaceFields(windowCommands.SeatChange);
  const doneFields = interfaceFields(windowCommands.SeatChange.slice(windowCommands.SeatChange.indexOf("done:") + 5));
  assert.deepEqual(sorted(typeFields("SeatsStatus")), sorted(status));
  assert.deepEqual(sorted(typeFields("SeatRow")), sorted(row));
  assert.deepEqual(sorted(typeFields("SeatChange")), ["done", "status"]);
  assert.deepEqual(sorted(typeFields("SeatDone")), sorted(doneFields));
  assert.match(windowCommands.error, /Err\(\{code, message\}\)/);
  assert.deepEqual(sorted(typeFields("SeatFailure")), ["code", "message"]);
  const allowed = new Set([...status, ...row, ...change, "code", "message"]);
  // Reads on the values the backend answered: the status, a row (named seat or row), a change (result), its done, a failure.
  const reads = [...`${panel}\n${api}`.matchAll(/\b(status|next|seat|row|result|done|failure)\??\.([a-z_]+)/g)]
    .map((match) => match[2])
    .filter((field) => !["current", "length", "some", "filter", "map", "trim"].includes(field));
  assert.ok(reads.length > 15, `${reads.length} reads found`);
  assert.deepEqual(reads.filter((field) => !allowed.has(field)), []);
});

test("A06: the agent ids of interface.ui_ids with their effect classes, only through the isolated probe; test ids on both profiles", () => {
  const ids = contract.interface.ui_ids.isolated_only_action_ids as Record<string, string>;
  assert.deepEqual(Object.keys(ids), ["agent-seats-name", "agent-seats-make", "agent-seats-toggle.<seat>", "agent-seats-new-key.<seat>", "agent-seats-new-key-confirm", "agent-seats-new-key-cancel", "agent-seats-help"]);
  for (const [id, effect] of Object.entries(ids)) {
    const literal = id.includes("<seat>") ? `\`${id.replace("<seat>", "${seat.seat}")}\`` : JSON.stringify(id);
    const effectClass = effect.split(",")[0];
    const input = effect.includes("data-agent-input-kind text") ? ", true" : "";
    assert.ok(panel.includes(`{...agentAction(isolated, ${literal}, "${effectClass}"${input})}`), id);
    assert.ok(panel.includes(`data-testid=${id.includes("<seat>") ? `{${literal}}` : literal}`), `test id ${id}`);
  }
  for (const id of ["agent-seats-section", "agent-seats-list", "agent-seats-row.<seat>", "agent-seats-status"]) {
    const literal = id.includes("<seat>") ? `{\`${id.replace("<seat>", "${seat.seat}")}\`}` : JSON.stringify(id);
    assert.ok(panel.includes(`data-testid=${literal}`), id);
    assert.ok(contract.interface.ui_ids.testids.includes(id), id);
  }
  assert.match(panel, /import \{ readIsolatedHeadless, type BridgeProbe \} from "\.\.\/sourcebook\/adoptApi";/);
  assert.match(panel, /if \(!isolated\) return \{\};/);
  assert.equal(panel.match(/data-agent-action-id/g)?.length, 2, "the action id is set in agentAction only");
});

test("A06: no id, name, aria-label or placeholder of a seat control holds cookie, token, password, secret or credential", () => {
  assert.doesNotMatch(panel, /cookie|token|password|secret|credential/i);
  for (const key of ["name_label", "make_button", "help_button_label", "new_key_button", "new_key_confirm_yes", "new_key_confirm_no", "enable_button", "disable_button"]) {
    assert.doesNotMatch(contract.interface.options[key], /cookie|token|password|secret|credential/i, key);
  }
  assert.doesNotMatch(panel, /\bname=|placeholder=/, "no name or placeholder attribute");
});

test("no key or hash anywhere: no type field holds one, nothing is logged, the window commands answer the path only", () => {
  for (const source of [api, panel]) assert.doesNotMatch(source, /seat_key|key_sha256|vvseat1|\b(key|hash|secret)\??:/i);
  for (const source of [api, panel]) assert.doesNotMatch(source, /console\.|localStorage|sessionStorage/);
  assert.match(windowCommands.never, /No field holds a key or a hash/);
});

test("A27: one options-setting-section, no card, no style attribute, no data-setting-id; CSS without content words or boxes", () => {
  assert.equal(panel.match(/<section\b/g)?.length, 1);
  assert.match(panel, /<section className="options-setting-section as-section"/);
  assert.doesNotMatch(panel, /className=\{?["`][^"`]*card/i, "no card class");
  assert.doesNotMatch(panel, /\bstyle=/);
  assert.doesNotMatch(panel, /data-setting-id/);
  assert.match(panel, /import "\.\/agentSeats\.css";/);
  assert.doesNotMatch(css, /\.[\w-]*card/i, "no card selector");
  assert.doesNotMatch(css, /(^|[;{\s])content\s*:/);
  assert.doesNotMatch(css, /(^|[;{\s])border\s*:/, "rules only (border-top, border-bottom), never a box");
  assert.doesNotMatch(css, /border-(left|right)\s*:/);
  assert.match(panel, /<span className="as-prefix">\{SEAT_WORDS\.refused_prefix\}<\/span>\{line\.failure\.message\}/, "Refused: is text before every error, never CSS content");
  assert.match(panel, /window\.dispatchEvent\(new Event\("voxvulgi-open-manual"\)\)/);
  assert.match(panel, /setInterval\(\(\) => void refresh\(\), AGENT_SEATS_POLL_MS\)/);
});

test("A27, A39: OptionsPage.tsx names AgentSeatsPanel in one import and one element, the last child of Diagnostics; the pins stay", () => {
  const options = read("src", "pages", "OptionsPage.tsx");
  assert.equal(options.match(/import \{ AgentSeatsPanel \} from "\.\.\/features\/agentSeats\/AgentSeatsPanel";/g)?.length, 1);
  assert.equal(options.match(/<AgentSeatsPanel\b/g)?.length, 1);
  assert.equal(options.match(/[{<] ?AgentSeatsPanel\b/g)?.length, 2, "named twice: one import, one element");
  assert.match(options, /\{diagnosticsMessage \? <p role="status">\{diagnosticsMessage\}<\/p> : null\}\r\n {10}<\/section>\r\n {10}<AgentSeatsPanel \/>\r\n {8}<\/>\r\n {6}\) : null\}/);
  // The WP-0364 pin: the safety-copy section still ends with SafetyCopyPanel (tests/wp0364SourcebookContract.test.ts).
  const start = options.indexOf('data-setting-id="diagnostics.sourcebook-data-root"');
  const section = options.slice(start, options.indexOf("</section>", start));
  assert.match(section, /<SafetyCopyPanel onDataDirChanged=\{setSourcebookData\} \/>\s*$/);
  assert.doesNotMatch(options.replace(/\r\n/g, ""), /\n/, "CRLF only");
  // No registry setting: the Options registry names no seat setting, so its pins do not move.
  assert.doesNotMatch(read("src", "lib", "optionsSettingsRegistry.ts"), /agent.?seat/i);
});
