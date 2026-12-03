---
file_id: sourcing-manager-planning-20261203-round-2-architecture-delivery
file_kind: research_report
updated_at: 2026-12-03
role: modular-architecture and delivery planner
round: 2
---

<topic id="what-changed" summary="Changes since round 1">

# What changed since round 1

- **Crates: 15 → 4 at Milestone 1, 7 at version one.** Kernel, store port and command descriptor merge into one crate. All Sourcebook records live in one crate because one write must stay in one transaction (L10).
- **First packet with a picture is now packet 1, and it needs no new crate, table or seam.** Seams arrive with their first consumer (tags and notes), not in a plumbing packet.
- **No new job lane, executor, job type, writer thread or receipts table in version one.** The dig loop runs on the existing Images lane; verified below that this needs no engine edit to enqueue.
- **A capture is never written by two owners.** The engine keeps its existing single transaction (item, provenance, lineage). Sourcebook stores the order (job, event, source) and derives placement from the engine's lineage.
- **Round 1 errors corrected.** "One engine file, nothing else changes" was wrong: the engine manifest and both lockfiles gain a local package, and errors arrive as strings. The digest's "31 lock sites in 11 files" is wrong: I count about 160 call sites in 38 files.
- **Added:** decision gates, rollback point per packet, a "not in version one" list, and what starting beside the open packets means.

</topic>

<topic id="verified-facts" summary="V5, V6, V7 read in source">

# Verified in source (read-only)

**V5 store seam** (`product/engine/src/surreal_trial.rs`).

- One call path: `query`, `pub(crate)`, returns `Result<Vec<Value>, String>` (:285). One request is one SQL string plus parameters; response cap 32 MiB (:286).
- A write is sent once (:296, `tries = 1` unless `only_reads`, :76-82); timeout 60 s, 300 s inside a startup phase (:8-9). The digest's 20 s is wrong. A timed-out write has an unknown outcome.
- Errors are strings. Conflict is exactly `SurrealDB transaction conflicted` (:331-333). Every other refused statement becomes `SurrealDB statement failed` and the server's reason is dropped outside test builds (:325-334), so a caller cannot tell a duplicate key from a thrown rule. Slow storage carries "storage is slow" (:311-312).
- Write mutex: `pub(crate) writes: Arc<Mutex<()>>` (:145), taken through `lock_trial_work` (`surreal_trial_work_store.rs:836-840`): a standard mutex with no timeout, held across the HTTP round trip. About 160 call sites in 38 non-test files; 44 files open transactions.
- `startup_phase` is public (:224).

What a new crate needs: a port with `read`, `write`, `ensure_schema`; typed errors mapped from those exact strings inside the engine (a unit test pins them); caller-made record ids with `UPSERT` so a re-send after a timeout is safe; conflict retry (three tries); batches of at most 200 rows. **Mutex stance:** Sourcebook and annotation tables are disjoint from legacy tables, so their writes do not take the legacy mutex and never queue behind root-rebind or job claims. A write to a legacy table stays in an engine function under the engine's own locking. The port exposes no lock.

**V6 new tables at startup.**

- Base tables: `TABLES[74]` defined with `DEFINE TABLE IF NOT EXISTS … SCHEMALESS` (`surreal_desktop_bootstrap.rs:31-55`, `:201-210`). Tests pin that list (`:427-431`), so it is never extended.
- `bootstrap::apply` runs only when a store is created (`surreal_desktop_runtime/native_profile.rs:119`); its checks iterate only `TABLES` (`bootstrap.rs:322-335`).
- An existing store's start reads only the stored `vv_migration:full` record and compares recorded numbers (`surreal_desktop_runtime.rs:212-226`). No live table inventory exists outside tests (grep for `INFO FOR DB`).
- Later features define tables in idempotent prepare functions (`surreal_trial_work_store.rs:842-860`, `surreal_trial_providers.rs:217-227`, `surreal_trial_workers.rs:179-187`), but those run from `start_with_queue` (`:170-172`), which is skipped without queue workers.
- One index takes about a second on the pinned server, one request each (`bootstrap.rs:198-200`).

