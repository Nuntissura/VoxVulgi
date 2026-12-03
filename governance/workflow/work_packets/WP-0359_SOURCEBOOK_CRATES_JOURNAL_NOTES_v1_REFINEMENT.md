---
file_id: wp-0359-sourcebook-crates-journal-notes-refinement
file_kind: refinement
updated_at: 2026-12-03
---

<topic id="scope" wp="WP-0359">

# Scope

Packet 3 of Sourcebook (plan `governance/research/sourcing_manager_planning_20261203/SOURCEBOOK_PLAN.md`, delivery table row 3; thin order 0, 1, 2, 3, 8: packet 8, WP-0364 restore, follows this one). The operator approved the plan with all defaults (O1) and asked that VoxVulgi hold metadata "together with its notes and tags" (O5). This packet adds the first Sourcebook records and the safety copy that every later packet extends, and it carries WP-0357's A27 (the gallery's first screen within 2 s on the full library).

What the packet does (contract `WP-0359_SOURCEBOOK_CRATES_JOURNAL_NOTES_v1.json`):

- Four workspace crates: `voxvulgi_kernel` (store port, typed errors, ids, time, command descriptor, lock-order assertion, save gate), `voxvulgi_annotations` (sb_note, sb_item, notes, hide), `voxvulgi_journal` (canonical lines, chain, append, mirror, checkpoint, fold), `voxvulgi_sourcebook_host` (the only crate naming the engine: schema step, repair, save sequence, registry, gallery query, register-by-hash) (A01, A02).
- One engine port file plus one line each in the engine's `lib.rs` and manifest (A06, A07).
- One schema step in the database-ready phase, also in Safe Mode, with the startup-order tests kept (A16, A37).
- One command registry behind `/agent/command` and one window command `sourcebook_invoke`, run on blocking workers (A18, A19).
- Notes under the item in the viewer, a pencil mark on tiles with a note, Hide everywhere, a Hidden filter, Show again and Undo (A27 to A29).
- The journal for every Sourcebook save, the save lock rule and the startup repair, so replay equals rows (A12 to A15, A20, A35).
- The gallery's own first-page query through the store port (A22 to A26).
- Register-by-hash, built and tested, unused until packet 9 (A21).
- Spike 5 (A33, A34) and the "window live under a 60 s lock" proof (A36).

Non-goals: tags, albums and Find over notes (WP-0360); subjects, books and "Hide from her book" (WP-0361); restore, standalone rebuild and the Facial folder (WP-0364); the daily removal check that sets `removed` (open decision 6); capture hooks in `image_batch.rs` and friends (WP-0367); seats and the seat allow-list (WP-0366); any change to the Media Library page or its commands; any engine file beyond the port file and two lines.

Invariants: engine rows never change for Sourcebook (VV-0356-TD-009); the Media Library and its 19 text-reading tests unchanged; database-first startup (VV-STARTUP-001 to 004) and shutdown order (VV-DBRUNTIME-005); version 0.2.1 and `BUILD_CHANGELOG.md` unchanged; no drive letter or user path in product code; nothing committed until the operator asks; the operator's standing rule (no discard, overwrite or delete command anywhere) binds every microtask.

How it relates to the project: the kernel, the journal and the save sequence are the base for `voxvulgi_sourcebook` (packet 5) and the restore drill of gate G3 (packet 8); the registry is where packet 10 adds the seat allow-list; the gallery query is where packet 4 adds tag filters and Milestone 3 A moves the Media Library.

</topic>

<topic id="current-state" wp="WP-0359">

# Current state (read 2026-12-03, `main` at cbcfbb1 plus the uncommitted WP-0357 and WP-0358 changes)

## Workspace and dependencies

