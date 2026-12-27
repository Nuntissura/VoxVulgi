---
file_id: wp-0369-sourcebook-new-tab-refinement
file_kind: refinement
updated_at: 2026-12-27
status: cancelled
---

<topic id="summer-first">

<a id="summer-first"></a>

## 2026-12-27 decision

Operator abandoned WP-0369 on 2026-12-27. The proposed New tab, research notifications and Pause all are cancelled. Existing fetch controls and WP-0377 are unchanged. Earlier draft retained for history only.

## 2026-12-26 amendment

Show open locale and event gaps, blocked sources and the next action in New using the existing pause and Waiting records. Keep WP-0377 independent.

Current scope takes precedence over earlier scheduling and duplicated tool ownership. VV-0373-POLICY-007 retires robots work throughout older drafts. Keep all other proof and consent gates.

**Failure check**  Pause with open branches, resume and reconcile the same pending rows. A blocked site cannot report completion.

</topic>

<topic id="scope" wp="WP-0369" status="draft_ahead" summary="What the packet does and why">

# Scope

Packet 13 of Sourcebook (plan delivery row 13: "New tab, notification, Pause all | No navigate by a seat; foreground unchanged | 12"). Contract: `WP-0369_SOURCEBOOK_NEW_TAB_v1.json`. Written ahead on 2026-12-12 at 9687f5c on the operator's request; reviewed independently twice (review-1 and its recheck, review-2) but not lead-confirmed.

For a reader with no context:

- After packet 12, VoxVulgi reads one public site by itself in the background. The operator should not have to watch it. This packet gives the operator one place to glance at (the **New** tab) and a **Windows notification** only when something actually needs them.
- The New tab says, in three sentences, what was read and found since the last look, what waits, and what comes next; then up to five Waiting lines, new pictures per event, the next seven days of events, a trust line (how many reachable sources were read to a clean end, how many are out of reach), and "VoxVulgi was closed from ... to ...; nothing was read" for overnight gaps.
- **How thorough** (Quick, Normal, Everything) and a pause button for Sourcebook reading (its label is open decision 3: default 'Pause reading', plan word 'Pause all') live there too.
- The notification fires only when the Waiting set gains a new kind, at most once an hour, never brings the window forward, never fires in a hidden run.
- Sourcebook still opens on Calendar; New is the first tab in the row.

</topic>

<topic id="current-state" wp="WP-0369" summary="Code facts read at 9687f5c (re-verify at start)">

# Current state at 9687f5c

- Tabs: `SourcebookPage.tsx:50` `"calendar"|"gallery"|"subjects"|"brought_in"`, opens on Calendar (:60), buttons with `data-agent-action-id` and effect class `read_only` (:81-90). Ids in `SB_IDS` (`galleryModel.ts`), one block per packet.
- No notification code. `src-tauri/Cargo.toml` has only `tauri-plugin-dialog` and `tauri-plugin-opener`; `package.json` likewise; capability `default.json` has `core:default`, `dialog:default`, `opener:default`, `opener:allow-open-path`. Tauri 2.10.2; rustc 1.91.1. Local cargo cache holds `tauri-plugin-notification-2.3.3` (rust-version 1.77.2; no focus or show calls on windows in `desktop.rs`) and `notify-rust-4.17.0`.
- Window: `tauri.conf.json` `visible:false, focus:false`; shown and focused at startup only when not hidden (`surreal_desktop_mode.rs:2366-2371`); `state.agent_headless` (:2243). No foreground-window probe exists in any script.
- No durable app session record: the trace rotates (32 MiB, 5 files, 24 h; `lib.rs:2277-2280`), `runtime_sample` only in visible runs, `agent_bridge.json` deleted on exit.
- Pause controls elsewhere: Jobs "Pause all" (`JobsPage.tsx:2503-2509`, `jobs_queue_control_set`, `meta:jobs_queue_paused`); recurring pause (`meta:jobs_recurring_paused`); automatic checking is only the file `config/subscription_auto_sync.txt` (default on) with no writer in the app.
- Status slots `tasks`, `waiting_for_operator`, `handed_in` are null (`voxvulgi_walks/src/agent.rs:259`).
- Seats reach only `/agent/command`; navigate, snapshot, dump, ui_audit and ui_action need `bridge_token` (`agent_bridge_guard.rs:766-773`).
- Manual: Sourcebook topics 34-43 (1-based); "For agents: words, quick start" before "Safety copy and Facial folder" (pinned by `wp0366Manual.test.ts`); the tail pinned exactly by `wp0367Manual.test.ts`; "Safety copy" last asserted by six contract tests.

</topic>

<topic id="research" wp="WP-0369" summary="Research basis">

# Research basis (checked 2026-12-12)

