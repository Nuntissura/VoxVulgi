---
file_id: wp-0360-sourcebook-tags-albums-refinement
file_kind: refinement
updated_at: 2026-12-03
---

<topic id="scope" wp="WP-0360">

# Scope

Packet 4 of Sourcebook (plan `governance/research/sourcing_manager_planning_20261203/SOURCEBOOK_PLAN.md`, delivery table row 4: "Tags, albums, tag index | (tag_id, item_id) index on the existing link table; 200 tagged items within 150 ms"; needs packet 3). Thin order 0, 1, 2, 3, 8, 4, 5, 9: this packet follows WP-0364 and comes before WP-0361. It reruns gate G3 for every journaled kind, the new tag kinds included. It also carries two items handed to it: Find over note words (D-2026-12-03-wp0359-deferrals) and the native snapshot wait for gallery tiles on the visible app (WP-0358 decision, VV-0358-TD-021, board row).

What the packet does (contract `WP-0360_SOURCEBOOK_TAGS_ALBUMS_v1.json`):

- Tags on any library item, kept in the engine's existing `tag` and `library_item_tag` tables (E17), with NFC names and a canonical caseless fold (A05 to A08).
- Albums as tags of kind `album` (round_3 M7), with their own order by fractional order keys and Move in the viewer (A09; operator question 2).
- The tag indexes in the schema step and the 150 ms proof at 100,000 links (A10).
- Gallery filters by tag (up to 4) and album, tag chips on tiles, Tags and Albums rows in the viewer (A11, A21, A22).
- Bulk link and unlink for a selection (up to 2,000) or the current view (up to 20,000), rename, merge, delete, and Undo in this session (A13 to A15).
- Find over note words (A12).
- Journal kinds `tag.name`, `tag.state`, `tag.link`, `tag.pos`; startup repair, Check now, restore and vv for them; G3 rerun (A04, A16 to A19, A26, A27).
- The native snapshot wait (A25).
- The new crate `voxvulgi_sourcebook` so the host stays under 5,000 lines (A01).

Non-goals: tag hierarchy, parents, siblings, aliases; tag colours; suggested or agent tags (sb_opinion, packet 15); tags on the Media Library, Instagram or TikTok pages (Milestone 3 A); XMP or keyword export; smart albums; subjects, events, books; any engine file; a live-store copy; undo across a restart.

Invariants: engine rows never change for Sourcebook except the `tag` and `library_item_tag` records Sourcebook writes (E17) and the rows the engine's import writes for a picture restore registers; subscription rows are read-only to Sourcebook; nothing is deleted (an untag detaches its row); database-first startup and shutdown order (VV-STARTUP-001 to 004, VV-DBRUNTIME-005); version 0.2.1 and `BUILD_CHANGELOG.md` unchanged; no drive letter in product code; nothing committed until the operator asks; the operator's standing rule binds every microtask.

How it relates to the project: tags and albums are what the subjects packet (5) and the calendar (6) build their filters next to; `voxvulgi_sourcebook` is where packet 5 adds subjects and sources; the tag kinds join the restore that packet 9 relies on before any hash-named picture (G3).

</topic>

<topic id="current-state" wp="WP-0360">

# Current state (read 2026-12-03, `main` at cbb4699, working tree clean)

## Crates (product/crates, src lines by `wc -l`, inline tests included)

- `voxvulgi_kernel` 1,166 (tests/ 448): `EntryKind` has note.text, item.hidden_everywhere, item.hash, item.removed, void, repair, checkpoint; `VALUE_KINDS` has 4 and a WP-0364 test pins that length (`src/journal_entry.rs:26`, `:98`); the additive guard accepts `DEFINE INDEX IF NOT EXISTS idx_sb_*` on any table and refuses CONCURRENTLY (`src/schema.rs`).
- `voxvulgi_annotations` 1,391: `SCHEMA` has 6 statements and a test pins its length and last entry (`src/schema.rs:27-29`); conditional commit macro `commit_sql!` (`src/plan.rs:58-68`); `identity_key` (`:101-109`).
- `voxvulgi_journal` 2,463: `fold` keys by (kind, item_id, field) (`src/fold.rs:9-47`); `ItemFolder` folds one value per (item, kind).
- `voxvulgi_restore` 2,510; `voxvulgi_handoff` 825; `vv` 300; `voxvulgi_tiles` 1,775.
- `voxvulgi_sourcebook_host` 4,528 (limit about 5,000): `gallery.rs` 1,013, `journal_service.rs` 569, `save.rs` 432, `schema.rs` 415 (plan_repair and read_rows at `:193-:316`), `lib.rs` 342, `items.rs` 254, `runs.rs` 250. Gallery plans at `gallery.rs:39-501` use only `StorePort`; the engine calls are Find (`:519-521`, `desktop_library_selection_snapshot`), hydration (`:661-682`) and the census.
- Workspace rules test pins eight crates and their exact dependency lines (`voxvulgi_kernel/tests/workspace_rules.rs:29-87`, `:335-357`).

