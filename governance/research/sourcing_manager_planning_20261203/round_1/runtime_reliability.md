---
file_id: sourcing-manager-planning-20261203-round-1-runtime-reliability
file_kind: research_report
updated_at: 2026-12-03
role: runtime_reliability_engineer
round: 1
---

<topic id="recommendations" summary="Ten rules, each with why, reuse, risk and proof">

# Runtime reliability: recommendations

Core idea: **four gates**. Sourcing code may touch the database, the disk, the network and child processes only through four gate functions in one small crate (working name `vv_budget`). Each gate enforces a hard limit and feeds the meter the operator sees. A source test forbids `ureq::`, `Command::new`, `File::create` and `.query(` anywhere else in the sourcing crates. Hammering then needs a deliberate change to one file, not an accident in any file.

| # | What | Why (evidence) | Reuses | Risk → mitigation | Proof |
|---|---|---|---|---|---|
| R1 | One bounded write queue, one writer thread, batched transactions | Writes sent once, no batching, mutex covers 11 of 45 files. Server default `sync=every` means one disk sync per commit, so 200 rows per commit cost one sync, not 200 | `SurrealTrial.writes` mutex, `THROW` ownership checks | Long mutex hold → 200-row cap, alarm at 2 s | T1, T2 |
| R2 | Deterministic row ids; every write is an upsert | Makes retry after conflict or timeout harmless | Record-key pattern in bootstrap | Wrong id scheme → duplicates, caught by T7 | T2, T7 |
| R3 | Gallery and calendar read rollup rows; never count captures | 152 s library count; N+1 hydration | Keyset pagination, `VV-0341-LISTS-001` | Rollup drift → on-demand recount | T3 |
| R4 | Database is the file index: no scan, hash or stat on a timer | 88.5 MB re-hash per poll; 255 per-row stats; 2.4 M files | `media_file_digest_cache`, availability observations | Files moved outside VV → explicit budgeted verify job | T5, T6 |
| R5 | Local staging, completeness check, one move into fanned-out folders | Truncated JPEGs passed as complete; 174,995 files in one folder | `PhysicalOutputGuard`, `isolated_directory` | Staging fills → free-space guard | T8, T9, T17 |
| R6 | One socket budget, per-host pacing and breaker, children counted | 15,825 TIME_WAIT sockets; 255-request burst block | WP-0345 pooled client, YouTube cooldown/canary shape | Slower digs → shown as "pacing" | T4, T10 |
| R7 | Leases with fencing number; idempotent commands with stored receipts | Stale and racing lock files, two ledger repairs | Dotted-command receipts, claim nonce | Agent thinks past the lease → 10 min, renewed by any call | T11, T12 |
| R8 | VV writes the evidence; status derived from it; hash-chained audit | "Exhausted" after one search; 579 free-text source names | `ingest_provenance`, lineage, trace | Gamed counters → counters come from the gates | T13, T14 |
| R9 | Events from the single writer; a short allowed-timer list | Seven parallel poll loops; each lane adds a 1 s store poll | Lane condvar `wake()`, Tauri events | Missed event → 30 s safety tick | T15 |
| R10 | One status strip, one pause switch, automatic holds with plain reasons | Operator cannot see why VV is slow | Queue pause flag, `vvwatch`, trace writer | Pause loses work → queue drains, cursors kept | T16 |

</topic>

<topic id="numeric-budgets" summary="Defaults for every limit">

## Numeric budgets (defaults; all are settings)

