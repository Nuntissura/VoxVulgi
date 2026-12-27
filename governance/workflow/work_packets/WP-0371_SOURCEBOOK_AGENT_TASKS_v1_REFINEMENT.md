---
file_id: wp-0371-sourcebook-agent-tasks-refinement
file_kind: refinement
updated_at: 2026-12-27
status: draft_ahead
---

<topic id="summer-first">

<a id="summer-first"></a>

## 2026-12-27 decision

WP-0369 is cancelled. Use task status for pending counts. Retain proposal isolation without a New tab dependency.

WP-0371-R01 through R03 cover a fresh agent resuming from the stored brief, deeper searches on past dates and adding a distinct quota with its bucket. Test with two seats, an earlier one-page result and a repeated request for 500 additional fansign originals. Database versioning remains a design option. Preserve the existing review and claim boundaries.

## 2026-12-26 amendment

Assign work by event, locale and source with existing seats and claims. Reuse WP-0373 source suggestions and WP-0376 event proposals. Keep opinions and review separate.

Current scope takes precedence over earlier scheduling and duplicated tool ownership. VV-0373-POLICY-007 retires robots work throughout older drafts. Keep all other proof and consent gates.

**Failure check**  Two seats resume a partially searched event without claiming the same branch twice. A new original reopens the prior closure.

</topic>

<topic id="scope" wp="WP-0371" status="draft_ahead" summary="What the packet does and why">

# Scope

Packet 15 of Sourcebook, the last before stop 2 (the first version). Plan delivery row 15: "Agent tasks, task.next, task.answer, suggest, test reads | Proposals change no colour | 10, 14". Contract: `WP-0371_SOURCEBOOK_AGENT_TASKS_v1.json`. Written ahead on 2026-12-12 at 9687f5c on the operator's request; reviewed independently twice (review-1 and its recheck, review-2) but not lead-confirmed.

For a reader with no context:

- Since packet 10, an agent (another AI tool the operator runs) can hold a narrow key, a **seat**, and read Sourcebook's status and look things up through the `vv` client. It cannot change anything.
- This packet lets VoxVulgi **ask agents questions**: where else is she posted (`find_sources`), which event is this (`place`), what pictures are on this page I could not read (`read_page`), and, if a spike proves agents agree with VoxVulgi's own checks, is this source really hers (`check_source`).
- An agent claims a question for 30 minutes and answers with rows. Everything it adds starts **Proposed** and changes no colour or count until the operator accepts. Picture links it hands in go through the same checked path as the operator's own hand-ins (packet 14). A proposed source gets a small test read before it can be listed.
- Limits per seat and per day stop floods; over a limit the answer is TOO_MANY with the reset time. One button rejects everything a seat handed in on one day.
- After this packet comes stop 2: the operator tries packets 12 to 15 and says what comes next (Milestone 3).

</topic>

<topic id="current-state" wp="WP-0371" summary="Code facts read at 9687f5c (re-verify at start)">

# Current state at 9687f5c

- Seats: `config/agent_seats.json` and `agent_seats/<seat>.json` (`src-tauri/src/agent_seats.rs`); 4 seats, 3 enabled (enforced); limiter 2 a second and 60 a minute, exact sliding log keyed by seat name, cleared by a restart (`agent_bridge_guard.rs:871-924`); `SEAT_ALLOWED_COMMANDS = ["sourcebook.status","sourcebook.lookup"]` in code (:776-777); seat calls reach handlers with actor = seat name and `actor_verified` true.
- Not enforced: open tasks, per-answer caps, per-day caps, suggest caps, 20 proposed sources, reject a seat's day.
- Agent reads (`voxvulgi_walks/src/agent.rs`): two at once, status cached 5 s, lookup kinds source, subject, event, picture; status slots `tasks`, `waiting_for_operator`, `handed_in` null.
- `vv` (`product/crates/vv`): verify, rebuild, show; `doctor`, `sourcebook status [--for operator]`, `sourcebook lookup`; eight errors BAD_INPUT, UNKNOWN_ID, NOT_PERMITTED, TASK_EXPIRED, TOO_MANY, STORE_BUSY, NO_TASKS, APP_NOT_READY; TASK_EXPIRED and NO_TASKS point at "packet 15"; manifest description still says "no network".
- Registry: descriptors `{name, effect: Read|Write|Proof, max_input_bytes, summary}`; writes need operation_id; no schema objects; names and counts pinned by tests.
- Tables: no `sb_task`, `sb_opinion`, `sb_link` (packet 14 creates `sb_link`); `sb_source` states only listed and out_of_reach.
- Manual: "For agents: words, quick start" before "Safety copy and Facial folder"; pins in `wp0366Manual.test.ts`, `wp0367Manual.test.ts` and six contract tests.

</topic>

<topic id="research" wp="WP-0371" summary="Research basis">

# Research basis (checked 2026-12-12)

