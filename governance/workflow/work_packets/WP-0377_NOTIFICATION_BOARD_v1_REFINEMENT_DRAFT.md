---
file_id: wp-0377-notification-board-v1-refinement-draft
file_kind: refinement
updated_at: 2026-12-16
wp: WP-0377
status: draft
author: research subagent; not lead-confirmed; no contract written yet
---

<topic id="draft-status" wp="WP-0377" status="draft" summary="What this file is and what it sits beside">

# Status of this draft

- No stub, contract or refinement file for WP-0377 existed on 2026-12-16; only the board row in `governance/workflow/TASK_BOARD.md` (line 445). Nothing was overwritten. This draft differs from the board row only by adding detail; it changes none of its statements.
- Research basis: `governance/research/notification_board_20261216/01_research.md`.
- Names below (table, crate, asset, commands, action ids) are proposals for the lead to confirm. No spec text, no board row, no other packet was changed.
- Nothing here is decided until the operator answers topic `operator-decisions`.

</topic>

<topic id="operator-request" wp="WP-0377" summary="The operator's words">

# The operator's request

2026-12-14, about Sourcebook site refusals: the pace "should be set per site by the agent and escalate automatically with a notification somewhere (I want to build the center console as notification board that expands to a pop up window, this is a new asset/ component shared by all modules in the future".

Read as four requirements:
1. The header's center console becomes a notification board.
2. It expands into a pop-up window.
3. It is a new shared asset or component.
4. Every module uses it in the future (Video Archiver, Instagram and image archive, Localization, Sourcebook, Jobs, Diagnostics), and possibly other apps.

Spec anchors: `PRODUCT_SPEC.md` VV-0373-POLICY-025; `TECHNICAL_DESIGN.md` VV-0373-TD-017; board row WP-0377; `WP-0373_SOURCEBOOK_AGENT_TOOLBOX_v1.json` decision `D-2026-12-14-wp0373-pace-notices-crates`.

</topic>

<topic id="scope" wp="WP-0377" status="draft" summary="What the packet does, why, and its edges">

# What the packet does and why

**Why.** VoxVulgi tells the operator things in more than fifty places, each inside its own page and each gone when the page changes (research topic `exists-today`). A site that starts refusing, a queue that paused, a safety copy that fell behind: the operator sees it only on the right page at the right moment, and an agent cannot read it at all. The pacing work (WP-0373 MT-02) now needs "a notification somewhere".

**What.** One store of notices that any module writes to with one call, one line in the center console that is always visible, one expanded board that lists them, and one way for agents to read them. The reusable parts become a shared asset.

**In**
- The notice record, its table, and the rules for repeats, rate and "back to normal".
- A port any module calls to emit a notice, usable from the engine and from every Sourcebook crate.
- The console line on every page; the expanded board; seen and put away; history.
- Commands for the window and for agents; a seat may read.
- The shared asset: core rules in Rust, and the React parts if the operator wants them there.
- Adoption of the VV-0373-TD-017 notices.
- One producer outside Sourcebook, to prove "shared by all modules".
- Manual topic, spec rules, bridge table rows.

**Out (non-goals)**
- No Windows toast, no tray icon, no sound. WP-0369 keeps its toast.
- No real second window in the first version unless the operator chooses it (decision 1).
- No rewrite of the fifty existing message places. They stay; modules move over one by one in their own packets.
- No change to the diagnostics trace, the freeze reports or the Jobs page.
- No deleting of notice rows.
- No snooze, no per-notice "do not show again", no e-mail or phone delivery.
- No change to WP-0369's or WP-0373's text.

**Assumptions**
- WP-0373 MT-02 may land before or after this packet; both orders are covered in topic `adoption`.
- The app stays on Tauri 2.10.2 for this packet.
- Core-only build; version and changelog unchanged.

</topic>

<topic id="design" wp="WP-0377" status="draft" summary="Proposed design in plain terms">

# Proposed design

## 1. The notice record
The nine fields of VV-0373-TD-017 keep their names and meaning. The added fields are optional or have a default, so a TD-017 row is already a valid board row.

