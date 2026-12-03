---
file_id: sourcing-manager-planning-20261203-round-3-agent-tooling
file_kind: research_report
updated_at: 2026-12-03
role: agent-tooling designer
round: 3
---

<topic id="decisions" summary="Final decisions for agent tooling">

# Agent tooling, round 3 (final)

## Decisions

1. **Bridge hardening is its own packet, before packet 2** (the first packet that registers a new bridge-callable write). It carries the seat mechanism with an empty allow-list; the agent packet adds the five names.
2. **Token on `navigate`, `snapshot`, `dump` on every profile**, so headless proofs test the production rule. The two freeze routes stay token-free.
3. **No wildcard cross-origin header.** Origin must be absent or the app's own; Host must be the loopback address and port.
4. **Five commands stay.** `sourcebook.suggest` stays, hard-capped (M12 needs it).
5. **Direct picture links with their page of origin are a row kind, `picture`.** This is the long-tail path.
6. **A proposed source changes no colour** until VoxVulgi's test walk shows it is about the subject or the operator accepts it (M8).
7. **Correction:** "no command reaches the network" becomes "no agent call fetches anything or sets a pace; hand-ins cause VoxVulgi's own guarded, paced fetches later, inside the caps below".
8. **Seat files live in app data** (`agent_seats/<seat>.json`); VoxVulgi keeps only a hash. It is the same trust zone as the full token.
9. **`check_source` ships only if its spike passes.** Tag and note writes get no seat access in version one.

</topic>

<topic id="bridge-hardening-packet" summary="M5: exact route changes, affected flows, authority text">

## Bridge hardening packet (M5)

**Route changes** (`T/` = `product/desktop/src-tauri/src/`):

| Route | Today | After |
|---|---|---|
| POST `/agent/navigate`, `/agent/snapshot`, `/agent/dump` | No token (`T/surreal_desktop_bridge.rs:88-90`) | `bridge_token` in the body, all profiles |
| POST `/agent/command` | One token, plain compare (`:459`) | Full token (constant-time compare) or `seat_key`; a seat passes only the allow-list |
| POST `/agent/ui_audit`, `/agent/ui_action` | Full token | Unchanged; seats refused |
| POST `/agent/freeze_event`, `/agent/freeze_dump` | No token | No token; `freeze_dump` at most one per 10 s |
| Headless-only POST routes | No token, refused on the normal profile | Unchanged (the offline-installer test calls one) |
| GET routes | No token | Unchanged |
| Every request | No Origin or Host check (`T/lib.rs:324-339`) | Host must be loopback and port; Origin absent or the app's own |
| Every reply | `Access-Control-Allow-Origin: *` (`T/lib.rs:372`) | Header only for the app's own origin, echoed |
| Every request | Body cap on three routes only (`T/lib.rs:341-354`) | 16 KiB, 128 KiB on `/agent/command`; 16 connections at once |

The freeze routes keep no token because they must work when the app is broken, they append only bounded diagnostics, and a local program able to call them can read the token file anyway. The Origin check shuts out web pages.

**Who calls these routes today (grep over scripts).** No repo script calls `navigate`, `snapshot` or `dump`. `vv_freeze.ps1:52,56` calls `freeze_dump`; `vv_watch.ps1:347,358` calls `health` and `state`; the offline-installer test calls `command`, `health`, `state`, `capabilities` and the localization proof; the WebView worker posts `freeze_event` (`freezeDetector.worker.ts:175`). None of these changes. What changes is every agent that follows the documented curl example.

**Text that must change in the same packet:**

- `CLAUDE.md` and `AGENTS.md` lines 150-152 (endpoint table) and 173-177 (example); identical in both today, and must stay so.
- `build_rules.md:21-23`; `PROJECT_CODEX.md:99` (tells agents to call `navigate` to open the manual); `PRODUCT_SPEC.md:531-532`.
- `agentManual.json` endpoint entries; route descriptions and the token-flag test in the bridge file (`:88-90`, `:969-971`).

**What the authority text must then say:**

