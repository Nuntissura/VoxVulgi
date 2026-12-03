# Repo Agent Notes

## Subagents

- [VV-AGENT-TEAM-001] Use subagents for VoxVulgi work and give each subagent a distinct responsibility.

## Desktop Build Output Policy

- Follow `build_rules.md` for build verification and UI construction rules: built surfaces must be inspected visually and through backend or frontend navigation/interaction without popping up the app window or hijacking the operator keyboard/mouse, and new UI must not introduce more cards.
- For desktop release builds, use `governance/scripts/build_desktop_target.ps1` (or `npm run build:desktop:target` from `product/desktop`). The governed app/core build is `build_desktop_target.ps1 -CoreOnly -ExpectedVersion <assigned version>`. The desktop has one build flavour, the SurrealDB app: no feature or config flag selects a database, and the script checks the staged pinned `runtime/surrealdb/surreal.exe`.
- Follow the offline payload policy in `build_rules.md`: routine builds must reuse a verified payload when inputs did not change, while explicit release/full-refresh builds must state that payload refresh can be slow and show useful progress.
- [VV-CODEX-VERSION-001] Every desktop target build must retain the already-assigned desktop semantic version and leave `governance/release/BUILD_CHANGELOG.md` unchanged.
- [VV-CODEX-VERSION-002] Version assignment is a separate explicit operator-directed product-release action; installer builds, repairs, retries, tests, and offline packaging must never calculate or apply a version bump.
- [VV-CODEX-VERSION-003] Add a release-changelog entry only after the exact operator-designated release artifact passes its required proof gates.
- Managed desktop build-output folders and filenames we control must not use spaces; prefer `snake_case`.
- Build logs for each desktop target build must be written under:
  - `product/desktop/build_target/logs`
- Build outputs must go under:
  - `product/desktop/build_target/Current`
- Previous build outputs must be archived under:
  - `product/desktop/build_target/old_versions`

## Installer Maintenance Mode Policy

- Preserve these exact installer maintenance labels:
  - `Update`
  - `Reinstall (keep preferences and options)`
  - `Full reinstall`
  - `Uninstall (keep preferences and options)`
  - `Full uninstall`
- Keep existing-install flow clear: show the pre-maintenance explainer before maintenance selection.
- Keep app-data behavior explicit: `%APPDATA%\\com.voxvulgi.voxvulgi` is retained by the keep-actions and only removed by the full actions.
- Managed desktop installer builds retain the already-assigned semantic version; building, repairing, retrying, or testing an installer never changes it.
- If wording semantics need to change, update canonical policy docs first:
  - `governance/spec/PRODUCT_SPEC.md`
  - `governance/spec/TECHNICAL_DESIGN.md`

## Offline Installer Reminder

- [VV-CODEX-INSTALL-001] The offline installer is one ISO containing the existing working VoxVulgi app/core, all existing dependencies, installer, and offline tooling; packaging only bundles them and never builds, downloads, repairs, starts, warms up, or upgrades them.
- [VV-CODEX-INSTALL-002] Create it package-first: hash and reuse existing inputs, build the wrapper and ISO, then test that exact ISO offline and publish only the passing hash.
- [VV-CODEX-INSTALL-003] Creating or retrying the installer is not a desktop build and never bumps the version or changelog; product builds and version changes happen separately.
- [VV-CODEX-INSTALL-004] `offline-installer-runtime/GUIDE.md` is the sole detailed authority; use only an entrypoint it marks conforming and do not duplicate its procedure here.

## Artifact Cleanup Policy

- Use `governance/scripts/cleanup_artifacts.ps1` to remove generated test/tool artifacts.
- Default mode is dry-run; pass `-Force` to execute deletions.

## Managed Video Container Policy (MKV-Only New Outputs)