- `product/Cargo.toml`: virtual workspace, members `crates/*`, `exclude = ["engine", "library-query", "desktop/src-tauri"]`, `[workspace.package] version = "0.1.0", edition = "2021"`; `product/Cargo.lock` holds only `voxvulgi_tiles`.
- `product/crates/voxvulgi_tiles/Cargo.toml`: no dependencies (VV-0357-TD-011).
- `product/engine/Cargo.toml`: serde 1.0.219+, serde_json 1.0.143+, sha2 0.10.9, hex 0.4.3, uuid 1.18.1, ureq 3.2.0; no SurrealDB crate: the engine talks to the pinned `surreal.exe` over HTTP RPC (`surreal_trial.rs:339-358`).
- Locks: engine and src-tauri hold serde, serde_core, serde_derive 1.0.228, serde_json 1.0.149, syn 1.0.109 and 2.0.116 (src-tauri), proc-macro2 1.0.106, quote 1.0.44; library-query already holds serde 1.0.229 with syn 3.0.9.
- `src-tauri/Cargo.toml` depends on `voxvulgi_engine` and `voxvulgi_tiles` by path; tauri 2.10.2 enables serde_json `raw_value` (registry manifest); no package in the src-tauri lock enables `arbitrary_precision` (scan of 395 extracted manifests).
- Spike 6 (`wp_runs/WP-0356/spike_06/summary.md`): a kernel crate consumed by the engine adds only its package entry to the engine and src-tauri locks; `cargo metadata --offline` exits 101, `cargo tree` and `cargo check` work offline; a fresh worktree needs the pinned `surreal.exe`; an unknown `sb_note` table costs no start time.

## Canonical JSON asset

- `D:/Projects/LLM projects/.assets/assets` at 388f29fb (origin `codex/handpick` head); `shared/handshake_canonical_json` 0.1.0, MIT: `jcs_bytes`, `jcs_from_slice`, `sha256_hex` (`src/lib.rs:41-42`); dependencies serde =1.0.229, serde_json 1, serde_json_canonicalizer =0.4.1 (which enables serde_json `float_roundtrip` and needs ryu-js 1.0.x), sha2 0.10, hex 0.4; integers above 2^53 must be strings (`src/lib.rs:7-9`); `jcs_from_slice` refuses duplicate keys and needs serde_json without `arbitrary_precision` (`src/strict_jcs.rs:13-36`).
- Cargo cache: `~/.cargo/git/db/assets-e692370c83ff40ed` contains 388f29fb; checkout `~/.cargo/git/checkouts/assets-e692370c83ff40ed/388f29f` (2026-11-30) has a byte-identical `shared/handshake_canonical_json` and no second package of that name; registry cache holds serde/serde_core/serde_derive 1.0.229, serde_json_canonicalizer 0.4.1, ryu-js 1.0.3, syn 3.0.9.
- `serde_derive` 1.0.229 requires `syn = "3"` (registry manifest), so src-tauri gains syn 3.0.9 as a new package; proc-macro2 1.0.106 and quote 1.0.44 already satisfy syn 3.0.9's and serde_derive's minimums (1.0.91 / 1.0.74 and 1.0.35).
- `build_desktop_target.ps1:921-944` sets only `CARGO_TARGET_DIR`; no `CARGO_HOME`, no repo `.cargo/config.toml`, no user `~/.cargo/config.toml`: the governed build uses the default cargo cache.

## Store client and write lock

- `surreal_trial.rs:140-151` `SurrealTrial`; `:145` `writes: Arc<Mutex<()>>` shared by every clone of the one managed store; `:285-337` `query` is `pub(crate)`; `:296` a request that only reads is retried (2 tries, 3 during a start), a write is sent once; `:311-319` "storage is slow" texts; `:331-334` "SurrealDB transaction conflicted" and "SurrealDB statement failed" (THROW texts are dropped); `:224-227` `startup_phase`.
- `surreal_trial_work_store.rs:836-840` `lock_trial_work()` locks `writes`; 148 call sites in 35 engine files; `surreal_trial_images.rs:418-783` takes `store.writes` directly around single image-job mutations. No engine code calls Sourcebook today, so the save lock can never be taken under the write lock in this packet.
- `surreal_desktop_auto_retry.rs:42-43` `CONCURRENTLY` job indexes; `:195-219` an unfinished concurrent index is rebuilt at start because it "refuses every write to the jobs".

## Startup and shutdown