```text
[VV-BRIDGE-001] Every POST route except /agent/freeze_event and /agent/freeze_dump
  requires bridge_token in the JSON body. GET routes need none.
[VV-BRIDGE-002] The bridge answers only when Host is 127.0.0.1:<port> or localhost:<port>
  and Origin is absent or the app's own. It sends no wildcard cross-origin header.
[VV-BRIDGE-003] On the operator's normal app, navigate, ui_action and a snapshot with
  scroll_top change what the operator sees. Use them only when the operator asked for a
  live look in this session; otherwise use an isolated --agent-headless profile.
[VV-BRIDGE-004] A seat key reaches only the sourcebook commands listed by capabilities,
  operation.get for its own operations, and GET routes. Sourcing agents use the vv client
  and their seat; they never read agent_bridge.json.
[VV-BRIDGE-005] A seat's actor is the seat name. With the full token, actor_id is
  self-declared and is recorded as unverified.
Example: TOKEN from the PID-checked agent_bridge.json, then
  POST /agent/navigate {"bridge_token":"…","page":"video_ingest"}
```

Proof, on an isolated profile: each changed route refuses without a token and passes with it; a foreign Origin is refused; the freeze worker keeps reporting; a seat is refused every command outside the allow-list.

</topic>

<topic id="seat-limits" summary="M8: seat limits with numbers and the pen">

## Seat limits (M8)

| Limit | Value |
|---|---|
| Seats | 4 may exist, 3 enabled at once |
| Requests per seat | 2 a second, 60 a minute, reads included |
| Open tasks per seat | 2; claim 30 minutes, compared when read |
| Rows per call | 200 |
| Per task answer | 10 `source`, 50 `picture` or `page`, 40 `placement`, 8 `opinion`, 5 `event`, 1 `remark` of 500 characters |
| Per seat per day | 30 `source`, 1,000 `picture`, 200 `page`, 400 `placement` |
| Proposed sources waiting, per subject | 20; beyond that `TOO_MANY` until the operator clears some |
| Test walk of a proposed source | 1 listing page and 8 pictures; 20 test walks a day in total |
| Pictures from a host nobody accepted yet | first 50 fetched, the rest parked until the operator accepts the site |

Over a limit: `TOO_MANY`, naming the limit and its reset time. One operator button per seat: "Reject everything this agent handed in today". Sourcebook never fetches provider hosts (YouTube, Instagram, TikTok): a `source` row there becomes a proposal to link the subscription to the subject (M1); a `picture` row there is refused. Per-host pacing belongs to acquisition and runtime.

</topic>

<topic id="command-table" summary="Final command table, row kinds, where each row is stored">

## Final command table

| Command | Purpose | VoxVulgi records |
|---|---|---|
| `sourcebook.status` | Counts, my tasks, what waits; `--for operator` in plain lines | nothing |
| `sourcebook.lookup` | Read subjects, events, sources, links, pictures (filter, fields, cursor) | nothing |
| `sourcebook.task.next` | Take one judgement task | seat, expiry |
| `sourcebook.task.answer` | Hand in rows for a task (`--more`, `--give-up`) | every row, seat, operation |
| `sourcebook.suggest` | Hand in rows without a task | same; stored as a closed task of kind `unasked` |

Task kinds: `find_sources` (starts from the measured "mentioned, not listed" names), `place`, `check_source`, `read_page` (also used when the operator pastes a link or screenshot for an event).

| Row | Fields | VoxVulgi does | Stored in (proposal to data model) |
|---|---|---|---|
| `picture` | `url`, `page_url` (required), subject, event?, credit? | Fetches it paced, guarded, without cookies; fetches each distinct page once and checks the link is on it (origin "seen" or "claimed"). Never changes a colour | `sb_link`, then `sb_capture` |
| `page` | `url` | Extracts it with a shipped profile; otherwise makes a `read_page` task | `sb_link` |
| `source` | `url` or handle, kind? | Proposed; test walk; listed only when shown to be about the subject or accepted | `sb_source`, state `proposed` |
| `placement` | item, event | Applied, marked as an agent's opinion, unconfirmed | `sb_item` |
| `opinion` | source, right / mixed / wrong | "Mixed" or "wrong" raises checking; "right" changes nothing | `sb_source` |
| `event` | name, date, place, `evidence_url` | Added as unconfirmed | `sb_event` |
| `remark` | text | Shown; closes nothing | task answer only |