## Engine facts (read-only)

- Tables `tag` {vv_id, name} and `library_item_tag` {vv_sqlite_rowid, item_id, tag_id}, schemaless (`surreal_desktop_bootstrap_fixture/empty_sqlite_v68.json:459-469`, `:1171-1182`); indexes `idx_vv_search_item_tag` (item_id) and `idx_vv_search_tag_vv_id` (`surreal_desktop_bootstrap.rs:97-100`).
- Readers: Media Library search (`surreal_desktop_library/search.rs:72-75`, `:110-115`, `:142-145`), match reasons rank 6 for a tag (`hydration.rs:70-79`, `:196-198`), Jobs search (`surreal_desktop_job_search.rs:35-46`, `:117-120`); all join on `tag_id` and read `tag.name` without any kind or state filter.
- Writer: none in product code; the archive admin deletes `library_item_tag WHERE item_id` with the item (`surreal_parity_archive_admin.rs:96`).
- Find order: match rank, then the sort key, then id (`surreal_desktop_library.rs:630-651`).
- SurrealDB is pinned at 4.0.1 (`TECHNICAL_DESIGN.md:245`, `surreal_desktop_runtime.rs:542`); an interrupted CONCURRENTLY index build stays "indexing" and refuses writes (`surreal_desktop_auto_retry.rs:193-197`); more than 32 bound IN values are not planned as index lookups (`surreal_desktop_queue_admission.rs:250`).

## Spike 7 (`wp_runs/WP-0356/spike_07/summary.md`)

Live `tag`, `library_item_tag`, `smart_tag`, `library_item_smart_tag`: 0 rows each. On a scratch table of the same shape: `DEFINE INDEX ... FIELDS tag_id, item_id` 504 ms at 100,000 links; 200 item rows 5.54 ms median; HTTP 413 above about 4,000 rows per INSERT.

## Shell and frontend

- `/agent/snapshot` without `scroll_top` tries the native capture first (`src-tauri/src/lib.rs:741-748`) and so skips the frontend's tiles wait (`App.tsx:3641-3642`); a blank native capture falls back (`lib.rs:687-689`).
- Gallery toolbar: kinds, Find (accessible name "Find", pinned by `wp0364FacialFolderBar.test.ts:181`), count, Size, Captions, Slideshow, Send to Facial (`Gallery.tsx:257-311`). No selection.
- Manual topics end with "Sourcebook: gallery", "Notes and hide", "Safety copy and Facial folder"; `wp0364SourcebookContract.test.ts:147-148` pins the last topic and one "Notes and hide".
- Favourites stay in the UI preference shared with the Media Library (VV-0357-POLICY-013).

## Asset repository (read-only)

`D:/Projects/LLM projects/.assets/assets` at 388f29fb; `git fetch origin` on 2026-12-03 exit 0; `origin/codex/handpick` = 388f29fb. The create-assets bootstrap was not run by the contract author. Searched by behaviour (tags, albums, collections, fractional index, order keys, Unicode normalisation, full-text, undo): see the research topic. No asset owns a tag store, an album order or an order-key function, so this packet adopts none and the bootstrap is not needed for it; the order-key function is a candidate to promote to an asset when a second app needs one.

</topic>

<topic id="research" wp="WP-0360">

# Research basis

## Sources checked

