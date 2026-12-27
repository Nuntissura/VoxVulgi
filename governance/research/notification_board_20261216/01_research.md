---
file_id: notification-board-research
file_kind: research_report
updated_at: 2026-12-16
wp: WP-0377
author: research subagent (three web-research helpers under it); no product code changed
---

<topic id="how-to-read" wp="WP-0377" summary="What was read, how, and how far to trust it">

# How to read this note

- Repo facts were read in the working tree on 2026-12-16 (branch main, uncommitted work present). Paths are relative to the repo root. Line numbers are of that tree.
- Web facts were read on 2026-12-16 by three helpers through a fetch tool that passes pages through a small summarising model. Identifiers and numbers are as relayed. Re-open the URL before copying a constant into a spec. Refs `[n]` point to the list in topic `sources`.
- Four Tauri claims were checked a second time in the local cargo registry source (`tao-0.34.5`, `wry-0.54.2`, `tauri-2.10.2`, `tauri-plugin-notification-2.3.3`); those are marked **local source**.
- Nothing was built, run or launched. No request carried a name or an email.

</topic>

<topic id="exists-today" wp="WP-0377" summary="What VoxVulgi has today, with file and line">

# What exists in VoxVulgi today

## The center console
- `product/desktop/src/App.tsx:4337-4339`: `<section class="module-status-screen" aria-label="Module status display" data-testid="module-status-screen" data-window-drag-region="true">` holding one empty `<div id="voxvulgi-module-status" class="module-status-screen-glass" data-no-drag="true">`. It sits in the header between the two navigation groups (`App.tsx:4305-4386`).
- Skin: `product/desktop/src/App.css:2998-3020`. The glass is at least 112 px high; 140 px under 1250 px wide and 204 px under 600 px (`App.css:3023-3037`).
- One user: `product/desktop/src/components/archiver/SubscriptionStatusScreen.tsx:26-53` portals into `#voxvulgi-module-status`. It is mounted only by `product/desktop/src/pages/LibraryPage.tsx:5308` when the page is `video_ingest`. On every other page the glass is empty (the header has ten page buttons, `App.tsx:4308-4379`).
- It already follows the agent rules: buttons carry `data-agent-action-id` and `data-agent-effect-class`, a details toggle uses `aria-expanded` and `aria-controls`, messages use `role="status"` and `role="alert"`.

## Places that already tell the operator something (the future producers)
| Where | What it says | How it says it |
|---|---|---|
| `App.tsx:1049`, set at 27 places (`:1242` to `:2017`), shown at `:2037-2038` and `:2732-2733` | Localization results, queue resumed, voice setup, preset saved | One `notice` string in page state. `:2733` renders it in a `card` |
| `App.tsx:3853` and `src-tauri/src/lib.rs:77`, `:4086`, `startup_background.rs:179`, `:221` | Startup phases and startup errors | Tauri event `voxvulgi://startup-status` |
| `pages/JobsPage.tsx:2435`, `:2452`, `:2534-2551`, `:2695`, `:2998` | Queue notices, batch operations, track runtime, purge result, load errors | `role="status"` and `role="alert"` lines |
| `components/DownloadActivity.tsx`, `lib/failureStates.ts:50-70` | Download failures with "who acts": `you` or `app` | Failure explainer rows |
| `SubscriptionStatusScreen.tsx:41-42` | "N need your attention", "N retrying automatically" | The console itself |
| `components/archiver/SubscriptionWaitLine.tsx:40`, `SubscriptionIndexStatus.tsx:40-80` | Waits and index progress | `role="status"` |
| `features/sourcebook/FetchPausePanel.tsx:71`, `SafetyCopyPanel.tsx:405-468` | Fetch pause, safety copy behind or failing | `role="status"` |
| `features/agentSeats/AgentSeatsPanel.tsx:187-188` | Seat results and refusals | `role="status"`, `role="alert"` |
| `pages/DiagnosticsPage.tsx:2954`, `:3391`, `:4494` | Diagnostics results | `role="status"` |
| `src-tauri/src/lib.rs:3576` (`append_diagnostics_trace_row_best_effort`), `engine/src/diagnostics.rs:22-26` (`install_trace_sink`, `emit_trace_event`) | Every backend event | `diagnostics_trace.jsonl`; not shown unless Diagnostics is open |
| `src-tauri/src/lib.rs:1109`, `:3329` | Freeze detected and recovered | Trace rows and freeze reports |
| `components/InWindowQuestion.tsx:6-20` | A question that needs an answer | An in-window `alertdialog`; its comment: "A question inside the window; nothing pops up." |