| Area | Budget | Default |
|---|---|---|
| Write queue | bulk capacity / reserved for operator edits | 4,096 / 256 intents |
| Write queue | batch rows / payload / linger | 200 / 256 KiB / 500 ms |
| Write queue | slow-down mark; wait when full | 75 % stops fetch permits; 10 s then `held` |
| Write retry | conflict or timeout | 5 tries, 50→800 ms with jitter, then split; bad row to dead-letter |
| Store requests | concurrent from sourcing = idle pool size | 8 |
| Reads | page size; queries per view open | 200 keyset; ≤ 3 |
| File writes | concurrent local / NAS | 4 / 2 |
| Disk write rate | local / NAS | 40 / 20 MB/s |
| Hashing | download; verify job | streamed while writing; 1 worker, 50 MB/s local, 20 MB/s NAS |
| Stat calls | verify job only, local / NAS | 500 / 50 per s |
| Folder size | entries per folder | ≤ 4,096 (two-level hex fan-out) |
| Free space | library / staging / database volume | max(10 GB, 5 %) / 5 GB / 5 GB (pauses all) |
| Thumbnails | workers; rate | 1; ≤ 5/s; viewed or newly accepted only; yields at queue > 50 % |
| Frames | ffmpeg at once; threads; frames per video before cull | 1; 2; 2,000; GPU never |
| Outbound sockets | total / per host / media CDN host | 16 / 2 / 4 |
| Request pace | per host / CDN | 1 per 2 s ±30 % / 2 per s |
| New connections | target / warn / auto-pause | 120 / 300 / 600 per min |
| Host breaker | trip; hold; release | 3 block answers in 10 min; 1 h doubling to 24 h; one canary |
| Child processes | total; yt-dlp `-N` | 3; 2 (counted as sockets) |
| Bridge | connections; per-agent rate; long-poll | 16; 2 req/s (burst 10); ≤ 20 s |
| Lease | duration; cap without measured progress | 10 min; 60 min |
| Claims | per agent / per subject | 2 / 4 |
| Receipts | dedupe window | 30 days; audit rows kept |
| Pause | time to quiet | ≤ 30 s |
| Restart | warm-up | half network budget, 5 min |

</topic>

<topic id="write-path" summary="Q1: queue, batching, backpressure, retry, fast reads">

## 1. Database write path

- **Shape.** A bounded std `sync_channel` feeding one writer thread; same backpressure as tokio's bounded mpsc, without adding a runtime the engine lacks. The writer takes the existing `writes` mutex once per batch and sends one `BEGIN … COMMIT`.
- **Load.** 50,000 records/hour is 14 rows/s, about two commits a second. Design ceiling 1.4 M rows/hour. UNVERIFIED until benchmarked on a profile copy; SurrealDB publishes no throughput figures.
- **Frames get no row each.** The old job wrote 176,372 frame rows (459 MB). One row describes a frame set; a capture row appears only when a frame is kept.
- **Full queue.** Nothing is dropped or spilled. At 75 % the network gate stops handing out fetch permits, so producers slow first. At 100 % a command waits 10 s, then returns `held: write_queue_full`. Operator edits (notes, tags, decisions) use reserved capacity and go ahead of bulk.
- **Retry.** SurrealDB 4.0 retries a standalone conflicting statement itself (up to 10 attempts) but not statements inside `BEGIN/COMMIT`, so batches need client retry. Deterministic ids make a re-send safe, even after a timeout.
- **Acknowledge after commit.** A tool call returns only when its rows are committed. A crash can lose queued intents, never acknowledged ones; cursors advance in the same batch as their rows.
- **Reads.** SurrealDB uses snapshot isolation, so reads do not wait for writers. Views read rollups (subject, event, source, day) updated in the same batch. Thumbnails come from a local cache keyed by content hash: no query per tile.
- **Limit.** The 34 older files that bypass the mutex are untouched; retry absorbs conflicts with them.

</topic>

<topic id="disk" summary="Q2: millions of files and NAS">

## 2. Disk

1. No timer may enumerate a folder, stat a file or hash a file.
2. Hash once, while bytes stream to staging. Cache by path + size + modified time; re-hash only on change or in an explicit verify job.
3. Staging is a local fixed disk: never the NAS, never the database folder. Acceptance: byte count equals declared length, image decodes to its end marker, hash not already known. Then one move (same volume) or copy-then-rename (NAS).
4. Two-level fan-out with opaque names keeps folders small and satisfies R7. The old names shared leading characters across 174,995 files in one folder, the worst case for NTFS short-name generation (Microsoft cites 100k–300k files). Fan-out avoids it without touching Windows settings.
5. No file watchers: over SMB, change notification is capped at 64 KB buffers and overflows into "re-enumerate the folder".
6. NAS calls reuse standing bounds (700 ms root check, 3 s write probe, pool of 4). An unreachable NAS holds only work aimed at that root; no silent local fallback.
7. Thumbnails and cache eviction stay off the import path (WP-0324 lesson). Free space: one cached check per volume every 30 s.

</topic>

<topic id="network-and-ports" summary="Q3: pooling, caps, children">

## 3. Ports and network