Conclusion: startup tolerates added tables by code reading (not run). Sourcebook needs its own schema step after database-ready and before the bridge, outside `start_with_queue`, so it works in Safe Mode; about eight indexes at most at Milestone 1; failure is a startup error (`VV-STARTUP-003`). NOT_INSPECTED: whether profile transfer or backup copies only listed tables.

**V7 lane claim** (`surreal_trial_workers.rs`).

- `Lane` is a private enum: Direct, Images, Localization, Provider (:679-685). `Lane::claim` hard-codes kinds and tracks; Images claims `download_image_batch` on `image_archive` (:713).
- All lanes claim under one shared dispatch mutex (:779). Idle wait 1 s, 5 s after an error (:788-791). Each claimed job gets its own thread (:864-892).
- Budgets are per track, re-read at most once a second (:31, :800-814); one lane can serve several tracks with separate budgets (:728-736, :838-843). Round 1 question T16 is answered yes, and is not needed.
- `enqueue_image_request` is already public and takes the full crawl request (:456-466); the bridge exposes only `urls`.

Conclusion: the Milestone 2 dig loop enqueues through the existing public function, with no edit to `Lane`, `jobs.rs` or the work store. Risk: `image_archive` has budget 1, so a long Sourcebook crawl would block the operator's own image jobs. Control: orders run as bounded slices (page cap per job); the next slice is enqueued only after the previous one ends. Queue priority between operator and Sourcebook jobs is NOT_INSPECTED.

Confirmed for the operator advocate: existing library pictures can be shown large through the asset protocol today (`media_asset_allow`, `surreal_desktop_mode.rs:607-638`; `MediaLibraryPlayback.tsx:10-11`). Proof limit: only the installed start may open media outside the profile folder (`:617-622`; `surreal_desktop_commands_library.rs:73-75`), so gallery proof uses fixture pictures imported into the isolated profile.

</topic>

<topic id="crate-set" summary="Crates under L10">

# Crate set

Workspace as in round 1: `product/Cargo.toml` virtual, flat `product/crates/*`, the three old crates excluded.

| When | Crate | Owns | Transaction boundary |
|---|---|---|---|
| Packet 2 | `voxvulgi_kernel` | store port, typed errors, ids, dates, age-at-date, target reference, command descriptor, journal line format | none (no tables) |
| Packet 2 | `voxvulgi_annotations` | tags, notes, favourite, hide on any target | one annotation write |
| Packet 2 | `voxvulgi_sourcebook_host` | only crate naming the engine: port wiring, schema step, command registration, file reading for imports | none of its own |
| Packet 3 | `voxvulgi_sourcebook` | subjects, events, placement, later sources, orders, coverage | every Sourcebook write |
| Packet 6 | `voxvulgi_journal` | recovery journal reader, readable-copy planner (extracted from kernel) | file only |
| Packet 6 | `vv` | standalone restore; agent client only if agent tooling keeps it | none |
| Packet 7 | `voxvulgi_gates` | host pacing, private-address guard, block classification | none |

`voxvulgi_sourcebook` splits only at about 5,000 lines and only along a transaction boundary. Legacy tables stay engine-owned. Rules kept from round 1: only `*_host` names the engine; no build scripts; manifest check in tests.

</topic>

<topic id="critic-points" summary="Answers to critic points in this area">

# Critic points

