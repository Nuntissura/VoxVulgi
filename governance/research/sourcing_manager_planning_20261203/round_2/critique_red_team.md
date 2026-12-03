---
file_id: sourcing-manager-planning-20261203-round-2-critique-red-team
file_kind: critique
updated_at: 2026-12-03
round: 2
target: round_2/SYNTHESIS.md (draft_v2)
authority: none (planning input)
method: read directive, synthesis, runtime and acquisition reports in full, greps in the other role reports; read-only reads in VoxVulgi source; no build, launch, script, network or credential file
---

<topic id="round-1-scorecard" summary="My twelve round 1 problems: fixed, partly fixed or not fixed">

# 1. Round 1 scorecard

| # | Round 1 problem | Verdict | Where | What remains |
|---|---|---|---|---|
| 1 | "Dug" gamed through agent-controlled inputs | Partly fixed | Method, "Claims never close anything" | Press depth is still agent-fed; adding work is free (problems 1, 4) |
| 2 | Months of queries; nothing closes | Partly fixed | Method arithmetic; decision 8 | Arithmetic is honest now, but the colour rule keeps everything amber (problem 2) |
| 3 | Agents as the clock | Partly fixed | Part 1; "What agents use" | VoxVulgi is named the clock, but no clock is designed (problem 5) |
| 4 | Account and home-connection risk understated | Fixed | Part 1 "The risk, plainly"; questions 5, 6; decision 14 | Agents' own browsing outside VoxVulgi (problem 4) |
| 5 | Database loss | Partly fixed | Appendix E; packet 5; gate G3; decision 4 | Scope, order and proof of the journal (problem 7) |
| 6 | Vault rewrite | Fixed | Appendix B; decision 13; packet 4 proof | — |
| 7 | One all-powerful token | Partly fixed | Appendix F | Fix lands in packet 7; open all through Milestone 1 (problem 9) |
| 8 | Shared lock, one lane, orphan window | Partly fixed | Appendix E crash steps; decisions 1, 2 | Decision 2 contradicts the crash table; UI wait (problems 6, 8) |
| 9 | Migration | Fixed | Migration | 1.48 M files still unexplained; engine function for an adopted item open |
| 10 | Facial hand-off holes | Fixed by removal | Part 1; Appendix B | Returns with the hand-off packet |
| 11 | R7 weakened | Partly fixed | Questions 2, 4; decision 4 | New pictures may keep today's names (problem 6) |
| 12 | Fetch and session security | Partly fixed | Appendix D; Appendix F | Fixes are opt-in and late; `csp: null` and plain-text sessions have no packet (problems 9, 10) |

Correction to my own round 1 table: I wrote "redirects off at `image_batch.rs:313`". That holds only when a fixture origin is set (`:311-314`). Acquisition's finding is right: live crawls follow redirects.

</topic>

<topic id="top-ten" summary="Ten remaining problems, ranked, with fix and owner for round 3">

# 2. Top ten remaining problems

**1. Version one's dig loop may have almost nothing to walk, and Part 1 shows a state it cannot reach. Critical.**
Of three first sources: kpopping answered 403 to an automated fetch today (acquisition); press is not walked at all, "agent supplies article links; VoxVulgi extracts" (`acquisition.md:87`), yet the synthesis arithmetic lists "press, whole back catalogue, 13,680 pages" as a walk; the third is a wiki file list. The mock says "walked 14 sources … 3 events are now Dug". For the first subject, 21 fan accounts are imported and decision 6 keeps every event they touch amber.
Fix: before G0, with the operator's yes, one control-page request per candidate site; choose three that answer. Redraw the mock as the first subject will really look. Say in Part 1: "for a subject with known fan accounts, nothing turns green in version one". Say that press pictures arrive only when an agent finds the article.
Owner: acquisition + workflow + lead.

**2. The colour rule carries no information. High.**
"Weakest kind, no exemption" plus "Not started: no source of that kind is listed" is undefined for the five or six kinds with no source. Read one way, every event is Not started for ever. Read the other way, a kind with no source is ignored and a short source list goes green. With fan accounts listed, everything is amber, so the operator cannot tell "all reachable sources finished" from "nothing done". One unfetchable link (agents will hand in X post links) also holds a cell amber until the operator clears it.
Fix: two signals per event. Colour = sources VoxVulgi can walk. Beside it, plain counts: "out of reach: 4 fan accounts", "no source known: community, partner". Links on refused hosts park as "out of reach" and do not hold the colour.
Owner: workflow + UI.