Counts over `product/desktop/src`: 184 uses of `role="alert"`, `role="status"` or `aria-live` in 52 files; 92 `useState` hooks named for a notice, error, message or status in 29 files.

## What does not exist
- No toast library: `product/desktop/package.json` has React 19.1, `@tauri-apps/api`, the dialog and opener plugins, `html2canvas` 1.4.1.
- No tray icon and no Windows notification: no match for `notification` or `tray` in `product/desktop/src-tauri/src` beyond a preference-change event (`ui_preferences.rs:51`).
- No notice table yet: no `sb_notice`, no `PaceChange` consumer in `product/crates`, `product/engine` or `src-tauri/src`. WP-0373 MT-02, which writes the first notices, is `TODO` in its contract. So nothing has to be migrated today.
- No history: every message above is gone when its page state changes.

## Platform facts
- Tauri 2.10.2, tao 0.34.5, wry 0.54.2 (`product/desktop/src-tauri/Cargo.lock`); rustc 1.91.1.
- Main window config: `visible: false`, `focus: false`, `transparent: true`, `decorations: false` (`src-tauri/tauri.conf.json:14-24`). It is shown with `show()` then `set_focus()` only when the launch is not hidden (`surreal_desktop_mode.rs:2362-2371`); a hidden launch calls `hide_agent_headless_window` (`lib.rs:221`).
- A second window already exists: the sign-in window (`surreal_desktop_sign_in_window.rs:129-153`). It is built `visible(false).focused(false)`, then shown and focused only when not hidden. It is the house pattern for a second window.
- One capability file, for the label `main` only (`src-tauri/capabilities/default.json`).
- Agent events are sent to every window: `app.emit("agent-navigate", …)` and the snapshot events (`lib.rs:480-489`, `:572`, `:770`, `:879`).
- The agent bridge route list is fixed (`agent_bridge_guard.rs:62-66`); the seat list is `SEAT_ALLOWED_COMMANDS` (`agent_bridge_guard.rs:781`), pinned by tests. No query-string handling was found in the guard (grep for `query` and `split('?')`: no match). **Not verified** whether a GET with a query string is served.
- The command registry that `/agent/command` reaches for Sourcebook is `product/crates/voxvulgi_sourcebook_host/src/registry.rs:14-64`; engine commands are listed in `surreal_desktop_bridge.rs:28` and `:217-237`.
- `product/engine/Cargo.toml:8` depends on `voxvulgi_kernel`, so an engine module can use a port that lives in the kernel. The store port is `voxvulgi_kernel/src/store.rs:57-62`.
- Crate rules: `product/crates/voxvulgi_kernel/tests/workspace_rules.rs` (crate list, dependency contract, size limits); no `DELETE` or `REMOVE` statement in any Sourcebook crate (`product/crates/voxvulgi_sourcebook/tests/no_delete.rs`). There are 18 crates under `product/crates`.
- The UI audit sees any rendered element (`product/desktop/src/lib/agentUiAudit.ts:189-197`, `:301`), so a panel inside the main window is inspectable without new bridge work.

</topic>

<topic id="assets-found" wp="WP-0377" summary="The asset repository: what is there and the rules for a new asset">

# Existing assets

