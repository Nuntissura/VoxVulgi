---
file_id: sourcing-manager-planning-20261203-round-3-critique-red-team
file_kind: critique
updated_at: 2026-12-03
round: 3
target: round_3/SYNTHESIS.md (draft_v3)
authority: none (planning input)
method: read brief, directive, v3 in full, round 2 red team, all round 3 role files; read-only source reads and greps; no build, launch, script, network or credential file
---

<topic id="scorecard" summary="Round 2 top 10: fixed, partly, not fixed">

# 1. Scorecard (round 2 top 10)

| # | Problem | Verdict | v3 section | What remains |
|---|---|---|---|---|
| 1 | Nothing to walk; mock unreachable | Fixed | Part 1 mock, "How dug works"; Appendix D; spike 11 | Reachability still measured only from a hosted fetcher |
| 2 | Colour carries no information | Fixed | Method table | Green can dominate (issue S1) |
| 3 | Incomplete source list undetectable | Partly | Method ("Mentioned, not listed") | Count never touches colour; shown only at 3+ pages |
| 4 | Adding work is free | Partly | Method "Claims"; Agents "Limits" | Numbers differ across files; page check bypasses the tick (problem 8) |
| 5 | No clock | Fixed | Method "Clock" | New side effects (problems 1, 2; S2) |
| 6 | Capture path unresolved | Partly | Appendix E; Decision 7 | Role files still disagree; two repair paths race (problem 5) |
| 7 | Journal not enough | Mostly fixed | Appendix C, E; packet 6; G3 | Copy-failure rule contradicts itself (S4) |
| 8 | Write lock, window thread | Fixed | Appendix E; packet 3 proof; spike 5 | Save lock held across child processes (problem 6) |
| 9 | Bridge open through M1 | Fixed | Bridge hardening, packet 2 | Rule text breaks the installer proof; Part 1 overclaims (problem 9) |
| 10 | Crawler fixes opt-in | Partly | Appendix D | Operator's own image jobs keep cookie-to-every-host and redirects with no packet; no content policy packet |

</topic>

<topic id="top-ten" summary="Ten remaining problems, ranked">

# 2. Top 10 remaining problems

**1. "Dig deeper" and "Check now" go straight through a block wait. Critical.**
Manual admission returns allowed before any pause check and skips the due test, which holds `next_allowed_refresh_at_ms` (`surreal_trial_images.rs:203`, `:225-229`). Runtime maps "Dig deeper now" to the existing "queue one" command. Scenario: asiachan answers 429 at 14:00 with a wait until 15:00. The row is amber with "next try 15:00", Dig deeper is offered because the source is unfinished, the operator presses it, and a slice hits the refusing site at once. A second refusal can escalate to a block of the household. The labelled Sourcebook row in the Image Archive list offers the same "Check now".
Fix: the gates crate keeps the per-host wait and refuses every Sourcebook request before it, whatever the admission. Hide Dig deeper while a wait runs. Sourcebook rows are read-only in the Image Archive list (no check, edit or delete).

**2. Pacing is per job, not per host. High.**
The image track's concurrency is an operator setting: default 1, maximum 16 (`jobs.rs:193`, `:153`, `:4165-4168`). If it is raised, two subjects have rows on one site, or a hand-in batch, a slice and a test read coincide, then two or three jobs hit one host, each at "one per 2 s". The operator's own image subscription on the same site adds more.
Fix: one process-wide host gate (next allowed time and daily counters per host) for every Sourcebook fetch: slices, test reads, hand-ins, page checks. Sourcebook jobs run one at a time whatever the track limit. Proof: fixture with track limit 4 and two rows on one host shows no two requests closer than the interval.

**3. Linked archives: mixed channels and the walk rule mislead. High.**
- Mixed channel: linking a group or label channel puts every video in her book with her as subject. Videos are placed on her events by date, and those events can turn green. UI's answer is "Hide is how she trims it", but Hide is global, so it also hides the video from the other members' books.
- Deleted posts: Instagram stories expire daily and creators delete posts. "Total did not shrink" then fails on most refreshes, so linked Instagram sources stay amber for ever.
- Coverage: "oldest archived item to last refresh" claims coverage over a gap when the first refresh was capped.

Fix:
- Each link is marked "only her" or "mixed". A mixed link adds an item only when its title or caption contains an approved name; others go to a "No subject yet" shelf.
- Add "Remove from book" next to Hide.
- The walk test compares items: every earlier item is still listed or recorded deleted. Stories are excluded.
- Coverage starts at the earliest refresh with no item limit that reached the end of the listing.

