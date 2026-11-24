---
file_id: wp-0353-surrealdb-migration-rehearsal
file_kind: refinement
updated_at: 2026-11-12
---

<topic id="scope" wp="WP-0353">

Rehearse a normal VoxVulgi desktop backed by SurrealDB using a verified backup and a disposable profile. Carry settings, library, playlist and cleanup history, existing job identities and attempt order, and links to media in place. Prove recovery to SQLite with records created or changed after migration. The existing installation, live queue, browser sessions and media stay outside the run.

</topic>

<topic id="nas-write-and-recovery" wp="WP-0353">

The operator authorized NAS writes on a disposable copy while keeping the full migrated queue paused. Bind a fresh SMB directory outside the existing library to a separate isolated desktop profile. Never derive the test destination from imported library records or provider settings. Limit dispatch to selected test jobs. Reuse existing per-job folders, exclusive file leases, media verification and no-replace publication. Keep SurrealDB local and publish its library record only after verifying the file at the scoped SMB destination.

Verify exact file and job identities after an interruption of the test app, including attempt, retry state and priority, and independently open the SMB output after restart. Inspect SMB operation counts and queue responsiveness during concurrent work. A mapped drive alone proves neither write access nor recovery. Do not change the SMB mapping or interrupt the server. The installer remains gated on parity.