| Field | From | Meaning |
|---|---|---|
| `id` | TD-017 | UUID |
| `at_ms` | TD-017 | when it first happened |
| `module` | TD-017 | who says it: `sourcebook`, `video_archiver`, `image_archive`, `instagram`, `localization`, `jobs`, `diagnostics`, `app`, or `agent:<seat>` |
| `kind` | TD-017 | a stable code inside the module, such as `site_slowed` or `site_back_to_normal` |
| `subject` | TD-017 | what it is about, such as a site key; short text |
| `sentence` | TD-017 | one plain sentence written by VoxVulgi, at most 300 characters |
| `level` | TD-017 | `info`, `warn` or `error` (the words the diagnostics trace uses) |
| `until_ms` | TD-017 | when the condition is expected to end, or none |
| `seen` | TD-017 | the operator had it listed in front of them |
| `key` | new, default `id` | the repeat key: a second notice with the same `module`, `kind` and `key` updates the open row instead of adding one |
| `count` | new, default 1 | how often it repeated |
| `changed_at_ms` | new, default `at_ms` | last change; the cursor for agents |
| `needs_you` | new, default false | the operator has to do something |
| `closed_at_ms` | new, default none | the producer said it is over ("back to normal") |
| `put_away_at_ms` | new, default none | the operator put it away |
| `seen_at_ms` | new, default none | when it was seen |
| `go` | new, default none | where to look: a page name and an optional item id |
| `actor`, `verified` | new, default none | set only for a notice an agent posted |

Level says how bad; `needs_you` says who acts. They are kept apart, as in every system looked at.

