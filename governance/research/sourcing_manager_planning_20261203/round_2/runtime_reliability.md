---
file_id: sourcing-manager-planning-20261203-round-2-runtime-reliability
file_kind: research_report
updated_at: 2026-12-03
role: runtime_reliability_engineer
round: 2
---

<topic id="what-changed" summary="Changes since round 1">

# Runtime reliability, round 2

## What changed since round 1

1. **Cut for version one**: the write queue and writer thread, the four-gate crate and its source test, socket and process gates, hash chain, fencing numbers, receipts table, change events, long-poll, pace learning, the meter drawer, the verify job, frames. Version one adds **no thread, no lane and no timer**.
2. **One new mechanism, replacing three**: an append-only **recovery journal** file. It replaces the nightly mapping export, the `staged` row and the audit chain, and it is the L7 recovery path.
3. **Corrected fact**: the write mutex is the app-wide convention, not a minority habit. Grep finds 164 lock calls in 38 engine files, against `BEGIN TRANSACTION` in 45. Digest 03 said 11 files; my round 1 line "34 files bypass the mutex" was wrong. Sourcebook takes the same mutex.
4. **Corrected budget**: the "5 % free" guard would hold for ever on C: (2.3 % free). Guards are now absolute, and Sourcebook puts nothing bulky on C:.
5. **Arithmetic redone** around walking sources, not cells × queries: one subject's mechanical sweep is one to two days, a normal cell minutes.
6. Milestone 2 pacing is the existing crawler's page delay plus the existing single image slot. No new gate crate.

</topic>

<topic id="verified-facts" summary="V5, V9, V14 with file and line">

## Verified this round (read-only)

**V5, store seam** (`product/engine/src/surreal_trial.rs`)
- `query` is `pub(crate)` and returns `Result<Vec<Value>, String>` (:285). Timeout 60 s, 300 s in a startup phase (:8-9); digest 05's "20 s" is wrong.
- A write is sent once (:296; write detection :76-82). A timed-out write returns "storage is slow" (:311-312): outcome unknown.
- Conflict is the exact string `SurrealDB transaction conflicted` (:332). Every other failure collapses to `SurrealDB statement failed`; the server's reason is dropped outside tests (:326-334). A caller cannot tell "already exists" from a syntax error.
- `writes: Arc<Mutex<()>>` (:145), taken through `lock_trial_work` (`surreal_trial_work_store.rs:836-840`) or directly. Some holders keep it across many round trips (`surreal_trial_images.rs:617-662`: up to 128 alias reservations under one guard).
- Nine transaction-issuing files show no lock call in the same file. File-level grep only; a caller may hold the lock.
- Pinned server is 4.0.1 (`surreal_desktop_runtime.rs:542`); the launch line has no `sync` parameter (`surreal_desktop_runtime/windows.rs:90`), so the documented default `sync=every` applies. Server-side retry on the pinned binary: NOT_INSPECTED; one store test settles it.
- **What a new crate needs**: one new engine file exposing `read` and `write_chunk`. `write_chunk` takes the mutex, sends one transaction, releases, and maps the two exact strings to typed errors (Conflict, OutcomeUnknown, Refused); a unit test pins the strings. No edit to `surreal_trial.rs`. Because the refusal reason is lost, Sourcebook writes are upserts with caller-made ids only.

**V9, HTTP client pool** (ureq 3.2.0, `Cargo.lock:1585-1586`; source read in the local cargo registry)
- Defaults: 10 idle connections overall, 3 per host, 15 s idle age (`config.rs:889-891`). VV's store client sets none of them (`surreal_trial.rs:211-216`).
- No cap on active connections: `connect` opens a new socket whenever no idle one exists (`pool.rs:29-57`). On return, idle connections beyond 3 per host are dropped (`pool.rs:211-222`).
- `age()` returns `now.duration_since(now)`, always zero (`pool.rs:153-155`), so the idle-age limit never fires in this version.
- Consequence: up to 3 concurrent store requests reuse 3 sockets with no churn. Each extra simultaneous request costs one socket that is closed afterwards and waits 4 minutes in TIME_WAIT. Writes are serialised by the mutex; reads are not (9 lanes, job threads, UI commands). The churn rate in VV is NOT_INSPECTED; `Get-NetTCPConnection -State TimeWait` grouped by the store port during a busy queue settles it.
- Sourcebook rule: at most 2 concurrent store reads. Recommended separately, outside this feature: one line raising the store client's idle cap.