**4. No age rule on hand-offs. High.** See the age topic. v3 says only "age at a date is computed when filtering" (Appendix C). Readable copies (packet 6) and the Facial folder ship in version one.

**5. The capture sequence and its repair are still two designs. High.**
Runtime puts everything in one transaction (`runtime_reliability.md:61`). Data model checks for a known hash before the journal and uses two transactions (`data_model.md:50-58`). Architecture derives side rows "afterwards from lineage" (`architecture_delivery.md:89`).
A crash after the rename has two repairs: runtime registers the file "through the adoption write path", and the restarted job re-fetches it through the crawler. Both start after the database is ready, so they race. The result is a duplicate, or an item recorded as a local import whose web-address record is never bound, so every walk fetches it again.
"Caller-made ids make a resend harmless" is false for the engine write: `prepare_media_item` makes a new id (`library.rs:684`), and an existing path throws (`surreal_trial_images.rs:699-701`).
Fix: one step table in v3. Repair runs inside the database-ready startup phase, before job runners (VV-STARTUP-001). A crawler capture is repaired only by retrying through the crawler path (known bytes bind the address record), never through local import.

**6. The save lock is held across child processes, and lock reentrancy is unaddressed. Medium-high.**
- The engine write lock is the same mutex as `lock_trial_work` (`surreal_trial.rs:145`; `surreal_trial_work_store.rs:836-840`). It is not reentrant.
- The crawler's finalize runs ffprobe between admission and the write lock (`surreal_trial_images.rs:684-711`; `library.rs:709-713`). Local import probes, then locks (`surreal_desktop_localization.rs:438-442`).
- If "journal → rename → engine transaction" runs under the save lock, every operator note waits behind a probe and thumbnail per captured picture, and about 2 s per adopted file × 5,300.
- If Sourcebook code holding the write lock calls local import, it deadlocks itself.
- If the settle hook runs inside `enqueue_image_subscription` (which holds the write lock) and takes the save lock, it deadlocks against operator saves (AB-BA).

Fix: one rule. The save lock covers only the journal append and one commit. No file, child-process or network work happens under it. The save lock is never taken while the write lock is held. Add a debug lock-order assertion. Spike R1 also runs during adoption.

**7. Placement by upload date misplaces at scale. Medium-high.**
- Behind-the-scenes videos posted weeks later land on whatever event falls in the two days before the upload.
- The 456 unconfirmed candidates (90 of them unlabelled clusters) make "exactly one" fail on the busiest days, or pick a wrong candidate.
- "Confirm 12" invites mass mis-confirmation.

Fix: only confirmed events receive by-date placements. Bulk confirm only for items whose title names the event or an alias; others are confirmed per item. Upload date is stored as an upper bound, not as the picture's date.

**8. The hand-in reaches further than stated. Medium-high.**
- The page check fetches `page_url` on any host; only picture hosts need the tick.
- The refusal list names YouTube, Instagram and TikTok but not their image servers (ytimg, googlevideo, cdninstagram, fbcdn, tiktokcdn). Agents can hand in Instagram image-server links, bypassing the Instagram lane's pacing.
- X's image server (`pbs.twimg.com`) is not refused either. After one tick, fan-account pictures flow in at 200 a day while Part 1 says X is "out of reach".
- The guard is proven on literal addresses only. A name resolving to loopback or the NAS, 100.64/10 (Tailscale), fc00::/7 and IPv4-mapped IPv6 are not named.
- Limits disagree: 300 links (v3) against 1,000 (`agent_tooling.md:89`); tick against first 50 free against 20 a day in total.

Fix: page check only on listed or ticked hosts, otherwise "claimed". Refuse providers by registrable domain, image servers included. Park `twimg` as out of reach until question 5. Check addresses in the HTTP client's resolver, so every connection is checked. One limit table.

**9. The bridge rule text breaks a proof path, and Part 1 overclaims. Medium-high.**
- VV-BRIDGE-001 ("every POST except the two freeze routes needs the token") contradicts the role's own route table ("headless-only POST routes unchanged").
- The installer test posts `/agent/localization_offline_proof` without a token (`test_offline_full_installer_runtime.ps1:1003`; flag `false` at `surreal_desktop_bridge.rs:98`; `subscription_status` at `:94`). Enforced as written, the ISO proof gate fails.
- Part 1 step 2, "agents can no longer move your screen", is false: every agent following `CLAUDE.md` reads the full token. Only web pages and seats (packet 8) are stopped.
- `freeze_event` stays without token or rate cap, so forged freeze rows and trace growth remain possible.