- `surreal_desktop_mode.rs:2143-2213` `NativeDesktop::initialize`: `:2171` phase "desktop start", `:2172` verified migration, `:2175` `prepare_auto_retry`, `:2186` cancel check, `:2187-2211` queue block only when `run_queue` (Safe Mode skips it), `:2212` returns the store.
- `:2215-2294` `publish`: `:2223` `app.manage(store)`, `:2292` `spawn_agent_bridge` last.
- `:2402-2403` `run_queue` is always true for `--agent-headless` (NormalCopy) and follows `config/safe_mode.json` (`paths.rs:1038-1039`) on installed and installed-proof profiles; `--surreal-installed-profile-proof` accepts no other argument (`:2301-2303`).
- `:2405-2440` `db_schema` running, initialize, error path (`:2429-2438`), ready; `:2662-2694` Exit arm: startup worker join, `queue.workers.stop()`, `sourcebook_tiles::shutdown`, UI preference drain, provider probe, SurrealDB runtime shutdown, trace flush.
- `:2706-2783` `wp0354_surreal_startup_keeps_database_gate_before_background_surfaces` (marker lists for run, initialize, publish); `:2789-2810` `wp0354_failed_hidden_startup_exits_and_visible_startup_keeps_its_window` (4 `.fail(` and 4 `exit_failed_hidden_startup(`).
- `:341-348` `query_store` (spawn_blocking); `:356-379` `measured_store` (phase rows); `:28-29` `sourcebook_tiles` module declaration; `:2458` invoke handler; `:2654-2655` tile-cache commands; `:1937` main-window-only commands.

## Bridge

- `surreal_desktop_bridge.rs:14-54` `BRIDGE_READS`, `BRIDGE_QUEUE_WRITES` (includes `jobs_enqueue_image_batch`, `image_subscriptions_upsert`, `image_subscriptions_queue_one`, `jobs_queue_control_set`, `jobs_enqueue_import_local`), `BRIDGE_EXPORTS`; `:80-100` route table; `:174-230` capabilities; `:293-305` `bridge_command_mutates`, `command_mutation_gate`; `:499-685` `bridge_command_with`: credentials (WP-0358), operation id, mutation gate, `:518-520` manual branch, then the match (on the bridge connection thread). `tests/agentManual.test.ts:113-127` pins `command_mutation_gate(...) return refusal; } if manual::serves(`.
- `surreal_desktop_bridge_manual.rs:374-463` receipts under `diagnostics/agent_operations`.

## Library queries the gallery uses today

- `product/desktop/src/features/sourcebook/Gallery.tsx:85-86` `createLibraryCollection(libraryCollectionReader(predicates))` with `usePagedRows`; `lib/libraryCollection.ts:13-43`: one `library_collection_snapshot` (all ids) then `library_query_rows` per page.
- `surreal_desktop_mode.rs:192-218`: both commands run under `measured_store`; the snapshot waits for `LIBRARY_PROJECTION` (one projection at a time, `library_query_rows.rs:4`).
- `surreal_desktop_library.rs:776-795` snapshot: `:745-757` evaluate; `:460-559` `pull_statement`: with no subscription, search, favourites or lineage scope, `:517` `SELECT VALUE <row> FROM library_item` (every row); `:437-454` Pictures and Videos also pull path, width, height and codecs; `:584-651` filter and sort in Rust; all ids returned. `:723-742` hydration with `RESOLVE_CONTEXT` (`:29-66`) per item; `:76-103` batched `HYDRATION_CONTEXT`.
- `:194-196` extension lists, `:333-346` `media_kind` (private); `galleryModel.ts:56-74` mirrors it.
- `surreal_desktop_bootstrap.rs:75-76, 101-102` indexes on `library_item`: `source_uri`; `created_at_ms,vv_id`; `file_status,created_at_ms`; `media_path.?.lowercase()`. Library and lineage records are keyed by the item id (`surreal_desktop_library.rs:32, 86`).
- WP-0357 P16 (`wp_runs/WP-0357/p16_scale/p16_result.json`): All snapshot 2,284 ms + first rows 6,371 ms (first call after start); Pictures 2,028 + 688 ms (1 item); Videos 2,152 + 54 ms (same first rows as All, warm). One `freeze_detected` row in that run.

## Records that exist today