| Point | Answer |
|---|---|
| Scope 3: split the seams packet | Accept. Each seam ships with its first consumer. |
| Scope 4, L10: four crates | Accept; table above. |
| Scope 7: reuse Images lane and receipt files | Accept; V7 shows no engine edit to enqueue. Receipts stay on the existing file mechanism. |
| Scope seam check (string errors, write-once, mutex, lockfiles) | Accept all; see V5. Proof compares resolved versions between the workspace and desktop lockfiles. |
| Scope 10: gates, rollback, exclusions | Accept; below. |
| Contradictions 1, 2, 3, 4, 6, 7, 18 | Resolved: lockfiles change by local packages only; no seam before its consumer; 4 and 7 crates; no lane, job type or shutdown change in version one (one additive startup step); table owner equals transaction owner, no writer thread; receipts as files; the spec change is made in packet 0 before packet 1's contract. |
| Red team 3: VoxVulgi is the clock | Accept. Orders are rows; VoxVulgi enqueues crawl slices itself; no thread sleeps through a hold. |
| Red team 5: recovery | Accept. Journal from the first operator-written data (packet 2); standalone restore and drill (packet 6) gate any opaque file name. A separate Sourcebook database (second server process and port) is rejected for version one unless the packet 0 measurement shows start-time harm. |
| Red team 7: one all-powerful token | Change. The command descriptor carries a permission class; the fall-through refuses a sourcing token outside `sourcebook.*` and `annotations.*`. Token issue is agent tooling's design. No Sourcebook flow calls navigate. |
| Red team 8: shared mutex, one lane | Change; see V5 stance and V7 slices. |
| Advocate 2: picture first | Accept; packet 1. |

</topic>

<topic id="packet-list" summary="One ordered list with visible result, proof, dependencies, gates, rollback">

# Packet list

Standard proof (S): isolated `--agent-headless` profile; capabilities → command with operation id → independent row read → `ui_audit`, snapshot, dump; proof bundle with `summary.md`; governed `-CoreOnly` build at the assigned version.

| # | Packet | Operator sees | Proof beyond S | Needs | Rollback |
|---|---|---|---|---|---|
| 0 (WP-0356) | Decisions, spec edits (gallery beside list), picture mock-ups, three spikes: image-grid snapshot; one empty crate consumed by the engine (inheritance, lockfile diff); write rate and mutex wait on a profile copy | Illustrated plan | Spike evidence files | — | Nothing shipped |
| 1 (0357) | Gallery on pictures already in the library: grid, large viewer, next and previous, favourite on today's storage. No crate, no table | A real gallery | Fixture pictures inside the profile; `LibraryPage` untouched; import-rule test | 0 | Revert page and three touch-point lines; no data |
| 2 (0358) | Tags, notes under the picture, favourites in the store (copied, not moved), hide; journal file; three crates; store port; registry; one Tauri command; schema step | Tag, note, heart and hide on a picture and a video | Crate tests on a fake store; Safe Mode write; second start with tables present; startup-order tests; journal line per commit; lockfile diff | 1 | Revert touch-point commits; tables stay inert (V6); old favourites list intact |
| 3 (0359) | Subjects and "the book" | Karina's book; add pictures to it | Age-at-date filter test | 2 | Drop prefixed tables |
| 4 (0360) | Calendar: past and announced events, forgiving quick add, list and year strip, read-only vault import, pictures on events | Karina's timeline with pictures; add a future appearance | Vault files byte-identical before and after; re-import adds nothing; 500 events in chunked writes | 3, vault shapes (V3) | Delete import batch by id |
| | **Milestone 1. Gate G1** | | | | |
| 5 (0361) | Adopt one old job from its ledgers, stills only, files left in place | Old pictures by event; "No event yet" shelf; mismatch report | Dry run first; only ledger-named files read; job folder unchanged; subset copy on the isolated profile, then operator-started on the real one | 4, V10 | Delete adoption batch by id; folder never written |
| 6 (0362) | Recovery: standalone restore from the journal alone; "Make a readable copy" | A readable folder on request | Drill: remove the database, rebuild the tree, compare counts and hashes | 2 | Additive |
| 7 (0363) | Dig loop on the existing crawler: three public sources, orders, VoxVulgi-run slices, pictures land on the event, colour changes only on measured evidence, pacing and private-address guard, narrow permission | Press Dig; new pictures arrive | Fixture server: pages, 429, challenge page, redirect to a private address refused; close refused without evidence; blocked never shown as empty; operator image job starts between slices; one bounded live canary | 4, 6, G2, G3 | Crawler options default to today's behaviour; drop order tables |
| 8 (0364) | "While you were away", waiting sentences, pause, Dig deeper, "I found one you missed" | The landing screen | Trace shows zero navigate calls by the sourcing token | 7 | Revert screen |
| | **Milestone 2 = version one. Gate G4** | | | | |