Fix: list the headless exceptions in 001, or add the token to the test and to `offline-installer-runtime/GUIDE.md` in packet 2. Part 1: "web pages can no longer move your screen; agents are told not to". `freeze_event`: at most 2 a second, listed event names only.

**10. Gates hang on open packets. Medium.**
- G2 needs "WP-0351 done". WP-0351 is IN_PROGRESS, and WP-0354 now "carries every open WP-0351/0352/0353 item" (`TASK_BOARD.md:419`, `:422`), so WP-0351 may never close on its own.
- WP-0351's open item, "recurring refresh", is the clock itself.
- Packet 4 has no gate, yet linked archives filling "by themselves" need provider recurring refresh, which WP-0352 still lists as open.

Fix: G2 and packet 4 name the exact proven items (image recurring refresh and provider recurring refresh on SurrealDB, at the app boundary), wherever they close.

</topic>

<topic id="age-rule" summary="Downstream-use safeguard">

# 3. Age at capture on hand-offs

v3 records birth dates and computes age at a date (Appendix C, decision text) but states no rule for hand-off lists, readable copies or the Facial/CUI Studio folders. Round 1 had one ("certainly in range" default, unknown dates excluded and counted); it was lost. Upload and download dates are upper bounds only: a 2024 repost of a pre-debut photo would compute as adult.

Minimal rule for Appendix C and the list builder in `voxvulgi_sourcebook`:

```text
[SB-AGE-001] A hand-off list, readable copy or export folder includes an item only when,
  for every subject linked to the item (and, for an event of a group, every member of
  that group on that date), the lower bound of age at the picture's date
  (earliest picture date minus latest birth date) is 18 or more.
[SB-AGE-002] Excluded by default: no birth date; no picture date; a date whose only basis
  is upload, download or capture time.
[SB-AGE-003] The list records how many items were left out, per reason.
[SB-AGE-004] The default lives in the list builder, not the UI; no agent command or seat
  can change it; only an operator setting on that list can.
```

Proof (packet 6): fixtures with a birth date 18 years minus one day before the picture date, an unknown date, and an upload-date-only item are all excluded and counted.

</topic>

<topic id="smaller" summary="Smaller issues">

# 4. Smaller issues

- **S1. Green dominance.** With one linked channel plus Commons (300 files, read in minutes), most recent events turn green while the best material (fan accounts) is untouched. "Out of reach: 21" is per subject and identical on every row, so it becomes noise; the year strip shows none of it. Fix: label "Dug 2 of 23 known sources". Year-strip dots get an outline when anything is out of reach.
- **S2. Clock side effects.**
  - One file (`config.rs:26-30`) switches automatic checking for the provider lanes (`surreal_trial_workers.rs:757`) and the image scan (`surreal_trial_images.rs:175`). Turning it off to calm YouTube also stops Sourcebook. Say so on the switch.
  - Recurring pause and queue pause also stop it (`:202-213`).
  - With track limit 1, the operator's single image downloads wait up to 10 minutes behind a slice.
  - The isolated headless profile skips rows with `output_dir_override` (`:179`, `:243-246`). The store root must not travel that way, or every packet-9 proof diverges from production.
- **S3. Thin-library rule is not measurable as stated.** `LibraryItem` has no picture/video kind, and width and height are optional (`library.rs:321-347`). Define a picture as a present file with an image container or extension, frames excluded. Unknown size counts as small. Use a fixed-seed sample. Count the first subject's linkable items too: a large library of other people passes while she has nothing.
- **S4. Journal copies.** Runtime: "a save needs one copy written". Data model: "primary fails: the save fails". Under runtime's rule the copies diverge both ways. Take the data-model rule; the second copy is a prefix mirror, caught up from the primary's tail and compared by last sequence number.
- **S5. Removals.** "Journaled when Sourcebook next lists it" (decision 10) means a restore resurrects a deletion not yet listed. Data model's daily check is the safer of the two. Pick one.
- **S6. Agent-handed pictures carry the agent's subject claim** into `sb_item`, contradicting "agents never write pictures' records". Land them on a "handed in" shelf with the subject proposed. This also matters for the age rule.
- **S7. Number conflicts the final editor must collapse:**
  - test read: 15 requests or 10 pages + 20 pictures or 1 page + 8 pictures; 10 or 20 a day
  - waiting proposals: 20 or 50
  - body cap: 16/128 KiB or 128 everywhere
  - home spike: "two of three" or "three"
  - monthly re-read: decision 6 against runtime's "weekly only" (clamp 10,080 min, `image_subscriptions.rs:112`)

  v3 cites role files for pass values, so state "v3 wins".
