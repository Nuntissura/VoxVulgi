---
file_id: wp-0358-bridge-hardening-refinement
file_kind: refinement
updated_at: 2026-12-03
---

<topic id="scope" wp="WP-0358">

# Scope

Packet 2 of Sourcebook (plan `governance/research/sourcing_manager_planning_20261203/SOURCEBOOK_PLAN.md`, topic `bridge-hardening`, delivery table row 2; operator decision O1 "All defaults"). The bridge must be safe before packet 3 registers the first new bridge-callable writes and packet 10 gives agents seats.

What the packet does (contract `WP-0358_BRIDGE_HARDENING_v1.json`):

- `navigate`, `snapshot` and `dump` need `bridge_token` in the JSON body on every profile (A01).
- Host must be `127.0.0.1:<port>` or `localhost:<port>`; Origin absent or `http://tauri.localhost`; no wildcard cross-origin header (A07 to A09).
- Body 16 KiB on every route, 128 KiB on `/agent/command`; headers 16 KiB; 10 s to send a request; 16 connections (A10 to A12).
- `freeze_dump` once per 10 s on the bridge; `freeze_event` 2 a second with its four names (A13, A14).
- `/agent/command` takes the full token (now compared in constant time) or a seat key; the seat allow-list is empty until WP-0366 (A02, A04, A05).
- Plain refusals with a code and one coalesced trace row each (A15).
- Rule text VV-BRIDGE-001 to 005 in CLAUDE.md, AGENTS.md, build_rules.md, PROJECT_CODEX.md, both spec files and the manual (A19 to A21).
- Hidden-app proof of every old hole and every documented flow (A22 to A29).

Non-goals: seat creation, seat storage, the Options seat screen, seat limits and the five Sourcebook commands (WP-0366, WP-0371); any frontend change; any change to the freeze worker, `vv_freeze.ps1`, `vv_watch.ps1` or the offline installer; operating-system separation of the token (honest limit); the WP-0357 item "native snapshot path waits for tiles" (open decision 1); a reusable asset for the guard (the guard is VoxVulgi bridge policy, host-owned under GLOBAL-ASSETS-003; asset discovery has been blocked since WP-0356 MT-03).

Invariants: a correct caller sees no change except supplying the token on three routes; startup order (VV-STARTUP-001 to 004) untouched; `surreal_desktop_mode.rs` not edited; version 0.2.1 and `BUILD_CHANGELOG.md` unchanged; nothing committed until the operator asks; WP-0357's uncommitted working-tree changes kept.

</topic>

<topic id="current-state" wp="WP-0358">

# Current state (read 2026-12-03, working tree on `main` at cbcfbb1 plus WP-0357's uncommitted changes)

`T/` = `product/desktop/src-tauri/src/`.

## Server and connections

- `T/lib.rs:232-282` `spawn_agent_bridge`: token = two UUID v4 simple forms, 64 hex (`:236-241`); binds `127.0.0.1:0` (`:244`); writes `agent_bridge_port.txt` and `agent_bridge.json` with `port`, `pid`, `started_at_ms`, `bridge_token` into the active profile root (`:253-265`; the root is the isolated base dir on hidden launches, `T/surreal_desktop_mode.rs:2067-2068`, `:2292`).
- `T/lib.rs:269-280`: one thread per accepted connection, no cap; 5 s read and write timeouts per call (`:272-273`), so a trickling client holds a connection indefinitely.
- `T/lib.rs:309-379` `handle_agent_request`: request line and headers read with unbounded `read_line` (`:313-339`); only Content-Length is read, no Host or Origin check; a body cap exists only for `/agent/command` (128 KiB) and `ui_audit`/`ui_action` (16 KiB) (`:341-349`, 413 with an empty body); otherwise `vec![0u8; content_length]` is allocated from the client's number (`:351`); `read_exact` errors ignored (`:353`); OPTIONS answers 204 (`:362-363`); every reply carries `Access-Control-Allow-Origin: *`, methods, headers, max-age 86400 (`:368-376`), with a comment naming the worker origin `http://tauri.localhost`.

## Routes