Every packet carries its manual text and agent declarations.

**Gates.** G0 before any contract: name; a sourced picture is a library item with side records (data model V1, V2); where database, thumbnails and staging live (V14); spikes passed; start beside the open packets. G1: the operator has used Milestone 1; continue or adjust. G2 before the first network packet: WP-0351 closed or shown not to affect the crawl path; closing arithmetic shown (L4); risk statement given (L12). G3 before the first opaque file name: packet 6 drill passed. G4: which "later" items come next.

</topic>

<topic id="beside-open-packets" summary="What starting beside WP-0351 to WP-0355 means in practice">

# Starting beside the open packets

All work is on `main` in one worktree. In the last 40 commits the hot files were `surreal_desktop_mode.rs` (13), `surreal_trial_workers.rs` (11), `surreal_trial_work_store.rs` (11), `jobs.rs` (9), `LibraryPage.tsx` (9), `OptionsPage.tsx` (9), `agentManual.json` (7), `surreal_trial_images.rs` (6).

- **Milestone 1 touches none of the engine's hot files.** Touch points: engine manifest and `lib.rs` (one line each), one new engine file; desktop manifest; `surreal_desktop_mode.rs` (one command, one startup call); the bridge (one fall-through, capability merge, page list); `App.tsx` (page entry); a manual fragment file instead of edits to `agentManual.json`. Each touch point is its own small commit, so it can be re-applied or reverted alone.
- **Milestone 2 edits `image_batch.rs`** (naming option, address guard; 4 changes in the same period) and nothing in workers, work store or `jobs.rs`.
- **Proof needs a provable `main`.** Builds keep version 0.2.1 and never write the changelog. A Sourcebook proof records the commit and runs only where the open packets' focused tests pass; otherwise the packet stays `IN_PROGRESS`.
- **Inherited defects.** WP-0354's UNC-versus-drive path defect affects NAS pictures: the gallery resolves files only through the existing library resolver. WP-0355 must close before any signed-in fetching, which is outside version one.

</topic>

<topic id="not-in-version-one" summary="Explicit exclusions">

# Not in version one

- Runtime: new job lane or executor, writer thread and queue, receipts table, hash chain, fencing numbers, separate database, workspace unification, engine code extraction, Tauri plugin.
- Digging: search commands and adapters, gallery-dl, signed-in fetching (X, Instagram), frames and `voxvulgi_measure`, learned site profiles, blind second pass, thin-yield model, dials, dig windows.
- Data: vault writing, physical move or rename of old job folders, adoption of frames and of jobs 0004 to 0006, perceptual hashing.
- Screens: month grid, lanes, compare and survey modes, search across notes, review sheets, notifications, calendar feed.
- Other apps: hand-off runs to Facial and CUI Studio (the manifest is designed, not built); the small Facial change.
- **The main Media Library keeps its current screen until after version one.** The new gallery shows the same library pictures from packet 1; switching the old page and splitting `LibraryPage` (19 text-reading tests) is the first packet after G4, once WP-0354 is closed. This must be said plainly to the operator.

</topic>

<topic id="unverified" summary="Open items">

# Still unverified

Startup tolerance for added tables (packet 2's second-start proof settles it). Workspace inheritance through outside path dependencies and snapshot fidelity for image grids (packet 0 spikes). Queue priority between operator and Sourcebook image jobs. Whether lineage is indexed by job (data model V1).

</topic>