**3. An incomplete source list cannot be detected; "Dug, 3 sources" reads as done. High.**
The only checks are agents' find-sources tasks and the operator's "I found one you missed". Both are claims; nothing is measured.
Fix: one measured counter, no new fetching: hosts and handles that walked pages credit or link to, and hosts in the old ledgers (8,623 links, 705 source rows), that are not on the source list. Show "mentioned, not listed: 12" beside the label and feed it to find-sources tasks.
Owner: workflow + acquisition + data model.

**4. Adding work is free, so junk floods the operator. High.**
"Add a source: applies at once; cells drop to Partly"; removal needs the operator's tick. One confused or injected agent turns the whole book amber and leaves hundreds of ticks. A test-walk is a request to an agent-chosen host, so "no command reaches the network" is not strictly true. `sourcebook.suggest` works outside any task. Seat limits exist without numbers. `check_source` asks an agent to judge the right person from eight thumbnails; that is unreliable, and version one has no other identity check, so question 11's default ("only subjects you added") cannot be carried out. Finding sources also means agents browse with their own tools from the home connection, outside every budget.
Fix: suggested sources sit in a pen and change no colour until a VoxVulgi test-walk on a shipped profile measured pictures, or the operator accepts. Numbers: at most 10 sources and 50 links per task, a daily cap per seat, bulk reject by seat. Drop `suggest` outside tasks or cap it hard. Reword question 11 or move it later. Manual never-list: no local fetching of target sites; discovery through hosted search only.
Owner: agent tooling + workflow.

**5. VoxVulgi is the clock, but no clock exists. High.**
Runtime: "no thread, no lane, no timer". The synthesis: "the next slice is queued only after the last ends", waiting is "a row with a wake time", walks repeat weekly. No role says what queues the next slice, wakes a hold or starts the weekly walk (grep over four role reports: nothing). If it happens only when the page or an agent calls, digging stops after one slice (200 pages or 10 minutes) while VoxVulgi sits minimised. "About a week in the background" then is not true.
Fix: name the driver. The existing 60 s maintenance tick is the candidate; that is an edit to a worker file, which "Milestone 2 edits only the crawler file" forbids. Decide and correct that sentence. Proof: an untouched minimised app completes a three-slice walk.
Owner: runtime + architecture.

**6. The capture path for new pictures is unresolved, and with it the hash names. High.**
Decision 2: the engine keeps its capture transaction and Sourcebook writes side rows afterwards. Runtime's crash table: journal line, rename to hash name, then "library item plus side records, one transaction". They cannot both hold (round 3 item 1 admits it). Runtime's fallback: "if Milestone 2 keeps today's file names…". Today's crawler writes `<host>/images/<url stem>_<hash start>` in a per-job folder with a manifest of page and picture URLs beside the files. Part 1 promises meaningless names for new pictures.
Fix: settle before G2, as its own gate. If today's names stay in version one, Part 1 must say so. The crash-step proof (crash after steps 1, 2, 3) stays in packet 7 either way.
Owner: data model + architecture + runtime.