**V14, disks and locations** (volume query; `paths.rs`; path files in the app-data `config` folder; bounded size count of app-data folders)

| Thing | Where | Measured |
|---|---|---|
| C: | NTFS, fixed | 174.2 GB free of 7,450.8 GB (2.3 %) |
| D: | NTFS, fixed | 3,619.4 GB free (24.3 %) |
| Z: | SMB share `\\MIR\home` | 4,283 GB free |
| App data | `%APPDATA%\com.voxvulgi.voxvulgi` (C:) | — |
| Database | `<app data>\surrealkv` | 61 files, 3.83 GB |
| Thumbnail cache | `<app data>\cache\thumbs` (`paths.rs:510-516`) | 12,665 files, 0.50 GB: at its 512 MiB cap, about 40 KB each |
| Old SQLite backup | `<app data>\sqlite_backup` | 5.38 GB |
| Download folder | `download_dir.txt` → `D:\yt fetch` | — |
| Video root / image root | `feature_storage_roots.json` → `Z:\Video\…` / not set | images go under the download folder |
| Staging | none exists; the crawler writes straight into the job folder | — |

Credential and session files were not opened.

</topic>

<topic id="critic-answers" summary="Accept, reject or change, per critic point">

## Critic points in my area

| Point | Answer |
|---|---|
| Red team 8: writer takes the legacy mutex and starves legacy work | **Changed.** No bulk writer. Sourcebook writes are operator edits and small side records, in chunks of at most 200 rows with a pause between chunks. Spike S1 measures wait and hold |
| 8: a walk holds the lane slot; a job sleeps through a cooldown | **Accepted.** No new lane. A dig job is one chunk (200 pages or 10 minutes); waiting is a row with a wake time, never a sleeping thread |
| 8: orphan file after a crash; `staged` row lost | **Accepted.** Journal, below |
| 8: writer dies, edits hang, note text lost | **Accepted.** No writer thread. "Saved" appears only after commit; text stays in the field on failure |
| Red team 5: recovery misses notes, tags, calendar; nightly scan | **Accepted.** Journal written with each fact, from the first packet that stores one |
| Red team 2 and 4: months of work; self speed-up; 404 storms | **Accepted.** Arithmetic below; no automatic speed-up; a 404 burst is a block signal; no id-range probing |
| Smaller: 5 % guard on C: | **Accepted.** Absolute guards |
| Smaller: host counters flushed late | **Accepted.** Daily counters reserved in blocks of 50 before use; a crash counts the rest as spent |
| Smaller: expiry checked only at the next claim | **Accepted.** "Working" is computed at read time |
| Smaller: daily random re-fetch | **Cut** |
| Scope 7, 9: reuse the Images lane and receipt files; defer fencing, chain, queue | **Accepted** (L9) |
| Scope contradiction 5: timer list | **Resolved.** New code adds none. Inherited: 1 s lane claim loop, 350 ms cancel re-read, 200 ms child poll |
| Scope contradiction 16: thumbnail location | **Resolved.** One tile cache, outside the store root, on the library volume |
| Scope: budget numbers unmeasured | **Accepted.** All are start values |

</topic>

<topic id="write-path-and-journal" summary="Write path, crash window, recovery journal">

## Write path and the recovery journal