- No hidden state anywhere in the engine or the library; favourites live in the UI preference `voxvulgi.v1.library.favorites` (VV-0357-TD-026); `tag` and `library_item_tag` exist and are empty on the live store (spike 7).
- Local import: `surreal_desktop_localization.rs:363-378` `desktop_import_local_file` (pub); `:412-432` an existing item is looked up only with `add_to_localization_workspace` (spike 12 caveat 1); `:442` takes `lock_trial_work`.

## Frontend Sourcebook files (WP-0357)

- `features/sourcebook/`: `Gallery.tsx` (279 lines), `GalleryTile.tsx` (66), `Viewer.tsx` (154: facts block `:137-142`, actions `:143-151`, favourite save with "Saving…"/"Saved" `:95-108`), `galleryModel.ts` (161: `GALLERY_KINDS` `:25-30`, `SB_IDS` `:7-23`), `SourcebookPage.tsx`, `SourcebookHelp.tsx`, `sourcebook.css`; `shared/` tiles and favourites.
- Tests pinning them: `tests/wp0357SourcebookModel.test.ts:46` (`GALLERY_KINDS` list), `tests/wp0357SourcebookRender.test.ts:48, 111` (fake `library_collection_snapshot`).
- Options: tile-cache folder row and registry setting `diagnostics.tile-cache-root` (VV-0357-TD-017); `tests/optionsSettingsRegistry.test.ts` pins the diagnostics count.

</topic>

<topic id="research" wp="WP-0359">

# Research basis

## Sources checked