- Leases with expiry: AWS SQS visibility timeout (default 30 s, extend as heartbeat, release with 0, at-least-once so consumers are idempotent); Temporal activity task tokens (a retried attempt invalidates the old holder's token: the model for TASK_EXPIRED on a stale claim_id).
- Idempotency keys: Stripe (first response stored and replayed; a reused key with other parameters is an error).
- Proposed until accepted: Wikipedia pending changes (readers see the last accepted version); Hydrus PTR petitions (pending until a janitor approves; rejections not reported back: here the answer records them).
- Plan research basis: "done computed, never typed" (Anthropic notes on agent tools; studies of agent self-reports); command-line client first (MCP specification); operation ids reused on retry, expiring claims (Stripe, Temporal, SQS).
- round_3/agent_tooling.md: command table, seven row kinds, reply counts (taken, known, parked, refused with reasons), example session, never-list, spikes A3, A5, A6.

Selected: VoxVulgi-made tasks with 30-minute claims and a claim token; idempotent receipts by operation_id; proposals in their own tables; accept turns a proposal into a real row; per-day counters persisted.

Rejected: agents writing `sb_item`, events or placements directly (VV-0356-TD-011); agent tags and notes (plan Appendix F, not in version one); an MCP adapter (not in version one); per-seat allow-lists (WP-0366 "if ever").

</topic>

<topic id="scope-edges" wp="WP-0371" summary="Scope edges">

# Scope edges

In: tasks, answers, suggest, proposals, test reads, seat limits, reject a seat's day, vv client additions, manual topics 11 and 12, status slot `tasks`, the stop-2 summary.

Out: agent tags and notes; a second agent's check; contact sheets; an MCP adapter; a hidden start; "Mentioned, not listed" from fetched pages (open decision 5); shipping vv.exe unless decided.

</topic>

<topic id="red-team" wp="WP-0371" summary="Red team">

# Red team

| Risk or failure | Minimum control |
|---|---|
| An agent floods proposals or links | per-answer and per-day limits persisted across restarts; 20 proposed sources per subject; TOO_MANY with reset (A05, A06) |
| Agent claims turn colours green ("done" self-reported) | proposals change no colour (A07); only accepted rows and measured walks count |
| A stale agent answers a task another seat now holds | claim token; TASK_EXPIRED (A04, A05) |
| Retry duplicates rows | idempotent receipts by operation_id (A04) |
| Agent hand-ins bypass ticks or refused domains | the packet 14 hand-in path, same checks (A09) |
| A seat reaches operator-only commands | allow-list by exact names; refusal tests (A11) |
| Injected instructions in pages make an agent fetch in bulk | VoxVulgi fetches only handed-in picture links, under caps; agents cannot start fetching; never-list in the manual (A17) |
| Test reads hammer a proposed site | 15 requests each, 10 a day; tick and host gate apply (A10) |
| The operator cannot undo a bad day | reject a seat's day; accepted rows listed for undo (A08) |

</topic>

<topic id="spec-plan" wp="WP-0371" summary="Spec rules to write at start">

# Spec plan

VV-0371-POLICY: task kinds and questions; proposals and the colour rule; accept and reject; test reads; seat limits and TOO_MANY; reject a seat's day; agent hand-ins; the never-list; manual topics 11 and 12; stop 2. VV-0371-TD: sb_task, sb_opinion, proposed sb_source fields; claims and tokens; receipts; persisted per-day counters; allow-list growth; vv commands; amendments to VV-0366-POLICY-007, -009, -015 and VV-0360-POLICY-026.

</topic>

<topic id="microtask-plan" wp="WP-0371" summary="Microtasks, order and gates">

# Microtask plan

| MT | Owns | Starts |
|---|---|---|
| MT-01 | tasks, opinions, mentions, claims, answers, suggest, proposals, seat day, test reads, error codes, status slot | after lead-confirm |
| MT-02 | seat allow-list by name, persisted per-day counters, window-only refusals in src-tauri | after lead-confirm |
| MT-03 | vv task and suggest commands, error mapping, manifest description | MT-01 command stubs |
| MT-04 | proposals screens, reject a seat's day, New-tab questions line, manual topics 11 and 12 | MT-01 command stubs |
| MT-05 | spec S0, fixtures, spike A3 on the operator's 20 judged sources, agent session, build, hidden proofs, stop-2 summary | S0 with lead-confirm; S1 after MT-01 to MT-04 |

</topic>

<topic id="review-1" wp="WP-0371" summary="Independent review 1 and how it was applied">

# Review 1 (2026-12-12)

WP-0371 FAIL (1 blocker, 6 major, minors). Applied as `D-2026-12-12-wp0371-review-1`: proposals.decide and seat_day.reject window-only; TASK_EXPIRED and NO_TASKS as kernel codes mapped in vv; 'Mentioned, not listed' old-list half computed here, fetched-page half not in version one; test reads only on sites with a profile; typed-string round trips for agent text; spikes A3 and A5 as round_3 defines them; sb_opinion kinds limited to the plan's four; operation.get named as VV-0366-POLICY-007 does; the lookup amendment stated.

</topic>

<topic id="review-2" wp="WP-0371" summary="Recheck of review 1 and how it was applied">

# Review 2 (recheck, 2026-12-12)

Recheck FAIL (4 major, minors), applied as `D-2026-12-12-wp0371-review-2`: proposals controls without agent ids on installed profiles; 'Mentioned, not listed' in its own table sb_mention; agent picture fetches excluded from every count, book and colour until accepted; test reads need consent and live enablement; A11's operator-only list completed; proofs P20-P24.

</topic>