| Area | Source | What it says, as used here |
|---|---|---|
| Photo managers: tags | [Immich tags](https://docs.immich.app/features/tags/), [Immich discussion #2168](https://github.com/immich-app/immich/discussions/2168) | Hierarchical tags read from XMP TagsList and IPTC Keywords, written back to sidecars; tags added one item at a time from the info panel. Taken: "+ Add" in the viewer; hierarchy and sidecars left out. |
| Photo managers: tags | [digiKam tagging tutorial](https://userbase.kde.org/Digikam/Tutorials/Tagging_and_Face_Tags), [KDE bug 459370](https://bugs.kde.org/show_bug.cgi?id=459370), [KDE bug 186308](https://bugs.kde.org/show_bug.cgi?id=186308), [KDE bug 331864](https://bugs.kde.org/show_bug.cgi?id=331864) | Delete removes a tag from every file; merge by drag; merges leaving old tags behind and moves not reaching XMP are long-standing bugs. Taken: delete and merge are journaled runs with a change list and Undo; no file metadata is written. |
| Photo managers: tags | [darktable tagging](https://docs.darktable.org/usermanual/stable/en/module-reference/utility-modules/shared/tagging/) | Pipe-separated paths, free nodes, category flags, synonyms, per-tag image order. Taken: none of the hierarchy; noted that darktable also keeps an image order per tag. |
| Photo managers: tags | [Hydrus tags](https://hydrusnetwork.github.io/hydrus/getting_started_more_tags.html), [Hydrus siblings](https://git.redxen.eu/RepoMirrors/hydrus/src/branch/master/docs/advanced_siblings.md) | Namespaces `namespace:tag`, siblings as undoable aliases, parents as implied tags. Taken: "group: name" stays plain text; siblings and parents left out (non-goals). |
| Photo managers: albums | [Lightroom Classic community threads on custom order](https://community.adobe.com/t5/lightroom-classic/why-can-t-list-of-collections-be-sorted-manually/td-p/9376959) | Standard collections have a user order, smart collections and keywords do not; keywords and collections are separate. Taken: an album's own order is what sets it apart from a tag. (Forum, not official docs.) |
| Photo managers: albums | [PhotoPrism labels](https://docs.photoprism.app/user-guide/organize/labels/), [PhotoPrism FAQ](https://docs.photoprism.app/user-guide/faq/) | Labels and albums are separate; renaming a label applies to every photo; no hierarchy. Taken: rename applies everywhere; no hierarchy. |
| Photo managers: albums | [Eagle tag groups](https://docs-en.eagle.cool/article/493-tag-groups), [Eagle smart folders](https://docs-en.eagle.cool/article/559-smart-folders) | Tag groups with colours; smart folders filter by several tags. Taken: AND of up to 4 tags; colours left out. |
| Unicode | [W3C Character Model: String Matching](https://www.w3.org/International/charmod-norm/) | Content in NFC; compatibility folding changes meaning (8½, circled digits) and should not be used for user content; case folding (not lowercasing) for caseless matching; Turkish I, ß, invisible characters as pitfalls. Taken: NFC display, canonical caseless fold, no NFKC, documented ß and Turkish results, ZWJ and ZWNJ kept. |
| Unicode | [UAX #31](https://www.unicode.org/reports/tr31/) | Comparison form vs display form; NFKC_Casefold for case-insensitive identifiers; should use case folding, not toLowercase. Rejected NFKC_Casefold for tags (it is aimed at programming identifiers); recorded that to_lowercase is not full case folding. |
| Unicode | [icu_normalizer 2.1.1 docs](https://docs.rs/icu_normalizer/2.1.1/icu_normalizer/) and `product/Cargo.lock` | `ComposingNormalizerBorrowed::new_nfc().normalize(&str)`; the crate and its data are already in both locks. Feature defaults not confirmed on the docs page: MT-01 S1 checks the lock. |
| Unicode | `.assets/assets/handpick/src/query.rs:2-15` | Hosts normalise to NFC, then lowercase words: the same practice as decision tag-names. |
| SurrealDB | [DEFINE INDEX](https://surrealdb.com/docs/surrealql/statements/define/indexes) | Without CONCURRENTLY a DEFINE INDEX blocks until built; CONCURRENTLY builds in the background and reports status; FULLTEXT needs an analyzer and one index per field; composite indexes. The page does not state the planner's prefix and ORDER BY rules for standard composite indexes: the contract proves them with EXPLAIN on the pinned 4.0.1 server. |
| SurrealDB | [Index types and strategies](https://surrealdb.com/docs/learn/schema-management/indexes/index-types-and-strategies) | Composite index use by the planner changed across 2.2 and 3.0 (search extract). UNVERIFIED for 4.0.1: hence the EXPLAIN proof and fallback (open decision 5). |
| SurrealDB | [Full-text search](https://surrealdb.com/docs/learn/data-models/full-text-search/overview.md), [analyzers](https://surrealdb.com/docs/learn/data-models/full-text-search/analyzers-and-tokenizers.md), [scoring](https://surrealdb.com/docs/learn/data-models/full-text-search/scoring-and-ranking) | DEFINE ANALYZER, FULLTEXT ANALYZER ... BM25, `@@` and search::score; word tokens. Rejected for notes: outside the additive guard, word matching differs from the engine's substring Find. |
| SurrealDB | [Record links vs graph relations](https://surrealdb.com/docs/learn/data-models/graph/record-links-vs-graph-relations) | Edges are records that can hold data; RELATE with an existing id errors. Taken: plain link records with caller-made keys (the engine readers expect `item_id` and `tag_id` fields, not edges). |
| Ordering | [Figma: realtime editing of ordered sequences](https://www.figma.com/blog/realtime-editing-of-ordered-sequences/), [rocicorp/fractional-indexing](https://github.com/rocicorp/fractional-indexing/) | Fractional index keys placed between neighbours without renumbering; base-62, integer head 'a0'; keyBetween and nKeysBetween; compare with plain byte order; keys grow with repeated inserts in one gap. Taken: order_key with a 48-byte cap and a respace run; ties by item_id. |
| Undo | [Command-based undo (dev.to)](https://dev.to/npbee/command-based-undo-for-js-apps-34d6), [Google Ads: undo bulk changes](https://support.google.com/google-ads/answer/10591951?hl=en-uk), [Origin: undo a bulk edit](https://support.useorigin.com/hc/en-us/articles/41981789469069-Can-I-undo-a-bulk-transaction-edit) | Undo as a command with an inverse; a bulk undo is a new change that may not revert everything; a short undo window after a bulk edit. Taken: change lists with before and after; undo writes back only where the row still holds the run's value; session-only. |
| Assets | `.assets/assets/hsscrap/crates/hsscrap/src/tags.rs`, `organization.rs` | Tag assignments with revision fencing and `removed_at` tombstones; folder placements with `sort_order: Option<i32>`. Taken: detach instead of delete; not adopted (own record model, as E21 and WP-0364 already ruled). |
| Assets | `.assets/assets/handshake-studio-assets/crates/hsk-studio-interop-lrcat/src/lib.rs` (descriptor) | Lightroom catalog tables AgLibraryKeyword, AgLibraryKeywordImage, AgLibraryCollection, AgLibraryCollectionImage: keywords and collections kept apart. Taken as background for albums vs tags. |
| Repo | engine readers, spike 7, host gallery and schema code (topic current-state) | Decisions tag-model, link-rows, index, gallery-filters, find-notes, repair, split. |

Read depth (2026-12-03): fetched in full or in large parts: the SurrealDB DEFINE INDEX page, UAX #31 (first 100,000 characters), W3C String Matching (first 100,000 characters), rocicorp/fractional-indexing README, Immich tags page, icu_normalizer docs page. The other web rows rest on search-result extracts; the Lightroom row rests on community threads. Repo code and asset sources were read directly.

Blocked or thin: nothing blocked. Not confirmed by any source: SurrealDB 4.0.1's planner for `WHERE tag_id = $t ORDER BY item_created_at_ms DESC LIMIT n` on the new index (proven by EXPLAIN in MT-03, fallback open decision 5); icu_normalizer's default features adding no package (checked in MT-01 S1); the scan time of `string::contains` over 10,000 notes (budget proof in MT-03).

## Patterns taken

- Keywords and albums apart in the UI, one tag store underneath (Lightroom, PhotoPrism, round_3 M7).
- Tombstone rows instead of deletes for assignments (hsscrap), keeping revisions for repair and undo.
- NFC display plus canonical caseless matching; no compatibility folding (W3C).
- Fractional order keys between neighbours (Figma, Greenspan, rocicorp).
- Bulk undo as a new inverse change that respects later edits (Google Ads, command pattern).
- Index-backed keyset pages newest first (WP-0359's Hidden index), applied to tags.

## Rejected options

- An sb_ tag-link table (E17 loser; Find and the engine readers would not see tags).
- sb_album and sb_album_item tables (a second code path for what tags already do).
- DELETE on untag (breaks the repair's last-save rule and the no-delete rule).
- NFKC_Casefold or no normalisation.
- CONCURRENTLY index build (guard; 4.0.1 hazard).
- SurrealDB FULLTEXT or an in-memory word index for notes.
- Integer or float album positions.
- Undo lists persisted across restarts (open decision 3 alternative).
- A tenth crate `voxvulgi_tags`, or growing the host past 5,000 lines.
- Tag colours, hierarchy, parents, siblings (not needed for the plan's filters; colour already means depth).

## Selected approach

The contract's decisions `tag-model`, `tag-names`, `albums`, `link-rows`, `journal-kinds`, `repair`, `index`, `order-keys`, `gallery-filters`, `find-notes`, `bulk-runs`, `undo`, `tag-retire`, `restore`, `vv`, `facial`, `split`, `native-snapshot`, `engine-effects`, `ui` and `manual`.

## Validation plan

Pure unit tests per crate (MT-01: kernel, annotations, journal, vv; MT-02: voxvulgi_sourcebook and voxvulgi_restore with fakes); host store tests on the pinned `surreal.exe` the test starts in memory (MT-03), including the ignored 100,000-link scale test with EXPLAIN and timings and a 10,000-note Find budget; src-tauri tests of the snapshot wait; jsdom tests (MT-04); then the governed core build and hidden-app proofs P01 to P14 on isolated profiles A, B, C, D and a Safe Mode profile, with independent set checks, the G3 drill for all eight kinds and a name scan (MT-05).

</topic>

<topic id="red-team" wp="WP-0360">

# Red team

| Risk | Failure scenario | Minimum control |
|---|---|---|
| Duplicate tags | Two windows or an agent create "Stage" at once; or a decomposed Hangul name makes a second tag | Fold with NFC; uniqueness re-checked inside the conditional commit; race store test (A05, A06) |
| Fold surprises | "ß" vs "SS", Turkish İ, fullwidth letters | Documented table test; manual sentence (A05, A23) |
| Detached rows confuse the engine | A Media Library search still matches an untagged item | Readers join on tag_id; detached rows carry NONE; store test on the engine snapshot and hydration (A08) |
| Media Library changes without the operator knowing | Album names start matching in the Media Library search | Operator question 1; manual sentence; operator smoke (A30) |
| Engine deletes links | Archive admin deletes an item and its links; the repair voids committed lines | Repair keeps lines when the library item is gone (A16) |
| Repair misses a field | Like WP-0364 D1: a new field not read back, lines voided at restart | Repair reads every new field; restart test after every kind (A16) |
| Two tags on one item collide in the fold | Fold keyed by item only keeps one tag | subject_of keys; test with two tags on one item (A04, A16) |
| Index plan not used | 4.0.1 scans the link table for a tag view | EXPLAIN proof at 100,000 links; fallback decided by the lead (A10, open decision 5) |
| Index build blocks writes | An interrupted background build stays "indexing" | Synchronous build in the schema step; no CONCURRENTLY (A10) |
| Startup slower | Index build on a large link table | Timed; at most 2,000 ms at 100,000 links; 5+5 start comparison (A10, A29) |
| Tag page slow | Many links or IN lists not using the index | Per-id statements; 150 ms page and 20 ms marks budgets (A10, A11) |
| Bulk hits the wrong set | Only loaded tiles are tagged | Server-side walk of the canonical view; 1,050-row test; independent set check (A11, A13, A20) |
| Bulk too big | 160,000 videos tagged by mistake | Refused above 20,000 before any write; confirm line names N (A13) |
| Bulk freezes the window | Long chunks hold the gate | 200 items, 256 KiB, 50 ms pause, gate under 250 ms; live checks during the run and a 60 s lock (A13, A28) |
| Undo clobbers later edits | Undo writes back over a change made after the run | Write back only where the row still holds the run's value (A14) |
| Undo promise broken | Operator expects Undo after a restart | Session-only stated in the UI and manual; NOT_FOUND sentence (A14, A23) |
| Delete of a big tag | Removes a tag from thousands of items by a slip | Inline confirmation with N; Undo; refused above 20,000 (A15) |
| Merge across kinds | A tag merged into an album | Refused (A15) |
| Order keys grow | Many moves into one gap make long keys | 48-byte cap and respace run (A09) |
| Find note scan slow | 50,000 notes | 150 ms budget at 10,000; time at 50,000 recorded; plan revisits when notes grow (A12) |
| Find order confusing | Note-only hits mixed by date with title hits | Note-only hits after the engine's matches, marked sb_match note; manual sentence (A12, A23) |
| Restore maps tags wrong | A fresh profile already has "best" with another id | By id, then by kind and active fold, counted per rung; partly filled drill (A18, A27) |
| Restore doubles tags | Rerun makes a second "best" | Mapping by id after the first restore; rerun adds 0 (A26) |
| Snapshot still shows grey tiles | Native capture before tiles load | Settle wait before the native capture; source-order test; settle row before every capture (A25) |
| Snapshot hangs | WebView frozen, no settle answer | At most 3,500 ms, then capture; answered false in the row (A25) |
| Host crate too large | Host passes 5,000 | Gallery plans and repair move to voxvulgi_sourcebook; host limit 4,700 in A01 |
| The move breaks earlier proofs | Moved gallery code changes a plan | Moved as is (diff saved); plan_statements re-exported; WP-0357 and WP-0359 store tests unchanged (A01, A11) |
| Lock drift | icu_normalizer pulls a new package | S1 lock diff; fallback form; stop to the lead (A03) |
| Earlier tests edited loosely | A test changed to hide a regression | Only the named count and list lines change, logged before and after (decision earlier-tests) |
| Names leak | A tag name ends up in a file or folder name | Tags live in rows only; name scan (A33) |
| Proof deletes something | Untag implemented as DELETE | Source test: no DELETE or REMOVE in Sourcebook crates (A07) |
| Live profile touched | A proof opens the operator's store | Isolated profiles only; app-data listing identical (A33) |
| Another agent's edits | Other packets edit the same files | Precondition git status; stop and report |
| Compile collisions | Two agents run cargo together | Foreign compiler check and wait; -j 4; warm cache |
| Version drift | A build bumps the version | `-ExpectedVersion 0.2.1`, hashes before and after (A32) |

</topic>

<topic id="open-decisions" wp="WP-0360">

# Open decisions (defaults used by the contract until the lead or operator says otherwise)

1. **Operator question 1: Media Library search finds Sourcebook tag and album names.** Tags and albums live in VoxVulgi's existing tag tables (E17), which the Media Library and Jobs searches already read. Default: accept; no Media Library file changes. Alternative: keep them out, which means Sourcebook's own tag store and tag search.
2. **Operator question 2: album order.** Default: your own order, new pictures at the end, Move in the viewer, slideshow in that order. Alternative: newest first like every view (the plan's version one).
3. **Undo after a restart.** Default: not offered. Alternative: the last 20 change lists kept in sb_meta.
4. **Limits.** 5,000 tags, 1,000 albums, 64 tags per item, 20,000 items per album, 2,000 picked, 20,000 per view bulk or retire, names 1 to 64 characters, keys 48 bytes. Default: keep until a live measurement.
5. **Index fallback.** Only if EXPLAIN shows a table scan: the lead picks the spike 7 shape with an in-memory sort, or a third index field.
6. **Name fallback.** Only if icu_normalizer cannot be added without a new package: names without NFC, recorded as a known gap.
7. **Repo authority text.** Default: none. Alternative: a short note in CLAUDE.md and AGENTS.md.

</topic>
