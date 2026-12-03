# VoxVulgi - Project Codex (How to Operate This Repo)

Date: 2026-02-19  
This repo has three separate top-level sibling worktrees: product code in `product/`, repo governance in `governance/`, and offline-installer work in `offline-installer-runtime/`.

## Critical release entrypoint

Before full-offline installer work, follow the single canonical guide: [`offline-installer-runtime/GUIDE.md`](offline-installer-runtime/GUIDE.md). Do not create a second guide or treat an unproved ISO as deliverable.

## 1) Repo layout (canonical)

- `product/` - the actual app code (UI + job engine + workers).
- `governance/` - specs + how we work: templates, scripts, and workflow artifacts (task board, roadmap, work packets).
- `offline-installer-runtime/` - the full-offline installer worktree and the only full-offline installer guide, wrapper, scripts, contracts, packaging state, and packaging outputs.
- `product/`, `governance/`, and `offline-installer-runtime/` are peer folders under the repository root. None is nested inside another, and offline-installer work does not use `product/` or `governance/` as its worktree.

## 2) Workflow (simple and strict)

Single source of truth for work status:

- `governance/workflow/TASK_BOARD.md`

How work happens:

1. Create/choose a Work Packet in `governance/workflow/work_packets/` (use the template).
2. Add/update the WP row in `governance/workflow/TASK_BOARD.md`.
3. Implement only what the WP says is in scope.
4. Update the WP and Task Board to reflect outcome and next steps.

Rules:

- Keep WPs small and shippable.
- Don't mix unrelated work in one WP.
- If scope changes, update the WP first, then code.
- `DONE` requires a proof bundle and verification that meets `governance/workflow/PROOF_STANDARD.md`.
- Builds and UI-impacting changes must follow `build_rules.md`.
- Do not vibecode medium- or high-difficulty technical implementations.
- For medium- or high-difficulty technical work, research the current code path and relevant primary sources first, then translate that into governed implementation scope before coding.

## 3) Where decisions live

- Product decisions and requirements: `governance/spec/PRODUCT_SPEC.md`
- Technical architecture decisions: `governance/spec/TECHNICAL_DESIGN.md`
- Desktop release build history and included WPs: `governance/release/BUILD_CHANGELOG.md`
- Delivery phases and milestones: `governance/workflow/ROADMAP.md`
- Build verification and UI construction rules: `build_rules.md`
- AI agent behavior + safety rules: `MODEL_BEHAVIOR.md`
- Agent bridge HTTP API, visual debugger, freeze-report tooling (WP-0221): `AGENTS.md` (mirrored in `CLAUDE.md`)

## 4) Two engines approach (recommended)

- **Product engine** (in `product/`): the actual app (UI + job engine).
- **Governance engine** (in `governance/`): keeps work traceable and safe.

## 5) Next step

Pick the first real implementation WP from `governance/workflow/ROADMAP.md` and activate it:

- create the WP file
- add it to `governance/workflow/TASK_BOARD.md`

## 6) Data safety (library + subscriptions)

- Any work involving user libraries/subscriptions or third-party migration sources must be **backup-first** and **non-destructive by default**.
- Do not delete/overwrite user lists/subscriptions unless explicitly requested and called out in the Work Packet.

## 7) Desktop build traceability

- Follow `build_rules.md` for headless visual/app-boundary verification and the no-new-cards UI rule.
- Follow `build_rules.md` for offline payload handling: reuse a verified payload for routine builds when dependency inputs did not change, and reserve slow payload refreshes for explicit release/full-refresh cases or changed/missing/stale payload inputs.
- Every desktop target build must require the caller to state the expected version and write a build log under `product/desktop/build_target/logs`; see [VV-CODEX-VERSION-001], [VV-CODEX-VERSION-002], [VV-CODEX-VERSION-003] in `AGENTS.md`/`CLAUDE.md` for the version/changelog-retention policy.
- Managed desktop build-output folders and filenames we control should avoid spaces; prefer `snake_case` such as `build_target` and `old_versions` (see "Desktop Build Output Policy" in `AGENTS.md`).

## 8) Installer mode policy (Windows)

- Desktop Windows packaging uses a two-tier distribution strategy:
  1. **Core App Installer (NSIS)**: Produces the per-machine application binary, uninstaller, shortcuts, and maintenance mode selector.
  2. **Single-unit Full Offline ISO (Inno Setup 7+)**: Produces one UDF ISO with root `Install_VoxVulgi.exe` and five non-solid `.7z` payload archives under the ISO's `payload/` folder, verified and extracted natively by Inno. The user launches only the root executable; no manual archive extraction, terminal, Python/pip, or network step is allowed (`offline-installer-runtime/scripts/build_offline_full_installer.ps1`).