- Every newly managed video download or newly muxed video artifact must finalize as `.mkv`; no new single, subscription, provider, direct-HTTP, preview, or export video output may finalize as `.mp4`.
- New MKV video outputs must contain the selected video/audio streams and selected or available subtitle tracks with truthful language/title metadata where the source supplies it.
- Routine video downloads must embed subtitles and must not retain SRT/VTT sidecars as the user-facing video deliverable after successful embedding; explicit subtitle-only export remains allowed when separately requested.
- Existing `.mp4` media remains a valid input, playback, import, library, identity, dedupe, availability, migration, repair, and cleanup-inventory format.
- The MKV-only new-output policy does not authorize converting, moving, deleting, redownloading, or otherwise cleaning historical MP4 files.
- Enforce MKV at the engine/execution boundary so saved legacy presets or queued parameters cannot create a new MP4 output.
- Keep archive roots machine-configurable and disk-agnostic; never hardcode a drive letter or operator-specific archive path into product code or repo authority.

## Proof Standard Policy

- [VV-VALIDATION-SCOPE-001] Run or add tests and validation only for the code, behavior, artifacts, or requirements being worked on in the current operator-authorized task.
- [VV-VALIDATION-SCOPE-002] Do not run unrelated test suites, audit adjacent features, or expand validation tooling beyond what directly verifies that work.
- A WP is not `DONE` unless it satisfies `governance/workflow/PROOF_STANDARD.md`.
- New proof bundles should include `summary.md` under `product/desktop/build_target/tool_artifacts/wp_runs/<WP-ID>/...`.
- Build-only verification is not sufficient for UI/operator-heavy packets when the proof standard requires app-boundary or manual evidence.

## Workflow Failure Source-of-Truth Policy

- [VV-SOT-001] When fixing a repeated VoxVulgi workflow failure, first identify the canonical source-of-truth entities before proposing, patching, or claiming a fix.
- [VV-SOT-002] For queue, batch, retry, recovery, import, archive, or library bugs, explicitly distinguish source videos, batch members, job attempts, outputs, cached projections, visible UI rows, filtered lists, paginated slices, grouped displays, and derived counts.
- [VV-SOT-003] Do not treat visible queue counts, loaded rows, search results, collapsed panels, or grouped display counts as the full backend state until verified against the canonical job or library store.
- [VV-SOT-004] For retry and recovery bugs, prove whether the action targets the whole canonical failed set or only the currently visible, loaded, filtered, or paginated subset.
- [VV-SOT-005] Do not claim video title, source URL, original filename, path, or context visibility is fixed unless failed, never-started, partial-success, retried, and successful paths all have a reliable metadata source.
- [VV-SOT-006] When the operator repeats the same VoxVulgi complaint across turns, restate the stable core workflow requirement before acting and validate every proposed fix against that requirement.
- [VV-SOT-007] Before claiming a fix for an operator-reported VoxVulgi workflow, test the exact reported batch, job, URL, or library case, or state why exact runtime proof is unavailable.
- [VV-SOT-008] If the operator asks for explanation, root cause, accountability, or why a VoxVulgi fix failed, stop implementation and answer from evidence only until the operator explicitly resumes implementation.

## Research-First Implementation Policy

- Do not vibecode medium- or high-difficulty technical implementations.
- For medium- or high-difficulty technical work, research first:
  - inspect the current repo/code path,
  - inspect the current spec/design intent,
  - consult primary-source documentation, papers, or official vendor/project references when the solution space is uncertain or fast-moving.
- Convert that research into explicit governance before implementation when scope, architecture, or runtime behavior changes.
- Do not ship speculative integrations or architecture changes based only on plausible-sounding patterns; implementation must be grounded in repo evidence plus researched technical constraints.

## Diagnostics Trace Folder Policy

- Default folder: `%APPDATA%\\com.voxvulgi.voxvulgi\\diagnostics\\traces`.
- The user can move this folder in-app (Diagnostics -> Diagnostics trace -> Move folder...).
- The current active folder is read from app config (`config/diagnostics_trace_dir.txt` override when present).
- Legacy compatibility: if `config/codex_diagnostics_dir.txt` exists from older builds, treat it as fallback.

## User Data Preservation Policy (do not delete)

- The user’s **subscription lists**, **playlists**, and **video library metadata** are considered irreplaceable; do not delete or overwrite them.
- Treat third-party app databases/exports (e.g., 4KVDP SQLite + export dirs) as **read-only** unless the user explicitly requests modification.
- Avoid running deletion/cleanup commands against user media/library/export folders; keep cleanup limited to generated artifacts and require explicit confirmation for destructive modes (e.g., `cleanup_artifacts.ps1 -Force`).

