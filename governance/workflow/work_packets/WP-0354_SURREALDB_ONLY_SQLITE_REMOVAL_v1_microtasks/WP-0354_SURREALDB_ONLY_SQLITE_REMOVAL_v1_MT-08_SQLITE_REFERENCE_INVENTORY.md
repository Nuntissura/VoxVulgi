---
file_id: wp-0354-mt-08-sqlite-reference-inventory
file_kind: microtask_input
updated_at: 2026-11-25
wp: WP-0354
---

<topic id="scope" wp="WP-0354" status="open" updated_at="2026-11-25">

Read-only inventory (2026-11-25, at commit b159362) of non-Rust references that still assume SQLite. Line numbers are from that commit; re-verify before editing. Prefixes: GS = `governance/scripts/`, OIR = `offline-installer-runtime/`, PD = `product/desktop/`, TD = `governance/spec/TECHNICAL_DESIGN.md`, PS = `governance/spec/PRODUCT_SPEC.md`.

Largest gap: PS, TD, `CLAUDE.md` and `AGENTS.md` never mention SurrealDB; they need SurrealDB added, not only SQLite wording removed.

No hits: `vvwatch.cmd`, `vvfreeze.cmd`, `vvstart.cmd`, `build_rules.md`, `PROJECT_CODEX.md`, `PROOF_STANDARD.md`, `OIR/GUIDE.md`, `tauri.conf.json`, `tauri.surreal.conf.json`, `PD/package.json`, all other `GS/*.ps1`.

</topic>

<topic id="must-change" wp="WP-0354" status="open" updated_at="2026-11-25">

## Must change when the SQLite runtime is deleted

Watcher
- GS/vv_watch.ps1:937, 940-1000 — probes `db\app.sqlite`, `-wal`/`-shm`, Python `sqlite3` read-only. Replace with a SurrealDB store-size and bridge-health probe; otherwise reports "db missing" forever.
- GS/vv_watch.ps1:1279, 1354-1364, 1843 — `database locked|busy` signals. Confirm whether the SurrealDB path emits them; retire or rename.
- PD/src-tauri/watcher/vv_watch.ps1 — byte-identical copy; keep in sync.
- GS/test_vv_watch.ps1:29-30, 76 — WAL/SHM helper and "database is locked" fixture.

Offline installer (re-verified at 91d444e, 2026-11-25; full record with file:line in the contract, `mt_06_07_progress.i1_offline_installer_inventory_2026_11_25`)
- OIR/scripts/build_offline_full_installer.ps1:1088, 1091, 1093-1112, 1244-1291 — legacy publisher: SQLite snapshot texts and two Python `sqlite3` re-reads of `db\app.sqlite`.
- OIR/scripts/test_offline_full_installer_runtime.ps1:243-278, 698-757, 759-819, 821-842 (`--offline-update-preservation-seed`), 844-922 (`--offline-localization-proof`, "app.sqlite absent before launch", `terminal_status.json`), 1115-1117, 1150.
- OIR/tests/offlineFullInstallerContract.test.ts:330, 502-518, 538-539, 554-562, 568-572, 587-588 — regexes over the two scripts above; line 518 forbids bridge use.
- OIR/tests/localizationOfflineProofContract.test.ts — all five tests describe the removed one-shot mode in `lib.rs`.
- RESOLVED 2026-11-25 (commits 7f92514 scripts, and the I3 test commit; records `i2_offline_installer_scripts_2026_11_25` and `i3_offline_installer_tests_2026_11_25`): the acceptance script holds no SQLite text and drives the hidden installed-profile proof through the bridge; the legacy publisher refuses instead of reading `app.sqlite`; all 52 offline-installer contract tests pass. Still open: Phase B has not been run with the reworked script, and `OIR/scripts/test_offline_installer_performance.ps1:356` keeps a placeholder fixture file named `database.sqlite.fixture` (a name only).
- Not SQLite, found by the same inventory: the acceptance script pointed the hidden app at the standard app-data folder (refused by the app), assigned `$pid`, and tested path prefixes with `'\\'`; the wrapper's close list lacks the installed `runtime\surrealdb\surreal.exe`; Phase A never checked that the core setup carries that server; Phase B's firewall attestation requires a loopback TCP block while the app needs loopback TCP to its own server.

