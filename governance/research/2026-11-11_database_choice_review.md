---
title: Database choice for VoxVulgi
date: 2026-11-11
---

# Database choice for VoxVulgi

**Keep SQLite for the installed app. Put SurrealDB first on the list for a trial if VoxVulgi can show a recurring database bottleneck or a library feature that would benefit from it.** The code review, work-packet review, and market research reached that recommendation for different reasons. No alternative was benchmarked against VoxVulgi in this review.

## What the work packets showed

- **Queue delays and slow browsing improved with SQLite.** The 468-link queue took 4 minutes 40 seconds in the earlier run and 1.6 and 2.5 seconds in two fresh test profiles after VoxVulgi grouped its saves. The machines’ background load was uncontrolled between runs. A separate repair shortened library and job reads that had taken 65 and 99 seconds. [Batch proof](../../product/desktop/build_target/tool_artifacts/wp_runs/WP-0347/summary.md) · [Read repair proof](../../product/desktop/build_target/tool_artifacts/wp_runs/WP-0338/20261016/summary.md)
- **Some database waits were real.** An October incident recorded an 11.6-second database read, a 12.1-second save to disk, and nine write timeouts. A database that lets independent saves run together could help if that pattern recurs. The investigation left the underlying Windows storage delay unresolved. Separate incidents involved media storage, the download provider, and the window itself. [October investigation](2026-10-20_download_freeze_causes.md) · [Provider proof](../../product/desktop/build_target/tool_artifacts/wp_runs/WP-0345/summary.md)
- **The earlier SurrealDB proposal ended before a comparison.** VoxVulgi kept SQLite after reviewing the delays in the installed app. The proposal used SurrealDB with a different storage engine from the current embedded option. [WP-0315 decision](../workflow/work_packets/WP-0315_SURREALDB_ROCKSDB_SHADOW_BENCHMARK_AND_MIGRATION_DECISION_v1.md) · [Current SurrealDB storage options](https://surrealdb.com/docs/build/embedding/storage-engines)

## What a switch would cost

VoxVulgi uses SQLite to decide which job owns a download, what runs first, which attempt to recover, and whether a video already exists or was deliberately removed. A switch would require rebuilding those rules and checking that search, playlists, history, and backups still agree. The separate Windows watchdog can currently inspect the database while VoxVulgi is frozen. Embedded SurrealDB allows one process to open the store, so that diagnostic would need a new route. Interface preferences already live separately, and media files stay on disk. [Queue and recovery design](../spec/TECHNICAL_DESIGN.md) · [Embedded SurrealDB](https://surrealdb.com/docs/reference/rust/embedding)

## Free options

| Option | Fit for VoxVulgi |
| --- | --- |
| **SQLite** | Public domain, runs offline inside the app, and supports live backups. Writes take turns, which remains its main limit here. [SQLite](https://sqlite.org/whentouse.html) |
| **SurrealDB** | Runs offline inside the app and supports overlapping writes. Its current core license permits ordinary app use and limits offering it as a database service. The license is source-available. [Exact license](https://raw.githubusercontent.com/surrealdb/surrealdb/v4.0.1/LICENSE) · [Transactions](https://surrealdb.com/docs/learn/querying/concepts-and-guides/transactions) |
| **Turso Database** | Open source and the closest match to SQLite. It supports overlapping writes on Windows, while some controls VoxVulgi uses for saving and diagnostics are still incomplete. [Turso](https://github.com/tursodatabase/turso) · [Compatibility](https://github.com/tursodatabase/turso/blob/main/COMPAT.md) |
| **PostgreSQL** | Open source and a good fit if several computers need one shared library. It runs as a separate service. [Architecture](https://www.postgresql.org/docs/current/tutorial-arch.html) · [License](https://www.postgresql.org/about/licence/) |
| **Firebird, redb, DuckDB** | Firebird offers embedded Windows SQL with more packaging and query work. redb still makes writes take turns. DuckDB fits library reports better than a continuously updated job queue. [Firebird](https://www.firebirdsql.org/file/documentation/html/en/firebirddocs/qsg5/firebird-5-quickstartguide.html) · [redb](https://github.com/cberner/redb/blob/master/docs/design.md) · [DuckDB](https://duckdb.org/docs/stable/connect/concurrency.html) |

If recent freezes again point to database waits, the first trial should use a disposable SurrealDB copy and today's SQLite build under the same workload. The decision should require faster browsing while jobs are being saved, the same priority order and job history after interruption, and a verified backup, restore, and rollback on Windows. [Prior comparison design](../workflow/work_packets/WP-0315_SURREALDB_ROCKSDB_SHADOW_BENCHMARK_AND_MIGRATION_DECISION_v1_REFINEMENT.md)