## Built-in Visual Debugger (Agent Usage)

- Agents can capture a snapshot of the current application surface to visually debug the frontend state.
- **Trigger via JS**: Evaluate `window.__voxVulgiRequestSnapshot(subfolder?, label?)` in the active WebView. This returns the absolute file path to the saved PNG snapshot.
  - `subfolder` (optional): organizes snapshots into `governance/snapshots/<subfolder>/`. Use a WP ID (e.g. `"WP-0161"`), audit name (e.g. `"audit_2026-04-08"`), or test label.
  - `label` (optional): prefixes the filename instead of the default `snapshot` (e.g. `label: "library_page"` → `library_page_<timestamp>.png`).
- **Trigger via hotkey**: While the app window is focused, press `Ctrl + Shift + S`. Hotkey snapshots go to `governance/snapshots/manual/`.
- **Folder structure**:
  ```
  governance/snapshots/
    manual/              ← hotkey captures
    WP-0161/             ← per-work-packet test captures
    audit_2026-04-08/    ← agent audit runs
  ```
- Agents can then use their `view_file` tool to inspect the captured PNG file to visually evaluate layout, UI state, or evaluate QA conditions.

## Headless Agent Bridge (WP-0171)

The app exposes a localhost-only HTTP API so agents can navigate pages, trigger snapshots, and read state **without stealing window focus or using keyboard/mouse simulation**.

For quiet app-boundary verification, launch the desktop executable with `--agent-headless`. The WebView remains mounted for navigation, snapshots, and dumps, but its window is hidden before background work starts. Confirm the launch mode through `GET /agent/state`; `agent_headless` must be `true`, and `app_version` identifies the artifact under test. `--agent-headless` starts an isolated data folder that carries its own pinned SurrealDB tool. `--surreal-installed-profile-proof`, given as the only argument, starts an isolated data folder hidden the way the installed app starts, with the bundled SurrealDB server.

Every hidden launch requires `VOXVULGI_AGENT_HEADLESS_BASE_DIR` set to an absolute directory other than the standard app-data directory; the launch is refused without it. The bridge sidecars, database, config, traces, and snapshots for that run use the isolated root. A normal visible launch always uses the standard app-data directory and refuses the override.

### Discovery

On startup the app writes two files:
```
%APPDATA%\com.voxvulgi.voxvulgi\agent_bridge_port.txt   (port number, plain text)
%APPDATA%\com.voxvulgi.voxvulgi\agent_bridge.json       ({"port", "pid", "started_at_ms", "bridge_token"})
```
Both are removed on graceful shutdown. After a hard kill the JSON file is **stale** — verify the `pid` is still alive before trusting the port (avoids hanging on a network probe to a dead listener).

Recommended discovery flow for an agent:
1. Read `agent_bridge.json`. If missing, fall back to `agent_bridge_port.txt`.
2. If JSON present: confirm the PID is alive (`Get-Process -Id $pid` on Windows). If the PID is dead, treat as stale and stop here.
3. Probe `http://127.0.0.1:<port>/agent/health` with a **short timeout (≤ 3 seconds)** to distinguish stale-port (timeout) from busy-app (slow but eventually responding).

Treat `bridge_token` as a per-process secret. Include it in the JSON body of `POST /agent/navigate`, `POST /agent/snapshot`, `POST /agent/dump`, `POST /agent/ui_audit`, `POST /agent/ui_action` and `POST /agent/command` on every profile (WP-0358); without it these routes answer 403 `token_required`. The backend validates it and removes it before WebView dispatch. It is never returned by `/agent/state`, audit/action receipts, or diagnostics traces. A restarted app has a new token.

A timed-out health check on a stale port file is the most common false-negative — always pair the file read with a PID check or a short timeout. (WP-0210)

### Endpoints