Cargo
- PD/src-tauri/Cargo.toml:39 — `rusqlite`.
- product/engine/Cargo.toml:11 — `voxvulgi_library_query` `sqlite` feature.
- product/library-query/Cargo.toml:10, 13 — `sqlite` feature and optional `rusqlite`; also `product/library-query/README.md`.

Frontend and its tests
- PD/src/lib/agentManual.json:475-500 — `database.runtime_status` entry (WAL, passive checkpoint).
- PD/src/lib/diagnosticsDemandCoordinator.ts:29, 34 — `database_runtime_status`, `database_checkpoint_passive`.
- PD/src/pages/DiagnosticsPage.tsx:835-915, 1221-1223, 1696, 1783-1797, 3541-3640 — runtime-status types, checkpoint state, invoke, checkpoint action, the "bounded SQLite access service" panel and its button `database.passive-checkpoint`.
- PD/tests/wp0312DatabaseRuntimeDiagnosticsContract.test.ts — whole file.
- PD/tests/freezeContainmentContract.test.ts:374, 403, 706-728.
- PD/tests/queueIdentityCompactionContract.test.ts:18-47.
- PD/tests/dbStartupContentionContract.test.ts:128.

Specs
- PS:267, 632.
- TD:10, 33, 57, 72, 76, 77, 81, 85, 86-91 (VV-TD-CP-001..003, VV-TD-CR-001..002), 170, 713, 720, 730, 828-829, 862, 882, 894, 900, 924.

Scripts tied to the SQLite runtime
- GS/wp0245_unblock_and_retest.py:25-41 — read-write `sqlite3` on the live app path; retire.
- GS/wp0286_reconcile_library.py:87, 104 — retarget or mark legacy-only.
- GS/wp0333_crash_reopen.py — delete with `product/engine/examples/wp0333_*.rs`.
- GS/surreal_full_rollback.py and GS/test_surreal_full_rollback.py — rollback into a SQLite file nothing can run; operator decision: retire or keep as export-only.
- product/engine/tests/test_library_removal_history.py (3 hits).

</topic>

<topic id="must-stay" wp="WP-0354" status="open" updated_at="2026-11-25">

## Must stay

- One-way migrator: `product/engine/resources/tooling/voxvulgi_surreal_full_transfer.py`, `surreal_first_launch.py`, GS/surreal_full_transfer.py, GS/test_surreal_full_transfer.py, GS/test_surreal_first_launch.py.
- 4K Video Downloader+ importer: PD/src/pages/OptionsPage.tsx:2400; PS:503; TD:697-698; `CLAUDE.md`:99, `AGENTS.md`:99, `MODEL_BEHAVIOR.md`:58.
- product/engine/Cargo.toml:18 `rusqlite` only if the importer stays in Rust; trim `backup`/`cache` features after checking.

</topic>

<topic id="authority-rules" wp="WP-0354" status="open" updated_at="2026-11-25">

## CLAUDE.md / AGENTS.md (identical text; mirror every change)

- Watcher paragraph (lines 242-248): reword the DB probe, "startup database-lock errors", the SQLite probe suppression and "DB locks".
- VV-STARTUP-001, 002: reword to "the database". VV-STARTUP-003: keep; confirm the `db_schema` event survives. VV-STARTUP-004: keep.
- VV-DBRUNTIME-001: obsolete or reword (`AppDatabase` gone). 002: reword only if the SurrealDB runtime keeps bounded admission. 003, 005: keep with minor rewording. 004, 006, 007, 008: obsolete (WAL, PASSIVE, WP-0333).
- Do not renumber IDs; retire or supersede.

Editing these files needs an operator decision on the replacement wording.

</topic>