Each reply lists, per kind: taken, known, parked, refused with a reason (`provider_host`, `private_address`, `over_limit`, `bad_url`). Errors stay eight: `BAD_INPUT`, `UNKNOWN_ID`, `NOT_PERMITTED`, `TASK_EXPIRED`, `TOO_MANY`, `STORE_BUSY`, `NO_TASKS`, `APP_NOT_READY`.

</topic>

<topic id="manual-outline" summary="Manual chapter outline including Milestone 1 screens">

## Manual chapter outline (R14)

One fragment file beside the existing manual; `vv manual sourcebook` prints only it. Each screen topic has four parts in at most 1,200 characters: what it is for; what you can do; what it never does; how an agent reads it (page id, declared action ids). Each packet ships its topic.

| # | Topic | Packet |
|---|---|---|
| 1 | Pictures: grid, viewer, slideshow, favourite, hide | 1 |
| 2 | Agents and the bridge: tokens, seats, never moving the operator's screen | hardening |
| 3 | Tags and notes; suggested tags stay out of search until accepted | 2 |
| 4 | Subjects and books; linking an archived subscription to a subject | 3 |
| 5 | Calendar: add an event, unconfirmed events, pictures on events | 4 |
| 6 | Safety copy and "Make a readable copy" | 5 |
| 7 | Bringing in an old job | 6 |
| 8 | Dig, the colours, "out of reach", Waiting | first source |
| 9 | While you were away; what to do with agents ("do Sourcebook tasks") | landing screen |
| 10 | For agents: the words; quick start | agent packet |
| 11 | For agents: what you may hand in, what VoxVulgi does with it, the limits | agent packet |
| 12 | For agents: errors with the next move; the never-list | agent packet |

Never-list: no fetch scripts or bulk downloads; for a site with no profile, hand in direct links with their page or propose the source; browse with hosted search and fetch tools where possible, at reading pace, never through the operator's signed-in accounts; no `navigate`, `snapshot` or `ui_action`; no file moves; no cookie, token or seat files. VoxVulgi cannot enforce the browsing rule; it shows links handed in per seat and host so bulk scraping is visible.

</topic>

<topic id="agent-session" summary="One agent session in version one, start to finish">

## An agent session in version one

VoxVulgi is open (minimised is fine). The operator made seat "agent-1" once in Options and tells an agent: "do Sourcebook tasks".

```text
$ vv doctor
{"app":"0.2.x","seat":"agent-1","ok":true}
$ vv manual sourcebook            (topics 10-12)
$ vv sourcebook status
{"tasks_waiting":6,"mine":0,"waiting_for_operator":1}
$ vv sourcebook task next
{"task":"T-41","kind":"find_sources","subject":"Karina","event":{"id":"E-0417","date":"2025-04-26"},
 "know":{"sources":3,"pictures":41},"mentioned_not_listed":["fansite-a.example","@handle_b"],
 "answer_with":["source","picture","page","remark"],"expires_s":1800}
  (agent reads pages with its own hosted tools)
$ vv sourcebook task answer T-41 --from-file rows.json
{"source":{"proposed":2,"known":1},"picture":{"taken":38,"known":4,"parked":0},
 "page":{"taken":1},"refused":[{"row":7,"why":"provider_host"}],"task":"done"}
$ vv sourcebook task next
{"task":"T-42","kind":"place","items":20,"candidates":[…],"answer_with":["placement","remark"]}
$ vv sourcebook task answer T-42 --from-file rows.json
{"placement":{"taken":17},"task":"done"}
$ vv sourcebook task next
{"error":"NO_TASKS","msg":"Nothing waits for an agent.","next":"status --for operator"}
$ vv sourcebook status --for operator
VoxVulgi took 38 picture links and 2 proposed sources from agent-1. 31 pictures fetched so far.
2 proposed sources wait for a test. 17 pictures placed as agent's opinion. Nothing closed by an agent.
```

When no agent runs, VoxVulgi keeps its own walks; the landing screen says "6 questions wait for an agent".

</topic>

<topic id="critic-answers" summary="Round 2 critic points aimed at agent tooling">

## Critic points