- The create-assets before-use bootstrap ran and passed: status `UPDATED`, origin revision `ef0922e872f055bc38b331001b1993d6c22603c9`, branch `codex/handpick`, local catalog `CURRENT`, source synchronization `NOT_VERIFIED`. No conflict. Nothing in the asset checkout was edited by hand.
- Portal Libraries discovery was not available (no `PORTAL_LIBRARY_SESSION` in this environment). The GitHub inventory was used, as the skill allows.
- Catalog `assets-index.yaml` 1.2.0 (2026-12-15), 88 entries. Searches for notification, inbox, activity feed, status board, toast, alert, event log, message center: **no asset owns notices**. The whole list of 88 purposes was also read; none fits.
- Near matches, read and set aside:
  - `Kumihimo` (window and frame mechanics, popouts): Rust with egui and a WASM adapter. Not a fit for a Tauri and React pop-up.
  - `hsk-studio-observe`: "bounded correlation/progress/outcome adapter, not a recorder or authority". It forwards bytes to a diagnostic owner; it keeps no notices.
  - `taskboard`: a Rust library plus a React 19 component (`taskboard/package.json`, `web/Taskboard.tsx`) where the host owns persistence and passes a typed `request` function. This is the precedent for an asset with a Rust core and a browser part.
  - `host_pacing_gate` (`assets/host-pacing-gate`): the first producer's asset. Its pattern: std only, a host-owned store trait, an injectable clock with a fake, a `check_host_store` helper for the consumer's own store test.
- VoxVulgi consumes assets by git revision: `product/crates/voxvulgi_gates/Cargo.toml:16-17`, `product/crates/voxvulgi_journal/Cargo.toml:14`.

## Rules for a new asset (from the skill and `repo-governance/asset-catalog-policy.yaml`)
- Create one only after the candidates cannot own the capability; record the reason in the catalog entry (ASSET-SCOPE-009, ASSETS-CATALOG-004).
- One folder in the one repository, on the shared branch; no own repository, no permanent branch (ASSET-SCOPE-003). Recent assets live under `assets/<name>`.
- The host provides the GUI. Reusable logic lives in the asset core. A GUI that the asset needs goes in a separate package that depends on the core; the core carries no GUI dependency (ASSET-CORE-006 to -008).
- Build and test the capability in the asset first, then move the host's pin. No host copy of asset logic (ASSET-CORE-001, -002).
- Governance for a small asset is optional; documentation and tests in proportion (ASSET-GOV-002, -004).
- Update `assets-index.yaml`, run `refresh` and `check`, publish through the sync helper with a plan after the asset's tests pass, then fetch and reread the published revision (ASSET-INDEX-001, ASSET-SYNC-003 to -005).

</topic>

<topic id="sources" wp="WP-0377" summary="URLs read">

# Sources checked

**Editors and operating systems**
1. VS Code source, `raw.githubusercontent.com/microsoft/vscode/main/src/vs/`: `platform/notification/common/notification.ts`, `workbench/common/notifications.ts`, `workbench/browser/parts/notifications/notificationsToasts.ts`, `notificationsStatus.ts`, `notificationsAlerts.ts`, `notificationsCommands.ts`
2. https://code.visualstudio.com/api/ux-guidelines/notifications
3. https://plugins.jetbrains.com/docs/intellij/notification-balloons.html ; `JetBrains/intellij-community` `NotificationDisplayType.java`, `Notification.java`, `ApplicationNotificationsModel.kt`
4. https://docs.github.com/en/rest/activity/notifications ; GitHub "About notifications" and "Managing notifications from your inbox"
5. https://linear.app/docs/inbox ; https://linear.app/docs/notifications
6. Microsoft Learn, app notifications: `app-notifications-ux-guidance`, `manage-app-notifications`, `app-notifications-progress-bar`, `app-notifications-content`; `toastnotification.suppresspopup`
7. Apple HIG: `managing-notifications`, `notifications`; `UNMutableNotificationContent.threadIdentifier`
8. https://prometheus.io/docs/alerting/latest/alertmanager/ and `/configuration/`
9. https://docs.pagerduty.com/developer/send-alert-event
10. https://docs.sentry.io/concepts/data-management/event-grouping/