| Method | Path | Body | Description |
|--------|------|------|-------------|
| `GET` | `/agent/health` | — | Liveness check. Returns `{"status":"ok"}`. |
| `GET` | `/agent/state` | — | Returns `{"current_page","editor_item_id","safe_mode","agent_headless","app_version"}`. |
| `POST` | `/agent/navigate` | `{"bridge_token":"<sidecar-token>","page":"video_ingest"}` | Token-authenticated (WP-0358). Switches the active page. Valid pages: `localization`, `video_ingest`, `instagram_archive`, `image_archive`, `media_library`, `sourcebook`, `jobs`, `diagnostics`, `options`. |
| `POST` | `/agent/snapshot` | `{"bridge_token":"<sidecar-token>","subfolder":"WP-0171","label":"jobs_page"}` | Token-authenticated (WP-0358). Captures a snapshot via html2canvas and returns `{"path":"..."}`. Blocks up to 30 seconds. |
| `POST` | `/agent/dump` | `{"bridge_token":"<sidecar-token>","subfolder":"WP-0209","label":"after_run"}` | Token-authenticated (WP-0358). Writes a JSON state dump (URL, viewport, `.content` scroll, filtered `voxvulgi.*` localStorage, mounted `loc-*` element ids, last 200 console entries) and returns `{"path":"..."}`. Blocks up to 10 seconds. (WP-0209) |
| `POST` | `/agent/ui_audit` | `{"bridge_token":"<sidecar-token>","limit":700,"include_offscreen":true}` | Token-authenticated semantic inventory of rendered headings, regions, tables, disclosures, controls, roles, names, states, bounds, product IDs/test IDs, temporary audit IDs, declared product actions/effect classes, bounded non-secret select choices, and allowlisted actions. Works in hidden headless and normal installed sessions. Returns a structured receipt. |
| `POST` | `/agent/ui_action` | `{"bridge_token":"<sidecar-token>","audit_id":"vv-audit-12","action":"activate_product_action","actor_id":"codex.agent-1","expected_product_action_id":"youtube.connect-selected-browser"}` | Token-authenticated semantic interaction. Isolated `--agent-headless` sessions allow actions; normal installed sessions enable token-authenticated actions by default; `VOXVULGI_AGENT_LIVE_ACTIONS=0` explicitly disables them. Supports structural actions plus explicitly declared non-destructive product activation, select, and non-secret text actions. Product/input actions require a stable actor ID and the exact audited product-action ID. Arbitrary selectors/scripts and credential/destructive controls are refused. Re-audit after state changes. |
| `POST` | `/agent/subscription_status` | `{"id":"<subscription-id>","status":"deleted"}` | Headless-only, explicit assistant mutation for the manual subscription lifecycle status. Accepted statuses are `deleted` and `normal`; the engine attributes the action to `assistant`, preserves subscription/video/metadata/history records, and returns the updated row plus canceled refresh-job count. Automatic failures cannot call this path. (WP-0282) |
| `POST` | `/agent/freeze_event` | `{"event":"freeze_detected","details":{...},"level":"warn"}` | Worker-only ingress used by the freeze detector. No token. `event` is required; accepted values: `freeze_detected`, `freeze_recovered`, `worker_alive` (the v0.1.20 liveness heartbeat, fires every 30 s) and `heartbeat_source_acknowledged` (sent after each `worker_alive`); any other or missing name is 400 `unknown_event`. Limits (WP-0358): `worker_alive` and `heartbeat_source_acknowledged` at most 2 a second; `freeze_detected` and `freeze_recovered` exempt; at most 20 `freeze_event` requests a second overall; over a limit 429 `rate_limited`. Appends a row to `diagnostics_trace.jsonl`. Returns `{"status":"ok"}`. (WP-0221) |
| `POST` | `/agent/freeze_dump` | `{"limit":1000,"note":"..."}` | Bundles app version, pid, bridge port, agent state, and the recent trace tail into a single JSON report. Writes a timestamped file plus `freeze_report_latest.json` under the trace dir's `freeze_reports/` subfolder. Returns `{"path","latest_path","trace_rows_included"}`. Runs on the bridge thread, so it works even when the WebView is frozen. No token. At most once per 10 s through the bridge; sooner is 429 `rate_limited` with `retry_after_ms` (WP-0358). (WP-0221) |
| `POST` | `/agent/provider_verify` | `{"bridge_token":"<sidecar-token>","actor_id":"codex.agent-1","operation_id":"<uuid>"}` | Headless-only, and only without queue workers (Safe Mode). Starts the single current-process YouTube provider verification flight against the disposable headless app-data root, or joins the running one, and returns immediately. (WP-0313) |
| `GET` | `/agent/provider_verify` | — | Headless-only, and only without queue workers. Returns provider verification progress (phase, state, files and bytes completed), the last result and the flight state while bridge health stays independently probeable. (WP-0313) |
| `GET` | `/agent/capabilities` | — | Routes and backend commands the running build serves, `queue_paused`, `actions_enabled`, and the profile kind. Authoritative for the running build. |
| `GET` | `/agent/manual` | — | Built-in product manual, the same document as Options → User manual. Its dotted backend command catalog is not served by this build; use the commands listed by `/agent/capabilities`. |
| `GET` | `/agent/jobs_tracks` | — | Job track runtime state. |
| `GET` | `/agent/subscriptions_activity` | — | YouTube subscription refresh activity. |
| `POST` | `/agent/command` | `{"bridge_token":"<sidecar-token>","actor_id":"codex.agent-1","operation_id":"<uuid>","command":"jobs_cancel","input":{"job_id":"<job-id>"}}` | Token-authenticated backend command: `bridge_token`, or `seat_key` instead (none until WP-0366; both together is 400 `bad_request`); body up to 128 KiB. Only the commands listed by `/agent/capabilities` (`commands`, `queue_commands`, `export_commands`). Reads always run; queue and export commands follow `actions_enabled`, and queue commands exist only while queue workers run. `jobs_cancel` cancels a queued or running job and returns its status before and after. |
| `GET` | `/agent/localization_offline_proof` | — | Isolated headless profile only. Offline localization proof state, run ID and summary. |
| `POST` | `/agent/localization_offline_proof` | `{"media_path":"...","asr_lang":"...","proof_run_id":"...","proof_started_at_ms":0}` | Isolated headless profile with queue workers and a running queue; media inside the profile. Runs the offline localization proof on the desktop job queue. |