| Point | Answer |
|---|---|
| Red team 4: adding work is free; no numbers; `suggest` outside tasks | Accept. Proposed state, numbers, bulk reject. `suggest` kept, capped (M12) |
| Red team 4: `check_source` unreliable; agents browse from the home connection | Opinion only, spike A3 decides. Browsing: advice plus visibility |
| Red team 9, scope "bridge leak": holes open through Milestone 1 | Accept. Hardening before packet 2 |
| Red team 9: token on every POST | Change. Freeze routes excepted, reason given |
| Red team 3: incomplete source list | `find_sources` carries the measured names |
| Scope, R12: a site with no profile | Row `picture`; never-list |
| Operator advocate: what do I do with agents; agents propose events | Topic 9; `event` row; `read_page` from a pasted link |

</topic>

<topic id="appendix-text" summary="Final Appendix F text, under 400 words">

## Appendix F. Agent tooling (final text)

**What agents get.** Five commands through a small client (`vv`): `sourcebook.status`, `lookup`, `task.next`, `task.answer`, `suggest`. No call fetches anything or sets a pace. Agents answer four kinds of question: find sources, place pictures, judge a source from eight samples, read a page. They hand in rows: picture links with the page they came from, pages, sources, placements, opinions, events, remarks.

**What VoxVulgi does with a hand-in.** It fetches picture links itself, paced and guarded, and checks the page of origin once. This is the path for every site without a profile and replaces the old throwaway scripts. A proposed source is test-walked and changes no colour until it is shown to be about the subject or you accept it. Placements show as an agent's opinion. Nothing an agent says closes anything.

**Limits.** Three seats at once; 60 calls a minute; 2 open tasks; per day 30 sources, 1,000 picture links, 200 pages, 400 placements; 20 proposed sources waiting per subject; the first 50 pictures from a site nobody accepted, the rest parked. One button rejects everything a seat handed in today.

**Bridge hardening, an early packet of its own.** Verified holes: `navigate`, `snapshot` and `dump` need no token; every reply carries a wildcard cross-origin header; one token reaches destructive commands; actor names are self-declared. Fix: token on those routes; Origin and Host check; body and connection caps; seat keys limited to the five commands, actor taken from the seat. The freeze-report routes stay token-free so they work when the app is broken. The agent instructions in the repo and the built-in manual change in the same packet.

**Honest limits.** Any program of the same Windows user can read the full token file; seats stop mistakes and injected instructions, not a program that goes looking. VoxVulgi cannot control how an agent browses with its own tools; it shows what each seat handed in. VoxVulgi must be open; agents cannot start it.

**Manual.** Twelve short topics: eight screens, one on agents and the bridge, three for agents. It replaces the 255 KB rule spec.

**Not in version one.** Contact sheets made by VoxVulgi, agent tags and notes, a second agent's check, learned site profiles, an MCP adapter, a hidden start.

</topic>

<topic id="spikes" summary="Spikes owned by agent tooling, with pass values">

## Spikes I own

| # | Measured | Passes when |
|---|---|---|
| A1 | Origin and Host the WebView worker sends on `freeze_event` (isolated run, throwaway build) | One constant Origin over 20 posts; with the wildcard header removed, `worker_alive` rows still arrive at least every 35 s for 5 minutes |
| A2 | 200 `jobs_overview` reads at 2 a second against a hidden-window instance, then (with the operator's yes) the minimised normal app | 100% answered, 95% under 300 ms, no `freeze_detected` row |
| A3 | `check_source` on 20 sources the operator already judged, eight thumbnails each | 18 of 20 agree; otherwise the kind is dropped |
| A4 | Page-of-origin check on 200 picture links from 5 sites | Link found on its page for 70% or more; otherwise origin is always "claimed" and the page fetch is dropped |
| A5 | One scripted session of 10 tasks on fixture data | At most 600 tokens of tool traffic per task; zero scripts; zero `navigate` calls |
| A6 | Receipt folder after 1,000 writes | `operation.get` 95% under 50 ms; sets retention (start value 90 days) |

Unverified: the app's exact Origin string (a code comment says `http://tauri.localhost`; A1 settles it). All limits are start values until A5 and the first live week.

</topic>