**Tauri**
11. https://v2.tauri.app/reference/config/ ; docs.rs `WebviewWindowBuilder` (tauri 2.13.1)
12. tauri changelog (`crates/tauri/CHANGELOG.md`), PR 13564; tao PRs 1120, 1342, 1358
13. tauri issues 7519, 11566, 12055, 13270, 14515, 15841, 16341, 16618, 5170; tao issue 1297
14. https://v2.tauri.app/develop/calling-frontend/ ; https://v2.tauri.app/reference/acl/capability/ ; https://v2.tauri.app/security/capabilities/
15. plugins-workspace `plugins/notification/CHANGELOG.md`; tag `notification-v2.3.3`; https://v2.tauri.app/plugin/notification/
16. https://learn.microsoft.com/en-us/windows/win32/shell/enable-desktop-toast-with-appusermodelid
17. Field reports: `Davidb3l/pingmybell` PR 6; `libnyanpasu/clash-nyanpasu` PR 5685
18. **Local source**: cargo registry `tao-0.34.5/src/platform_impl/windows/window_state.rs` (lines 111, 120, 296-297, 315-334), `wry-0.54.2/src/webview2/mod.rs` (lines 543-544, 1243-1244), `tauri-2.10.2/src/webview/webview_window.rs` (lines 607-761), `tauri-plugin-notification-2.3.3/Cargo.toml` and `src/desktop.rs`

**React libraries and inbox products**
19. sonner: repo `package.json`, `src/state.ts`, `src/index.tsx`; docs; issues 306, 729, 801
20. react-hot-toast: `src/core/store.ts`, `src/core/toast.ts`; issues 31, 272
21. notistack: `src/types.ts`, `CHANGELOG.md`; issue 580
22. Radix: `packages/react/toast/src/toast.tsx`; Toast and Popover docs; primitives issue 3634
23. Novu: `docs.novu.co` JavaScript SDK, tabs, digest, self-hosting; `packages/js/src/ws/socket.ts`; issue 10817
24. Knock: message statuses, React feed, feed API, data retention
25. https://www.magicbell.com/docs/primitive/notification

**Accessibility and the web platform**
26. https://www.w3.org/WAI/WCAG22/Understanding/status-messages.html
27. https://www.w3.org/TR/wai-aria-1.2/#status ; MDN `log` role; MDN "ARIA live regions"
28. https://www.w3.org/WAI/ARIA/apg/patterns/alert/ ; `/patterns/disclosure/`
29. https://html.spec.whatwg.org/multipage/popover.html ; `/interactive-elements.html` ; MDN Popover API
30. https://adrianroselli.com/2020/01/defining-toast-messages.html

**Fatigue and lost notices**
31. VS Code issues 46676, 144324 (mute requests), 51013, 63796, 90452 (hidden toasts); release notes v1.69
32. https://slack.engineering/how-slack-rebuilt-notifications/

**Could not reach or not verified**
- npmjs.com package pages (403); versions came from `registry.npmjs.org`.
- JetBrains "What's New" page: the claim that the tool window replaced the Event Log in 2022.1 is from memory.
- Windows per-app Notification Center cap of 20: from memory.
- Whether a Windows toast takes focus: no source found.
- GitHub grouping by repository and Linear grouping per issue: the docs only say "grouped".
- MagicBell full schema; Novu's 6-month in-app retention (community thread only); Slack retention not looked at.
- `noRedirectionBitmap` on Tauri 2.10: not verified. `TAO` issue 1297 fix release: not verified.
- Memory cost of one extra WebView2 window: no clean number; issue 16618 measured 72.6 MB for a whole one-window app.
- Whether `html2canvas` 1.4.1 draws an element shown through the Popover API: not tested.
- How a React package inside the asset repository reaches VoxVulgi's offline build: not looked at beyond the `taskboard` layout.

</topic>

<topic id="patterns" wp="WP-0377" summary="What the field does">

# Patterns found