- The full-offline ISO is also the public updater: every public install AND update artifact carries the complete dependency payload (all models, portable Python, wheels, caches, tools), and an update must never require network downloads for the default path. Running it over an existing install performs `Update` semantics — settings and database preserved, dependency payload trees refreshed; only the explicit full actions remove user data.
- See [VV-CODEX-INSTALL-001], [VV-CODEX-INSTALL-002], [VV-CODEX-INSTALL-003], [VV-CODEX-INSTALL-004] in `AGENTS.md`/`CLAUDE.md` for the full-offline installer definition, workflow authority, and version/changelog handling.
- Use and preserve these maintenance labels in installer UX/copy (see "Installer Maintenance Mode Policy" in `AGENTS.md`/`CLAUDE.md` for the keep-vs-full distinction and app-data retention rule):
  - `Update`
  - `Reinstall (keep preferences and options)`
  - `Full reinstall`
  - `Uninstall (keep preferences and options)`
  - `Full uninstall`
- Canonical source of truth:
  - `governance/spec/PRODUCT_SPEC.md` (sections 8.1.8 and 8.1.9)
  - `governance/spec/TECHNICAL_DESIGN.md` (section 2.1)

## 9) Operator and agent diagnostics (WP-0221)

The app exposes a localhost-only agent bridge and a freeze-detector pipeline so that an agent can inspect runtime state and freeze evidence without operator relay. Canonical details, endpoints, trace/report paths, and the terminal trigger (`vvfreeze.cmd`) live in `AGENTS.md` / `CLAUDE.md` under "Headless Agent Bridge" and "Freeze Report (WP-0221)"; read those before claiming a diagnostic capability is missing.

Do not invent parallel diagnostic surfaces; extend the existing freeze-detector pipeline and add new event names to the existing trace so agents and the Diagnostics page keep working without re-discovery.

## Built-in agent manual

- [VV-CODEX-MANUAL-001] Discover the live PID-validated bridge and read `/agent/capabilities` and `/agent/manual` before claiming tools are missing. Options → User manual renders the same product-owned catalog. Use `/agent/navigate` with `{"bridge_token":"<sidecar-token>","page":"options","section_id":"options-manual"}` to open it quietly.
- [VV-CODEX-MANUAL-002] Prefer documented bridge frontend/backend commands and saved visual snapshots. Never substitute Computer Use without explicit operator authorization. Mutations and accepted receipts require canonical outcome verification; downloads stopped by this task must have verified replacement/recovery lineage.
- Bridge rules (WP-0358; design `governance/spec/TECHNICAL_DESIGN.md` VV-0358-TD-001 onward):
  - [VV-BRIDGE-001] POST /agent/navigate, /agent/snapshot, /agent/dump, /agent/ui_audit, /agent/ui_action and /agent/command need the bridge token as "bridge_token" in the JSON body on every profile; /agent/command also takes a seat key (VV-BRIDGE-004). GET routes, /agent/freeze_event and /agent/freeze_dump need none. The headless-only proof routes keep their own rules: /agent/localization_offline_proof and /agent/subscription_status take no token; POST /agent/provider_verify takes the token.
  - [VV-BRIDGE-002] The bridge answers only when Host is 127.0.0.1:<port> or localhost:<port> and Origin is absent or the app's own (http://tauri.localhost). It sends no wildcard cross-origin header; it echoes only the app's own origin. Limits: body 16 KiB (128 KiB on /agent/command), headers 16 KiB, 16 connections at once, 10 s to send a request, /agent/freeze_dump once per 10 s, /agent/freeze_event with the names freeze_detected, freeze_recovered, worker_alive and heartbeat_source_acknowledged: worker_alive and heartbeat_source_acknowledged at most 2 a second, freeze_detected and freeze_recovered exempt, at most 20 freeze_event requests a second overall. A refusal is JSON {"error","code"} and writes an agent_bridge_refused row to the diagnostics trace, without the token or the request body.
  - [VV-BRIDGE-003] On the operator's normal app, navigate, ui_action and a snapshot with scroll_top change what the operator sees: use them only when the operator asked for a live look in this session; otherwise use an isolated --agent-headless profile.
  - [VV-BRIDGE-004] A seat key (vvseat1.<seat>.<64 hex>, in <app data>/agent_seats/<seat>.json) works only on /agent/command and reaches only the commands in seat_commands of /agent/capabilities (none until WP-0366 creates seats) and the GET routes; VoxVulgi keeps only a hash of it. Sourcing agents use their seat and never read agent_bridge.json.
  - [VV-BRIDGE-005] A seat's actor is the seat name; a request whose actor_id differs is refused. With the full token, actor_id is self-declared and receipts record it with actor_verified false.
  - Honest limit: any program running as the same Windows user can read agent_bridge.json and its token. The token, the Host and Origin checks and seats stop web pages, mistakes and injected instructions, not a local program that goes looking for the file.