**Write path (both milestones).** UI command or bridge command → `write_chunk` → existing mutex → one transaction → release. Upserts with caller-made ids, so a conflict or an unknown outcome is re-sent safely (3 tries, 100 → 400 ms). No file, network or hashing work while the mutex is held (`VV-DBRUNTIME-003`). A long legacy hold (root rebind, about a minute) shows as "saving…" on the field.

**Journal.** Plain text, one JSON line per fact, daily segments, append-only, flushed to disk per line (edits are rare) or per picture.
- Lines: subject, event, tag, note, favourite, hide; and per stored picture: hash, extension, size, source link, page link, subject, event, job, time.
- Order: journal line first, then the database commit. A line with no commit is re-applied at start.
- Place: a recovery folder on a different volume than the database and outside the picture store (default: the library volume, D:), with a second copy in app data. It holds the meaning the file names hide, so where it may live depends on the operator's answer on why names are opaque.
- Size: about 0.5 KB a line; a million pictures is about 0.5 GB.
- Start-up reads only the lines after the last checkpoint: no table scan, no tree scan.

**Crash between file move and commit (Milestone 2).**

| Step | Crash after it leaves | Start-up repair |
|---|---|---|
| 1 Download into `.staging` on the store's own volume, hashing while writing, completeness check | a staging file, no journal line | delete it; the link is fetched again |
| 2 Journal line | staging file + line | redo 3 and 4 |
| 3 Rename to the hash name (an existing same-size file is adopted) | stored file + line, no row | redo 4 from the line |
| 4 Database transaction: library item plus side records, one transaction | complete | — |

The staging folder is the only folder ever listed, and only at start. The existing crawler already writes an intent before the file (`surreal_trial_images.rs:652-654`, `repair_state='downloading'`) and commits after it (:698-719); the hash-named store adds steps 2 and 3. If Milestone 2 keeps today's file names, steps 1 to 3 wait and the journal still records each picture at commit.

**Exit gates.** Milestone 1: delete the Sourcebook tables on a profile copy, replay the journal, compare. Before the first hash-named file: rebuild a readable folder tree from the journal alone, with no database.

</topic>

<topic id="minimal-gates" summary="What Milestone 1 and Milestone 2 need, and the arithmetic">

## Minimal gates

**Milestone 1 (no network).**
- Writes as above; journal from the first operator fact.
- Reads: keyset pages of 200, at most 3 queries per view open, at most 2 at once. Counts for arbitrary filters are unproven at 3 M rows (S1).
- Tiles: see the table. Browsing never probes storage; a missing or NAS-offline file shows a placeholder.
- Disk: tile cache and journal off C:; absolute guards.

**Milestone 2 (one dig loop on the existing crawler).**
- **Pace**: the crawler is one thread with one client and sleeps between pages (`image_batch.rs:306-315`, `:531`); the `image_archive` track runs one job at a time. One slot plus a page delay is therefore the host gate. Sourcebook sets the delay per site (existing default is 350 ms, maximum 10 s). Needed from acquisition: a delay between image requests too, since pictures on one page are fetched back to back (NOT_INSPECTED in detail).
- **Daily cap** per host, reserved in blocks.
- **Block signals** end the chunk with a hold row (reason, next attempt): 403, 429, challenge text in a 200 page, login redirect, short body, 404 burst, suddenly empty listing. Never "nothing found" (L3).
- **Redirects**: the crawler disables them only when a network origin is set (`image_batch.rs:311-314`); the private-address guard must cover the other case too.
- **Disk guard** checked before each chunk, not on a timer.
- **Status line**: Calm / Working / Waiting: site until time / Paused / Disk low. Pause is the existing queue pause and job cancel; the cursor is kept.
- **Claims**: a row with expiry, renewed by any call; no fencing, because agents cannot write evidence. Idempotency through the existing receipt files.

