---
file_id: sourcing-manager-planning-20261203-round-1-critique-scope-feasibility
file_kind: critique
updated_at: 2026-12-03
role: scope, feasibility and sequencing critic
round: 1
reviews: round_1/SYNTHESIS.md (draft_v1)
authority: none (planning input)
---

<topic id="verdict" summary="Short judgement and what was checked">

# Verdict

The draft is a good description of the finished system and a poor first delivery. It front-loads plumbing (12 crates, 6 seams, a writer queue, a receipts table, a new job lane) and back-loads the two things the operator complained about: agents stay shallow, and the same tools are rebuilt. Those are first addressed at the ninth packet (0364). Milestone A shows old data in new screens; it changes nothing about how agents work.

Checked for this critique: the seven files named in the task; `product/engine/src/surreal_trial.rs:1-359` (read directly); digest 02 folder table and counts; digest 04 and 06 by search. Not checked: tag table field shapes, vault file shapes, `Lane::claim`, bootstrap tolerance for extra tables, any cargo behaviour (no cargo run). Those stay UNVERIFIED below.

</topic>

<topic id="top-ten-corrections" summary="Ranked corrections, each with the concrete change">

# Ten corrections, ranked

1. **Move the depth loop forward as one thin vertical slice.** Change: after subjects, calendar and gallery, the next packet is one family end to end on a fixture site, then one real gallery site: work order → VV enumerates → VV fetches → captures on the event → cell state computed → `close` refused without evidence. Reuse the existing image crawler and its `ImageAcquisition` seam. Everything else in sections 7 and 8 grows from that slice.

2. **Settle "is a captured picture a library item?" (T1, D15) before any packet contract.** The architecture report says yes (A7); the synthesis says a new record with a link. This decides whether there is one gallery or two for the whole delivery, whether tags reach videos, and whether existing archiver output appears in a subject's book (R6). Change: make it a decision gate in WP-0356, backed by reading the existing provenance tables, not a round-2 question.

3. **Split WP-0357.** It holds workspace, store port, command registry, a new gate class, job executor, new lane, single writer, receipts table, Subjects, client and manual. Only Subjects consumes any of it, so the executor, lane, writer and receipts are unprovable there and contradict the draft's own rule "no crate before its consumer". Change: each seam ships in the packet that first uses it (table in `lean-packet-list`).

4. **Cut the crate count for the first delivery to four.** See `crate-plan`. One capture write touches item, capture, publication, source, cell and cursor in one transaction; six "table-owner" crates cannot own one atomic write (T6 is this problem). The transaction boundary is the crate boundary.

