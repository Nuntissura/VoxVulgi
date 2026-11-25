import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { readDesktopBackendSource, readEngineSource } from "./support/desktopBackendSource.ts";
const desktopBackend = readDesktopBackendSource();

const desktopRoot = fileURLToPath(new URL("..", import.meta.url));
const repoRoot = join(desktopRoot, "..", "..");
const bridge = readDesktopBackendSource();
const diagnostics = readFileSync(join(desktopRoot, "src", "pages", "DiagnosticsPage.tsx"), "utf8");
const jobs = readEngineSource();
const tools = readFileSync(join(repoRoot, "product", "engine", "src", "tools.rs"), "utf8");

// WP-0354: the SQLite runner arm (`if let Some(prior) = prior_done_steps ... status: "queued"`) is
// now `SurrealTrial::run_install_phase2`: a prior-done step is looked up as `carried`, and the
// step status falls back to "queued" when it is not carried.
function priorDoneCarryBlock() {
  const start = jobs.indexOf("let carried = prior_done.get(&item.id).filter(");
  const end = jobs.indexOf('("queued", None, None, None)', start);
  assert.ok(start >= 0 && end > start, "prior-done carry must precede queued fallback");
  return jobs.slice(start, end);
}

test("WP-0228 keeps Phase 2 installation operator-triggered", () => {
  assert.doesNotMatch(desktopBackend, /phase2_auto_install_enqueue/);
  assert.doesNotMatch(desktopBackend, /should_auto_install_phase2\s*\(/);
  assert.match(desktopBackend, /fn jobs_enqueue_install_phase2_packs_v1/);
  assert.match(diagnostics, /Installs only after this explicit click/);
  assert.match(diagnostics, /if \(!ok\) return/);
  assert.match(diagnostics, /jobs_enqueue_install_phase2_packs_v1/);
});

test("WP-0229 skips satisfied packs and preserves an explicit all-pack force path", () => {
  for (const wrapper of [
    "install_spleeter_pack_if_needed",
    "install_diarization_pack_if_needed",
    "install_tts_preview_pack_if_needed",
    "install_tts_neural_local_v1_pack_if_needed",
    "install_tts_voice_preserving_local_v1_pack_if_needed",
    "install_voice_clone_cosyvoice_v1_pack_if_needed",
  ]) {
    assert.match(tools, new RegExp(`pub fn ${wrapper}\\b`), `${wrapper} must exist`);
  }
  assert.match(jobs, /#\[serde\(default\)\]\s*force: bool/);
  const carry = priorDoneCarryBlock();
  // WP-0354: `p.force` is `params.force` (InstallPhase2Params) in run_install_phase2; a forced
  // install never carries a prior-done step.
  assert.match(jobs, /let params: InstallPhase2Params = serde_json::from_value\(work\.params\.clone\(\)\)/);
  assert.match(carry, /\.filter\(\|_\| \{\s*if !item\.supported \|\| params\.force \{ return false; \}/);
  assert.match(carry, /let satisfied = tools::phase2_pack_step_satisfied\(paths, &item\.id\);/);
  assert.match(carry, /\n\s*satisfied\s*\}\)/);
  // WP-0354: the per-step force switch moved into `install_step(paths, step_id, force, log_path)`,
  // which the runner calls with `params.force`.
  assert.match(jobs, /if force \{ tools::install_spleeter_pack\(paths\)\?; \} else \{ tools::install_spleeter_pack_if_needed\(paths\)\?; \}/);
  for (const pack of ["diarization", "tts_preview", "tts_neural_local_v1", "tts_voice_preserving_local_v1", "voice_clone_cosyvoice_v1"]) {
    assert.match(
      jobs,
      new RegExp(`if force \\{\\s*tools::install_${pack}_pack\\(paths\\)\\?;\\s*\\} else \\{\\s*tools::install_${pack}_pack_if_needed\\(paths\\)\\?;\\s*\\}`),
      `${pack} must keep both the forced and the if-needed install path`,
    );
  }
  assert.match(jobs, /\|\| install_step\(paths, &step_id, params\.force, &log_path\)/);
  assert.match(bridge, /force: Option<bool>[\s\S]{0,180}force\.unwrap_or\(false\)/);
  assert.match(diagnostics, /onClick=\{\(\) => enqueueInstallPhase2Packs\(false\)\}/);
  assert.match(diagnostics, /onClick=\{\(\) => enqueueInstallPhase2Packs\(true\)\}[\s\S]{0,100}Force reinstall all packs/);
  const enqueueStart = diagnostics.indexOf("async function enqueueInstallPhase2Packs(");
  const enqueueEnd = diagnostics.indexOf("\n  async function ", enqueueStart + 1);
  assert.ok(enqueueStart >= 0 && enqueueEnd > enqueueStart);
  const enqueue = diagnostics.slice(enqueueStart, enqueueEnd);
  assert.match(enqueue, /if \(!ok \|\| !installConfirmationGate\.canStart\(\)\) return/);
  assert.match(enqueue, /await invoke(?:<[^\n]+>)?\("jobs_enqueue_install_phase2_packs_v1", \{ force \}\)/);
});

test("WP-0228 preserves only still-valid completed steps when resuming", () => {
  // WP-0354: same three facts in run_install_phase2: only "done" steps of latest.json are
  // candidates, a candidate is carried as "done" only when the current pack state still satisfies
  // it, and the install loop skips a carried step.
  assert.match(jobs, /read_to_string\(&latest_path\)[\s\S]{0,500}filter\(\|step\| step\.status == "done"\)/);
  assert.match(
    priorDoneCarryBlock(),
    /\.filter\(\|_\| \{[\s\S]*?let satisfied = tools::phase2_pack_step_satisfied\(paths, &item\.id\);[\s\S]*?\n\s*satisfied\s*\}\);[\s\S]*?else if let Some\(prior\) = carried \{\s*\("done", prior\.started_at_ms, prior\.finished_at_ms, prior\.delta_bytes\)/,
  );
  assert.match(jobs, /if matches!\(state\.steps\[index\]\.status\.as_str\(\), "skipped" \| "done"\) \{\s*continue;/);
});
