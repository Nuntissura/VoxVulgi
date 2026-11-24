---
file_id: vv-database-copy-trial-2026-11-11
file_kind: research-report
updated_at: 2026-11-11
---

# VoxVulgi database copy trial

<topic id="decision">

**Keep SQLite in the installed app.** SurrealDB is worth retaining as a candidate for write-heavy workloads. In this trial it saved batches faster, but SQLite read the queue and library faster, and both kept the tested priority and recovery rules. The actual app reproduced read overload on SQLite. The SurrealDB trial never ran VoxVulgi, so it cannot establish whether a switch would remove the freezes.

The trial used a verified backup. SQLite ran against a full clone. SurrealDB 4.0.1 imported all 58,653 jobs, 6,599 past attempts, 142 priority entries, 162,922 library entries and two queue settings. The databases were local to the test machine. The NAS was read-only, and the live app, database, library and queue were outside the test. [Import counts](../../.local/wp0349_db_trial/paired_bearer/import.json) · [SurrealDB file-backed storage](https://surrealdb.com/docs/running/file-backed)

</topic>

<topic id="performance">

## Speed and disk activity

Each read result matched field for field. These are the times within which 95% of 100 warm reads per database finished.

| Read | SQLite | SurrealDB |
| --- | ---: | ---: |
| Recent jobs | 0.55 ms | 5.62 ms |
| First 50 priority jobs | 0.35 ms | 8.58 ms |
| Recent library entries | 0.33 ms | 3.35 ms |

The mixed test offered 120 operations per round, with 90 reads and 30 saves that together wrote 468 test jobs. The test driver limited each burst to 32 outstanding operations and deferred 24 requests across the three bursts. Both sides finished all operations and the trial checked every saved job. The first four paired runs, at 2 and 16 workers, took 6.23–29.45 seconds for SQLite and 2.98–4.50 seconds for SurrealDB. Some of those runs overlapped other test setup, so the repeat below is the cleaner comparison. [Paired measurements](../../.local/wp0349_db_trial/paired_bearer/comparison.json)

In five more 16-worker runs per engine, with the SQLite clone flushed before timing and test order alternating, SQLite finished in 0.65 seconds median (0.60–1.42 seconds) and SurrealDB in 0.11 seconds (0.09–0.15 seconds). Both completed all 120 operations in every run. During those windows, the Windows counter for the whole test drive recorded a median 8.5 MB of writes during SQLite and 0.68 MB during SurrealDB. The counter includes other processes, and some writes can land outside a timing window. A separate run measured heavy background writeback from preparing the copy, so that run is excluded from these disk figures. [Five paired disk runs](../../.local/wp0349_db_trial/settled_disk/1794429368501056200/disk.json)

SQLite ran in-process with the backup's production indexes and full durability enabled. The test ran a passive checkpoint roughly every half-second and on drain. SurrealDB used a persistent local server with per-commit durability and the indexes needed for the trial. Local HTTP and JSON add cost to SurrealDB reads. The two schemas maintain different amounts of index and constraint data on writes. The SQLite test driver was 3.50.4. The packaged VoxVulgi probe used its own native SQLite build. [SurrealDB durability](https://surrealdb.com/docs/build/migrating/from-old-surrealdb-versions/3x-to-4x)

A separate stress test made 16 workers update the same record at once. SQLite queued the writes and saved all 16. SurrealDB rejected conflicting transactions. With at most three tries per worker, it saved seven in 44 attempts. The stored count matched the acknowledged successes on both sides. This deliberately contested one record. The distinct-job batches completed without client-visible engine errors. [Same-record test](../../.local/wp0349_db_trial/contention/1794429331762860400/collision.json) · [SurrealDB transaction behavior](https://surrealdb.com/docs/learn/querying/concepts-and-guides/transactions)

</topic>

<topic id="nas">

## NAS

Both databases returned identical paths for 32 sampled files. Each of four passes opened all 32 files over the real SMB connection and read 4 KiB from each. The first pass took a median 47 ms to check a file and 62 ms to read its first 4 KiB. On the repeated passes, the median small read was 0.7–1.0 ms. Both tests shared Windows and NAS caches. Database lookup for all 32 paths took a median 0.07–0.10 ms on SQLite and 2.91–3.10 ms on SurrealDB. The first pass shows why waiting on NAS file checks can dominate the time spent finding the path. [NAS measurements](../../.local/wp0349_db_trial/paired_bearer/comparison.json)

</topic>

<topic id="recovery">

## Priority and restart

The 142 copied priority entries matched exactly. Both engines returned the same first 50 eligible jobs. On restart, the two implementations of the recovery rules requeued two interrupted downloads and marked one interrupted localization job failed. They kept the original job and attempt history and ignored an outdated priority entry. Running recovery a second time made zero changes. All 1,872 committed jobs from the mixed trials survived. An independent SQLite crash test also confirmed that an uncommitted change was discarded. SurrealDB retained acknowledged writes across a normal shutdown and an abrupt process exit. [Recovery results](../../.local/wp0349_db_trial/paired_bearer/comparison.json)

</topic>

<topic id="app-pressure">

## What VoxVulgi itself did

- **Read pressure.** The isolated 0.1.207 app completed 10 of 10 low-load reads and 68 of 80 simultaneous reads. Twelve received explicit read_admission_overloaded errors. Zero hit read_admission_timeout. Both affected commands succeeded when retried after the burst, and all 60 health checks passed. Native counters recorded about 1.95 GB of logical SQLite reads in the sampled admitted work. That figure counts read requests to the filesystem, including data it can serve from memory.
- **Writes and retries.** Three enqueue requests hit the bridge's separate request limit. Reusing their operation IDs after the burst queued all 72 synthetic URLs exactly once. Two manually retried jobs kept their original IDs, archived attempt 1 and queued attempt 2. The exact priority order and pause settings in the clone stayed intact. The final checkpoint had no backlog.
- **Automatic retries.** The actual worker downloaded from a local test server. A transfer that started and disconnected queued attempt 2 after about 31 seconds and finished as MKV. A missing URL stayed failed at attempt 1. The worker made three HTTP requests while handling that first attempt.

The app pressure run used Safe Mode and kept the copied queue paused. The automatic retry run used a separate empty profile and two local test URLs. The pressure test observed the app backend and bridge health. It did not reproduce a frozen production window or establish the cause of earlier physical-disk stalls. [App pressure receipts](../../.local/wp0349_db_trial/probe_vv_runs/1794428985856145400/pressure_report.json) · [Automatic retry proof](../../.local/wp0349_db_trial/automatic_retry/1794429241780485200/retry.json)

The next app-side test should check whether overlapping requests for the same queue view can share one read, and whether the caller backs off after an overload. Both changes would target the failure reproduced here. Track completed reads, rejections, stale display time and drive activity together on the same cloned profile.

</topic>