**7. The journal is not yet enough to rebuild. High.**
- Scope: only Sourcebook and annotation writes. Library items, subscriptions, deletions on the old page and today's favourites file are not in it. Part 1's "a safety copy of everything VoxVulgi knows" overstates.
- The G3 drill proves a readable folder tree. Getting the book back into the app ("a file a fresh VoxVulgi can import") is in no packet. Journal lines are keyed by library item id; a rebuilt library issues new ids.
- A picture deleted on the old page is not journaled, so a rebuild brings it back and a later dig fetches it again.
- Order: the line is written first, outside the lock, by whichever thread saves. Two writers on one wide `sb_item` row (the operator hides a picture while an agent's placement answer lands) lose one update, and journal order can differ from commit order, so the start-up "re-apply the tail" can flip a value silently.
- Repair "redo 3 and 4": the journal line is flushed per line, the staging file is not. After a power cut the file can be short and still be renamed to the hash name.
- Second copy on C:: when written, and what happens to a save when either copy fails, is unstated.
- Adoption lines must not replay at start-up: 5,300 link operations in start-up, or impossible once the old tree is removed.
Fix: say "Sourcebook facts" in Part 1. Key lines by sha256 or path, never by item id alone. Field-level lines with a per-record version, checked in the write. Journal hide-on-delete from the old page. Re-hash the staging file in repair. The rebuild tool checks each file exists. Extend the drill: fresh profile, import, same counts, notes, tags and events on screen. A journal-against-database compare the operator can run.
Owner: data model + runtime.

**8. The existing write lock and the operator's own actions. Medium-high.**
Decision 1 accepts that a save can wait about a minute behind a root rebind. No role states that save commands run off the window thread; if they do not, that minute is a frozen window, a failure VoxVulgi has had before. The retry (3 tries, 100 to 400 ms) and the 200-row chunks have no stated ceiling for the reverse direction (cancel and queue pause waiting behind a bulk confirm of 456 events or an adoption). "Name the wait that reopens it" is still open.
Fix: state it as a rule and a proof: every Sourcebook save is asynchronous; the window stays responsive during a forced 60 s lock hold. Numbers for the packet 0 spike: 95% of single saves under 300 ms while a dig slice and a YouTube refresh run; a chunk holds the lock under 250 ms; otherwise decision 1 reopens.
Owner: runtime + architecture.

**9. Bridge: everything stays open through Milestone 1. High.**
Checked: every reply sends `Access-Control-Allow-Origin: *` (`lib.rs:372`); `navigate`, `snapshot` and `dump` need no token (`surreal_desktop_bridge.rs:88-90`). The fixes come in packet 7. Meanwhile packet 2 adds a tag and note write class that works in Safe Mode, under the one full token with a self-declared actor, and the operator starts keeping notes.
Fix: a small packet before packet 2: token on every POST of the normal profile, Origin and Host check, body cap. Project instructions that document token-less `navigate` and `snapshot` must change in the same packet. Seats can stay in packet 7.
Owner: agent tooling + architecture.

**10. Crawler defects: fixed before the first dig, but opt-in, and thinly proven. Medium-high.**
The six fixes share packet 7 with the first live fetch, so order inside the packet matters. Its rollback says "crawler options default to today's behaviour": the operator's existing image jobs keep following redirects, sending a supplied cookie to every host (`image_batch.rs:2026-2038`, checked) and fetching private addresses. The named proof covers three of six (429, challenge page, private-address redirect); none for the pause between pictures, the 403/429 skip, "no cookie sent" or the full-decode check. The guard's name-resolution gap is stated, not closed. Packet 7 also holds the gates crate, seats, five commands, the client, three profiles and a live canary. No packet sets a content policy (`csp: null`) or protects saved sessions.
Fix: split. 7a: safety fixes on by default for every crawl (guard, redirects, cookie bound to its host), one fixture proof per defect. 7b: dig loop and canary, only after 7a's proofs. 7c: seats, tasks, client. Give the content policy a packet before scraped captions are shown; the 184 caption-derived event labels arrive in packet 4.
Owner: acquisition + architecture.

</topic>

<topic id="silent-limits" summary="What version one cannot do and Part 1 does not say">

# 3. What version one cannot do and Part 1 does not say

- For a subject with known fan accounts, no event turns green.
- One of the three sites already refuses automated fetching; press needs an agent to find each article.
- No identity check: other members' pictures from group events come in.
- No near-duplicate detection: the same picture in two sizes shows twice.
- Most adopted pictures land under "No event yet" (92 ledger rows carry an event id). The risk table says "said up front"; Part 1 item 6 does not.
- The safety copy covers Sourcebook facts, not the existing library or subscriptions, and restoring into the app is unproven.
- New pictures may keep today's file names (problem 6).
- Archiver pictures and videos join a book only by hand.
- Digging continues only while something drives it (problem 5).

</topic>

<topic id="claims-checked" summary="Claims verified this round">

# 4. Claims I checked

| Claim | Result | Evidence |
|---|---|---|
| Redirects followed in live crawls | Confirmed; off only with a fixture origin | `image_batch.rs:311-314` |
| Cookie attached whatever the host | Confirmed in the request helper | `image_batch.rs:2026-2038` |
| No private-address check | Confirmed; the only origin test is the fixture one | `image_batch.rs:2041-2045` |
| Bridge sends a wildcard cross-origin header | Confirmed | `src-tauri/src/lib.rs:372` |
| `navigate`, `snapshot`, `dump` are token-less routes | Confirmed (flag `false` in the route table) | `surreal_desktop_bridge.rs:88-90` |
| Press is walked by VoxVulgi | Contradicted inside the plan: links come from agents | `round_2/acquisition.md:74, 87` against the synthesis arithmetic table |
| Something queues the next slice and the weekly walk | Not found in any role report | grep in architecture, workflow, data model, agent tooling; `runtime_reliability.md:15` |
| Decision 2 and the crash table agree | No | synthesis decision 2 against `runtime_reliability.md:106` |
| Journal covers everything | No: Sourcebook and annotation writes only | `data_model.md:121`; `runtime_reliability.md:93` |
| Seat limits have numbers | No | `agent_tooling.md:137` |
| Scraped text absent from Milestone 1 | Contradicted: old event labels enter in packet 4 | `ui_frontend.md:215` against decision 7 |
| Workflow's thoroughness steps match decision 8 | No: the role report still lists weekly searches | `round_2/workflow.md:124-127` |

Not checked (needs a run or the network): the 403 from kpopping; whether save commands run off the window thread; lock wait under load; whether the crawler resumes from a cursor.

</topic>