### Bridge rules (WP-0358)

- [VV-BRIDGE-001] POST /agent/navigate, /agent/snapshot, /agent/dump, /agent/ui_audit, /agent/ui_action and /agent/command need the bridge token as "bridge_token" in the JSON body on every profile; /agent/command also takes a seat key (VV-BRIDGE-004). GET routes, /agent/freeze_event and /agent/freeze_dump need none. The headless-only proof routes keep their own rules: /agent/localization_offline_proof and /agent/subscription_status take no token; POST /agent/provider_verify takes the token.
- [VV-BRIDGE-002] The bridge answers only when Host is 127.0.0.1:<port> or localhost:<port> and Origin is absent or the app's own (http://tauri.localhost). It sends no wildcard cross-origin header; it echoes only the app's own origin. Limits: body 16 KiB (128 KiB on /agent/command), headers 16 KiB, 16 connections at once, 10 s to send a request, /agent/freeze_dump once per 10 s, /agent/freeze_event with the names freeze_detected, freeze_recovered, worker_alive and heartbeat_source_acknowledged: worker_alive and heartbeat_source_acknowledged at most 2 a second, freeze_detected and freeze_recovered exempt, at most 20 freeze_event requests a second overall. A refusal is JSON {"error","code"} and writes an agent_bridge_refused row to the diagnostics trace, without the token or the request body.
- [VV-BRIDGE-003] On the operator's normal app, navigate, ui_action and a snapshot with scroll_top change what the operator sees: use them only when the operator asked for a live look in this session; otherwise use an isolated --agent-headless profile.
- [VV-BRIDGE-004] A seat key (vvseat1.<seat>.<64 hex>, in <app data>/agent_seats/<seat>.json) works only on /agent/command and reaches only the commands in seat_commands of /agent/capabilities (none until WP-0366 creates seats) and the GET routes; VoxVulgi keeps only a hash of it. Sourcing agents use their seat and never read agent_bridge.json.
- [VV-BRIDGE-005] A seat's actor is the seat name; a request whose actor_id differs is refused. With the full token, actor_id is self-declared and receipts record it with actor_verified false.
- Honest limit: any program running as the same Windows user can read agent_bridge.json and its token. The token, the Host and Origin checks and seats stop web pages, mistakes and injected instructions, not a local program that goes looking for the file.