- **Finding in VV source.** The SurrealDB client uses default pool settings (`surreal_trial.rs:211-216`). ureq defaults: 3 idle connections per host, no cap on active ones (3.1.2 source; VV pins 3.2.0, UNVERIFIED for that version). More than 3 concurrent store requests open extra sockets that close on return, each then held 4 minutes in TIME_WAIT. Nine lanes at 1 s plus job threads at 350 ms make this plausible today; not measured. Sourcing caps its own store concurrency at 8 with a matching idle pool.
- **Outbound.** One shared keep-alive client. Every request needs a global permit, a host permit and a host pace slot. `Retry-After` is honoured. No HEAD per candidate, no ping per item; health checks are single-flight.
- **Breaker.** Block answers (403, 429, challenge page) create a durable per-host hold with reason and next-attempt time, released by one canary. Shape copied from YouTube protection, thresholds not (the spec forbids that).
- **Budgets belong to VV, not agents.** Five agents on one site share one site budget.
- **Children.** A child needs a process permit and reserves its sockets up front. ffmpeg never receives a URL: download first, extract locally. gallery-dl is not in VV; if added, same rule.
- **Bridge.** Thread-per-connection is unbounded, and a polling agent opens a new loopback connection per call from the same machine-wide port range. Add a connection cap, a per-agent rate limit (`429`), and a long-poll `wait`.

</topic>

<topic id="agent-concurrency" summary="Q4: leases, idempotency, no double import">

## 4. Several agents on one subject

- **Unit of work**: one calendar cell (event × source), one account sweep, or one video.
- **Lease row**: unit, holder, ever-increasing fencing number, expiry. Any tool call on the unit renews it: no heartbeat loop. Expiry is checked inside the next claim transaction: no reaper timer, no lock files.
- **Fencing** (Kleppmann): each write carries the number; VV rejects an older one in the same transaction, so a stalled agent cannot overwrite its successor.
- **Agent dies**: the lease runs out and the unit reopens with its cursor intact, because VV did the fetching and holds the progress.
- **Idempotent commands**: `operation_id` + `actor_id` on every mutation; receipt stored as a database row; same id and input returns the stored receipt, different input 409. The dotted-command behaviour, moved from files to rows.
- **Never the same file twice**, three locks: (1) canonical URL claim (`media_source_identity` + aliases); (2) capture id = content hash, so concurrent accepts conflict at commit and the loser attaches its source to the existing capture; (3) final rename refuses to overwrite.

</topic>

<topic id="attestation" summary="Q5: meaning and minimum mechanism">

## 5. Attestation in plain terms

**VV keeps the notebook. Agents cannot write in it; they ask VV to do things, and VV records what actually happened.**

- **Receipts as a side effect.** Each tool call stores actor, operation, lease, times, and counters measured by the gates: requests, status codes, bytes, pages fetched, items listed, new versus seen, files accepted, duplicates, blocks.
- **Status is derived.** "Exhausted" requires VV to have reached the end of a listing; "blocked" an observed block answer; "dry" a fetched result page for each required query. An agent's own claim is stored as *asserted* and shown beside the evidence ("agent says done: 1 page, 11 items").
- **Append-only audit.** Rows carry a sequence number and `sha256(previous hash + row)`; no edit or delete command exists; the head hash is copied daily to the diagnostics trace. An in-place repair becomes detectable for one hash per row.
- **Cheap re-checks.** (a) daily sample of 50 captures: stat and size, 5 re-hashed; (b) rollup versus indexed count on demand; (c) re-fetch page one of a random "exhausted" cell and reopen it if unseen items appear; (d) receipt totals must equal the network gate's per-host counter.
- **Actor identity** is a session token issued by the bridge: a lookup, not cryptography.
- **Not building**: per-agent keys or signatures, Merkle trees, transparency logs, external timestamping, write-once storage. The threat is over-optimistic agents and silent repairs, not a skilled attacker.

</topic>

<topic id="events-and-polling" summary="Q6: events and allowed timers">

## 6. Events instead of polling

The single writer knows what changed. It bumps a generation number and emits one coalesced UI event (at most every 500 ms); agents long-poll. SurrealDB live queries are rejected for now: they need WebSocket, and VV's client is blocking HTTP.

Allowed timers, complete list: lane safety tick 30 s (normally woken by enqueue); meter sample 1 s (memory only); meter trace row 60 s; free space 30 s; NAS reachability 60 s per root; schedule tick 60 s on the existing maintenance thread; cancel is an in-memory flag with a 5 s store re-read fallback. Anything else is a defect (T15).