## The notice record
The same fields come back everywhere:
- **Level**: three or four steps. VS Code Info, Warning, Error [1]; PagerDuty critical, error, warning, info [9].
- **How loudly to interrupt, apart from level**: VS Code `NotificationPriority` DEFAULT, OPTIONAL, SILENT, URGENT [1]; Apple passive, active, time sensitive, critical [7]; Windows `scenario` [6].
- **Producer**: id plus label, used for "who said this" and for mute per producer (VS Code `source`, JetBrains group id) [1][3].
- **Dedupe key**: an explicit id; a repeat replaces or updates the open notice. VS Code closes the equal older one and puts the new one on top [1]; Windows replaces on equal Tag and Group [6]; PagerDuty `dedup_key` applies repeats to the open alert and a resolve closes it [9]; Sentry fingerprint [10]; sonner and react-hot-toast merge on equal `id` [19][20].
- **Group key, different from the dedupe key**: Windows Group, Apple `threadIdentifier`, Alertmanager `group_by` [6][7][8].
- **States kept apart**: seen (it was listed in front of the user; clears the badge), read (opened), archived or done (out of the default list). Knock and Novu keep a time and a count for each [23][24]. GitHub: unread, done, saved [4].
- **Expiry and retention**: toasts 4 to 15 s [1][19][20]; Windows keeps a notice 3 days at most [6]; GitHub 3 months unless saved [4]; Linear caps open notices at 2,000 [5]; Knock keeps feed items indefinitely [24].
- **Actions**: one or two buttons, plus "do not show again" and "remind me later" (VS Code, JetBrains) [1][3].

## Rate and noise
- VS Code shows at most 3 toasts, and at most 3 new ones per 800 ms; the rest go to the center only. It has no cap on the center [1].
- Alertmanager: wait 30 s to batch a group, 5 min between updates of a group, 4 h before repeating an unchanged alert; inhibition hides lesser alerts under a greater one [8].
- Novu digest: collect events for a subscriber and one key over a time window into one message [23].
- Guidelines agree: one at a time, do not repeat, combine, give a "do not show again" [2][7].
- VS Code Do Not Disturb turns non-error notices silent, it does not drop them; errors always get through; mute works per producer [1][31].

## Producer does not know the UI
- VS Code: any code calls `INotificationService.notify`; a model holds the items; toasts, center, status bell and screen-reader alerts are separate views of that model [1].
- JetBrains: a plugin declares a group; the user decides per group how it is shown [3].
- Ops tools: the producer posts a fact with a key; grouping and silence are the receiver's business [8][9].

## Reading by scripts
- GitHub: `GET /notifications?since=…`, `Last-Modified` and `If-Modified-Since` with 304, `X-Poll-Interval` as the minimum seconds between polls; mark read and mark done are separate calls [4].
- Knock: cursor paging with `after` and `before`; the answer carries `total_count`, `unread_count`, `unseen_count` computed by the server [24].

## Accessibility
- One live region that is in the page from the first render; text is put into it later. `role="status"` is polite and must not take focus [26][27].
- Announce a whole sentence such as "3 new notifications", not each item [26].
- Alerts must not move keyboard focus and should not vanish by themselves [28].
- The list itself is not a live region [27].
- Radix uses `role="status"` for every toast "to avoid stuttering issues with role=alert" [22].

## A second window in Tauri on Windows
- `focused(false)` makes the first show non-activating (`SW_SHOWNOACTIVATE`); `focusable(false)` adds `WS_EX_NOACTIVATE` (**local source** [18]). wry moves focus into the web view at creation only when `focused` is true (**local source** [18]).
- In tao 0.34.5 the "do not focus" mark is cleared on a copy (`apply_diff(mut self, …)`), so later shows also do not activate. That is an accident. tao 0.37.1 clears it for real; from then `show()` uses `SW_SHOW`, which activates even a non-focusable window until tao PR 1358 ships [12]. Tauri 2.12 pulls tao 0.37.
- One `focus` flag steers both the window and the web view (issue 15841, open) [13].
- A hidden transparent window can flash white when shown (issue 14515, closed without a fix); long-lived transparent windows can turn black on Windows 11 (issue 16341, open) [13].
- Position: the APIs give physical pixels; a logical position at creation can land on the wrong monitor with mixed scaling (tao issue 1297). The positioner plugin places relative to the screen or tray only, not relative to another window [11][13].
- A window label that is in no capability has no access to commands at all [14].
- Global events reach every window; an event sent to one window is not seen by global listeners [14].
- A test trap: a process started in the background cannot take the foreground anyway, so a naive "focus did not move" test passes falsely. Put a real window in front and sample the foreground window [17].

