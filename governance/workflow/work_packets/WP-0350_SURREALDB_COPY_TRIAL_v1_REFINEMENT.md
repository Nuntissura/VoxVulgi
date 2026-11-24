---
file_id: wp-0350-surrealdb-copy-trial-refinement
file_kind: work-packet-refinement
updated_at: 2026-11-11
---

# SurrealDB copy trial refinement

<topic id="scope" wp="WP-0350">

Build an isolated Windows VoxVulgi mode for native SurrealDB queue and NAS-backed playlist workflows. Use the exact 468-link fixture, the verified WP-0348 backup and read-only NAS files. Exercise persisted queue priority, attempt history, forced process exit, recovery and rollback of trial changes to a fresh SQLite file. The installed app, its database and the canonical installer remain outside the trial.

</topic>

<topic id="research" wp="WP-0350">

The prior WP-0349 benchmark validated SurrealDB 4.0.1 with persistent SurrealKV on Windows. The current AppDatabase owns concrete SQLite connections, with SQLite SQL and migrations embedded throughout the engine. Keep the SQLite desktop mode intact. Use a separate clone-only startup mode in the actual desktop executable and native SurrealQL for the trial workflows. A SQLite file mirror or page adapter would retain SQLite query behavior. An embedded SDK upgrade adds toolchain and build changes that are unnecessary for this comparison. Use a private authenticated loopback SurrealDB instance with the existing Rust HTTP client. The trial will use the app's canonical URL identities and the copied membership joins. The 468-link submission stores queue records only. [Database trial](../../research/2026-11-11_database_copy_trial.md) · [SurrealDB transactions](https://surrealdb.com/docs/learn/querying/concepts-and-guides/transactions) · [File-backed SurrealDB](https://surrealdb.com/docs/running/file-backed)

</topic>

<topic id="red-team" wp="WP-0350">

Risk of writing the live queue. Require an explicit isolated profile, check its identity and reject an existing application SQLite database. Use only loopback and require authentication on the SurrealDB connection. Stop only owned processes. Treat media paths as read-only.

Risk of misleading rollback. Restore into a new SQLite copy, apply acknowledged trial changes including history and priority, verify integrity, and independently compare restored rows. Verify that an abrupt process exit keeps committed attempts and rejects stale priority grants. Unsupported workflows are outside this trial.

</topic>
