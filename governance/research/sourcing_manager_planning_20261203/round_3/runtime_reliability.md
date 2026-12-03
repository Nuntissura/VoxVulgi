---
file_id: sourcing-manager-planning-20261203-round-3-runtime-reliability
file_kind: research_report
updated_at: 2026-12-03
role: runtime_reliability_engineer
round: 3
---

<topic id="decisions" summary="Final decisions for M3, M6, M8, M9, M10 and the critic points">

# Runtime reliability, round 3: decisions

1. **The clock exists already (M3).** The Images lane scans image subscriptions every 60 seconds and queues the ones that are due. Each walkable Sourcebook source owns one image subscription row. No new thread, lane or timer. "No timer" in draft v2 becomes "no new timer".
2. **One capture sequence (M6):** bytes to staging and flushed → hash → journal line → rename to the hash name → one database transaction. It needs hooks in four engine files. "Milestone 2 edits only the crawler file" is withdrawn.
3. **One save lock for Sourcebook (M9).** Every Sourcebook save takes it, appends its journal line, then takes the existing database write lock and commits. Journal order equals commit order; two saves on one record cannot lose an update, because saves are field-level and serialised.
4. **Restore is an operator-started job** that replays the journal into empty Sourcebook tables in chunks, resumable. Start-up only repairs the short tail after the last checkpoint.
5. **Saves never run on the window thread (M10).** Every Sourcebook command uses the existing blocking-worker helper. Verified in source that the helper exists; proof is a forced 60-second lock hold with no freeze event.
6. **Seat limits have numbers (M8)**, in the budget table.
7. **Tiles:** draft v2 decision 3 stands; numbers below.
8. **Decision 1 (existing write lock) reopens** only if the spike shows a single save slower than 300 ms at the 95th percentile.

</topic>

<topic id="clock" summary="M3: what was read, how it is reused, what it cannot do">

## The clock (M3), from source

- `IMAGE_SUBSCRIPTION_SCAN_INTERVAL` is 60 s (`surreal_trial_workers.rs:28`); the Images lane calls `schedule_desktop_image_subscriptions` at that pace (`:770-777`).
- A source is due when it is active, not stopped, has no queued or running job, its `next_allowed_refresh_at_ms` has passed, and its interval has elapsed since it was last queued (`surreal_trial_images.rs:306-311`). The interval is clamped to 5 minutes … 7 days (`image_subscriptions.rs:112`).
- The scan respects the automatic-checking setting, queue pause, recurring pause and per-source stop and resume (`surreal_trial_images.rs:172-213`, `:230-235`). It queues one `download_image_batch` job on the `image_archive` track with the row's page cap and delay and no cookie (`:262-280`, `:313-332`).
- The YouTube, Instagram and TikTok lanes have the same scan (`surreal_trial_workers.rs:754-761`). For M1 sources that scan is the clock and Sourcebook adds nothing.

**How Sourcebook uses it**

| Need | Existing mechanism |
|---|---|
| Weekly re-walk | interval 7 days |
| Next slice of an unfinished walk | interval 5 minutes while unfinished, plus a resume link on the row (hook below) |
| Wake after a block | `next_allowed_refresh_at_ms` with the existing retry kinds |
| Dig deeper now | existing "queue one" command |
| Pause all / pause one site | queue pause / stop and resume of that source |

**Limits.** It runs only while VoxVulgi is open, outside Safe Mode, with automatic checking on; the status line says so otherwise. A monthly re-walk exceeds the 7-day clamp: version one has weekly only. Sourcebook-owned rows appear in the Image Archive list unless UI marks them. The scan reads every image subscription row once a minute, so version one caps Sourcebook sources at 500.