5. **Do not write the Obsidian vault in the first version.** D4 puts a vault rewriter in the third packet; nobody has read the four file shapes, and two other writers exist (the weekly timeline skill, Facial's `timeline-ledger propose-*`). Change: read-only, idempotent import first; write-back is a later packet behind a gate (shapes inspected, operator answer to question 2, skill changed to propose into VV).

6. **Adoption is ledger-driven, never a folder walk.** The 2.4 million files are mostly scratch and review batches. The real library is about 4,105 accepted + 544 rejects + 656 sub-1080 stills and about 175,000 frames in one flat folder (digest 02). Change: section 10 step 2 becomes "register only files named by the ledgers; re-hash those; never enumerate the job tree". Stills first (about 5,300 files), frames later, scratch never.

7. **Reuse the existing Images lane and receipt files before adding new ones.** A new lane adds a 1-second claim loop and edits `Lane::claim` and `jobs.rs` while WP-0351..0354 are open. Dotted commands already have idempotent receipt files read by `operation.get`. Change: first slices run on the `image_archive` track and the existing receipt wrapper; a dedicated lane and a receipts table need measured contention or volume first. (Lane reuse is UNVERIFIED until `Lane::claim` is read.)

8. **Remove the VV review sheet and suggestion commands from the first version.** Facial already has `review_montage`, `review_claim`, `review_decide`, `review_export`. Section 4 says "VV shows results, not a sorter"; section 5 then builds a sheet renderer, reason codes and a `face` mode. That is the third sorter the operator refused (R2). Change: pre-screening happens in Facial on a hand-off view; revisit only if Facial's montage cannot serve agents.

9. **Defer the mechanisms that guard against failures not yet observed in VV:** blind second pass, expected-yield "thin" model, hash chain, fencing numbers, learned site profiles, Depth/Flow dials, dig windows. Each has an open question behind it (T17, no data) or no named verifier. Keep the cheap honesty check: any URL the operator drops that VV lacked reopens the cell.

10. **Add the missing delivery controls:** decision gates, a rollback point, and an explicit out-of-first-version list (`missing-delivery-controls`). Also back up operator-written data in the packet that creates it: notes and tags arrive in 0361 but the first export is in 0365.

</topic>

<topic id="crate-plan" summary="Minimum crates and the store seam check">

# Crate plan

**Minimum that still honours "no more large crates":**

| When | Crate | Content |
|---|---|---|
| Subjects packet | `voxvulgi_store_api` | store trait, typed errors, shared ids, dates, target reference (kernel folded in until a second consumer needs it alone) |
| Subjects packet | `voxvulgi_sourcebook` | all Sourcebook records, schema, rules, commands; pure; split at about 5,000 lines along transaction boundaries |
| Subjects packet | `voxvulgi_sourcebook_host` | engine adapter and registration; only crate naming the engine |
| Tags packet | `voxvulgi_annotations` | tags and notes; a real second consumer (archivers) |
| First fetch | `voxvulgi_gates` | host pacing only at first |
| First agent loop | `vv` | client |
| Frames | `voxvulgi_measure` | decode, perceptual hash, blur |

Four at the first milestone, seven at the end of version one. No crate over the size rule; the split rule stays as written.

**Seam check against source.** The "one engine file, about 60 lines" claim holds for line count only:

- `query` is `pub(crate)` and returns `Result<Vec<Value>, String>` (`surreal_trial.rs:285`). A typed `Conflict` or `Timeout` means string-matching three message shapes (`:311-334`) or editing the client.
- A write is sent once; a 60 s timeout leaves the outcome unknown (`:8`, `:296`). Safe re-send needs caller-made ids on every row, but the data model gives capture, probe and lead ULIDs.
- The process-wide `writes` mutex (`:145`) is not mentioned by the draft. If the Sourcebook writer takes it, bulk work queues behind root-rebind (about a minute) and job claims; if not, there are two serialisers.
- The engine must depend on the new crate, so the engine and desktop lockfiles change. Section 9 says they are untouched.
- New crates are tested under a new workspace lockfile but shipped under the desktop lockfile; versions can differ. Proof must include the governed `-CoreOnly` build and a `cargo tree` diff.
- Digest 05 says the store timeout is 20 s; the source says 60 s.

</topic>

<topic id="lean-packet-list" summary="Corrected order with dependencies, visible result and proof">

# Leaner packet list

No existing engine code moves in any packet below. Proof column: H = obtainable on an isolated `--agent-headless` profile; O = needs the operator.

| # | Packet | Needs | Operator sees at the end | Proof |
|---|---|---|---|---|
| 0 | Decisions, spec edits, spikes S1–S8 | — | Illustrated plan page; spike results | governance + spike evidence |
| 1 | Subjects; store port; 3 crates; registry fall-through; bookkeeping gate class; manual stub | 0 | New page; add a subject in the UI or by agent, same row | H: command → independent row read → audit, snapshot |
| 2 | Calendar v1: past and announced events, uncertain dates, quick add, list + year strip; read-only import of the 456-row registry and the vault | 1, S4 | Karina's timeline; add a future event (R8) | H, on copies of the import files |
| 3 | Gallery v1: grid + large viewer over images **already in the library** | 0 (T1), S2 | Real gallery on existing pictures (R17 starts) | H, if S2 passes; else O |
| 4 | Tags and notes on pictures and videos, with export file | 3 | Tag and note under a picture and a video (R9, R10) | H: same command, two target kinds |
| | **Milestone 1: see and annotate** — no migration, no network, no new lane | | | |
| 5 | Adopt job 0007 stills from ledgers, in place | 2, 3 | Old pictures by event; large "unplaced" shelf; mismatch report | H: job folder read-only, rows in isolated profile |
| 6 | Dig loop slice: sources, probes, cells, work orders (`next`, `close`, `status`, `lead.add`), one enumerate adapter, minimal host pacing, `vv` client | 2, S5 | Coverage bar per event that changes only on evidence | H: fixture server; `close` refused without evidence |
| 7 | Fetch: staging, checks, opaque store, mapping export, Inbox | 6 | New pictures land on an event; "12 new" | H fixture + one bounded live canary |
| 8 | Holds, breaker, status strip, pause | 7 | "Blocked: site X until 14:20"; pause button | H: fixture returning 429 and a challenge page |
| | **Milestone 2: first honest dig — end of version one** | | | |
| 9 | gallery-dl enumerate + X sign-in | 8, WP-0355 closed, S7, question 5 | Fan-account cells fill | O: signed-in session cannot exist on an isolated profile |
| 10 | Frame lane | 7 | Frames with link to the moment | H: local video, GPU idle |
| 11 | Hand-off to Facial and back | 7, S6 | "Sent 412, 380 kept" | H on a subset copy |
| 12 | Calendar II: month grid, catch-up, vault write-back if gated | 2 | Month view; overdue events | H |
| 13 | Adopt 0007 frames; jobs 0004–0006 accepted images | 5, 10 | All old jobs visible | H, subset first |
| 14 | Media Library switches to the new gallery; `LibraryPage` split | 3, 4, WP-0354 closed | New main library | H: retargeted tests + app boundary |

Milestone 1 is four small packets and already gives calendar, tags, notes and a usable gallery. Version one ends at packet 8, where both operator pains are fixed for the first family.

Expectation to state at packet 5: only 92 of 8,626 old rows carry an event id; most pictures will sit on the unplaced shelf, and the old coverage matrix was never updated, so the first grid is nearly all "untouched".

**Packets in disguise in the draft:** 0357 (six seams), 0358 (four views, two imports, a rewriter), 0359 (media address, item records, three thumbnail tiers, grid, viewer), 0362 (sources, grid, orders, leases), 0365, 0366 (three adapters), 0369 (six features), 0370 (three migrations), 0371 (switch, split, archiver tags). None is too small.

</topic>

<topic id="keep-simplify-defer" summary="Verdict per large mechanism">

# Keep, simplify, defer

| Mechanism | Verdict | How, or until what evidence |
|---|---|---|
| 15 crates | Simplify | 4 at Milestone 1, 7 at version one |
| About 26 tables | Simplify | About 14 first: subject, name, event, event-subject, source, publication, lead, probe, capture, item, cell, order, tag, tagging, note. Defer place, links, aliases, parents, revisions, cell log, runs, campaigns, profiles, rollups |
| 16 commands | Simplify | 9 first: next, close, status, registry upsert/list, lead.add, find.enumerate, capture.fetch, annotations.apply, adopt |
| Computed cell state, `close` takes no outcome | Keep | This is the fix for R5 |
| Leases | Simplify | Row with expiry checked at claim. Fencing deferred: VV fetches and computes, so a stale agent can only call `close` |
| Hash chain, daily re-checks | Defer | Until someone is named who verifies it; agents cannot write audit rows anyway |
| Four gates crate + source test | Simplify | Host pacing at first fetch; batches through the store port; staging free-space check; process gate when child tools arrive |
| Writer thread, 4,096 queue | Simplify | Chunked transactions with caller-made ids; build the queue only if S1 shows conflicts or stalls |
| New lane, executor | Defer | Until the Images lane shows measured contention |
| Receipts as rows | Defer | Receipts are per command, not per item; files suffice |
| Site profiles | Simplify | Shipped data for three sites; learned and proposed profiles later |
| Recipes, `find.search` | Defer | No search adapter is designed; engines block scrapers |
| Blind second pass, thin model | Defer | Until version-one data shows false `dug` cells; keep the operator miss test |
| Depth/Flow dials, dig windows | Defer | One saturation setting; "happened, not dug" in the Inbox |
| Vault rewriter | Defer | Gate in correction 5 |
| Opaque names for new files, mapping export | Keep | Cheap now, costly to change; export in the same packet as the first opaque file |
| Hard-link views, physical move of old jobs | Defer | S6; operator approval per job |
| Perceptual hash, blur | Defer | With frames |
| Review sheets, suggestions | Defer | Correction 8 |
| Gallery | Simplify | Grid + viewer + inspector first; compare, survey, paint mode, scrubber later |
| Calendar | Simplify | List + year strip; month second; lanes later |
| Command registry | Keep | Stops the giant files growing |
| gallery-dl, frame lane, Facial hand-off | Keep | After version one, gated as listed |

</topic>

<topic id="contradictions" summary="Internal contradictions with section references">

# Contradictions in the draft

1. §9 "lockfiles untouched" against §9 "one new engine file implementing the trait" (the engine gains a dependency).
2. §9 and D10 "no crate before its consumer" against §11 0357 building executor, lane, writer and receipts with only Subjects as consumer.
3. §9 ceiling of 15: the list has 15 crates plus the `vv` binary. "All but measure" in Milestone A, yet 0359 and 0360 need decode, placeholder and hashing; `gates` is counted in Milestone A while its packet (0363) is in Milestone B.
4. §11 "no existing code moves until WP-0354 closes" and "additive, about 30 lines" against 0357 adding a job type, a lane, a bridge gate class and a changed startup and shutdown order (§8), all in files the open packets edit; 0371 does not list WP-0354 as a dependency.
5. §8 "allowed timers, complete list" omits the new lane's own 1 s claim loop, per-job cancel re-read (350 ms today; the list says 5 s) and 200 ms child polling.
6. §9 "a crate writes only tables it defines" against D20 one writer and §8 "cursors advance in the same batch".
7. D16 receipts as rows against the existing receipt files and `operation.get`; the architecture report reuses the file wrapper.
8. §2 "Probe replaces sweep" against §3 using Sweep as a stage and an order kind. A sweep order is one source across all events; §12 risk 22 says an order is one event × one family.
9. §5 "coverage has no write command" against §3 operator waiver, `not_applicable` and `operator_closed`.
10. §4 "review stays in Facial" against §5 sheets, suggestions and "VV deals review preparation".
11. Event ladder: §3 (announced, confirmed, changed, postponed, cancelled, occurred) against the data model carried "as written" (announced, rescheduled, postponed, cancelled, happened, unknown; confirmed is a separate field).
12. Tables: data model "19, no more" against T13 "about 26". Prefix `sm_` against `sb_`.
13. Tags and items: A7 (existing tag tables; captures are library items) against D14 and D15.
14. §6 "name is the hash, so Facial notes read back by file name" is false for adopted files until the optional move in 0370.
15. Frames: §8 "no row each" against §10 importing 176,372 frame rows as items; §7 150–400 per video hour against §8 150 kept per video.
16. Thumbnails: §6 parallel tree in the store against §12 local cache; the existing cache cap is 512 MiB.
17. §3 one blind check in five against question 7's default, which implies a second agent every time.
18. §11 "decide the gallery spec change before 0356" against 0356 containing that spec change.

</topic>

<topic id="spikes-first" summary="Highest uncertainty and the measurement that removes it">

# Spikes to run first (in packet 0)

| # | Uncertainty | Measurement |
|---|---|---|
| S1 | Store behaviour when rows roughly double (live store holds 3.17 M; commits are known to stall) | On a profile copy: batched insert of 200,000 then 2 M rows, conflict count against a running queue, bucketed gallery query plans |
| S2 | Headless visual proof of an image grid served by an app media address (today's thumbnails are data URLs; html2canvas and custom schemes are unproven) | One page of 200 tiles; snapshot must show pixels; WebView2 cache hit rate |
| S3 | Schemafull tables, enum asserts, n-gram full-text and concurrent index builds on the pinned 4.0.1; bootstrap tolerance for new tables | Store test with one table of each kind, old and new profile start |
| S4 | Vault file shapes and current writers | Read the four files and the skill; decide import mapping; no write |
| S5 | Whether the Images lane and `enqueue_image_request` can carry Sourcebook work | Read `Lane::claim` and the image worker; list the exact edits |
| S6 | Hard links on the operator's NAS; Facial reading a provenance list | 1,000 links on a scratch share |
| S7 | gallery-dl licence for bundling, offline payload step, exit codes | Read licence and `offline-installer-runtime/GUIDE.md` |
| S8 | Workspace inheritance through path dependencies; lockfile effect | One empty crate consumed by the engine; lockfile and `cargo tree` diff |

Further high-uncertainty items with no spike yet: X account risk (operator decision), search adapters, churn in `SurrealTrial` while WP-0354 is open.

</topic>

<topic id="missing-delivery-controls" summary="Gates, rollback and exclusions the plan lacks">

# Missing from the plan

- **Decision gates.** G0 before any contract: T1, event owner, name, start beside open packets. G1 after Milestone 1: operator uses calendar, gallery, tags and notes; continue or adjust. G2 after packet 6: did the loop refuse an early `close` on a real site? G3 before packet 9: WP-0355 closed, licence read, operator accepts account risk. G4 before any vault write or physical move.
- **Rollback.** All new tables carry one prefix and nothing legacy points at them, so the feature can be removed by dropping those tables. D14's re-pointing of the two existing tag readers breaks this; postpone it to packet 14. Adoption writes nothing into job folders. Opaque files are reversible only with the mapping export, so the restore drill belongs in packet 7.
- **Dependency on open packets.** WP-0354 carries an open defect (UNC media paths against a `Z:` root) that affects any path resolution for NAS items; packet 3 and packet 5 must state how they resolve roots. WP-0353's track-limit defect affects any shared YouTube budget.
- **Out of the first version (say so to the operator):** search commands, review sheets, blind checks, thin flags, dials, dig windows, vault write-back, lanes view, compare and survey modes, archive lookups, learned profiles, old-job folder renaming, CUI Studio hand-off, switching the main Media Library.
- **Proof limits to record.** Signed-in sources cannot be proven on an isolated profile. NAS writes cannot be proven inside an existing library folder. Every budget number in section 8 is unmeasured; none should appear as an acceptance value until S1 or a canary supplies it.

</topic>