## 2. The table
- One table for the whole app (proposed name `vv_notice`; not `sb_`, because it is not Sourcebook's). Defined after the database is ready (VV-STARTUP-001), with idempotent statements.
- Indexes for the two hot reads: open rows by `changed_at_ms`, and rows by `module`, `kind`, `key` where not closed.
- Text goes through `voxvulgi_kernel::text` (VV-0372). Ids are never guarded.
- No row is deleted. The crate holds no `DELETE` or `REMOVE`; the existing no-delete scan covers it.

## 3. How a module emits
- `voxvulgi_kernel` gains a small value type and a port (`NoticePort::emit(notice)`), beside the fetch port. The host installs it after the database is ready. The engine already depends on the kernel, so engine modules and all Sourcebook crates can emit without a new dependency.
- A new small crate (proposed `voxvulgi_notices`, under 2,000 source lines, depends on the kernel and the asset core) holds the store side: write with repeat rule, list, counts, seen, put away, bring back.
- Emit rules:
  - One small commit, off the window thread, never inside another transaction, no file or network work around it (VV-DBRUNTIME-003).
  - A repeat (same `module`, `kind`, `key`, row not closed) adds 1 to `count`, replaces `sentence`, `level` and `until_ms`, sets `changed_at_ms`, and makes the row new again only when the level rose.
  - "Back to normal": the producer emits its closing kind with the same `key`; the open row gets `closed_at_ms` and the closing notice is stored as its own row. VV-0373-POLICY-025 asks for both.
  - Rate cap per module: at most 60 new rows an hour; beyond that one row "and N more from <module>" that counts up.
  - Emit never fails the producer's work. A notice that cannot be stored writes one trace row `notice_dropped` (module, kind, reason; no sentence).
  - Before the database is ready, up to 256 notices wait in memory; more are dropped with a trace row.
  - Every stored notice writes one trace row `notice_emitted` (id, module, kind, level), so freeze reports show notices in their timeline.
- After a commit the host sends one event to the main window ("notices changed", no content). The window then reads the counts and the top rows. A slow poll (30 s) covers a missed event.

## 4. The console line
- The glass keeps its portal target `#voxvulgi-module-status`, so the subscription screen is untouched.
- Above it, on every page, one line: the newest open notice of the highest level, then the counts ("2 need you · 5 new"), then the button that opens the board.
- When no module shows its own status in the glass (every page but Video Archiver today), the free room shows the next two or three notices (decision 2).
- The line is one permanent `role="status"` region, present and empty from the first render. Its text is one whole sentence, changed at most once every 2 s. No notice gets `role="alert"`.
- Stable ids: `notices.board.toggle`, `notices.line.open-newest`; `data-testid="notice-line"`.

## 5. The expanded board ("pop-up")
Two ways to build it:

| | A: a panel inside the main window | B: a second Tauri window |
|---|---|---|
| Focus and foreground | Cannot raise or activate anything | Safe on Tauri 2.10.2 only with `focused(false)` and never `set_focus()`; the non-activating `show()` is an accident of tao 0.34.5 and ends with Tauri 2.12 until tao PR 1358 ships |
| Hidden runs | Works; the page exists | Must be created hidden, like the sign-in window |
| Agent bridge | Audit, action and snapshot work as today | The bridge reaches only the main web view; a second copy of the app would answer the global agent events twice; needs new bridge work |
| Other work | None | Capability entry for the new label; position by physical pixels on mixed-scale monitors; white flash of transparent windows |
| Use on a second monitor, or with the main window minimised | No | Yes |
| Memory | None | One more WebView2 process group; no clean number found |

Proposal: build A now, and build it so that B can reuse it. The board is one self-contained component that takes only a `request` function. B becomes its own later packet ("detach the board into a window") once the bridge can address a second web view and a foreground test exists. The operator's words say "pop up window", so this is decision 1 and not the lead's to settle.

Form of A:
- A region under the console, over the page content, opened by the toggle. Not a `<dialog>` (both ways of opening one move focus). A plain positioned region is preferred over the Popover API until a spike shows that `html2canvas` snapshots draw a popover.
- Opening moves focus into the board only when the operator opened it with the keyboard. A notice that arrives never moves focus, never opens the board, never scrolls it.
- Escape closes and returns focus to the toggle. `aria-expanded` and `aria-controls` on the toggle.
- Inside: a toolbar (All, Needs you, per module; Open, History) and a list. No cards. Each row: level mark, module, sentence, time, count when above 1, "until" when set, and the buttons Open (when `go` is set), Put away, Mark as new.
- Rows carry stable ids built from the notice id.

## 6. Seen and put away
- **Seen** clears "new". A row becomes seen when the board is open in a window that is visible and focused, or when the operator presses "Mark all seen". Reading by an agent never marks seen. "Mark as new" reverses it.
- **Put away** takes a row out of the Open list. History still shows it; "Bring back" reverses it.
- Both are operator actions: the window, or the full bridge token under its declared name. A seat is refused, as with `sourcebook.fetch.pause` (VV-0373-TD-014).
- No "read" state and no snooze in the first version (decision 6).

## 7. Retention
- Nothing is deleted, in line with the Sourcebook crates.
- Growth is held down by the repeat rule and the hourly cap. The Open list reads open rows only; History reads pages of 50.
- The total count is shown in the board's History and in `notices.summary`.
- Folding old rows into a file is not part of this packet (decision 7).

## 8. How agents read
- `notices.list {after?, limit?, module?, open_only?}` (Read): rows in `changed_at_ms` order with a cursor; a changed row comes again. Limit at most 200.
- `notices.summary {}` (Read): open, new, needs-you and total counts, newest `changed_at_ms`.
- Both through `POST /agent/command`, with the bridge token or a seat key; both added to the seat list and its pinned tests.
- `GET /agent/notices` (no token, like the other GET routes): the summary and the newest 50 open rows. No query string; whether the bridge serves one is not verified.
- Writes for the operator only: `notices.seen`, `notices.put_away`, `notices.bring_back`.
- Headless only, effect Proof: `notices.proof.emit`, so proofs can write as any module.
- `/agent/capabilities` lists `notice_commands`; the built-in manual gains a topic "Notices".
- Agents on the operator's normal app read; they do not open the board there unless the operator asked for a live look (VV-BRIDGE-003).

## 9. What lives where
**The shared asset** (proposed folder `assets/notice-board`, id `NOTICE-BOARD-ASSET-001`; reason for a new asset: no catalog entry owns notices, see research topic `assets-found`):
- Rust core, std and serde only: the notice type and its limits; the repeat decision as a pure function; the hourly cap; "back to normal" pairing; the counts and the choice of the console sentence; the list order and the cursor; a store trait the host implements; a `check_notice_store` helper for the host's own store test; an injectable clock with a fake.
- If decision 3 says so, a React 19 package beside it (the `taskboard` precedent): a headless hook over a `request` function the host passes, the line and the board with stable test ids and a host-given id prefix, plain CSS with variables for the host's skin. No other dependency.

**VoxVulgi keeps**: the table and its SurrealQL, the text guard, the kernel port and who installs it, the commands, token and seat rules, the window event, where the line sits and how it looks (the brushed-metal glass), which module emits what and in which words, the `go` targets, and every decision about toasts.

The asset is built, tested and published first; then VoxVulgi pins its revision (as `voxvulgi_gates/Cargo.toml` does today).

</topic>

<topic id="adoption" wp="WP-0377" status="draft" summary="Adopting the VV-0373-TD-017 table without loss">

# Adopting the TD-017 notices

On 2026-12-16 no notice table exists in the code; WP-0373 MT-02 is not started. Two orders are possible.

**This packet's store lands first (preferred).** MT-02 emits through the kernel port from its first day. There is nothing to adopt. The lead tells MT-02 so before it starts.

**MT-02 lands first.** It writes TD-017 rows into its own table.
- If it uses the table name and the nine field names proposed here, this packet only adds the optional fields. No row is copied or changed.
- If it used another table, this packet copies every row once into the board's table: same `id` and the nine fields unchanged, `key` = `id`, `count` = 1, `changed_at_ms` = `at_ms`. The copy is idempotent by `id`; a meta row records that it ran. The old table is kept and no longer written. No row is deleted.
- The read command MT-02 gives agents (name not fixed yet) keeps working: it answers from the board's table, filtered to `module` = `sourcebook`.

Either way, the proof is the same (acceptance A04): a store holding TD-017 rows as MT-02 writes them is opened by the new build; every row is listed with its nine values equal and the count equal; a second start changes nothing.

VV-0373-TD-017's last sentence ("No Windows notification and no window is raised by a notice") holds for the whole board in this packet.

</topic>

<topic id="wp0369" wp="WP-0377" status="draft" summary="Reconciling with WP-0369's notification part">

# Reconciling with WP-0369

WP-0369 was written before the board. Its notification part says: a Windows toast when the Waiting set gains a kind that was not there at the last toast, at most one an hour, never in a hidden run, never in Safe Mode, sent from Rust through `tauri-plugin-notification` 2.3.3, with a `sourcebook_notify` trace row for every decision.

Proposed reading, applied when WP-0369 starts (its files are not changed now):
- Each Waiting kind becomes a notice with `needs_you` true and the kind as `key`. The New tab's Waiting lines and the board's "Needs you" list are then two views of the same rows. The `waiting_for_operator` status slot (VV-0366-POLICY-009) reports the same count.
- The toast stays WP-0369's, with its rule unchanged. Its trigger becomes "the board gained a needs-you notice of a new kind". This packet leaves a place in the host for that (a function called after such a notice is stored); it adds no plugin and sends nothing.
- Pace notices are `needs_you` false, so they never toast. That matches VV-0373-TD-017.
- WP-0369's A09 and A14 are re-read against this at its start; if the wording must change, that is a WP-0369 amendment decided then.
- What WP-0369's research already found stays true and is reused: plugin 2.3.3 builds with Tauri 2.10.2 and Rust 1.91.1; a toast shows only for the installed app.

</topic>

<topic id="acceptance" wp="WP-0377" status="draft" summary="Acceptance criteria provable at the hidden-app boundary">

# Acceptance criteria

Each is proven on an isolated `--agent-headless` profile through the bridge unless it says otherwise. Evidence goes to `product/desktop/build_target/tool_artifacts/wp_runs/WP-0377/`.

- **A01 Asset.** The asset is published; its catalog entry exists with the reason for a new asset; the parity check passes; VoxVulgi pins it by revision; the core's dependency tree holds no GUI crate.
- **A02 Crates.** The new crate is in the workspace rules with its dependency contract and a 2,000-line limit; the no-delete scan covers it; the kernel gained only the type and the port.
- **A03 Start order.** The table is defined after database-ready; the port is installed after it; the focused start-order tests still pass; the packaged hidden start shows no `db_schema` error.
- **A04 Adoption.** As in topic `adoption`: nine values equal for every TD-017 row, counts equal, a second start changes nothing.
- **A05 Emit.** `notices.proof.emit` as three different modules stores three rows; `notices.list` returns them with every field; each wrote a `notice_emitted` trace row without the sentence.
- **A06 Repeats.** 100 emits with the same module, kind and key give one row with `count` 100 and the last sentence. A higher level makes it new again; the same level does not.
- **A07 Rate.** 500 emits with different keys from one module inside a minute give at most 60 rows plus one "and N more" row whose number is right. Another module is not held back.
- **A08 Back to normal.** A closing emit sets `closed_at_ms` on the open row and stores its own row; the console line no longer shows the closed one. A notice past `until_ms` leaves the console line and stays in the list.
- **A09 Exact text.** Sentences and subjects shaped like a date, a record id or a uuid come back exactly (VV-0372). Control characters become spaces. Over 300 characters is refused. Markup in a sentence is shown as text.
- **A10 Line on every page.** For each page the bridge can navigate to: navigate, audit; the line is there with `role="status"` and its counts equal `notices.summary`. On `video_ingest` the subscription screen is still there with its action ids unchanged.
- **A11 Board.** The toggle opens the board; the audit lists the rows, toolbar and buttons with stable ids; filters change the list; History pages by 50; Escape closes.
- **A12 Nothing pops.** While 50 notices of every level arrive with another window in front: the foreground window is the same before and after (sampled by the proof script), the process has no new top-level window, `agent_headless` is true, and the lock file gained no notification plugin.
- **A13 Focus stays.** A frontend test shows that an arriving notice changes neither the focused element nor the board's open state nor its scroll position.
- **A14 Seen.** A seat's `notices.list` leaves every `seen` value as it was. `notices.seen` by a seat is refused `NOT_PERMITTED`. "Mark all seen" through a declared action marks them; "Mark as new" reverses one. The focus-and-visible rule is pinned by a frontend test, since a hidden window never has focus.
- **A15 Put away.** A put-away row leaves Open and is in History; "Bring back" returns it; the table's row count never goes down across the whole run.
- **A16 Agent read.** `notices.list` with `after` returns only rows changed since; a seat key works; the seat-list tests and `/agent/capabilities` show the two read commands; `GET /agent/notices` answers without a token; the manual has the topic.
- **A17 Live update.** After an emit the line changes within 3 s with no navigation. With the window event switched off for the proof, it changes within the poll time.
- **A18 Before ready and under load.** Notices emitted before database-ready are stored after it, up to 256; the rest write `notice_dropped`. During 1,000 emits `GET /agent/health` answers within 3 s every time.
- **A19 Shutdown.** The notice writer stops before the database stops (VV-DBRUNTIME-005); no error row at close.
- **A20 Looks right.** Snapshots with 0, 1 and 50 notices, a 300-character sentence, the board open and closed, at the header's three widths: nothing overlaps, nothing is cut, the header is not taller than before. No new `card`.
- **A21 Screen reader markup.** One status region, present at first render; the board is a labelled section with a list and is not a live region; the toggle has `aria-expanded` and `aria-controls`.
- **A22 No leak.** A test shows that pace notices hold only the site key and numbers, and that no sentence written by this packet's producers holds a token or an absolute path.
- **A23 Size.** With 10,000 stored notices `notices.summary` and the first Open page each answer within 200 ms on the pinned server.
- **A24 Producers.** The Sourcebook pace notices arrive through the port (fixture refusals: one notice per escalation and per return to normal, as VV-0373-POLICY-025). One producer outside Sourcebook emits through the same port (decision 9).
- **A25 Paper.** Spec rules VV-0377-POLICY and VV-0377-TD written; the bridge table and rules in `CLAUDE.md`, `AGENTS.md` and `build_rules.md` gain the new route and commands; version and changelog unchanged; `summary.md` written.

Not provable hidden, said plainly: the look on the operator's own monitor and real screen-reader speech. Both are an operator smoke on the built app.

</topic>

<topic id="microtasks" wp="WP-0377" status="draft" summary="Microtask plan">

# Microtask plan

| MT | What | Ends with |
|---|---|---|
| MT-00 | Spikes, no product change: (1) does `html2canvas` draw a popover, or only a plain positioned region; (2) how the asset's React package reaches the offline build; (3) does the bridge serve a GET with a query string; (4) two emits with one key at the same moment on SurrealDB 4.0.1 give one row; (5) does the UI audit report the focused element | A short findings file; decisions 1 and 3 can be confirmed |
| MT-01 | Asset core in Rust: type, limits, repeat rule, cap, closing, counts, cursor, store trait, store check, fake clock; tests; publish; catalog entry | A published revision |
| MT-02 | Kernel type and port; the store crate; table; text guard; adoption of TD-017 rows; workspace rules | A01 to A09 on the pinned server |
| MT-03 | Host: install after database-ready, queue before ready, writer and shutdown order, window event, trace rows, `notices.*` commands, seat list, `GET /agent/notices`, capabilities, proof emit, manual topic | A05, A16, A18, A19 through the bridge |
| MT-04 | Asset React package (or VoxVulgi component, per decision 3): hook, line, board; frontend tests for focus, live region, seen rule | A13, A14 (rule), A21 |
| MT-05 | VoxVulgi console: the line in the header, the board under it, skin, action ids, the `go` targets | A10, A11, A17, A20 |
| MT-06 | Producers: Sourcebook pace notices through the port or adopted; the one producer outside Sourcebook | A04, A22, A24 |
| MT-07 | Hidden-app proof run, snapshots, `summary.md`, spec propagation, board, packet and microtask status in step | A12, A23, A25 |

Each microtask gets its own file in a `WP-0377` subfolder when the contract is written.

Lead check by reading the code, 2026-12-16 (no run):
- Spike 3: the bridge does not serve a GET with a query string. `resolve_endpoint` in `product/desktop/src-tauri/src/surreal_desktop_bridge.rs` matches method and path exactly, and neither it nor `agent_bridge_guard.rs` splits the path at `?`. `GET /agent/notices` therefore takes no query string, as section 8 already says; paging goes through `notices.list`.
- Spike 5: the UI audit does not report the focused element. `product/desktop/src/lib/agentUiAudit.ts` holds no focus read. A13 stays a frontend test.
- Spikes 1, 2 and 4 are still open.

</topic>

<topic id="red-team" wp="WP-0377" status="draft" summary="Red team: risks, failure scenarios, minimum controls">

# Red team

| # | Scenario | Minimum control | Proven by |
|---|---|---|---|
| R1 | A site refuses in a loop, or 86 downloads fail together: thousands of notices, the real one is buried | Repeat key; hourly cap per module with one overflow row | A06, A07 |
| R2 | An agent audits or reads the board on the operator's app and the "new" mark is gone before the operator looked | Reading never marks seen; seen needs a focused visible window or the operator's own press; seats refused | A14 |
| R3 | The board, or a later toast, takes the keyboard while the operator types or an agent works | No window, no toast, no `<dialog>`, no autofocus on arrival | A12, A13 |
| R4 | The proof of R3 passes falsely because a background process cannot take the foreground anyway | The proof puts another window in front and samples the foreground window | A12 |
| R5 | A notice is lost: crash between the fact and the notice, emit before the database is ready, slow store | Producer sequence and catch-up (`pace_seq`); queue before ready; a trace row for every drop | A18, A24 |
| R6 | A stale notice: "waits until 14:00" still on the line at 16:00; an escalation never closed because the site was never visited again | `until_ms` takes it off the line; closing emit; the pacing step-back after a quiet day already emits a return | A08 |
| R7 | A site's text or an agent's text reaches the operator or another agent as an instruction | Sentences from fixed patterns with capped data; no site-chosen text; agent posts labelled and plain | A09, A22 |
| R8 | A sentence carries a token or a path with the Windows user name, and a seat or a diagnostics bundle reads it | Rule and test for this packet's producers; the same rule written into the spec for later producers | A22 |
| R9 | Emit runs inside a hot loop or under the engine's write lock and slows downloads | One small commit, off the window thread, never inside another transaction | A18, code review |
| R10 | The table grows without end | Repeat rule, cap, count shown, timed read at 10,000 rows; folding is a later decision | A23 |
| R11 | The header breaks at a narrow width; the subscription screen is squeezed; the drag region stops working | One line; snapshots at three widths; existing ids pinned | A10, A20 |
| R12 | The badge shows 3, the list shows 2 | Counts only from the store | A10 |
| R13 | A screen reader speaks every notice | One polite region, one debounced sentence | A21 |
| R14 | The React package is copied into VoxVulgi and drifts from the asset | Pin by revision with a parity check, or keep it in VoxVulgi and say so in the catalog | A01 |
| R15 | A proof writes notices into the operator's real store | Proof emit is headless only; hidden runs use the isolated root | A05 |
| R16 | The operator's "seen" is set by a hidden proof on a copied store and looks wrong later | Proofs run on fixture stores, never on the operator's profile | proof plan |
| R17 | A later Tauri upgrade makes a second window activate on show | Applies only if decision 1 picks a real window: a foreground regression test and no `set_focus()` | follow-up packet |
| R18 | A second window running the app answers the global agent events twice | Same condition as R17: a separate page for that window, or events sent to `main` only | follow-up packet |

</topic>

<topic id="additions" wp="WP-0377" status="draft" summary="High-return additions that are cheap now">

# High-return additions

| Addition | Why now | Reuses | Check |
|---|---|---|---|
| `needs_you` as the one meaning of "waits for the operator" for the board, the New tab and the status slot | Three packets were about to define it three times | `failureStates.ts` who-acts split; WP-0369 Waiting | One count, read three ways |
| "Open" on a notice goes to the page and item (`go`) | The operator's next step is always "where" | `switchPage`, the navigate route | A11 |
| A trace row per stored or dropped notice | Freeze and incident reports then show notices in order | The diagnostics trace sink | A05 |
| `vv notices` in the `vv` read client | Agents already use `vv`; no curl | Crate `vv`, seat key | Unit test of the subcommand |
| Agents may post a notice to the operator (`notices.post`, 20 a day per seat, labelled with the seat) | A sourcing agent that is stuck can say so where the operator looks | `voxvulgi_budget`, seat identity | Budget and label tests (decision 10) |
| A quiet switch per module: its notices stay on the board but off the line; errors and needs-you still show | The field asked for mute for years after shipping without it | UI preferences store | Frontend test |
| The foreground-window sampler as a governance script | WP-0369 needs the same proof for its toast | The proof of A12 | Used by A12 |
| Notice counts in `vvwatch` samples | The outside watcher sees "the app is shouting" without a database read | `GET /agent/notices` | One sample field |
| Replace the `card` at `App.tsx:2733` with a plain line when that file is touched | The build rules ask for fewer cards in touched surfaces | None | Snapshot |

The first four are proposed as part of the packet. The others wait for the operator's word.

</topic>

<topic id="operator-decisions" wp="WP-0377" status="draft" summary="Decisions for the operator, with a default each">

# Operator decisions

1. **The pop-up.** (a) A panel inside the main window now, built so it can move into a real window in a later packet; (b) a real second window now; (c) both now. *Default: (a).* A real window on Tauri 2.10 stays unfocused only by an accident that the next Tauri upgrade removes, and the agent bridge cannot yet look inside a second window.
2. **The console layout.** One notice line on top of the glass on every page, the module's own status below it; where no module shows status, the next two or three notices fill the glass. *Default: yes.*
3. **What the asset holds.** (a) Rust core and the React parts; (b) Rust core only, React parts stay in VoxVulgi for now. *Default: (a), falling back to (b) if spike 2 shows the React package cannot reach the offline build cleanly.*
4. **Names.** Asset `notice-board`, table `vv_notice`, crate `voxvulgi_notices`, commands `notices.*`, the word "notice" in the app. *Default: as written.*
5. **Levels.** `info`, `warn`, `error`, plus a separate "needs you" mark. *Default: yes.*
6. **States.** Seen and put away, both reversible; no snooze, no "do not show again" in the first version. *Default: yes.*
7. **Keeping.** Every notice is kept; the count is shown; a rule for folding old ones into a file is decided later. *Default: yes.*
8. **Windows toasts.** None in this packet; WP-0369 keeps its one toast and later takes its trigger from the board. *Default: yes.*
9. **The first producer outside Sourcebook.** (a) Jobs: "N jobs need you" as one repeating notice, and "the queue is paused"; (b) startup errors; (c) none, only the proof emitter. *Default: (a).*
10. **Agents posting notices** to the operator, 20 a day per seat, labelled. *Default: yes, as the last microtask.*
11. **A quiet switch per module.** *Default: later, in its own small packet.*

For the lead, not the operator: tell WP-0373 MT-02 to emit through the port or to use the proposed table and field names; confirm the action-id effect classes for "Mark all seen" and "Put away"; confirm the 60-an-hour cap and the 2 s line debounce.

</topic>
