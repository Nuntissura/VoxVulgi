import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { classifySafeAgentActions } from "../src/lib/agentUiAudit.ts";
const manual = JSON.parse(readFileSync(new URL("../src/lib/agentManual.json", import.meta.url), "utf8"));
test("manual command schemas cover authenticated requests and mutation receipts", () => {
  assert.equal(new Set(manual.commands.map((c: any) => c.name)).size, manual.commands.length);
  for (const command of manual.commands) {
    assert.equal(command.input_schema.properties.command.const, command.name);
    assert.ok(command.input_schema.required.includes("bridge_token"));
    if (!command.read_only) assert.ok(command.input_schema.required.includes("operation_id"));
  }
  assert.ok(manual.endpoints.some((e: any) => e.path === "/agent/command"));
});
test("Sourcebook explains discovery, evidence and safe recovery for shared site findings", () => {
  const { body } = manual.topics.find((topic: { title: string }) => topic.title === "Sourcebook shared site findings");
  for (const required of [
    "sites --include-hints", "sites --site <key>", "historical_hint", "untrusted", "site-finding --input",
    "site_key", "revision", "evidence_url", "locale", "original_rule", "pagination", "dead_end",
    "account", "aliases", "tags", "author and date", "After a conflict", "sourcebook.site.finding",
  ]) assert.ok(body.includes(required), required);
});
test("download URL inputs and manual search use bounded declared semantic actions", () => {
  assert.deepEqual(classifySafeAgentActions("textarea", "textbox", false, false, "downloads.urlbatchtext", "reversible_state_change", "text"), ["scroll_into_view", "set_value"]);
  assert.deepEqual(classifySafeAgentActions("input", "searchbox", false, false, "manual.search", "read_only", "text"), ["scroll_into_view", "set_value"]);
});

test("selected download choices and pause expose the exact shared product decisions", () => {
  const start = manual.commands.find((command: any) => command.name === "downloads.start_selected");
  assert.deepEqual(start.input_schema.properties.mode.enum, ["only", "continue_all"]);
  assert.equal(start.input_schema.properties.job_ids.maxItems, 1500);
  assert.deepEqual(manual.commands.find((command: any) => command.name === "downloads.enqueue").input_schema.properties.mode.enum, ["only", "continue_all"]);
  assert.ok(start.input_schema.required.includes("operation_id"));
  const members = manual.commands.find((command: any) => command.name === "downloads.batch_members");
  assert.equal(members.read_only, true);
  assert.ok(members.input_schema.required.includes("batch_id"));
  assert.equal(manual.commands.find((command: any) => command.name === "queue.pause").read_only, false);
  for (const id of ["downloads.start-only", "downloads.continue-all", "downloads.start-cancel", "downloads.start-existing.job-1", "downloads.start-batch.batch-1"]) {
    assert.deepEqual(classifySafeAgentActions("button", "button", false, false, id, "reversible_state_change", ""), ["scroll_into_view", "activate_product_action"]);
  }
});


test("quiet viewport commands document ownership, bounds units and explicit mutation receipts", () => {
  const inspect = manual.commands.find((c: any) => c.name === "ui.viewport.inspect");
  const resize = manual.commands.find((c: any) => c.name === "ui.viewport.set");
  assert.equal(inspect.read_only, true);
  assert.ok(inspect.input_schema.required.includes("expected_pid"));
  assert.equal(resize.read_only, false);
  assert.ok(resize.input_schema.required.includes("operation_id"));
  assert.equal(resize.input_schema.properties.width.minimum, 480);
  assert.equal(resize.input_schema.properties.width.maximum, 2560);
  assert.equal(resize.input_schema.properties.height.maximum, 1920);
  assert.match(resize.description, /not guaranteed CSS pixels/);
});


test("voice readiness is a bounded original read-only status command", () => {
  const command = manual.commands.find((c: any) => c.name === "tools.voice_readiness");
  assert.equal(command.read_only, true);
  assert.equal(command.effect, "read_only");
  assert.deepEqual(command.input_schema.properties.pack_id.enum, ["tts_neural_local_v1", "tts_voice_preserving_local_v1", "voice_clone_cosyvoice_v1"]);
  assert.equal(command.input_schema.additionalProperties, false);
  assert.deepEqual(Object.keys(command.input_schema.properties).sort(), ["actor_id", "bridge_token", "command", "pack_id"]);
});

test("private voice runtime paths expose no mutation inputs",()=>{const c=manual.commands.find((c:any)=>c.name==="tools.voice_runtime_paths");assert.equal(c.read_only,true);assert.equal(c.input_schema.additionalProperties,false);assert.deepEqual(Object.keys(c.input_schema.properties).sort(),["actor_id","bridge_token","command"]);});