Refusal codes and statuses: 403 `token_required`, `seat_refused`, `not_permitted`, `actor_mismatch`, `origin_refused`; 400 or 421 `host_refused`; 400 `bad_request`, `unknown_event`; 408 `request_timeout`; 411 `length_required`; 413 `body_too_large`; 429 `rate_limited`; 431 `headers_too_large`; 503 `too_many_connections`. `GET /agent/capabilities` shows the running build's `bridge_limits` and `seat_commands`. Design: `governance/spec/PRODUCT_SPEC.md` VV-0358-POLICY-001 onward and `governance/spec/TECHNICAL_DESIGN.md` VV-0358-TD-001 onward.

### Example (from a terminal or agent script)

PORT and TOKEN come from the PID-checked `agent_bridge.json` (Discovery steps 1 and 2); never print or save the token.

```bash
SIDECAR="$APPDATA/com.voxvulgi.voxvulgi/agent_bridge.json"
PORT=$(sed -n 's/.*"port": *\([0-9]*\).*/\1/p' "$SIDECAR")
TOKEN=$(sed -n 's/.*"bridge_token": *"\([0-9a-f]*\)".*/\1/p' "$SIDECAR")
# Navigate to Video Archiver
curl -s -X POST http://127.0.0.1:$PORT/agent/navigate -H 'Content-Type: application/json' -d "{\"bridge_token\":\"$TOKEN\",\"page\":\"video_ingest\"}"
sleep 2
# Capture snapshot + paired state dump
curl -s -X POST http://127.0.0.1:$PORT/agent/snapshot -H 'Content-Type: application/json' -d "{\"bridge_token\":\"$TOKEN\",\"subfolder\":\"audit\",\"label\":\"video_archiver\"}"
curl -s -X POST http://127.0.0.1:$PORT/agent/dump     -H 'Content-Type: application/json' -d "{\"bridge_token\":\"$TOKEN\",\"subfolder\":\"audit\",\"label\":\"video_archiver\"}"
```

For a full UI audit, read the current token from the PID-validated sidecar, launch with `--agent-headless`, call `/agent/ui_audit`, choose only an action listed in the target row's `safe_actions`, and call `/agent/ui_action` with the same token and target `audit_id`. Product/input actions also require `actor_id` and `expected_product_action_id`. Audit and snapshot again after state changes. Audit IDs belong to the current mounted DOM and must not be cached across rerenders. Both routes write `agent_ui_audit` / `agent_ui_action` timing and outcome rows into the existing diagnostics trace. For an already installed normal app, audit uses the same token; actions are enabled by default and can be explicitly disabled with `VOXVULGI_AGENT_LIVE_ACTIONS=0`. In this build a hidden launch can run the queue workers: the installed-profile proof starts them unless Safe Mode is on, and the `--agent-headless` copy always does. A newly created or newly migrated data folder starts with its queue paused; read `queue_paused` from `GET /agent/capabilities` before assuming nothing will run.

### JS globals (in-WebView use)

- `window.__voxVulgiNavigate(page)` — switch page programmatically.
- `window.__voxVulgiRequestSnapshot(subfolder?, label?)` — capture snapshot (returns path).
- `window.__voxVulgiRequestDump(subfolder?, label?)` — write paired JSON state dump (returns path). The dump file is `<label>_<ts>.dump.json` next to the snapshot under the same subfolder.

## Freeze Report (WP-0221)

The app continuously records UI freeze evidence (Worker-driven main-thread heartbeat + OS-thread scheduling skew + per-command timing for the most-suspect Tauri commands). Any agent investigating a freeze should read the freeze report directly — no operator relay required.

### Where the data lives (works on v0.1.18+)

- **Self-contained report**: `%APPDATA%\com.voxvulgi.voxvulgi\diagnostics\traces\freeze_reports\freeze_report_latest.json`
  - Overwritten each time the dump is triggered. **This is the canonical path agents should `Read` first.**
  - A timestamped sibling `freeze_report_<ts>.json` is kept alongside for history.
- **Raw continuous trace**: `%APPDATA%\com.voxvulgi.voxvulgi\diagnostics\traces\diagnostics_trace.jsonl`
  - JSON Lines, one row per event. Freeze-related event names: `freeze_detected`, `freeze_recovered`, `worker_alive` (v0.1.20+), `event_loop_skew`, `command_slow`, `command_completed`, `freeze_report_written`.