- Repo code and evidence listed under current-state (primary source; read-only, no builds).
- Plan research basis (`SOURCEBOOK_PLAN.md` topic research-basis): caller-made ids and small chunks (SurrealDB docs), operation ids reused on retry (Stripe, Temporal, SQS), content-hash names (Git, Hydrus), flat small crates (Cargo workspaces).
- Shared asset source `shared/handshake_canonical_json` (RFC 8785 via serde_json_canonicalizer 0.4.1, its research notes on RFC 8785 vectors) and the registry manifests of serde_derive 1.0.229, syn 3.0.9, serde_json_canonicalizer 0.4.1, ryu-js 1.0.3 from the local cargo cache.
- SurrealDB documentation (web search 2026-12-03): the query planner prefers an index that already returns rows in the ORDER BY order, a LIMIT without ORDER BY stops the scan early, `WITH INDEX` forces an index, and `EXPLAIN` shows the plan ([reference guide](https://surrealdb.com/docs/surrealdb/reference-guide/), [index data model](https://surrealdb.com/learn/fundamentals/performance/index-data-model)). No example of a compound-index range with ORDER BY DESC and LIMIT was found, and nothing was checked against the pinned 4.0.1 server: UNVERIFIED until MT-02 S3.
- General keyset pagination ("seek method": continue after the last row's sort key instead of an offset): a long-standing database practice; stated from background knowledge, not re-researched for this contract (UNVERIFIED as a citation; the S3 EXPLAIN and timings are the proof).

## Patterns taken

- Journal before commit, field-level lines, a hash chain and a checkpoint: write-ahead logging; rows stay the truth for committed state and the repair makes the journal agree with them.
- One process-wide save gate with a small waiting limit and cancellable waiters (plan Appendix E "4 waiting", "3 retries", "50 ms pause").
- Conditional transaction returning current revisions instead of THROW, because the engine reports every failed statement as one text (`surreal_trial.rs:325-334`).
- Keyset first page through the existing `(file_status, created_at_ms)` index and hydration by the engine's own row call, so every field matches today's gallery.
- Lock-order assertion with a ranked level per lock and a thread-local stack (common deadlock-prevention practice; the plan asks for it in the kernel).

## Rejected options

- Keeping `library_collection_snapshot` and caching its ids in the frontend: still 2 s per filter change and a 6 MB id list per view.
- A Sourcebook kind table filled for all 163k items: a second copy of library state that drifts on every import (engine import hooks stay closed in Milestone 1).
- A computed or stored `kind` field on `library_item`: changes engine rows (VV-0356-TD-009).
- `DEFINE INDEX ... CONCURRENTLY` on `library_item`: an unfinished build can refuse writes to the table (`surreal_desktop_auto_retry.rs:195-219`).
- THROW-based revision checks: the engine drops THROW texts.
- Taking the engine write lock for Sourcebook commits: needless waiting behind image jobs; sb_ tables have one writer.
- Copying the canonical JSON code into the repo, or writing a JSON canonicaliser: GLOBAL-ASSETS-002 and the lead's instruction.
- Journal lines as plain `serde_json::to_string`: key order and number forms are not canonical, so hashes and restore comparisons would be unstable.
- One journal file per save or per item: many small files and opaque-name churn; segments of 64 MiB instead.
- Running Sourcebook reads on the window thread or adding `#[tauri::command]` per Sourcebook command: the plan wants one registry and one generic window command.

## Selected approach

The contract's decisions `store-port`, `save-sequence`, `journal-format`, `journal-location`, `gallery-query`, `kind-rule`, `registry`, `repair`, `register-by-hash` and `canonical-json-dependency`.

## Validation plan

Pure unit tests per crate (MT-01); host store tests against a pinned `surreal.exe` the test starts in memory, the pattern of `surreal_retry_rules_store_tests.rs:60-87` (MT-02); an S3 fixture of 163,108 rows with EXPLAIN before the query is wired (MT-02); jsdom render tests (MT-03); then the governed build and hidden-app proofs P01 to P10, spike 5 and the live-copy scale proof (MT-04).

</topic>

<topic id="red-team" wp="WP-0359">

# Red team

| Risk | Failure scenario | Minimum control |
|---|---|---|
| Git dependency fails offline | The governed build runs with `CARGO_NET_OFFLINE=true` and cargo cannot find the pinned revision, or a later cache clean removes it | MT-01 S1 resolves offline against the cache that already holds 388f29fb; one fetch only on a lead-approved pin change; MT-04 S1 builds offline; on failure stop with open decision 3, never copy the asset |
| Lockfile drift | Adding the journal pulls newer proc-macro2, quote or serde_json into the desktop lock | Decision canonical-json-dependency lists the exact delta; MT-02 saves the lock diff and stops on anything else; no `cargo update` |
| Workspace lock differs from the app | `product/Cargo.lock` resolves the engine's tree with newer crates, so host tests prove code the app never ships | MT-01 S1 seeds it from the src-tauri lock; `lock_compare.py` at S1 and at the end (A03) |
| App-wide serde_json behaviour change | `float_roundtrip` (from the canonicaliser) changes float parsing for every JSON read in the desktop | MT-02 records the feature tree before and after; full src-tauri test filters and the hidden proofs run on that build; acceptance is open decision 2 |
| Two microtasks rewrite one lock | MT-01 and MT-02 change crate manifests in parallel and cargo rewrites `product/Cargo.lock` twice | Skeleton-first decision: all four manifests and the workspace lock fixed in MT-01 S1 before parallel work |
| Port widens the engine edit | A helper is added to `surreal_desktop_library.rs` or `surreal_trial.rs` | MT-02 files_edit names three engine places only; A06 `git diff --stat product/engine` |
| Deadlock | Engine code holding `writes` calls Sourcebook, which takes the save lock | No engine hook calls Sourcebook in this packet; kernel lock-order assertion (MT-01 A08); `with_engine_write_lock` enters EngineWrite; spike 5 reads the violation counter (MT-04 A33) |
| Slow saves hold the lock | `sync_data` on a slow or network data disk, or a slow commit, keeps the save gate past 250 ms and saves queue up | Only append and commit under the gate (MT-02 A20); 4 waiting, BUSY after; slow-hold trace rows (MT-01 A09); spike 5 measures, fallback single writer (MT-04 A33) |
| Window freeze | A Sourcebook call runs on the window thread while the store is slow | `sourcebook_invoke` inside spawn_blocking (MT-02 A19); MT-04 A36 holds each lock 60 s and checks freeze rows and health |
| Journal and rows disagree | Crash after append before commit, or a failed commit whose void line was not written | Void lines; saves disabled on a failed void; startup repair voids or adds repair lines (MT-01 A14, MT-02 A15); verify and an independent fold (MT-04 A35) |
| Silent overwrite of a note | Two windows or an agent save on stale text | `expected_rev` and REV_CONFLICT with "Changed elsewhere" and Reload (MT-01 A10, MT-03 A27); spike 5 races (MT-04 A33) |
| Duplicate save on retry | The bridge client retries a timed-out note.set and the note is journaled twice | Operation id with input hash on the row; replay returns the stored outcome; OPERATION_REUSED for another input (MT-01 A10, MT-02 A21 tests) |
| Primary on the same disk | The default puts primary and mirror on one volume; one disk failure loses both | Plain warning in Options and journal.status; folder setting with copy and verify (MT-02 decision journal-location, MT-03 A31) |
| Data root missing at start | The data disk is offline and startup fails | The schema step never fails on the journal; saves disabled with a reason (MT-02 A15, A16) |
| Folder move loses history | Moving the safety-copy folder starts an empty journal | Copy every segment, verify SHA-256 and chain, switch under the gate, old folder kept (MT-02 test wp0359_data_dir_move_copies_and_verifies, MT-03 A31) |
| Names leak identity | Journal files named after a person or date | Segment numbers only (MT-01 A12 test wp0359_names_are_opaque) |
| Startup slower | The schema step or an index build adds seconds on 163k rows | DEFINE IF NOT EXISTS only; library index only if S3 requires it, without CONCURRENTLY; start-time comparison and first-start timing on the live copy (MT-04 A38) |
| Startup order broken | The schema step is placed after the queue starts or before the store connects | Marker added to the wp0354 test; new wp0359 order tests (MT-02 A16); packaged trace order (MT-04 A37) |
| Safe Mode skips the schema | The call lands inside the `if run_queue` block | Test wp0359_sourcebook_schema_step_runs_outside_the_queue_block (MT-02); Safe Mode profile proof (MT-04 A37) |
| Shutdown loses a save | The store stops while a save commits | Exit arm order test; shutdown waits up to 2 s and checkpoints (MT-02 A17); close with a save in flight (MT-04 A37) |
| First page still slow | ORDER BY DESC is not index-backed on 4.0.1, or cold hydration takes seconds | S3 EXPLAIN and fixture timing before wiring, time-window plan, lean-row fallback (MT-02); live-copy measurement of both timings (MT-04 A26) |
| Pictures scan the table | The only picture is the oldest item, so a newest-first walk reads 163k rows | Sparse-kind plan filtered_scan or kind_index proven on a worst-case fixture (MT-02 S3, A23) |
| Hidden items cluster | Thousands of hidden items (packet 9 rejects) make a page walk many chunks | 8-chunk budget with next_cursor; the frontend continues (MT-02 A23, MT-03 A30) |
| Kind rule drifts | The engine's extension list changes and the Sourcebook filter disagrees with the Media Library | Pin test reading the engine source (MT-02 wp0359_kind_rule_matches_engine_source) |
| Media Library changed by accident | The gallery switch edits shared files or the old commands | A25 byte-identical checks; 19 tests (MT-03, MT-04) |
| Pinned bridge shape breaks | The new dispatch branch is inserted between the mutation gate and the manual branch | Branch placed after the manual block; source test and agentManual.test.ts (MT-02 A18) |
| Agent writes when actions are off | A bridge note.set on the normal app with `VOXVULGI_AGENT_LIVE_ACTIONS=0` | `bridge_command_mutates` consults the registry (MT-02 A18) |
| Proof command on the real app | `sourcebook.proof.hold_lock` reachable on the operator's installed app freezes saves for a minute | Served only on `--agent-headless`, absent from capabilities elsewhere, NOT_PERMITTED (MT-02 A18) |
| Register-by-hash duplicates | Packet 9 reruns adoption and the import adds items again | Hash then path lookup before import, single flight, rerun-adds-0 store test (MT-02 A21) |
| Register-by-hash in the Localization workspace | It reuses the import flag that dedupes | Calls `desktop_import_local_file(.., false, false)` and does its own lookup (MT-02 A21) |
| Hide everywhere misread | The operator expects the Media Library to hide the item too | Help text and manual sentence; open decision 4 (MT-03 A32) |
| Live store touched | The A26 copy step opens or writes the operator's store | Copy only while VoxVulgi is closed; robocopy without /MIR, /PURGE, /MOV; listings before, after copy and after run identical (MT-04 A26, A39) |
| Standing rule broken | A proof removes its profile or a microtask restores a file to fix a mistake | Decision standing-rule; proof scripts saved; "Left for the lead" list; precondition git status (all MTs, A39, A42) |
| Another agent's edits | WP-0355 or another packet edits `surreal_desktop_mode.rs` or the bridge file at the same time | Precondition `git status` of every files_edit entry; stop and report (MT-02, MT-03) |
| Compile collisions | Two agents run cargo together and the cache thrashes | Foreign cargo, rustc and link check with wait; `-j 4`; warm cache (all) |
| Version drift | A build bumps the version or the changelog | `-ExpectedVersion 0.2.1`, hashes before and after (MT-04 A40) |
| Large crate | The host crate grows past 5,000 lines with later packets | Workspace-rules size test (MT-01 A01) |

</topic>

<topic id="open-decisions" wp="WP-0359">

# Open decisions (defaults used by the contract until the lead or operator says otherwise)

1. **Proof leftovers and the standing rule.** WP-0357 and WP-0356 deleted their live-store copies and profiles; the standing rule forbids any delete. Default: microtasks leave every profile, copy (about 4.1 GB each) and synthetic store (3M rows) in place under `D:\VoxVulgi_wp0359_profiles` and `D:\VoxVulgi_wp0359_work` and list them in summary.md; the lead removes them with the operator's permission. The lead's "copy deleted" step of A27/A26 is therefore done by the lead, not by MT-04.
2. **serde_json `float_roundtrip` app-wide.** The canonicaliser turns it on for the whole desktop binary. Default: accept (correctly rounded float parsing; the asset's suite covers `raw_value`), with the feature tree saved and the full proofs run on that build. Alternative: ask the asset owner for a canonical-JSON entry point that does not need the feature (asset change first, GLOBAL-ASSETS-002).
3. **If the git dependency cannot build offline.** Default: stop and report; options for the lead: a one-time online `cargo fetch` with a cache listing before and after, or the asset published as a path the workspace can reach without an absolute path (not available today). Copying is excluded.
4. **"Hide everywhere" and the Media Library.** The Media Library is frozen until Milestone 3 A, so hidden items still show there. Default: "everywhere" means every Sourcebook view; help and manual say so. Alternative: a small Media Library filter, which breaks VV-0356-TD-050 and the 19 pinned tests.
5. **Find over note words.** VV-0356-POLICY-009 says Find covers notes, tags and titles. Default: notes join Find in WP-0360 together with tags, so Find changes once. Alternative: add note words to Find now (a union with `sb_note` matches; small).
6. **`removed` detection.** `sb_item.removed` exists from this packet, but the bounded daily check and the shutdown check (E3, VV-0356-TD-021) are not in the lead's list. Default: the field is defined and stays false; the check arrives with WP-0364 (restore needs it).
7. **Repo authority text.** No rule in `CLAUDE.md`, `AGENTS.md`, `build_rules.md` or `PROJECT_CODEX.md` changes; the commands appear in `/agent/capabilities` and the manual. Default: none. Alternative: a short "Sourcebook commands and the safety copy" note under the bridge section, mirrored in both files.
8. **Engine index on `library_item`.** Default: none unless MT-02 S3 shows Pictures over budget without it; then `idx_sb_library_kind_ext` without CONCURRENTLY, timed at first start on the live copy. The lead confirms before MT-02 adds it.
9. **Gallery totals.** Default: exact totals arrive after the first page; spike 5's 3M count decides whether they stay or become "<n>+ items".
10. **Spike 5 crawl load.** If the image crawler refuses a loopback fixture site, repeated local imports stand in for the engine write load. Default: accept the substitute and name it; alternative: wait for packet 11's fixture host.
11. **Order of the next packet.** Thin order puts WP-0364 (restore) right after this packet; the journal format here is what packet 8 restores. Default: no restore code here; the line schema, keys and `fold` are designed for it.

</topic>