- **S8. 200 picture rows per call** with signed image-server links exceed 128 KiB. Use 100, or "rows up to the body cap".
- **S9. Thin order.** Adoption before packet 4 needs `sb_source` (fan accounts arrive as out of reach) and `sb_capture` (listed as Milestone 2). Tables follow packets, not milestones.
- **S10. Bridge body.** Routes outside the three capped ones allocate whatever Content-Length says (`lib.rs:341-353`). Packet 2 covers this; name it in the proof.

</topic>

<topic id="claims-checked" summary="Claims verified in source">

# 5. Claims checked

| Claim | Result | Evidence |
|---|---|---|
| navigate, snapshot, dump token-free | Confirmed | `src-tauri/src/surreal_desktop_bridge.rs:88-90` |
| No repo script calls them | Confirmed (also the second `vv_watch.ps1` copy, health and state only) | `product/desktop/src-tauri/watcher/vv_watch.ps1:347,358`; `governance/scripts/vv_freeze.ps1:56` |
| Headless POSTs called token-free by the ISO test | Confirmed | `test_offline_full_installer_runtime.ps1:1003`; bridge `:94`, `:98` |
| Wildcard header; body cap on three routes | Confirmed | `src-tauri/src/lib.rs:372`; `:341-353` |
| 60 s scan; shared auto switch | Confirmed | `surreal_trial_workers.rs:28,770-777,757`; `config.rs:26-30` |
| Manual check bypasses pause and wait | Confirmed (new) | `surreal_trial_images.rs:203,225-229,306-311` |
| Interval clamp 5 min to 7 days | Confirmed | `image_subscriptions.rs:112` |
| Image track limit 1, max 16 | Confirmed | `jobs.rs:153,193,4165-4168` |
| Write lock is `lock_trial_work` | Confirmed | `surreal_trial.rs:145`; `surreal_trial_work_store.rs:836-840` |
| Probe before lock in finalize and import | Confirmed | `surreal_trial_images.rs:684-711`; `library.rs:709-713`; `surreal_desktop_localization.rs:438-442` |
| Resend of engine write harmless | Not true | `library.rs:684`; `surreal_trial_images.rs:699-701` |
| Store work on a blocking worker | Confirmed | `surreal_desktop_mode.rs:343-346` |
| Cookie sent to every host; redirects off only for fixtures | Confirmed | `image_batch.rs:2035,313,24` |
| Authority text lines to change; twins identical | Confirmed | `CLAUDE.md`/`AGENTS.md:150-152,173-177`; `PROJECT_CODEX.md:99`; `build_rules.md:21-23`; `PRODUCT_SPEC.md:531-532` |
| WP-0351 can be "done" | Doubtful | `TASK_BOARD.md:419,422` |

Not checked: the robots files of the first sources; whether the 456 candidates take part in placement; the hide field's owner.

</topic>

<topic id="part-one-check" summary="Part 1 promises with no packet, or a later one">

# 6. Part 1 promise check

| Part 1 says | Delivered | Gap |
|---|---|---|
| Step 2: "agents can no longer move your screen" | Packet 2 stops web pages only; seats in packet 8 | Overclaim (problem 9) |
| Step 4: pictures "enter her book by themselves" | The trigger is the settle hook in the worker file, packet 9; Milestone 1 "touches no hot engine file" | Add to packet 4: sync on link and when the book or calendar opens, from `provider_subscription_item` by success time |
| Step 5: by-date placement | Spike 8 may fail, leaving placement per item only | Say "where dates allow" |
| "Sending pictures to Facial is a folder" | No packet 0–12 | Add the neutral list plus hard-link folder to packet 6, or drop the sentence |
| "How thorough: Everything" (monthly) | No packet; runtime says weekly only | Name packet 9 or drop it |
| New tab: "I found one you missed", "Pictures you found that we missed" | Packet 10; fetching exists only from packet 11 | Move them to packet 11 |
| New tab: "4 questions wait for an agent" | Tasks arrive in packet 12 | Show from packet 12 |
| Quality of life: era bands, "Everything from this source" | No packet | Assign or drop |
| Step 8: "reads public sites from first page to last" | Newsen only where robots allow, else hand-in | Qualify |

</topic>