**If the crawler cannot report where it stopped** (acquisition's reading spike): a walk is one job capped at 1,000 pages and ends "capped" beyond that.

</topic>

<topic id="capture-sequence" summary="M6: the sequence, the engine hooks by file, the crash table">

## Capture sequence (M6)

The crawler holds a picture's bytes in memory and knows the hash before writing (`image_batch.rs:1730-1791`, per the scope critic). Staging therefore costs one write, not a second download.

| Step | What | Lock held |
|---|---|---|
| 1 | Write bytes to `<store>/.staging/<hash>.part`; flush to disk | none |
| 2 | Hash from the bytes in memory; extension from content | none |
| 3 | Journal line (hash, size, link, page link, source, subject, event if known, job) appended and flushed | save lock |
| 4 | Rename to `<store>/<abc>/<hash>.<ext>`; an existing same-size file is kept and the part file removed | save lock |
| 5 | One database transaction: library item, provenance, lineage and Sourcebook rows; a second find of known bytes writes only the capture row | save lock + write lock |

**Engine hooks, honestly** (estimate 100 to 150 lines; not measured):

| File | Hook |
|---|---|
| `image_batch.rs` | the file write goes through the existing acquisition trait (new method, default = today's behaviour); the walk reports its resume link and why it ended |
| `surreal_trial_images.rs` | accept the store root (`:687`); a path that already exists becomes "known bytes" instead of an error (`:699-701`); keep the page link (`:683`, `:714`); extra statements in the same transaction (`:698-719`); `subscription_request` reads the resume link (`:313-332`) |
| `image_subscriptions.rs` | two optional fields on the row |
| `surreal_parity_installed_sources.rs` | choose the Sourcebook acquisition for a Sourcebook job (`:785`) |

Existing image jobs keep today's behaviour except the M11 safety fixes.

**Crash table**

| Crash after | Left behind | Start-up repair |
|---|---|---|
| 1 | part file, no line | delete; the link is fetched again |
| 3 | part file + line | re-hash the part file; equal: do 4 and 5; short or different: delete it and write a "void" line |
| 4 | stored file + line, no row | confirm the file exists with the line's size; do 5 through the adoption write path |
| 5 | complete | — |

Repair reads only journal lines after the last checkpoint (a checkpoint every 100 captures and at job end) and lists only `.staging`. Budget: 2 seconds, off the window thread, after the database is ready. Adoption lines are never replayed at start-up.

</topic>

<topic id="journal" summary="M9: concurrency, copies, restore">

## Journal (M9)

- **Field-level lines**: "note text is…", "tag added", "hidden", "placed on event". Never a whole-record replace. Each line has a sequence number and identifies a picture by hash, then path, then item id.
- **Order**: the save lock is taken first and is the only place lines are written, so file order is commit order. Lock order is always save lock, then write lock; old code never takes the save lock, so no deadlock.
- **Failed commit**: a definite failure writes a "void" line before the lock is released. An unknown outcome (timeout) is re-sent; ids are made by the caller, so a repeat is harmless.
- **Two copies**: primary on the data disk outside the picture store, second in app data. A save needs one copy written; a capture needs the primary. The lagging copy is caught up at start and after the next save, outside both locks. The status line says when a copy is behind.
- **Bulk actions**: one line per chunk of 200 pictures; a 50 ms pause between chunks so cancel and queue pause get in.
- **Restore into the app**: a job reads the journal in order, 200 lines per transaction, checks each named file exists, creates library items through the adoption path and re-attaches facts by hash. Unmatched lines are counted and shown.
- **Check**: an operator-started compare of journal against database: counts per kind plus a sample.
- **Not covered**: the old library and subscriptions. A picture deleted on the old page is journaled as hidden the next time Sourcebook lists it.

**Window thread (M10).** `query_store` runs store work through `spawn_blocking` (`surreal_desktop_mode.rs:341-348`); a timed variant records where a command spent its time (`:350`). All Sourcebook commands use it. At most 4 Sourcebook saves wait at once; the page keeps one save in flight per field and shows "saving…", then "saved" only after commit.

</topic>

<topic id="budget" summary="The one final budget table">

## Final budget table (start values until the spikes and one canary)

| Area | Limit | Value |
|---|---|---|
| Clock | scan; unfinished walk; re-walk | existing 60 s; 5 min; 7 days |
| Walk | slice | 200 pages or 10 minutes; fallback 1,000 pages a job |
| Pace per host | pages / pictures | one per 2 s / one per second |
| Daily cap per host | pages / pictures | 2,000 / 5,000 |
| Handed-in links | per host a day; hosts with no profile | 200; 20 links a day in total, one per 5 s |
| Test walk of a proposed source | size; per day | 10 pages + 20 pictures; 10 |
| Sources | Sourcebook-owned subscriptions | 500 |
| Save | chunk; lock hold; pause between chunks | 200 rows / 256 KiB; under 250 ms; 50 ms |
| Save | retries; waiting saves | 3 (100 → 400 ms); 4 |
| Reads | at once; page; queries per view | 2; 200 rows; 3 |
| Journal | checkpoint; start-up repair | every 100 captures; 2 s |
| Disk | pause below | 20 GB database volume; 25 GB data disk |
| Tiles | size; workers on view / ahead | existing 480 px (about 40 KB); 2 / 1 at 5 a second, two screens |
| Tiles | requests in flight; queue; cache | 8; 256 newest first; 5 GB on the data disk (about 125,000) |
| Bridge | connections; body | 16; 128 KiB on every route |
| Seat | rate; seats at once | 2 requests a second, burst 10; 3 |
| Seat | open tasks: per seat / per subject; claim | 2 / 4; 30 minutes |
| Seat | per answer | 10 sources, 50 links |
| Seat | per day | 30 sources, 300 links, 200 answers |
| Seat | `suggest` outside a task, per day | 5 sources, 20 links |
| Mentioned, not listed | stored names | 200 a slice, 500 a subject |

"Mentioned, not listed" is cheap: names come from pages already fetched, saved as one chunk per slice, with no extra request.

Tiles, for UI: calendar rows reuse the same tile; a missing tile returns a placeholder at once; eviction runs off the request path; the viewer opens the original file.

</topic>

<topic id="spikes" summary="Spikes this role owns, with pass values">

## Spikes (packet 0, on a profile copy in a throwaway worktree)

| # | Measured | Passes when | If it fails |
|---|---|---|---|
| R1 | 1,000 single saves while a dig slice and a YouTube refresh run | 95 % under 300 ms; none over 5 s | decision 1 reopens: own serialiser for prefixed tables |
| R2 | 200-row chunk; 37,000-row write with a cancel issued during it | chunk holds the lock under 250 ms; cancel done within 1 s | smaller chunks, longer pause |
| R3 | Forced 60 s lock hold with a save pending | zero `freeze_detected` rows; save completes | the command is not on a blocking worker: defect |
| R4 | Journal append and flush on the data disk; replay of 100,000 lines; kill after steps 1, 3, 4 | append under 30 ms at 95 %; replay under 10 minutes with equal counts; each repair correct | per-chunk flush; restore stays a long job |
| R5 | Sockets in TIME_WAIT on the store port, 30 minutes of busy queue | under 500 | the one-line pool fix becomes a prerequisite packet |
| R6 | 60 tiles cold, then warm; sustained rate with 2 workers | 3 s; 300 ms; 20 a second | in-process decode instead of one ffmpeg per file |
| R7 | Filtered count at 3 million rows (with data model) | under 500 ms at 95 % | gallery shows no totals |
| R8 | Fixture source of three slices, app minimised and untouched (packet "one source end to end") | all three slices and the queued re-walk complete with no bridge or window call | cursor hook wrong; fall back to one capped job |

Settled by reading this round, no spike needed: a scheduler exists (the clock); saves have a blocking-worker helper.

</topic>

<topic id="critic-answers" summary="Round 2 critic points aimed at this role">

## Critic points

- Red team 5, scope contradiction 3 and S8 (no clock): settled by source.
- Red team 6, scope contradictions 1 and 2 (capture path): one sequence, four engine files named.
- Red team 7 (journal): all six accepted: save lock, field-level lines, flush and re-hash, copy rule, no adoption replay, restore job.
- Red team 8 (window thread, ceilings): rule, proof R3, values R1 and R2.
- Scope contradiction 9 (unique index on the hash): the hash is the record id, so no unique index is needed and a repeat is not an error.

</topic>

<topic id="appendix-text" summary="Final Appendix E text, under 400 words">

## Appendix E. Runtime (final text)

**The clock.** VoxVulgi already checks its image sources once a minute and queues the ones that are due. Every source Sourcebook can read is one of those sources, so slices, weekly re-reads and retries after a block need no new timer. It works while VoxVulgi is open with automatic checking on. Linked YouTube, Instagram and TikTok sources use their own existing schedule.

**Saving.** Every save runs on a background worker; the window never waits. A save writes one line to the safety copy, then the database, under one Sourcebook lock, so the safety copy is always in the same order as the database. Saves change one field at a time, so two saves on one picture both survive. "Saved" appears only after the database confirms. A save can wait behind a long existing operation; the field shows "saving…".

**New pictures.** Bytes go to a staging folder and are flushed; the hash is the file name; the safety-copy line is written; the file is renamed; one database transaction records it. A crash at any point is repaired at the next start from the last few safety-copy lines and the staging folder.

**Safety copy.** Plain text, one line per fact, on the data disk outside the picture folder, with a second copy in app data. It holds subjects, events, sources, which picture belongs to whom and to which event, tags, notes, favourites and hidden. Restoring is a job the operator starts; it rebuilds Sourcebook from the lines and reports anything it could not match. It does not cover the older library or subscriptions.

**Limits.** Per host: a page every 2 seconds, a picture a second, 2,000 pages and 5,000 pictures a day; slices of 200 pages. Collecting stops below 20 GB free on the database disk or 25 GB on the data disk. Agent seats: 2 requests a second, 10 sources and 50 links per answer, 30 sources and 300 links a day. All are start values.

**Engine edits.** Four engine files get small hooks: the crawler, the image worker, the image-source record and the job starter.

**Disks.** The database stays on C: (2.3 % free); pictures, staging, tiles and the safety copy go to the data disk.

**Proofs.** Crash at three points; a forced 60-second lock with a live window; three slices completed by a minimised, untouched app; restore into an empty profile with equal counts.

</topic>

<topic id="open" summary="Not inspected">

## Not inspected

- Where a finished image-source job updates its row on success; what restarts a job left running after a crash.
- Whether the tile generator holds a store permit while ffmpeg runs.
- Every number above: no run was made. The hook line estimate is a guess from reading.

</topic>