- Both paths follow the diagnostics trace dir override (`config/diagnostics_trace_dir.txt`); if the operator moved the trace folder, the freeze reports moved with it.

### How the operator (or an agent) triggers a fresh dump

- **From a terminal, while the app is frozen or responsive**: run `vvfreeze.cmd` at the repo root. It reads `agent_bridge_port.txt`, verifies the pid (per WP-0210), POSTs `/agent/freeze_dump`, and prints the resulting paths. Works while the WebView main thread is hung because the bridge runs on its own thread.
- **From inside the app**: Diagnostics → "Diagnostics trace" → "Freeze events" → "Capture freeze report now". Equivalent Tauri command: `invoke("agent_freeze_dump_now", { note })`.
- **Direct HTTP**: `POST http://127.0.0.1:<bridge_port>/agent/freeze_dump` with body `{"limit": 1000, "note": "..."}` (both fields optional). No token; at most once per 10 s through the bridge, sooner answers 429 `rate_limited` (WP-0358). The in-app button is not limited.

### Report payload schema

```json
{
  "wp": "WP-0221",
  "generated_at_ms": 1715900000000,
  "app_version": "0.1.18",
  "pid": 12345,
  "bridge_port": 51234,
  "agent_state": { "current_page": "diagnostics", "editor_item_id": null, "safe_mode": false },
  "note": "operator note or null",
  "trace_limit_requested": 1000,
  "recent_trace_count": 137,
  "recent_trace": [ /* DiagnosticsTraceEntry rows, oldest first */ ]
}
```

### Recommended agent flow

1. Operator says "I just ran vvfreeze" (or clicked the button). Read `freeze_report_latest.json` with the absolute APPDATA path above.
2. **Sanity check the Worker first (v0.1.20+)**: grep for `worker_alive` rows in `recent_trace`. They should appear every ~30 seconds. If they are entirely missing while `runtime_sample` rows are still ticking, the freeze-detector Worker silently failed to install — the absence of `freeze_detected` rows in older traces does not mean "no freeze happened", it means "the Worker never ran". Surface that as a separate bug rather than diagnosing the freeze itself.
3. Scan `recent_trace` for `freeze_detected` / `freeze_recovered` pairs to get freeze duration and surrounding context (last window event, current page, in-flight ping id). The threshold is **250 ms** as of v0.1.20 (was 500 ms in v0.1.18 / v0.1.19), so short stalls are now visible.
4. Cross-reference timestamps with `command_completed` / `command_slow` rows from the same trace window to identify which Tauri command was in flight when the freeze started.
5. `event_loop_skew` rows indicate process-level scheduling starvation (SMB stall on UNC paths, AV scan, DLL loader lock) — these are often the upstream cause of a freeze that masquerades as a Tauri command stall.
6. If `worker_alive` rows are present **but** there are no `freeze_detected` rows during a freeze the operator observed, the JS event loop is not the blocked thread. Suspect the WebView UI / GPU compositor layer (the app uses `transparent: true, decorations: false` in `tauri.conf.json`, a frameless+transparent config that has known DWM-compositor stalls on Windows under load). That class of freeze needs a different probe than the JS Worker — log it for the next diagnostic build.

## Sibling External Watch (WP-0242)

When the operator reports freezes and in-app diagnostics are insufficient, run the sibling monitor from the repo root:

```powershell
.\vvwatch.cmd -DurationSeconds 300 -IntervalSeconds 2
```

The monitor is out-of-process and writes to:

```text
%APPDATA%\com.voxvulgi.voxvulgi\diagnostics\external_watch\watch_<timestamp>\
```

Each run includes:

- `samples.jsonl` with Windows process responsiveness, process tree, heavy child processes, bridge health/state, startup-phase state/errors, database store-folder probe (file count and bytes of the `surrealkv` folder within a bounded file and time budget; the watcher never opens or queries the database), bounded NAS root path probe, Python package state, and latest freeze-report summary.
- `summary.json` for machine reading, including cross-sample process/bridge lifecycle transitions, stale-report provenance, startup database-lock errors, and incomplete startup phases.
- `summary.md` for quick human/agent triage with the same lifecycle and startup-failure signals.