| Budget | Start value |
|---|---|
| Write chunk; retry | 200 rows / 256 KiB; 3 tries, 100 → 400 ms |
| Store reads from Sourcebook | 2 at once; 200 rows a page; 3 queries a view |
| Page pace, unknown site / Korean community | 2 s / 4 s |
| Picture pace, per host | 2 a second |
| Daily cap per host, pages: unknown / community | 2,000 / 500 |
| Daily cap per host, pictures | 20,000 |
| Dig chunk | 200 pages or 10 minutes |
| Hold after a block | `Retry-After`, else 1 h doubling to 24 h; challenge page: until the operator acts |
| Free space: database volume / library volume | pause below 20 GB (warn 50) / 25 GB |
| Tiles: size; on view; ahead of view | 320 px; 2 workers; 1 worker, 5 a second, two screens |
| Tile cache | library volume, 5 GB (about 125,000 tiles), eviction off the request path |
| Viewer | the original file; no second copy in Milestone 1 |
| Bridge | 16 connections; 2 requests a second per token; 128 KiB body on every route |
| Claim | 15 minutes, renewed by any call |

**Arithmetic (L4).** Time = pages × page pace + pictures ÷ picture pace.

| Work | Pages / pictures | Time | Limit per host per day |
|---|---|---|---|
| One event at one gallery site | 45 / 300 | 4 min | 44 such cells |
| One whole source walked | 420 / 6,000 | 64 min, about 7 chunks | 3 walks (picture cap) |
| One event on a community board | 40 / 100 | 3.5 min | 12 cells |
| One subject, 30 sources of 300 pages and 3,000 pictures, one slot | 9,000 / 90,000 | 17.5 h of crawler time | one to two days |
| A 5,000-page board | 5,000 | 10 days | shown as partly dug with an end date |

The red team's 73 days came from cells × search queries; version one has no search engine route, and a walk fills a whole column at once. All figures are unmeasured until the fixture run and one live canary.

</topic>

<topic id="bridge-and-thumbnails" summary="Bridge safety under L8, thumbnail agreement with UI">

## Bridge safety (runtime part; facts belong to V8)

- Sourcebook commands return data and never call navigate or a UI action.
- Body cap on every route: digest 03 reports uncapped `Content-Length` allocation outside three routes.
- Connection cap with a 503 answer; per-token rate limit with 429.
- Reject a request that carries an `Origin` header or a `Host` other than `127.0.0.1:<port>`; token on every POST.
- Path inputs only from one inbox folder.

## Thumbnails (for UI to confirm)

The existing cache is full at 512 MiB with 12,665 files; a gallery over more pictures would thrash it, so tiles get their own cache and cap. Thumbnails today cost one ffmpeg process per file (digest 03). Target: a first screen of 60 tiles in 3 s; if S2 shows under 20 tiles a second, decode in-process. CPU only.

</topic>

<topic id="later-and-open" summary="Later list, proofs, open items, operator questions">

## Later (not version one)

Write queue and writer thread; gate crate and source test; socket and process budgets; change events and long-poll; pace learning; meter drawer and automatic holds beyond disk and host; fencing; hash chain; receipts table; verify job; frames; NAS staging rules; restart warm-up; a shared host gate with the YouTube, Instagram and TikTok lanes (needed before any signed-in route).

## Proofs kept

Journal replay; crash injected after steps 1, 2 and 3; an edit during a busy queue shows "saved" only after commit; a dig chunk never sleeps in the lane; fixture 429, challenge and 404 burst give a hold; daily cap survives a crash loop; idle Sourcebook does zero stats, hashes and listings; TIME_WAIT under 500 in a 30-minute run; same bytes from two links give one file.

## Open

- Mutex wait and hold under a running queue; counts at 3 M rows (S1).
- Whether the crawler can resume a walk from a cursor: NOT_INSPECTED; acquisition.
- What restarts an image job left `running` after a crash: NOT_INSPECTED.
- Churn of store sockets today (V9 measurement above).

## For the operator (two lines for the lead's list)

1. Where may VoxVulgi keep the small recovery notebook that says which picture is whose: on the big data disk, away from the pictures? Default: yes.
2. May VoxVulgi stop collecting by itself when a disk runs low? Default: yes.

</topic>