- `tauri-plugin-notification` (crates.io, npm): 2.8.1 latest (2026-11-10); plugins workspace pins Tauri 2.13 and Rust 1.94. Windows backend `notify-rust`. Default permission set and per-command permissions (v2.tauri.app/plugin/notification). Windows notifications "only work for installed apps"; the plugin sets the AUMID to the app identifier unless running from `target\debug|release` (plugins-workspace `notification/src/desktop.rs`).
- Microsoft: a desktop app's toast needs an AppUserModelID registered by a Start-menu shortcut (learn.microsoft.com, enable-desktop-toast-with-appusermodelid); mismatched AUMIDs drop toasts silently.
- Plugin changelog: click delivered to `onAction` since 2.6.0 while the toast is on screen; the plugin never raises the window; `isPermissionGranted` was wrong on Windows before 2.5.0 (JavaScript side; unused here).
- Patterns: notify on state change, rate-limited, never on routine progress (plan Appendix A; workflow.md).

Selected: Rust-side notification from the cached plugin version that builds offline; suppression in hidden and Safe Mode runs; persisted rate limit; an alive record in `sb_meta` for gaps written by an unconditional heartbeat; the pause (label per open decision 3) as one meta row read by the clock.

Rejected: a JavaScript plugin (needs package.json and capability changes); deriving gaps from the rotating trace; reusing the Jobs queue pause (would stop the operator's downloads).

</topic>

<topic id="scope-edges" wp="WP-0369" summary="Scope edges">

# Scope edges

In: New tab, Waiting set, alive record, notification, the pause and resume buttons (label per open decision 3), How thorough, status slot `waiting_for_operator`, manual topic "The New tab".

Out: "I found one you missed" (packet 14); "N questions wait for an agent" and the `tasks` slot (packet 15); a writer for the automatic-checking switch; event reminders.

</topic>

<topic id="red-team" wp="WP-0369" summary="Red team">

# Red team

| Risk or failure | Minimum control |
|---|---|
| A toast steals focus or raises the window while the operator types elsewhere | no set_focus or show on send or click (A09, open decision 4); foreground probe (A10); operator smoke on the installed build (A20) |
| Notification spam | only new kinds, one per rolling hour, persisted across restarts (A09) |
| Toasts during hidden agent proofs | suppressed_hidden rows; sender never called (A09) |
| Plugin pulls dependencies not in the offline cache | offline build check before anything (S13-2, A14); operator decides any fetch |
| "Pause all" read as pausing downloads | label and manual (open decision 3); queue and subscription flags unchanged (A08) |
| Resume turns on sources the operator had paused one by one | per-source states untouched by the pause (A08) |
| An agent resumes reading through the bridge or ui_action | Resume window-only; its control has no agent id on installed profiles (A22) |
| Closed-line false gaps after sleep or crash | gaps from alive times; threshold 30 minutes; crash shown as a gap (honest) |
| Agent activity moves the operator's view | pill only; dump before and after (A13) |
| Manual tests break on a new topic | amended in the same microtask (A16) |

</topic>

<topic id="spec-plan" wp="WP-0369" summary="Spec rules to write at start">

# Spec plan

VV-0369-POLICY: New tab content and wording; Waiting kinds and sentences; notification rule; the pause's scope and label; How thorough; closed line; the pill rule; seats never navigate. VV-0369-TD: alive record; Waiting computation; notification module, plugin version, suppression and trace rows; pause meta row read by the clock; status slot shape; manual topic position and the amended pins; amendment of VV-0362-POLICY-053's reading.

</topic>

<topic id="microtask-plan" wp="WP-0369" summary="Microtasks, order and gates">

# Microtask plan

| MT | Owns | Starts |
|---|---|---|
| MT-01 | Waiting set (three kinds added to packet 12's three), New-tab read, unconditional alive heartbeat, the pause and resume (label per open decision 3), thoroughness, status slot | after lead-confirm |
| MT-02 | notification module and plugin in src-tauri | after lead-confirm and open decision 1 |
| MT-03 | New tab, its '?' help, pill, manual topic and the amended pin tests | MT-01 command stubs |
| MT-04 | spec S0, foreground probe, seat refusal probes, core-only build, hidden proofs | S0 with lead-confirm; S1 after MT-01 to MT-03 |

</topic>

<topic id="review-1" wp="WP-0369" summary="Independent review 1 and how it was applied">

# Review 1 (2026-12-12)

WP-0369 FAIL (2 major, minors). Applied as `D-2026-12-12-wp0369-review-1`: Waiting kinds split between packet 12 (source_blocked, site_consent_needed, disk_low) and this packet (checking_off_due, queue_paused_due, safety_copy_behind); the alive heartbeat is unconditional after database ready so a paused queue never shows the app as closed; a headless-only Proof command for synthetic sessions; the smoke's toast trigger is the Jobs page pause; '?' help for New and the wp0365 help-id regex; Resume reading window-only on installed profiles.

</topic>

<topic id="review-2" wp="WP-0369" summary="Recheck of review 1 and how it was applied">

# Review 2 (recheck, 2026-12-12)

Recheck FAIL (1 major, minors), applied as `D-2026-12-12-wp0369-review-2`: the resume control has no agent id on installed profiles; the pause label stays open decision 3 everywhere; the headless-only Proof command `sourcebook.proof.session` named; the wp0365 help-id test in files; proof P19 added.

</topic>