- `T/surreal_desktop_bridge.rs:79-99` is the single route table (dispatch and capabilities): `navigate`, `snapshot`, `dump` have `bridge_token: false` (`:88-90`); `ui_audit`, `ui_action`, `command`, `provider_verify` POST have `true`; `subscription_status`, `freeze_event`, `freeze_dump`, `localization_offline_proof` GET/POST have `false`. `bridge_route` (`:110-137`) dispatches without any gate of its own.
- Token checks today: `validate_agent_ui_request` (`T/lib.rs:870-927`: 16 KiB, constant-time compare `:909-922` via `constant_time_token_eq` `:929-938`, strips the token `:923-925`); `bridge_command` plain `!=` compare (`T/surreal_desktop_bridge.rs:458-461`), actor shape only (`:462-467`), live-action gate (`:468-471`), dotted manual commands (`:472-474`); `provider_probe::start` checks its own token.
- Handlers forward only named fields to the WebView: navigate emits `agent-navigate` with page, item_id, section_id (`T/lib.rs:512-525`); snapshot tries native capture without `scroll_top` (`:782-789`) else emits `agent-snapshot-request` every 5 s up to 30 s (`:801-822`); dump emits `agent-dump-request` with subfolder, label (`:844-852`).
- `freeze_event` (`T/lib.rs:1033-1101`): missing `event` defaults to `freeze_detected` (`:1039-1045`); accepted names are `freeze_detected`, `freeze_recovered`, `worker_alive`, `heartbeat_source_acknowledged` (`:1046-1055`); CLAUDE.md lists only three. No rate limit.
- `freeze_dump` (`T/lib.rs:1193-1310`): no rate limit; also called directly by the IPC command `agent_freeze_dump_now` (`:7026-7034`) behind Diagnostics "Capture freeze report now".
- Headless proof routes: `subscription_status` headless only with its own 16 KiB check (`T/surreal_desktop_bridge.rs:270-310`); `localization_offline_proof` needs headless plus `VOXVULGI_AGENT_HEADLESS_BASE_DIR` equal to the active root (`:314-331`), then parses, canonicalizes `media_path` (400 "media_path cannot be opened", `:359-365`), needs queue workers (`:370-374`).
- Receipts: `T/surreal_desktop_bridge_manual.rs:391-396` `request_hash` strips `bridge_token`; `:399-457` writes receipts with `actor_id` as sent.
- `agent_background` exists only as a state field (`T/lib.rs:202`, `:454`); no code parses `--agent-background`, but the manual topic "Quiet startup and discovery" tells agents to launch with it.

## The app's origin

- `T/ui_preferences.rs:14` `const ORIGIN: &str = "http://tauri.localhost"`; `tauri.conf.json` has `devUrl` `http://localhost:1420` and no `useHttpsScheme` (Tauri 2.10.2, Cargo.lock).
- WP-0357's `vvtile` scheme echoes `Access-Control-Allow-Origin: http://tauri.localhost` only for that Origin (VV-0357-TD-007), and tiles fetched by the main webview loaded in the hidden proofs (wp_runs/WP-0357 P03, P04), so a fetch from the app sends that Origin. A Worker's origin is its page's.

## Callers

- WebView: only `product/desktop/src/lib/freezeDetector.worker.ts:170-195` posts to `http://127.0.0.1:<port>/agent/freeze_event` with `Content-Type: application/json` (a CORS preflight), 3 s timeout, no retry; `worker_alive` every 30 s (`:38`, `:128-159`) then `heartbeat_source_acknowledged`; `freeze_detected`/`freeze_recovered` on 250 ms stalls (`:87-118`). The port comes from `invoke("agent_bridge_port")` (`freezeDetector.ts:155`). Hidden runs of WP-0356 and WP-0357 recorded worker_alive rows (e.g. 33 in `wp_runs/WP-0357/raw/diagnostics_trace.jsonl`).
- `governance/scripts/vv_freeze.ps1:14-16` reads only `%APPDATA%\com.voxvulgi.voxvulgi`; `:52-58` POSTs `freeze_dump` (Invoke-RestMethod, Host `127.0.0.1:<port>`, no Origin). `vvfreeze.cmd` runs it with Windows PowerShell.
- `governance/scripts/vv_watch.ps1` (identical copy `T/../watcher/vv_watch.ps1`): `-AppDataDir`, `-OutputRoot`, `-TargetProcessId` parameters; GET `health` and `state` only (`:347`, `:358`). `vv_watch_supervisor.ps1:30` and `restore_verified_localization_assets.ps1:28` read the sidecar only; `test_vv_watch.ps1` writes fake sidecars.
- `offline-installer-runtime/scripts/test_offline_full_installer_runtime.ps1`: `Invoke-Bridge` (`:776-788`, `http://127.0.0.1:<port>`, NoProxy, Invoke-WebRequest); `/agent/command` with token (`:791-797`); GET health, state, capabilities (`:836-846`); tokenless POST `/agent/localization_offline_proof` (`:1003`) and GET (`:1014`), on a `--surreal-installed-profile-proof` profile. `GUIDE.md` does not mention the bridge.
- No tracked script calls `navigate`, `snapshot` or `dump` (search of `*.ps1 *.py *.cmd *.bat *.mjs *.js *.cjs *.ts *.tsx *.psm1 *.sh`, tracked and untracked, not ignored). Git-ignored proof scripts of WP-0357 (`wp_runs/WP-0357/scripts/*.py`) call them without a token; they are history.
- Nothing relies on the wildcard header except the worker, which only needs its own origin echoed.