The watcher reads startup trace state before its database probe. While a live `db_schema` phase is pending or running, it suppresses the probe and records the suppression reason. Whether the database answers is what the bridge probe reports.

Use `vvwatch.cmd` when the app itself may be frozen or when evidence must distinguish app UI hangs from database stalls, child process fan-out, bridge stalls, NAS stalls, and Python environment drift.

## Database-First Desktop Startup

- [VV-STARTUP-001] Database readiness (the owned SurrealDB store started and its schema verified: native bootstrap with the default video library for a new data folder, or the one-way migration from SQLite schema 68) is a hard predecessor to the agent bridge, offline-bundle hydration, watcher supervision, job runners, subscription auto-sync, and every other runtime background component that can access the database.
- [VV-STARTUP-002] Do not move a database reader or writer ahead of the database-ready startup gate; startup speed work must preserve database-first ordering.
- [VV-STARTUP-003] A schema/default-library initialization failure must emit a `db_schema` startup error before setup exits.
- [VV-STARTUP-004] Changes to desktop startup ordering must retain the focused database-ready and background-order regression tests and must be verified at the packaged headless app boundary.

## Bounded Desktop Database Runtime

- [VV-DBRUNTIME-001] (retired by WP-0354: SQLite runtime removed)
- [VV-DBRUNTIME-002] (retired by WP-0354: SQLite runtime removed)
- [VV-DBRUNTIME-003] Filesystem, NAS, network, hashing, and child-process work must occur outside the database write lock and write transactions unless an existing invariant is explicitly documented and proven.
- [VV-DBRUNTIME-004] (retired by WP-0354: SQLite runtime removed)
- [VV-DBRUNTIME-005] Shutdown must stop and join owned job-runner workers before the owned SurrealDB server is stopped, and flush the bounded diagnostics trace queue.
- [VV-DBRUNTIME-006] (retired by WP-0354: SQLite runtime removed)
- [VV-DBRUNTIME-007] (retired by WP-0354: SQLite runtime removed)
- [VV-DBRUNTIME-008] (retired by WP-0354: SQLite runtime removed)

## [OPERATOR-AUTHORITY] Operator Authority Over Pace, Scope, and Stopping

- [OPERATOR-AUTHORITY-001] The assistant/agent is FORBIDDEN to decide pace, scope, or when it stops working.
- [OPERATOR-AUTHORITY-002] The operator alone decides scope, pace, and when work stops.
- [OPERATOR-AUTHORITY-003] The assistant must not defer, split, subset, reprioritize, hand off, or drop any operator-requested work on its own judgment.
- [OPERATOR-AUTHORITY-004] The assistant must not stop, pause, slow down, or declare work "done for now" or "the rest is optional" unless the operator explicitly says so.
- [OPERATOR-AUTHORITY-005] When the operator lists multiple requirements, the assistant implements ALL of them and may not hand back a partial result and call it done.
- [OPERATOR-AUTHORITY-006] The assistant may not use tokens, session limits, capacity, or effort as a reason to stop, slow, or narrow operator-requested work.

## Quiet agent operation and built-in manual (WP-0317)

- [VV-AGENT-MANUAL-001] Before claiming a VoxVulgi capability is unavailable, discover the PID-validated bridge, read `GET /agent/capabilities` and `GET /agent/manual`, and inspect the exact endpoint/action receipt. The same product manual is under Options → User manual.
- [VV-AGENT-MANUAL-002] Use the built-in bridge for navigation, semantic interaction, backend commands, screenshots and dumps without native input or foreground activation. Computer Use is a last resort requiring explicit operator authorization. Build missing product capabilities when requested.
- [VV-AGENT-MANUAL-003] Backend mutations require the bridge token, stable actor ID and unique operation ID; poll receipts and independently read canonical jobs. Exact restart selections must retain originals and reconcile every replacement before declaring recovery.
- [VV-AGENT-MANUAL-004] In builds with WP-0317, token-authenticated live actions are enabled by default; `VOXVULGI_AGENT_LIVE_ACTIONS=0` disables them explicitly. Capability discovery is authoritative for the running build. Older build behavior documented above remains version-specific.
