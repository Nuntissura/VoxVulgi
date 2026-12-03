---
file_id: sourcing-manager-planning-20261203-round-3-critique-scope-feasibility
file_kind: critique
updated_at: 2026-12-03
role: scope, feasibility and consistency critic
round: 3
reviews: round_3/SYNTHESIS.md (draft_v3)
authority: none (planning input)
---

<topic id="verdict" summary="Overall judgement">

# Verdict

v3 is close to contract-ready. Order, scope cuts and the Milestone 3 outline hold. What blocks a clean WP-0356 contract: five limits with two or three different values, a spike table that disagrees with its own gate text, a thin-library order that breaks table and crate dependencies, a capture sequence missing one step and one crash case, and no rule protecting the operator's Image Archive subscription rows. Source checks below are read-only (`file:line` as of commit cbcfbb1).

</topic>

<topic id="scorecard" summary="Round 2 corrections and the 13 contradictions">

# Scorecard

**Round 2 corrections: all eight resolved** (spike pass values and worktree; packet 7 split into 2, 8, 9, 11, 12; bridge before any command; journal replay in packet 3; bulk confirm only for 182 labelled rows; subscription link in packet 4; X against frames at G4; engine split with trigger).

**The 13 contradictions**

| # | Score | Remaining issue |
|---|---|---|
| 1 Only the crawler file | Resolved | Line estimate covers hooks, not the fixes (see `capture-hooks`) |
| 2 Crash steps against no hook | Partly | Known-hash check missing from the sequence; failed-finalize cleanup missing from the crash table |
| 3 No timer | Partly | "Everything: monthly re-read" exceeds the 7-day clamp (`image_subscriptions.rs:112`, `clamp(5, 10_080)`); who evaluates the monthly due date is unstated |
| 4 Green mock-up | Resolved | |
| 5 Kind with no source | Resolved | Grey/amber precedence ambiguous (one reachable source, unfinished: both rows match) |
| 6 Search tags and notes | Partly | Mock-up "Find in these pictures" is unexplained in v3 (architecture: notes within the open view only) |
| 7 Two folders | Resolved | |
| 8 Event ids | Resolved | Whether the 43-row index is still imported is unstated |
| 9 Unique index | Partly | `sb_item` is keyed by library item id (data model) but "the hash is the record id" (runtime, architecture) |
| 10 Search reads suggestions | Resolved | |
| 11 Packet 1 no crate | Partly | Spike 4 measures the new two-worker cache, not today's thumbnails |
| 12 Videos in a book | Resolved | |
| 13 Gate G2 | Resolved as text | New risk: G2 may never open (see `packets`) |

</topic>

<topic id="inconsistencies" summary="Internal inconsistencies with fix">

# Inconsistencies (place A against place B → fix)