## Documents that show token-free calls

- `CLAUDE.md` and `AGENTS.md` (byte-identical today): endpoint rows `:150-152`, curl example `:173-177`, freeze_event row lists three names.
- `build_rules.md:21-23` route list; `PROJECT_CODEX.md:99` `navigate` example without token; `PRODUCT_SPEC.md:607` (descriptive); `agentManual.json` endpoints `navigate` `:2826`, `snapshot` `:2831`, `dump` `:2836`, topics "Quiet startup and discovery", "Navigation and visual inspection", "Interaction and availability". Historical WP files (WP-0171 ... WP-0290) are not live authority.

## Tests that pin the code

- Node tests reading Rust as text: `tests/dependencyInstallContract.test.ts:322-331` (`std::thread::spawn(move || { handle_agent_request` in `spawn_agent_bridge`); `tests/agentUiAuditContract.test.ts:56-75`; `tests/agentManual.test.ts:113-127` (`command_mutation_gate ... return refusal; } if manual::serves(`); `tests/wp0313StartupObservabilityContract.test.ts:64-80`; `tests/freezeContainmentContract.test.ts:793`; `tests/retryStopRules.test.ts`, `tests/selectedDownloadStart.test.ts` (bridge lists).
- Rust: `T/surreal_desktop_bridge.rs:860-1086` (route table, capabilities, token refusals, freeze bodies including the exact unknown-event body at `:1025-1026`, headless-only routes); `T/lib.rs:5466` `agent_ui_request_validation_allows_live_audit_but_gates_live_actions`, `:5540` `agent_bridge_cleanup_only_owns_its_exact_pid_marker`; `T/sourcebook_tiles.rs:793-795` calls `agent_handle_navigate` directly without a token; `T/surreal_desktop_mode.rs:2706`, `:2789` wp0354 startup-order tests.
- The desktop test executable must be run as a copy with a Common-Controls v6 manifest (0xC0000139 under plain `cargo test`), as `wp_runs/WP-0357/mt01/run_tests.ps1`.

## Ordering with other packets

- WP-0355 last touched `T/lib.rs` in commit 875860e (committed); its row is still IN_PROGRESS for operator tests. MT-01 checks for foreign uncommitted edits in the three Rust files before it starts.

</topic>

<topic id="research" wp="WP-0358">

# Research

## Sources checked

- The plan's `bridge-hardening` topic, Appendices E, F, G, decisions F13, E6; `round_3/agent_tooling.md` (route table, callers, text to change, spike A1 on the worker's Origin); `round_2/agent_tooling.md` V8 and narrow-permission.
- The code and tests listed under current-state; WP-0357's contract, proof bundle and `wp_runs/WP-0356/hidden_app_setup.md` (hidden launch sequence, pinned SurrealDB copy, shutdown).
- External standards were not fetched: this task ran with no network by instruction (GLOBAL-RESEARCH-057). The status codes chosen (400 and 421 for Host, 408, 411, 413, 429 with Retry-After, 431, 503) and the CORS rules (one echoed origin, `Vary: Origin`, preflight for `application/json`) are UNVERIFIED citations of HTTP and Fetch semantics; nothing in the contract depends on them beyond the status a client sees, and every client in the repo treats any non-2xx as failure.

## Patterns found and chosen approach