## The web platform for an in-window panel
- The Popover API moves focus only when the popover has `autofocus` or is a `<dialog>`. `<dialog>.show()` and `showModal()` both move focus [29].
- A disclosure is a button with `aria-expanded` and a region [28]. Radix Popover defaults to non-modal; Escape closes and focus returns to the trigger [22].

## Windows toasts
- `tauri-plugin-notification` 2.3.3: `rust-version` 1.77.2, built on `notify-rust`, sets the app id only outside `target\debug` and `target\release`, has no click or action callback on desktop (**local source** [18]; changelog [15]). 2.5.0 raises the minimum Rust to 1.90; desktop actions came in 2.6.0 [15].
- Windows shows a desktop toast only for an installed app with a Start-menu shortcut and an AppUserModelID; in development it shows as PowerShell [15][16].

</topic>

<topic id="went-wrong" wp="WP-0377" summary="What goes wrong in the field">

# What goes wrong

| What happened | Where | Lesson |
|---|---|---|
| Users asked for years to mute or snooze noisy producers | VS Code issues 46676, 144324 [31] | Mute per producer from the start; errors still get through |
| Toasts hid while the window was unfocused, or hid before being read; a flow waited for a toast button for ever | VS Code issues 51013, 63796, 90452 [31] | Nothing important lives only in a toast; never wait on a notice for an answer |
| Notification trouble was a top-three support cause; four different preference models | Slack engineering post [32] | One model, stored state, "off" means off everywhere |
| Dismissed toasts were never freed | sonner issue 729 [19] | Bound every in-memory list |
| Screen readers missed toasts because the live region was created with the toast, or was hidden by an open dialog | sonner issues 306, 801; Radix issue 3634 [19][22] | One permanent announcer, outside anything that hides the page |
| Duplicate storms | react-hot-toast issues 31, 272 [20] | The producer gives a stable key; the store updates in place |
| The unread badge drifted from the list | Novu issue 10817 [23] | Counts come from the store, never from a cached list |
| Timers not honoured | notistack issue 580 [21] | Do not hang meaning on timers |

</topic>

<topic id="reuse" wp="WP-0377" summary="What to reuse">

# Reuse opportunities

**In VoxVulgi**
- The console section and its portal target stay; the board is added beside the one existing user.
- `InWindowQuestion` shows the house way to ask something inside the window without a pop-up.
- The command registry pattern (`CommandDescriptor`, effect classes, `actions_enabled`, seat list, receipts) carries a `notices.*` family without a new mechanism.
- `voxvulgi_kernel` already holds ports that a host installs (`fetch_port`); a notice port fits beside it and reaches the engine and every Sourcebook crate without new dependencies.
- `voxvulgi_kernel::text` (VV-0372) stores free text exactly.
- `voxvulgi_budget` day counters can meter notices that agents post.
- `lib/failureStates.ts` already sorts failures by who acts (`you` or `app`); the same split marks a notice as "needs you".
- The diagnostics trace takes one row per emitted or dropped notice, so freeze reports show notices in their timeline.
- `pace_seq` (VV-0373-TD-016) is a ready catch-up rule for a producer whose notice was lost in a crash.
- The existing vitest and Testing Library setup (`package.json`) can pin focus and live-region rules.

**In the asset repository**
- `taskboard`: Rust core plus React 19 component, host passes a typed `request` function, stable `data-testid`.
- `host_pacing_gate`: store trait owned by the host, injectable clock, `check_*_store` helper, facts returned instead of callbacks.