</topic>

<topic id="meter-and-pause" summary="Q7: what the operator sees">

## 7. Resource meter and pause

A status strip (no cards) in plain words: **Calm / Busy / Holding back / Paused / Blocked: site X until 14:20**. Drawer: write queue, disk writes and free space per volume, open sockets and new connections per minute, per-site pace and holds, running helpers, active claims, "GPU: not used". The meter reads the gates' own counters, so it cannot disagree with enforcement. Also on the bridge and in the trace.

**Pause**: no new permits or claims → running requests finish or time out (≤ 25 s) → helpers stop, killed after 10 s, partial files stay staged → write queue drains → lease clocks freeze → receipt written. Automatic holds use the same path: low disk, commit time above 5 s for a minute, 600 new connections a minute, queue full for a minute, NAS unreachable.

</topic>

<topic id="crash-and-startup" summary="Q8: restart and ordering">

## 8. Crash, restart, startup order

Order: database ready (`VV-STARTUP-001`) → sourcing tables (`DEFINE TABLE IF NOT EXISTS`) → audit tail check (1,000 rows) → recovery sweep → writer → gates and meter → lane → bridge commands.

The sweep is database-driven, never a folder scan: `running` operations become `interrupted`; each `staged` row gets one stat and is accepted or discarded; leases expire by themselves. Site holds carry absolute times, so a restart cannot shortcut a cooldown. Runs resume from cursors at half pace for 5 minutes. Shutdown: stop permits, join sourcing workers, drain writer, then the existing order (`VV-DBRUNTIME-005`). The engine's recovery of running jobs is NOT_INSPECTED; sourcing does not rely on it.

</topic>

<topic id="acceptance-tests" summary="Q9: tests that would have caught each failure">

## 9. Acceptance tests

| Test | Catches |
|---|---|
| T1 100,000 leads in 10 min on a profile copy: queue within capacity, 0 lost, mutex hold < 2 s | no batching or backpressure |
| T2 Inject conflicts and a timeout mid-batch: rows identical, no duplicates | write-once |
| T3 Open gallery and calendar during T1: ≤ 3 queries, each < 300 ms | 152 s count, N+1 |
| T4 30 min mixed run: app TIME_WAIT sockets < 500, new connections < 120/min | 15,825 TIME_WAIT |
| T5 Poll status 1,000 times with an 88 MB file in the library: 0 media bytes read | re-hash per poll |
| T6 Idle 10 min on 100,000 files: 0 enumerations, 0 stats | timer scans |
| T7 Two agents accept the same bytes from two URLs: one file, one capture, two sources | double import |
| T8 Truncated JPEG served with a 200 answer: stays staged, reported incomplete | silent partial download |
| T9 NAS answering in 3.5 s, then offline: work held with reason, none failed, none on local | 300 ms probe |
| T10 Queue 255 account sweeps: host rate within budget; one 429 holds the host | burst block |
| T11 Kill an agent mid-claim: unit reopens, resumes from cursor, no repair | stale locks |
| T12 Late write with an old fencing number: rejected | racing locks |
| T13 Agent marks a cell exhausted after one page: shown as asserted, not derived | shallow "exhausted" |
| T14 Edit one audit row directly: verify reports the break | ledger repair |
| T15 Count timers in sourcing crates: equals the allowed list | polling storms |
| T16 Pause under load: quiet in 30 s, queue empty, resume from cursors | unclean stop |
| T17 Fill disk to the guard: collecting stops with a plain reason | disk exhaustion |

</topic>

<topic id="gaps-wins-failures" summary="Gaps, quality-of-life wins, failure scenarios">

## Gaps, wins, failure scenarios

**Gaps in the operator's ideas**
- "Dig everything" and "do not get blocked" pull against each other: a deep dig takes days at safe pace, so progress and expected time must be visible.
- Frame grabbing is the largest disk and write load; without a per-video cap and "rows only for kept frames" it repeats the 175,000-file folder.
- Attestation proves what VV did, not that an image shows the right person; that stays with Facial.
- Existing YouTube and Instagram lanes do not pass these gates. Sharing a site with them needs one shared budget.

**Quality-of-life wins**: "why is it slow?" in one line; "next attempt at" times instead of retry loops; an "while you were away" digest from receipts; a pause button safe to press at any time.