- Loopback HTTP servers used by local tools defend against web pages and DNS rebinding by validating Host and Origin and by never answering `*` (UNVERIFIED as a field survey; the repo itself already applies the exact-origin echo to `vvtile`, VV-0357-TD-007).
- Reuse inside the repo: `constant_time_token_eq` (`T/lib.rs:929`), the route table flag `bridge_token`, the trace writer `append_diagnostics_trace_row_best_effort`, the WP-0357 CORS pattern, `sha2` and `uuid` already in `Cargo.toml`.
- Chosen: one transport guard module called from `handle_agent_request`, and route gates in `bridge_route`, so handlers stay unchanged and direct handler callers keep working (decision guard-placement).

## Rejected options

- Token on every POST except the freeze routes (plan loser of F13): it would break the offline installer's tokenless proof call.
- Token check inside each handler: breaks the IPC freeze button and the WP-0357 navigate test, and spreads the rule.
- A new module edit in `surreal_desktop_mode.rs` to export a richer dispatcher: avoids nothing and touches a startup-order-tested file.
- Defaulting a missing `event` to `freeze_detected`: lets any body write a warn row; the worker always sends `event`.
- Refusing the 17th connection on a new thread: a flood would spawn threads; the fixed 503 fits the socket buffer and is written from the accept thread.

## UNVERIFIED (settled by the named step)

- WebView2 Private Network Access: today the worker reaches `127.0.0.1` with only `*`; whether a future WebView2 adds a private-network preflight is unknown. Settled for this build by MT-03 P06 (worker_alive rows continue).
- The worker's exact Origin header value: strong repo evidence for `http://tauri.localhost` (current-state); settled by MT-03 P06 (no origin_refused row for `/agent/freeze_event`, worker_alive rows continue).

## Validation plan

MT-01 unit tests per refusal path with injected clocks, sinks and registries; the pinned node tests unchanged; MT-02 docs test; MT-03 governed core build and hidden proof P01 to P08 (contract).

</topic>

<topic id="red-team" wp="WP-0358">

# Red team