1. **Spike set.** Delivery row 0 "12 spikes" and G0 "spikes 1 to 4" against "every other spike rides with its packet". Architecture numbers S1-S11 differently (its G2 cites S10, its packet 1 cites S1, S2, S4). → Packet 0 runs spikes 1-4, 6, 7, 12 (cheap); spikes 5, 8-11 are written with pass values in packet 0 and run inside their packets. v3 numbering is canonical; add a "Needs spikes" column (P1: 1-4; P3: 5, 6, 7; P4: 2, 8; P7: 12; P9: 9, 10, 11).
2. **Spike 4.** v3 "60 known tiles in 1 s; first-time 20 a second, 2 workers" against runtime R6 (cold 3 s, warm 300 ms) and architecture S4 (today's path, first 30 tiles within 3 s). → Spike 4 = today's thumbnails, 30 tiles ≤ 3 s; R6 values become packet 3 proof.
3. **Spike 5.** Drops runtime's "none over 5 s" and "cancel within 1 s". → Restore both.
4. **Body cap.** v3 and agent tooling 16 KiB / 128 KiB on command; runtime budget 128 KiB on every route. → 16 / 128 (agent tooling owns M5).
5. **Test read of a proposed source.** v3 and workflow "at most 15 requests"; runtime "10 pages + 20 pictures"; agent tooling "1 listing page + 8 pictures, 20 a day". Also "10 test reads a day": per subject (workflow) or total (runtime)? → 15 requests (1 listing + up to 14 items), 10 a day in total.
6. **Hand-in pace and cap.** v3 "one a second" and decision 19 "200 a day after one tick" against runtime "20 a day in total, one per 5 s" (named loser, still in runtime's final table) and agent tooling "first 50 free" (loser). → v3 values; mark runtime's row superseded.
7. **Seat rate.** v3 and agent tooling "2 a second, 60 a minute"; runtime "burst 10". → 60 a minute, no burst. Agent tooling's seat count "4 exist, 3 enabled" is missing from v3: add.
8. **Proposals waiting per subject.** v3 and agent tooling 20; workflow 50. → 20.
9. **Engine hook count.** v3 2 certain + 3 spike-dependent; runtime appendix "four files"; data model appendix "three files". → v3 list, plus `image_subscriptions.rs` promoted to certain (see `capture-hooks`).
10. **Capture order.** v3 "staging → hash → journal → rename"; data model hashes first and checks known hashes; runtime puts Sourcebook rows inside the engine transaction (named loser). → Canonical: hash in memory (`image_batch.rs:1730`) → known-hash check (second find: journal line + `sb_capture`, stop) → staging write + flush → journal → rename → engine transaction → Sourcebook transaction.
11. **Agent row homes.** v3 "every row stored as proposed in `sb_opinion`, `sb_link`, `sb_source`"; agent tooling stores `placement` in `sb_item` and `event` in `sb_event`; data model's opinion kinds still include `tag` (contradicts decision 12) and lack `event` and `page`. → `event` and `placement` in `sb_opinion`; `page` in `sb_link`; drop `tag`; `remark` in `sb_opinion`.
12. **Hide ownership.** Hide ships in packet 3, but `hidden` sits on `sb_item`, a table owned by `voxvulgi_sourcebook`, created in packet 4. v3 lists "which crate owns hide" as unverified; architecture puts hide in annotations. → `sb_item` (or a hidden flag record) is created in packet 3 by `voxvulgi_annotations`.
13. **Crate per milestone under thin order.** "Five at Milestone 1" holds only in normal order; thin order puts `vv` (packet 6) before G1. → State G1 follows packet 5 in both orders; count by packet, not milestone.
14. **Glossary.** Screen words used but not listed: Unconfirmed, By date, No event yet, Mentioned not listed, Proposed, Readable copy, Album. → Add.
15. **Arithmetic.** Commons "300 files: 5 minutes" assumes no per-file page; asiachan counts a page per post. → State the assumption per site.
16. **456 events.** 182 confirmable + 90 folded = 272; 184 rows unexplained. → Say what the rest are.
17. **Clock text.** Appendix B "Sourcebook sources show in the Image Archive list, labelled"; runtime "appear unless UI marks them"; no owner field exists on the row (`image_subscriptions.rs:16-51`). → Owner field decided (see `governance`).

</topic>

<topic id="packets" summary="Size, proof, dependencies, G2">

# Packet table

**Dependencies.** 0→1; 2 (should read "0", not "—"); 3←2; 4←3; 5←4; 6←3; 7←6,G3; 8←2; 9←5,7,G2; 10←9; 11←9; 12←8,11. Acyclic. "7←6" is redundant with G3. Say why 9 needs 7 (adopted hashes stop re-downloading 5,300 pictures).

**Thin order (1,2,3,6,7,4,5) breaks three things:**

- Packet 7 writes `sb_capture` and `sb_link` (Milestone 2 tables), `sb_source` (21 fan accounts) and needs `voxvulgi_sourcebook` (packet 4). Fix: in thin order packet 7 creates `sb_item` + `sb_capture` and keeps fan accounts, mentions and dates in its adoption batch; packets 4, 5 and 9 each run a repeatable "attach from batch" step.
- G3 is proven before subjects, events and sources exist. Fix: every packet that adds a journaled kind (4, 5, 7, 9, 12) extends restore and re-runs the drill; G3 is per kind.
- G1 position: fix as above (after packet 5 in both orders).

**Size.**

- Packet 3 is too large: four crates, port, registry, schema step (startup ordering → `VV-STARTUP-004` packaged headless proof, not listed), journal, tile cache, tags, albums, notes, hide, tag index. Split: 3a crates, port, schema step, journal with replay, notes, hide; 3b tags, albums, tag index, tile cache.
- Packet 9 is too large: capture sequence, eight fixes, lister, pacing, guard, walks, cells, colours, archive-refresh walks, canary. Split: 9a capture sequence + fixes + guard on fixtures; 9b lister, walks, colours, canary. High-ROI: archive-refresh walks and their colours need no network; move them right after packet 5, so the operator sees colours without any dig.
- Packet 8 is inert: seats with an empty allow-list until packet 12. Fold into 12, or give packet 8 `status` and `lookup`.
- Packet 11's hand-in has no agent entry until packet 12; its proof must use the operator paste ("I found one you missed", packet 10). Say so.

**Headless provability.** Packets 1, 3, 5 and 10 are keyboard-driven multi-step UI. `PROOF_STANDARD.md` §4 requires manual smoke or an explicitly deferred follow-up. Fix: each contract names its operator smoke, run at G1 (1, 3, 5) or G4 (10), recorded in the proof bundle.

**Collision.** "Milestone 1 touches no hot engine file" holds for the engine only. Packet 2 edits `src-tauri/src/lib.rs` (8,845 lines; wildcard header at `:372`) and `surreal_desktop_bridge.rs`: 11 WP-0354/0355 commits since 2026-11-25. Packet 1 adds a page to navigate's page list in the same file. Fix: packet 2 starts after WP-0355's build lands, or rebases per commit; state it.

**G2 stall.** WP-0351 is IN_PROGRESS. Per the task board, WP-0354 "carries every open WP-0351/0352/0353 item", so WP-0351 may close as superseded, not DONE, or only when WP-0354 closes. WP-0354 currently has 40 red contract tests. Fallback: G2 opens when (a) WP-0351 is DONE or superseded, or (b) its Image Archiver items are proven (the board already records real transfer, retry and restart passing on a copy) and no open packet changed `image_batch.rs`, `surreal_trial_images.rs` or `surreal_trial_workers.rs` in the last 14 days; packet 9 rebases at start and reruns the image tests. While G2 waits, `place` and `find_sources` tasks (no fetching) can ship from packet 12 minus the hand-in.

</topic>

<topic id="packet-zero" summary="Spike adjustments">

# Packet 0

| # | Verdict |
|---|---|
| 1 Picture count, sample | Keep; cheap; changes order. Record unreachable (NAS) files separately |
| 2 First subject's archives | Keep; needs Q1 or its default before running |
| 3 Hidden 200-tile snapshot | Keep; changes tile shape |
| 4 Tile speed | Re-aim at today's thumbnails (item 2 above) |
| 5 Saves under load | Ride with 3. Fixture crawl and fixture refresh only: a real refresh is provider traffic |
| 6 Crate + schema step | Keep in 0. Measure on a packaged hidden start; take baseline variance first |
| 7 Tag index | Keep in 0; live counts by read-only bridge command |
| 8 Upload dates | Ride with 4. The "30% on one event" pass needs the event list (packet 5); measure date coverage only, placement share later |
| 9 Capture prototype | Ride with 9; pass "about 150 lines" covers the capture hooks only |
| 10 Clock, hidden | Ride with 9 |
| 11 Reachability from home | Ride with G2, after Q4 is answered |
| 12 Hard links | Keep in 0; add "store and job tree on one volume" |

**Missing.**

- **Fixture host against the address guard.** Spikes 9 and 10 and packet 9 proofs need a local fixture site, but M11 refuses private and local addresses. Decide the test allowance (isolated profile only, named in capabilities) without a test-only code path (`VV-BUILD-AGENT-002`).
- **Live profile clock state.** Read `queue_paused` and automatic checking (`/agent/capabilities`). A migrated profile starts paused, and a paused queue stops every dig. Cheap; changes Part 1 wording.
- **Image subscription rows today.** Count and URLs, so the 500 cap and duplicate-URL rule can be decided.

</topic>

<topic id="capture-hooks" summary="Hook list against source">

# Capture hooks against source

Confirmed: trait `ImageAcquisition` at `image_batch.rs:199` (`before_write` `:203`, `finalize_guarded` `:205`, `cleanup_failed_output` `:208` defaults `Ok(true)`); name `{stem}_{digest[..12]}` at `:1787`; `write_selected_image` `:1878` uses `create_new` and already treats same bytes as success; `finalize_guarded` ignores `_page_url` (`surreal_trial_images.rs:683`), checks the job folder (`:687`), throws on an existing path (`:699-701`). Store root via `output_dir_override` → `saved_folder` (`surreal_trial_workers.rs:631-655`) is plausible; `surreal_installed_destination` may add an attempt folder (NOT_INSPECTED). Scheduled jobs carry no cookie (`subscription_request` `:313-332`; `installed_job_sign_in` reads only a per-job file).

**Believable, with three corrections.**

1. `image_subscriptions.rs` (117 lines) is effectively certain. Resume cursor, full-or-new mode and an owner marker need fields, because `subscription_request` builds the job from the row alone and `ImageSubscriptionUpsert` is `deny_unknown_fields`.
2. **Crash case missing.** When the engine transaction fails, `image_batch.rs:1792-1800` deletes the just-written file if no library item owns it. With journal-before-rename, a journaled hash file disappears. Add to the crash table: transaction refused → file removed → void line → re-fetch.
3. 100-150 lines is the capture hooks only. Eight always-on fixes, link-pair entry and end reason in a 2,365-line file are separate; estimate them separately (likely 200-400 lines with tests).

</topic>

<topic id="governance" summary="Conflicts with repo rules">

# Governance conflicts

1. **Data preservation: subscriptions.** Image subscription rows have no owner field. A Sourcebook row is indistinguishable from the operator's, and nothing stops Sourcebook updating, stopping or deleting an operator row: refusal handling sets `stopped_at_ms` and `next_allowed_refresh_at_ms`, rollback "remove profiles" is undefined, restore "re-link by profile link". Required rule and proof:
   - Sourcebook creates only rows carrying its owner marker and writes only those.
   - Operator rows and linked YouTube, Instagram and TikTok subscriptions are read-only to Sourcebook. Unlink, restore and rollback never create, change or delete them.
   - A URL the operator already subscribes to is linked read-only, never duplicated (duplication doubles traffic) or taken over.
   - The 500 cap counts owned rows only.
   - The Image Archive page labels owned rows and sends edits on them to Sourcebook.
   - Proof in packets 4, 9, 11 and every rollback: all non-owned subscription rows byte-identical before and after.
2. **Proof standard §4**: manual smoke for UI packets (see `packets`).
3. **No pop-ups during verification** (`build_rules.md`). The notification is on by default; an isolated `--agent-headless` profile must emit none. Proof: zero toasts in the trace, not only "foreground unchanged".
4. **New dependency.** `tauri-plugin-notification` and the new crates are compiled into the app, not the offline payload. Say "core-only build; payload reused, not refreshed". Add the capability permission entry; note that Windows toasts need the installed app identity.
5. **Version.** No packet says its governed build uses `-ExpectedVersion <assigned>` (currently 0.2.1 per the WP-0354 board note) with `BUILD_CHANGELOG.md` unchanged. Add to the standard proof.
6. **Startup ordering.** The packet 3 schema step falls under `VV-STARTUP-001` to `004`: after database readiness, with packaged headless proof.
7. **Bridge text.** Update list is complete (CLAUDE.md and AGENTS.md mirrored; `build_rules.md:21-23` lists navigate, snapshot and dump as the token-free verification path). Add agent tooling's `VV-BRIDGE-003` (live-look rule) to v3's summary.
8. **Spec.** `PRODUCT_SPEC.md:674` makes Media Library list-first. The Sourcebook grid needs its own spec section in packet 0, and packet A must change line 674.
9. No card conflicts in the mock-ups. Locations are settings (portability holds).

</topic>

<topic id="ready-for-wp-0356" summary="What the final plan must add">

# Ready for WP-0356: missing pieces

- [ ] One spike table: v3 numbers, owner, method, pass value, fail branch, gated packet, and "in 0" or "rides with N".
- [ ] One limits table: a single value per limit (items 4-8), runtime's superseded rows marked.
- [ ] Canonical capture sequence and crash table (items 10 above and capture-hooks 2).
- [ ] Table → creating packet → owning crate map, valid in both orders; hide resolved.
- [ ] Thin-order rules: attach-from-batch, per-kind G3, G1 position.
- [ ] Subscription ownership rule and its byte-identical proof.
- [ ] G2 fallback text.
- [ ] Packet 0 deliverables listed: decisions log; spec sections (file and heading); mock-up location and format; stubs WP-0357 to WP-0368; evidence folder `product/desktop/build_target/tool_artifacts/wp_runs/WP-0356/`; worktree and branch names; proof class (governance plus throwaway spikes, no product code merged).
- [ ] Live-profile reads permitted in packet 0 (bridge commands, read-only), with the live-profile no-write rule.
- [ ] Fixture-host decision.
- [ ] Questions needed before packet 0 ends: Q1 (spike 2), Q2 (name at G0), Q10 (start beside). Others can wait.
- [ ] Standard proof extended: ExpectedVersion, changelog unchanged, manual smoke per UI packet, headless no-toast.
- [ ] Glossary completed; monthly re-read either cut to "weekly full" or its evaluator named.
- [ ] Packet splits decided (3, 9, 8), because they change WP numbering from WP-0359 onward.

</topic>