**From the field (as models, not as dependencies)**
- The Novu and Knock field set: seen and archived with times, server-side counts, cursor paging.
- PagerDuty's key-plus-resolve for "return to normal".
- VS Code's rule that a muted notice becomes silent, not lost.
- GitHub's `since` polling for agents.

</topic>

<topic id="rejected" wp="WP-0377" summary="Options looked at and set aside">

# Rejected options

- **Novu, Knock, MagicBell as a dependency.** They need a server stack (API, worker, web socket, Redis, MongoDB) or a cloud account [23][24]. VoxVulgi is local and offline. Only the data model is useful.
- **sonner, react-hot-toast, notistack, Radix Toast as the board.** They keep toasts in memory (sonner history is 100 items and gone on reload [19]; react-hot-toast holds 20 [20]). The board must persist and be readable by agents. A toast library could still draw a short-lived line later; the board does not need one, because nothing is lost when a line fades.
- **Windows Notification Center as the board.** Three-day maximum life, installed apps only, no reading back by agents, and VV-0373-TD-017 forbids a Windows notification for a notice.
- **The diagnostics trace as the board.** It is a bounded, redacted, append-only log for debugging: no seen state, no dedupe, noisy.
- **A second Tauri window as the first form of the pop-up.** Not rejected for good; see the refinement draft. The reasons against doing it first: the no-activation behaviour on Tauri 2.10 rests on an accident that a Tauri upgrade removes [12][18]; the bridge audits and snapshots only the main web view; a second copy of the app would answer the global agent events twice (`lib.rs:480-489`); a new capability entry; transparent-window flash [13].
- **`<dialog>` for the panel.** Both ways of opening it move focus [29].
- **Kumihimo popouts.** Rust and egui; not usable from React.
- **A callback from the pacing asset to write notices.** Already rejected in `governance/research/sourcebook_toolbox_20261214/03_pacing_escalation.md`: the asset returns facts, VoxVulgi writes the notice.

</topic>

<topic id="risks" wp="WP-0377" summary="Risks with mitigations">

# Risks and mitigations

| Risk | Mitigation |
|---|---|
| One producer floods the board (a site refusing in a loop, a failing batch of hundreds of jobs) | A dedupe key per producer; repeats update one row with a count; a cap of new rows per producer per hour with one "and N more" row |
| An agent reading notices clears the operator's "new" mark | Reading never marks seen; only the operator's window does; a seat is refused the write |
| A notice steals focus or raises a window | No operating-system window and no toast in this packet; the panel is in the main window, opens without moving focus on arrival, and is never a `<dialog>` |
| A notice is lost (crash between the fact and the notice; emitted before the database is ready; store slow) | The producer keeps a sequence and catches up (as `pace_seq`); a small queue before database-ready; a trace row for every drop |
| A stale notice keeps shouting ("waits until 14:00" at 16:00) | `until_ms` takes it off the console line; a "back to normal" fact with the same key closes the open one |
| Text from a site or an agent reaches the operator or another agent through a notice (injection) | Sentences are written by VoxVulgi from fixed patterns with capped data; an agent's own post is labelled with its seat and shown as plain text |
| The table grows for ever because nothing is deleted | Dedupe and the hourly cap bound the rate; the count is shown; folding old rows to a file is a later, separate decision |
| Paths, tokens or account names leak through a sentence to seats or to a diagnostics bundle | A rule and a test: no token, no absolute path in a sentence; reuse the engine's redaction for free text |
| The header breaks: the subscription screen loses room, the glass grows, the drag region dies | One line for the board; snapshots at the three header widths; the existing action ids pinned by test |
| Screen-reader flood | One permanent polite region with one debounced sentence |
| The badge count drifts from the rows | Counts are always read from the store |
| The shared React package drifts into a host copy | Pinned by revision with a parity check, or kept out of the asset until that works |
| A later Tauri upgrade makes a second window activate on show | Applies only if the real window is built; a foreground-window regression test that puts another window in front first |

</topic>