**Failure scenarios**
- Database disk saturated (seen on C:) → commit-time alarm and automatic hold.
- Agent floods the bridge → per-agent rate limit and long-poll.
- Poison row blocks a batch → split, dead-letter, shown in the meter.
- Clock change → expiry compared inside the claim transaction; monotonic time for pacing.
- Limits too tight → every hold names its limit and current value.

</topic>

<topic id="questions" summary="Resolved technical questions and operator questions">

## Technical questions resolved

Async runtime for the queue: no. Live queries: not now. Retry writes: yes, once ids are deterministic. Cryptography: one SHA-256 chain. Widen the Windows port range: no (rejected in WP-0345; Microsoft calls it temporary). Heartbeat loop: no, tool calls renew. Relax `sync=every`: no, batching gives the gain without weakening durability.

## Questions for the operator

1. May VV stop collecting by itself when a disk is nearly full? Default: yes.
2. After a crash or restart, should collecting continue by itself, gently? Default: yes.
3. VV will work slowly on purpose on each site (about one page every two seconds), so a deep dig takes days. Acceptable? Default: yes.
4. New downloads wait on the fast local disk before moving to the library; about 50 GB free is needed. Acceptable? Default: yes.
5. From videos, keep only frames that pass the cull, plus the video, not every frame? Default: yes.
6. How many agents may work on one subject at once? Default: 4.

</topic>

<topic id="sources" summary="Read, rejected, unverified">

## Sources

- SurrealDB transactions and isolation: https://surrealdb.com/docs/transactions-and-isolation.md
- SurrealDB file-backed storage: https://surrealdb.com/docs/running/file-backed.md
- SurrealDB `start`, SurrealKV parameters: https://surrealdb.com/docs/reference/cli/db/commands/start.md
- SurrealDB live queries: https://surrealdb.com/docs/reference/javascript/concepts/live-queries.md
- surrealdb-core conflict error: https://docs.rs/surrealdb-core/3.0.2/src/surrealdb_core/kvs/err.rs.html
- ureq 3.1.2: https://docs.rs/crate/ureq/3.1.2/source/src/config.rs , https://docs.rs/crate/ureq/3.1.2/source/src/pool.rs
- tokio bounded mpsc: https://docs.rs/tokio/latest/src/tokio/sync/mpsc/bounded.rs.html
- Microsoft port exhaustion: https://learn.microsoft.com/en-us/troubleshoot/windows-client/networking/tcp-ip-port-exhaustion-troubleshooting
- Microsoft ReadDirectoryChangesW: https://learn.microsoft.com/windows/win32/api/winbase/nf-winbase-readdirectorychangesw
- Microsoft NTFS short names: https://learn.microsoft.com/en-us/archive/blogs/adioltean/ntfs-curiosities-part-i-short-file-names
- Microsoft file-server tuning (SMB caches): https://learn.microsoft.com/en-us/windows-server/administration/performance-tuning/role/file-server
- AWS SQS visibility timeout: https://docs.aws.amazon.com/AWSSimpleQueueService/latest/SQSDeveloperGuide/sqs-visibility-timeout.html
- Kleppmann, distributed locking (excerpts only): https://martin.kleppmann.com/2016/02/08/how-to-do-distributed-locking.html
- Crosby and Wallach, tamper-evident logging (slides, excerpts): https://static.usenix.org/events/sec09/tech/slides/crosby.pdf
- MDN Retry-After: https://developer.mozilla.org/docs/Web/HTTP/Headers/Retry-After
- VV source, read-only: `product/engine/src/surreal_trial.rs` lines 1-359; `product/engine/Cargo.lock` (ureq 3.2.0).

Rejected: live queries (WebSocket only); tree-based audit logs (built for outside auditors; a chain is enough); widening the port range or shortening TIME_WAIT (hides the leak); changing NTFS short-name or SMB cache settings (machine settings the app should not depend on); file watchers (unreliable on SMB); a tokio runtime in the engine (not needed for one queue).

UNVERIFIED: all throughput targets (no benchmark); ureq pool behaviour on 3.2.0 and the socket churn rate in VV; `sync=every` on the pinned server (inferred from the launch line); server-side statement retry on the pinned binary; bridge keep-alive support; per-process attribution of TIME_WAIT sockets; `media_file_digest_cache` fields; NAS model and SMB cache defaults.

</topic>
