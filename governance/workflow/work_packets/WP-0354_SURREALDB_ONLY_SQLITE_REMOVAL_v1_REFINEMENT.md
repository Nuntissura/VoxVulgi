---
file_id: wp-0354-surrealdb-only-sqlite-removal
file_kind: refinement
updated_at: 2026-11-24
---

<topic id="scope" wp="WP-0354">

Finish the move to SurrealDB so that the SQLite application database, its runtime and the `rusqlite` dependency can leave the repository, while the operator's NAS video library keeps resolving exactly as it does today. Operator request, 2026-11-24: "transfer everything to surealdb so we can remove sqlite from this repo" and "i have a massive library of videos on my nas that voxvulgi connects to so make sure this does not break and gets transfered too".

This packet extends WP-0353 and carries every item still open in WP-0351, WP-0352 and WP-0353; none is dropped. It records the reversal of the WP-0315 "keep SQLite" outcome.

Non-goals: moving, renaming, converting or deleting any media file; rewriting stored media paths; deleting `sqlite_backup/` or `legacy_app.sqlite` from any profile; a version bump or release; the shared browser sign-in plugin (separate repository).

</topic>

<topic id="current-state" wp="WP-0354">

Verified by read-only inspection on 2026-11-24 (file and line references are in the investigation these notes summarise; re-verify before editing).

- Two flavours are compiled from one source. The default flavour is SQLite. The SurrealDB flavour is selected with `--features surreal_desktop_build --config src-tauri/tauri.surreal.conf.json`, and the branch is a runtime `cfg!` check, so the SQLite code is still compiled into the SurrealDB binary.
- The live profile runs SurrealDB since 2026-11-23: 74 tables and 3,171,333 rows equal to the SQLite snapshot; `legacy_app.sqlite` and a read-only backup are retained with matching hashes.
- `rusqlite` is declared in three crates: engine, desktop and library-query. About 867 lines in 45 engine files reference it.
- Blockers inside the SurrealDB flavour:
  1. A clean profile gets its schema by creating a SQLite database (`db::ensure_schema`, `ensure_default_video_library`) and migrating it. There is no native SurrealDB bootstrap.
  2. The migration reads SQLite through Python `sqlite3`, accepts only `user_version == 68` and exactly 74 tables.
  3. About 60 `surreal_*` engine modules import types and helpers from SQLite-bearing modules, including the NAS media probe pool in `library.rs` and the root-rebind alias and receipt code.
  4. `AppState.database` is still an `AppDatabase` (a retired handle that refuses to open SQLite).
  5. `EngineError::Database` wraps `rusqlite::Error`.
- No routed command was found to open the application SQLite file in the SurrealDB flavour (traced one call level deep; deeper helpers only spot-checked).
- All SurrealDB source and WP-0350..0353 files are uncommitted.

</topic>

<topic id="nas-library" wp="WP-0354">

How the library reaches the NAS today, and what must stay true:

- `library_item.media_path`, `video_library.root_path`, subscription folder overrides and queued-job destinations are stored as absolute strings. The migration copied them byte for byte and rewrote none.
- Root moves are handled by `config/root_aliases.json` and `feature_storage_roots.json`. These are files, not database rows; media paths stay historical and resolve through the alias.
- NAS unavailability is bounded: root existence 700 ms, media probe pool of 4 workers with a queue of 64 and 1.5 s timeout, alias probes 300 ms read and 3 s write, deletion refused when storage is Unreachable or Slow.

Invariants for every microtask:

1. No stored path string changes. Proof is a row-by-row comparison before and after on a profile copy.
2. The alias and feature-root config files are neither rewritten nor dropped.
3. The probe pool and its limits move with the code that is extracted; they are never deleted with the SQLite module that currently hosts them.
4. `vv_sqlite_rowid` stays in migrated data because legacy queue and refresh admission read it.
5. No test or proof writes inside an existing library folder; NAS writes go to a dedicated test folder outside the library.

</topic>

<topic id="research" wp="WP-0354">

Basis recorded before implementation.

- Sources checked in-repo: WP-0350..0353 contracts and refinements; `governance/research/2026-11-11_database_choice_review.md`; `governance/research/2026-11-11_database_copy_trial.md`; the SurrealDB engine and desktop modules; the transfer and first-launch Python programs; proof bundles under `wp_runs/WP-0353/`.
- Patterns found: the transfer program already defines every table as `SCHEMALESS` and creates the index set (`INDEXES`, `EXTRA_INDEXES`), and first launch writes the `meta` rows and the `vv_migration:full` record. That is the specification for a native bootstrap.
- Reuse: the existing SurrealDB ports for all 393 commands; the existing root-rebind executor; the existing probe pool; the WP-0353 copy-and-verify harness for row and path comparison.
- External sources to consult per microtask before coding (not yet read for this packet; `UNVERIFIED` until done): SurrealDB documentation for `DEFINE TABLE`, `DEFINE INDEX`, transactions and the pinned server version's behaviour; SurrealKV commit behaviour for the 20 s stall; Rust guidance for splitting a crate without breaking public paths.
- Rejected: deleting SQLite modules first and fixing compile errors afterwards (loses the probe pool and receipt code silently); rewriting stored paths to a relative form (changes the identity the library depends on); dropping the migrator (strands the retained backup and any unmigrated profile).
- Selected approach: additive first, destructive last. Add the native bootstrap and a path-identity comparator, extract shared code, switch startup, then delete.
- Validation plan: per microtask focused tests; a profile-copy comparison for path identity; a packaged headless app-boundary run on a prepared SurrealDB profile; a dedicated NAS test folder for routing, delete, redownload and restore.

</topic>

<topic id="red-team" wp="WP-0354">

| Risk | Failure scenario | Minimum control |
|---|---|---|
| Library items orphaned | A path is normalised differently after extraction and no longer matches stored rows | MT-02 comparator must pass on a live-profile copy before and after MT-03, MT-04 and MT-05 |
| NAS backpressure lost | The probe pool is deleted with `library.rs` | MT-03 moves the pool with its tests; MT-06 proves bounded behaviour with the share unavailable |
| No way back | SQLite app removed, SurrealDB store damaged | `sqlite_backup/` is never touched; the one-way migrator stays; a store backup is taken before any proof that writes |
| Clean install broken | Native bootstrap misses an index, meta row or verification record | MT-01 compares a native-bootstrapped store against a migrated empty SQLite store, table by table and index by index |
| Unmigrated profile stranded | Profile below schema v68 meets a build with no SQLite migrations | Recorded operator decision before MT-05 deletes `db.rs` migrations |
| Live profile damaged by a proof | A proof run points at the installed profile | Proofs run only on copies with the isolated-profile override; the installed profile is read-only for this packet |
| Uncommitted work lost | Hundreds of untracked files are edited further without a commit | Ask the operator for a checkpoint commit before MT-03 |
| Third-party importer silently removed | 4KVDP import disappears with `rusqlite` | Importer isolated, or removal recorded as an operator decision |

</topic>

<topic id="open-decisions" wp="WP-0354">

Defaults the assistant will follow unless the operator says otherwise:

1. Keep the one-way SQLite to SurrealDB migrator (Python `sqlite3`), so "no SQLite" means no SQLite runtime and no `rusqlite`, not "cannot read an old profile".
2. Keep the read-only 4K Video Downloader+ importer through an isolated reader.
3. Profiles below schema v68: undecided; blocks MT-05 only.
4. A checkpoint commit of the current uncommitted SurrealDB work before large refactors.

</topic>
