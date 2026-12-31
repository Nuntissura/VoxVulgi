import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

// WP-0358 MT-02: the live documents and the built-in manual carry the bridge rules
// (contract interface.rule_text) and show no token-free call to navigate, snapshot or dump.
const repo = fileURLToPath(new URL("../../..", import.meta.url));
const readBytes = (...parts: string[]) => readFileSync(join(repo, ...parts));
const read = (...parts: string[]) => readFileSync(join(repo, ...parts), "utf8");

const contract = JSON.parse(read("governance", "workflow", "work_packets", "WP-0358_BRIDGE_HARDENING_v1.json"));
const ruleText: string[] = contract.interface.rule_text;
const manual = JSON.parse(read("product", "desktop", "src", "lib", "agentManual.json"));
const liveDocs = ["CLAUDE.md", "AGENTS.md", "build_rules.md", "PROJECT_CODEX.md"];

function manualStrings(): string[] {
  const out: string[] = [];
  const walk = (value: unknown) => {
    if (typeof value === "string") out.push(value);
    else if (Array.isArray(value)) value.forEach(walk);
    else if (value && typeof value === "object") Object.values(value).forEach(walk);
  };
  walk(manual);
  return out;
}

// A call to navigate, snapshot or dump shown with a JSON body: the route, then a body within 80 characters.
const shownCall = /\/agent\/(navigate|snapshot|dump)[^{}\n]{0,80}\{([^}\n]*)\}/g;
function tokenFreeCalls(text: string): string[] {
  const found: string[] = [];
  for (const line of text.split(/\r?\n/)) {
    for (const match of line.matchAll(shownCall)) {
      if (!match[2].includes("bridge_token")) found.push(match[0]);
    }
    if (/\bcurl\b/.test(line) && /\/agent\/(navigate|snapshot|dump)\b/.test(line) && !line.includes("bridge_token")) {
      found.push(line.trim());
    }
  }
  return found;
}

test("CLAUDE.md and AGENTS.md are byte-identical", () => {
  assert.ok(readBytes("CLAUDE.md").equals(readBytes("AGENTS.md")));
});

test("the contract rule text has the five rules and the honest limit", () => {
  assert.equal(ruleText.length, 6);
  for (let n = 1; n <= 5; n += 1) assert.ok(ruleText[n - 1].startsWith(`[VV-BRIDGE-00${n}] `));
  assert.ok(ruleText[5].startsWith("Honest limit: "));
  assert.match(ruleText[1], /worker_alive and heartbeat_source_acknowledged at most 2 a second, freeze_detected and freeze_recovered exempt, at most 20 freeze_event requests a second overall/);
});

test("every live document carries every line of the bridge rule text verbatim", () => {
  for (const doc of liveDocs) {
    const text = read(doc);
    for (const line of ruleText) assert.ok(text.includes(line), `${doc} lacks: ${line.slice(0, 60)}`);
  }
  const claude = read("CLAUDE.md");
  assert.ok(claude.includes("### Bridge rules (WP-0358)"));
  assert.ok(claude.indexOf("### Bridge rules (WP-0358)") > claude.indexOf("## Headless Agent Bridge (WP-0171)"));
  assert.ok(claude.indexOf("### Bridge rules (WP-0358)") < claude.indexOf("## Freeze Report (WP-0221)"));
});

test("no live document or manual text shows a token-free call to navigate, snapshot or dump", () => {
  for (const doc of liveDocs) assert.deepEqual(tokenFreeCalls(read(doc)), [], doc);
  assert.deepEqual(manualStrings().flatMap(tokenFreeCalls), [], "agentManual.json");
  assert.deepEqual(tokenFreeCalls('POST /agent/navigate with {"page":"x"}'), ['/agent/navigate with {"page":"x"}']);
});

test("CLAUDE.md names every token route, the four freeze_event names and the freeze_dump limit", () => {
  const claude = read("CLAUDE.md");
  const discovery = claude.split(/\r?\n/).find((line) => line.startsWith("Treat `bridge_token` as a per-process secret."));
  assert.ok(discovery);
  for (const route of ["navigate", "snapshot", "dump", "ui_audit", "ui_action", "command"]) {
    assert.ok(discovery.includes(`POST /agent/${route}\``), route);
  }
  const row = (path: string) => claude.split(/\r?\n/).find((line) => line.startsWith(`| \`POST\` | \`${path}\` |`)) ?? "";
  for (const path of ["/agent/navigate", "/agent/snapshot", "/agent/dump"]) assert.match(row(path), /\| `\{"bridge_token":"<sidecar-token>",/);
  assert.match(row("/agent/command"), /seat_key/);
  for (const name of ["freeze_detected", "freeze_recovered", "worker_alive", "heartbeat_source_acknowledged"]) assert.ok(row("/agent/freeze_event").includes(name), name);
  assert.match(row("/agent/freeze_event"), /at most 2 a second/);
  assert.match(row("/agent/freeze_dump"), /once per 10 s/);
  assert.match(claude, /\*\*Direct HTTP\*\*:.*once per 10 s.*429/);
});

test("the manual endpoints name bridge_token, seat_key and the freeze limits", () => {
  const endpoint = (path: string) => manual.endpoints.find((e: { path: string }) => e.path === path)?.description ?? "";
  for (const path of ["/agent/navigate", "/agent/snapshot", "/agent/dump"]) assert.match(endpoint(path), /bridge_token/, path);
  assert.match(endpoint("/agent/command"), /seat_key/);
  assert.match(endpoint("/agent/freeze_dump"), /once per 10 seconds/);
  assert.match(endpoint("/agent/freeze_event"), /heartbeat_source_acknowledged/);
  assert.match(endpoint("/agent/freeze_event"), /at most 2 a second/);
});

test("the manual has exactly one 'Agents and the bridge' topic and no --agent-background", () => {
  const topics = manual.topics.filter((topic: { title: string }) => topic.title === "Agents and the bridge");
  assert.equal(topics.length, 1);
  const body: string = topics[0].body;
  for (const needle of ["bridge_token", "Origin", "16 KiB", "freeze_dump", "seat", "Honest limit", "token_required", "live look"]) {
    assert.ok(body.includes(needle), needle);
  }
  for (const title of ["Quiet startup and discovery", "Navigation and visual inspection", "Interaction and availability"]) {
    const topic = manual.topics.find((t: { title: string }) => t.title === title);
    assert.ok(topic, title);
    assert.match(topic.body, /bridge_token/, title);
  }
  for (const text of manualStrings()) assert.ok(!text.includes("--agent-background"), text.slice(0, 80));
});

test("both spec files place the bridge hardening section before the Sourcebook gallery section", () => {
  for (const spec of ["PRODUCT_SPEC.md", "TECHNICAL_DESIGN.md"]) {
    const text = read("governance", "spec", spec).replaceAll("\r\n", "\n");
    const bridge = text.indexOf("\n## Bridge hardening (WP-0358)\n");
    const gallery = text.indexOf("\n## Sourcebook gallery (WP-0357)\n");
    assert.ok(bridge > 0 && gallery > bridge, spec);
  }
  assert.match(read("governance", "spec", "PRODUCT_SPEC.md"), /\[VV-0358-POLICY-001\]/);
  assert.match(read("governance", "spec", "TECHNICAL_DESIGN.md"), /\[VV-0358-TD-001\]/);
});