test("job cancel is served by the bridge, documented with its request shape, and declared on the Jobs page", () => {
  const cancel = manual.commands.find((c: any) => c.name === "jobs_cancel");
  assert.equal(cancel.read_only, false);
  assert.equal(cancel.effect, "reversible_state_change");
  assert.deepEqual(cancel.input_schema.required, ["bridge_token", "actor_id", "operation_id", "command", "input"]);
  assert.deepEqual(cancel.input_schema.properties.input.required, ["job_id"]);
  const bridge = readFileSync(new URL("../src-tauri/src/surreal_desktop_bridge.rs", import.meta.url), "utf8");
  const probe = readFileSync(new URL("../src-tauri/src/surreal_desktop_provider_probe.rs", import.meta.url), "utf8");
  assert.match(bridge, /BRIDGE_QUEUE_WRITES: &\[&str\] = &\[\s*"jobs_queue_control_set", "jobs_cancel",/);
  assert.match(bridge, /"jobs_cancel" => \{[\s\S]{0,900}store\.desktop_cancel_job\(paths, id\)\?;[\s\S]{0,400}"status_before": before, "status": after,/);
  for (const source of [bridge, probe]) assert.doesNotMatch(source, /json!\(\{"error":"[^"]*rehearsal|Err\("[^"]*rehearsal|ok_or\("[^"]*rehearsal/i);
  const jobs = readFileSync(new URL("../src/pages/JobsPage.tsx", import.meta.url), "utf8");
  assert.match(
    jobs,
    /disabled=\{busy \|\| !isActive\(job\.status\)\}\s*data-agent-action-id=\{`jobs\.cancel\.\$\{job\.id\}`\}\s*data-agent-effect-class="reversible_state_change"\s*onClick=\{\(\) => cancel\(job\.id\)\}/,
  );
  const activity = readFileSync(new URL("../src/components/DownloadActivity.tsx", import.meta.url), "utf8");
  assert.match(
    activity,
    /data-agent-action-id=\{`activity\.stop\.\$\{job\.id\}`\} data-agent-effect-class="reversible_state_change" onClick=\{\(\) => void action\("jobs_cancel", \{ jobId: job\.id \}\)\}>\{cancelJobLabel\(job\.job_type\)\}</,
    "the Cancel button of a running or queued download is the declared product action",
  );
  for (const id of ["jobs.cancel.job-1", "activity.stop.job-1"]) {
    assert.deepEqual(
      classifySafeAgentActions("button", "button", false, false, id, "reversible_state_change"),
      ["scroll_into_view", "activate_product_action"],
    );
  }
});

test("job retry, root rebind dry run and the dotted manual commands are served by the bridge and documented", () => {
  const bridge = readFileSync(new URL("../src-tauri/src/surreal_desktop_bridge.rs", import.meta.url), "utf8");
  const dotted = readFileSync(new URL("../src-tauri/src/surreal_desktop_bridge_manual.rs", import.meta.url), "utf8");
  const retry = manual.commands.find((c: any) => c.name === "jobs_retry");
  assert.equal(retry.read_only, false);
  assert.deepEqual(retry.input_schema.properties.input.required, ["job_id"]);
  assert.match(bridge, /"jobs_queue_control_set", "jobs_cancel", "jobs_retry",/);
  assert.match(bridge, /"jobs_retry" => \{[\s\S]{0,900}store\.desktop_retry_job\(paths, id\)\?[\s\S]{0,500}"status_before": before\["status"\]/);
  const dryRun = manual.commands.find((c: any) => c.name === "root_rebind_dry_run");
  assert.equal(dryRun.read_only, true);
  assert.equal(dryRun.effect, "read_only");
  assert.deepEqual(dryRun.input_schema.properties.input.required, ["from_root"]);
  // The dry run is a read; prepare, apply and rollback are not agent commands.
  assert.match(bridge, /const BRIDGE_READS[\s\S]{0,1400}"root_rebind_dry_run",\s*\];/);
  assert.match(bridge, /Some\("root_rebind_dry_run"\) => serde_json::to_value\(store\.desktop_root_rebind_dry_run\(/);
  assert.doesNotMatch(bridge + dotted, /desktop_root_rebind_(prepare|apply|rollback)/);

  const list = (name: string) => [...dotted.match(new RegExp(`const ${name}: &\\[&str\\] = &\\[([\\s\\S]*?)\\];`))![1].matchAll(/"([a-z_.0-9]+)"/g)].map((m) => m[1]);
  const reads = list("MANUAL_READS");
  const writes = list("MANUAL_WRITES");
  const notServed = [...dotted.matchAll(/\("([a-z_.0-9]+)", "[^"]+"\),/g)].map((m) => m[1]);
  const names = manual.commands.map((c: any) => c.name);
  for (const name of [...reads, ...writes]) {
    assert.ok(names.includes(name), `${name} is served and must be in the manual`);
    assert.equal(manual.commands.find((c: any) => c.name === name).read_only, reads.includes(name), name);
  }
  for (const name of names.filter((name: string) => name.includes("."))) {
    assert.ok(reads.includes(name) || writes.includes(name) || notServed.includes(name), `${name} is neither served nor listed as not served`);
  }
  assert.ok(writes.includes("jobs.retry") && writes.includes("jobs.cancel") && reads.includes("operation.get"));
  // Same gates as the SQLite dispatcher: token, actor, operation ID, live-action switch, receipts.
  assert.match(bridge, /fn bridge_command_mutates[\s\S]{0,200}manual::mutates\(command\)/);
  assert.match(bridge, /command_mutation_gate\([\s\S]{0,200}return refusal;\s*\}\s*if manual::serves\(/);
  assert.match(dotted, /cannot persist operation before execution/);
  assert.match(dotted, /operation_id already used for different input/);
  assert.match(dotted, /object\.remove\("bridge_token"\)/);
});