| Risk | Failure scenario | Minimum control |
|---|---|---|
| Freeze worker cut off | Removing `*` breaks the worker's preflight; worker_alive rows stop; freeze diagnosis looks clean while blind | MT-01: echo the app origin on OPTIONS and POST with methods, headers and max-age as today (unit test); MT-03 P06: worker_alive at most 35 s apart for 5 minutes, no origin_refused row for freeze_event |
| Wrong app origin | The worker sends something other than `http://tauri.localhost` (for example an https scheme after a Tauri change) | MT-01: origin list in one constant with its source; MT-03 P06 fails visibly; dev origin only with debug assertions |
| Freeze evidence dropped | 2 events a second drops a freeze_detected/recovered pair that coincides with worker_alive and its acknowledgement, or a choppy stall series | MT-01: shape errors do not consume the window; dropped events counted in the coalesced refusal row (`suppressed`); open decision 2 |
| Trace flood | A flood of refused requests writes one row each and fills the trace queue | MT-01: at most one row per (code, path) per second and 10 per second overall, with a suppressed count; unit test with 50 refusals |
| Memory exhaustion | A Content-Length of gigabytes allocates a buffer on a route without a cap (`T/lib.rs:351`) | MT-01: cap decided from Content-Length before any read or allocation; unit test at limit and limit+1 |
| Slow-client lockout | 16 clients trickle bytes and hold every permit; agents and the worker are refused | MT-01: 10 s deadline from accept releases the permit; unit test with a trickling reader; MT-03 P02 health served again after the idle 16 close |
| Thread flood | Each refused connection spawns a thread | MT-01: the 17th is answered from the accept thread with a fixed 503, no spawn |
| Reset instead of refusal | Closing with unread request bytes resets the socket and the client never sees 413 or 503 | MT-01: write-side shutdown and bounded drain (1 s, 1 MiB) before close; the 17th reads only what is buffered; MT-03 accepts 503 or a closed connection for the 17th and checks its trace row |
| Header bomb | Endless or huge header lines exhaust memory | MT-01: 16 KiB and 100 lines, 431; unit test |
| DNS rebinding | A web page rebinds a name to 127.0.0.1 and calls the bridge | MT-01: Host must be the loopback name and port, 421 otherwise; MT-03 P02 replays `Host: evil.example:<port>` |
| Cross-site request | A web page in a browser or in the sign-in window posts to the bridge | MT-01: foreign Origin 403 on every method, OPTIONS included; token routes also need the token; MT-03 P02 |
| Token leak | The token reaches the WebView, a receipt, a trace row, a response or the proof bundle | MT-01: handlers forward named fields only (source test), request_hash strips token and seat key, rows never carry body; MT-03 searches the bundle for the token (zero hits) |
| Timing leak | The command route's plain `!=` compare leaks token prefix timing | MT-01: constant-time compare on every token route; source test |
| Agent flows broken | Agents following the old curl example now get 403 | MT-02: every live document and the manual show the token; plain refusal text names `bridge_token`; MT-02 docs test forbids token-free examples |
| Installer proof broken | The guard or a token gate refuses the installer's tokenless localization proof call | MT-01: no gate on that route (unit test); MT-03 P04 replays the call shape on both headless profile kinds; operator stop runs the next installer acceptance |
| vvfreeze broken or limited | 429 on a second vvfreeze confuses the operator, or vvfreeze cannot reach the hidden app | Plain 429 text with retry time; IPC button unlimited (A13); MT-03 P05 runs both tools against the hidden app |
| vvwatch writes into operator app data | Its default output root is under %APPDATA% | MT-03 passes `-OutputRoot` inside the bundle; P07 app-data listing before and after |
| Seat check wrong when packet 10 adds seats | A seat reaches commands outside its list, or acts as another actor | MT-01: verifier, actor rule and empty allow-list tested with an injected one-seat registry now; packet 10 only adds creation and names |
| Seat key stored | A seat key lands in a receipt or row | MT-01: request_hash strips `seat_key`; receipts store actor only; unit test |
| Pinned tests break | Refactoring `spawn_agent_bridge`, `bridge_command` or the freeze handler breaks node source tests | MT-01: keep interface.pinned_source_shapes; run the listed node tests |
| Startup order changes | The guard starts work before database readiness | MT-01: `surreal_desktop_mode.rs` not edited; the bridge still starts at `:2292`; wp0354 tests rerun |
| Concurrent edits | WP-0355 or another agent edits `lib.rs` or the bridge file at the same time | MT-01 precondition: stop if foreign uncommitted edits exist in the three Rust files |
| Docs drift | CLAUDE.md and AGENTS.md diverge, or rule text differs between files | MT-02: one verbatim rule_text; docs test compares bytes and lines |
| Lost WP-0357 work | A microtask reverts the uncommitted WP-0357 lines | Decision no-commits; MT-03 P08 checks the `sourcebook` page line |
| Proof touches operator data | A hidden run writes to app data or a tool targets the live app | MT-03: profile on D: under a stamp folder, `VOXVULGI_AGENT_HEADLESS_BASE_DIR`, own PIDs only, app-data listing before and after (P07) |
| Version drift | The proof build writes a version | MT-03: `-ExpectedVersion 0.2.1`, hashes before and after |
| Compile collisions | Another agent's cargo runs at the same time | MT-01 and MT-03: foreign cargo, rustc and link check and wait; `-j 4`; warm cache |
| Honest limit misread | Someone believes seats or Origin checks stop a local program | Rule text states the limit in every document and the manual |

</topic>

<topic id="open-decisions" wp="WP-0358">

# Open decisions (lead)

1. **WP-0357 item handed to WP-0358.** Decision `D-2026-12-03-wp0357-open-items` says "the native snapshot path waits for tiles in WP-0358" (WP-0357 refinement open decision 9: on the visible installed app, `/agent/snapshot` without `scroll_top` captures natively, `T/lib.rs:782-789`, before the gallery's tiles settle). It is snapshot fidelity, not bridge security, and is outside the plan's bridge-hardening topic, so this contract does not carry it. Default: carried forward unassigned and named in the task-board row; the lead assigns it (WP-0359 or later) or adds it to MT-01 here.
2. **freeze_event 2 a second.** The worker can post more during choppy stalls (250 ms threshold, 100 ms ping) and posts two events within milliseconds every 30 s. The contract keeps the plan's value, never lets shape errors consume it, and counts drops. Default: keep 2 a second; alternative: exempt `freeze_detected` and `freeze_recovered` from the window.

Settled in the contract from code, listed for the lead to confirm: guard placement, app origin, transport extras (header cap, deadline, Transfer-Encoding), freeze gate semantics, refusal-row coalescing, seat-key format, `actor_verified` in receipts, no frontend change, proof tool method, installer proof method, docs scope (including removal of the `--agent-background` sentence).

</topic>