- [Windows SMB access on Synology](https://kb.synology.com/en-global/DSM/help/DSM/AdminCenter/file_winmacnfs_win)
- [Windows file flush](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-flushfilebuffers)
- [Windows file publication](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-movefileexw)
- [SurrealDB transactions](https://surrealdb.com/docs/learn/querying/concepts-and-guides/transactions)

</topic>

<topic id="desktop-parity" wp="WP-0353">

The operator requested native desktop parity on the verified copy before the installer and update. Keep the existing command contracts. Reuse the shipped status and track rules, exact query scopes, user-facing DTOs, and file-only sign-in stores. Start with native Jobs and Media Library search and selection, Localization Studio workspace and editor reads, and isolated desktop integration. Carry through each domain's mutations, workers, recoverability, and saved sign-in flows before releasing. Verify actual desktop commands and resulting native records on a disposable clone, including interrupted operations, exact playlist cleanup and recovery, and both queue lanes. Gate installed-profile activation on that proof.

The current work uses native query bindings and indexes for canonical search and exact membership, explicit transactions for job admission and durable attempt updates, and separate filesystem operations for media and session files. A global string search loses field precedence and scope, and a shadow SQLite database can diverge on recovery, so neither is the source of truth. Keep the copied output roots local and verify only read access to the linked NAS.

- [SurrealDB index definitions](https://surrealdb.com/docs/reference/query-language/statements/define/indexes)
- [SurrealDB transactions](https://surrealdb.com/docs/learn/querying/concepts-and-guides/transactions)
- [Tauri commands](https://v2.tauri.app/develop/calling-rust/)

</topic>

<topic id="research" wp="WP-0353">

The verified SQLite backup has 74 application tables and 3,164,663 rows. All tables have primary keys. The existing native SurrealDB trial migrates up to 18 tables and limits rollback to queue data. Its typed queue, library projection and provider transactions give the normal desktop implementation working behavior to reuse. The existing `AppDatabase` callbacks accept concrete SQLite connections and transactions, so replacing that wrapper alone cannot port the queries. Keep the current desktop command contracts and migrate the domains behind them to native queries. Avoid an untracked SQLite shadow and keep provider, file and NAS work outside database transaction ownership.

Use SQLite's consistent backup API to establish a source snapshot and SurrealDB's native records and transactions for the migrated state. Use bounded bulk imports, independently compare canonical rows, and keep the destination unavailable to the app until validation passes. A candidate import may retain its verified source SQLite schema for a rollback to a new file. Existing SQLite constraints and trigger effects must be reconciled during rollback.

- [SQLite online backup](https://www.sqlite.org/backup.html)
- [SurrealDB transactions](https://surrealdb.com/docs/learn/querying/concepts-and-guides/transactions)
- [SurrealDB bulk operations and data import](https://surrealdb.com/docs/learn/querying/concepts-and-guides/bulk-operations-and-data-import)

</topic>

<topic id="red-team" wp="WP-0353">

Detect missing tables, changed field types and ID collisions before reporting preservation. A count match alone cannot detect changed values or broken links. Keep imported jobs held until the disposable copy has proved priority, retry timing and exact attempt handoff. Prevent trial writes from following copied archive paths into the live NAS. Exercise a new native media publication before checking reverse migration, since a queue-only rollback omits its linked library record. Keep the staged output private until all applicable checks pass.

</topic>

<topic id="recurring-and-dubbing-parity" wp="WP-0353">

Continue the same rehearsal on the verified copy. Carry 26,683 recurring YouTube download jobs and 460 pending refresh attempts with their original parameters, settings, parent relationships and history. Reuse the prior copy-only destination guard and keep the original destination as data. Check eligibility from the saved cohort, parent, subscription and authorization at claim time. A copied browser selection or secret marker must hold the exact job until the corresponding isolated session is configured. Limit real provider verification to controlled selections, and preserve the rest of the queue and its histories.

Use bounded, indexed candidate reads and short attempt-bound transactions for admission, claim and publication. Reuse the existing Localization Studio stage contracts and verified local inference tools for a copied run through voice rendering, mixing, muxing and export. Verify the selected translated track, audio settings, working-file scope, artifact hashes and stream layout independently. Verify restart and original-record readback on the copy before packaging. A production installer still requires the normal runtime, complete parity and update proof.

- [SurrealDB indexes](https://surrealdb.com/docs/reference/query-language/statements/define/indexes)
- [SurrealDB transactions](https://surrealdb.com/docs/learn/querying/concepts-and-guides/transactions)
- [FFmpeg audio filter behavior](https://www.ffmpeg.org/ffmpeg-filters.html)

</topic>

<topic id="normal-startup-on-copy" wp="WP-0353">

Run the normal SurrealDB desktop entrypoint with the existing headless override to an explicitly disposable Windows profile. The normal-start candidate never selects the installed profile. Reuse the verified full importer, the pinned local SurrealDB process, and the existing desktop commands. Keep an immutable SQLite backup. After exact comparison, retain the copied legacy file under the backup directory and publish the activation marker last. The native runtime reopens the owned store and verifies its receipt before exposing the queue or bridge. Initial dispatch stays paused. A restart reopens the existing store.

SQLite's backup API supplies a consistent snapshot. SurrealDB initializes credentials on a new datastore, so the importer creates the staged store and exits before the desktop takes ownership. The existing headless profile guard uses Tauri's AppData paths to reject the installed profile. The rehearsal-only entrypoint and a fallback to SQLite both bypass the normal-start acceptance test. Interrupted migration, linked files and incomplete imports must fail closed. Verify source and backup hashes, native records, queue flags, and restart from the exact disposable executable before considering installer work.

- [SQLite Backup API](https://www.sqlite.org/backup.html)
- [SurrealDB start command](https://surrealdb.com/docs/reference/cli/db/commands/start)
- [Tauri app data paths](https://v2.tauri.app/reference/javascript/api/namespacepath/)

</topic>

<topic id="installed-startup-proof" wp="WP-0353">

Prove the installed startup path against a fresh copy of the verified SQLite snapshot and its copied settings. Use the installed profile, resource and database startup code with isolated inputs and the existing quiet desktop proof mechanism. Resolve and validate the required migration tools before changing the database. Keep an independent SQLite backup, verify exact native rows before activation, leave the queue paused and check the hold and priority order across restart.

Keep installed-profile proof independent of the live installation, sessions and data. Scope test writes to the disposable root and distinguish an installed-startup proof from an installer upgrade. If a database has SQLite sidecars, use SQLite's backup and locking semantics to preserve committed transactions. A raw copy of the main file alone cannot prove that. The existing migration importer, startup lifecycle and update proof are the starting points. Recheck protected paths and owned process cleanup at the app boundary before packaging.

- [SQLite backup API](https://sqlite.org/backup.html)
- [SQLite write-ahead logging](https://sqlite.org/wal.html)
- [Tauri app paths](https://v2.tauri.app/reference/javascript/api/namespacepath/)

</topic>

<topic id="direct-video-parity" wp="WP-0353">

The normal-start copy needs the existing Video Archiver direct HTTP transfer outside the loopback fixture. Reuse the current direct transfer, media validation, per-job local output confinement, retry handling and publication. Keep fixture restrictions when a fixture origin is configured. Admit only the existing direct-download classification and reject URLs containing inline credentials. HTML discovery and production NAS destinations need separate end-to-end evidence.

- [FFprobe stream inspection](https://www.ffmpeg.org/ffprobe.html)
- [IANA video/mp4 registration](https://www.iana.org/assignments/media-types/video/mp4)

</topic>
