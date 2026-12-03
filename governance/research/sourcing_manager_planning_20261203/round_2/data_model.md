---
file_id: sourcing-manager-planning-20261203-round-2-data-model
file_kind: research_report
updated_at: 2026-12-03
role: data-model and provenance architect
round: 2
---

<topic id="what-changed" summary="Changes since round 1">

## What changed since round 1

1. **T1 decided: a sourced picture is an existing `library_item` with side records.** The separate sha256-keyed "asset" record is withdrawn. One gallery, one delete path.
2. **Tag tables: reuse the four existing ones**, with added fields. Round 1's new tag tables are withdrawn.
3. **Tables cut from 19 to 11 new** (4 at Milestone 1, 7 more at Milestone 2), grouped by transaction. No edge tables, no schemafull tables, plain string ids as the engine does today.
4. **Recovery: an append-only journal file replaces the nightly mapping export**, and doubles as the crash-intent record. It starts at Milestone 1.
5. **Vault: read-only, and nearly empty for the calendar.** It holds 5 event records (2 Itzy, 2 IVE, 1 Odd Youth) and 2 planned events. The old job's 456-row registry is the real calendar seed.
6. **Dates use the vault's own time shape** instead of EDTF. Age is computed at query time; stored age fields are dropped.
7. **Hard-link adoption: yes**, under five conditions.
8. Withdrawn: "moving the store changes one root setting" (paths are stored absolute), thumbnails in a parallel tree, receipts table, note revisions table, full-text index.

</topic>

<topic id="verified-facts" summary="V1, V2, V3, V6 with file and line">

## Verified in source

| # | Fact | Where read |
|---|---|---|
| V1 | `library_item`: id, created_at_ms, source_type, source_uri, title, media_path, duration_ms, width, height, container, codecs, thumbnail_path, library_id, origin, file_status (+4 status fields), youtube_video_candidate. **No content hash, no size, no page URL, no picture date.** | `product/engine/src/surreal_desktop_bootstrap_fixture/empty_sqlite_v68.json` (table entries) |
| V1 | `ingest_provenance` (PK item_id): provider, source_url, rights_note, attested_at_ms. `library_download_lineage` (PK item_id): job, batch, subscription, service, origin_kind, work_track. **Exactly one of each per item.** | same fixture; written at `surreal_trial_images.rs:702-704, 714-719` |
| V1 | `media_source_identity` (PK service, media_id): canonical_url, library_item_id, active_job_id, repair_state. `media_source_alias` (service, media_id, source_url). `media_file_digest_cache` (PK path): size, modified, prefix/suffix/full sha256. | same fixture |
| V1 | `tag` (id, name); `library_item_tag` (item_id, tag_id); `smart_tag` (id, kind, value); `library_item_smart_tag` (item_id, smart_tag_id, confidence). Readers: search matches tag name and smart kind/value (`surreal_desktop_job_search.rs:35-46`), hydration returns both link sets (`surreal_desktop_library/hydration.rs:70-77`). Item delete already removes links (`surreal_parity_archive_admin.rs:96-97`). No other writer found. | as cited |
| V1 | Post-v68 fields are already added to legacy rows without a schema change (`trial_image_claim_token`, `source_job_attempt_no`). `media_path` is absolute, one item per path. | `surreal_trial_images.rs:653, 686-701, 716` |
| V2 | The crawler's one finishing transaction creates item + provenance + lineage and binds the identity. | `surreal_trial_images.rs:698-719` |
| V6 | The 74-table list and per-table counts are checked **only when a profile is first created** (`bootstrap::apply`, called from `native_profile.rs:119`). A normal start reads only the manifest record (`surreal_trial.rs:264-283`). Features add tables, typed fields and background index builds with `IF NOT EXISTS` at feature start (`surreal_trial_work_store.rs:848-853`, `surreal_desktop_auto_retry.rs:42-43`, six more sites). **Startup tolerates added tables.** Adding to `TABLES` would break its tests (`bootstrap.rs:427-429`). | as cited |
| V3 | Project root `D:\Obsidian\IS_main\4 - World_Building\Characters` (`timeline-maintenance.yaml`). Groups: IVE, Itzy, Odd Youth. `timeline-data/`: event-registry 5 lines, planned-events 4, artifact-registry 2,986, source-registry 3,053, candidate-facts 45, activity and series 0. | directory listing, first record of each file |
| V3 | Every line is one version of an entity: `record_id`, `sequence`, `prior_record_id`, `previous_hash`, `record_hash`, `operation` or `transition`. Event: title, categories, group_id, `occurrence_status`, `temporal.start{value, precision, timezone, basis, confidence}`, `location{venue, city, region, country, status, precision}`, `participants[]{member_id, planned_status, actual_status, roles, presence_mode, evidence}`. Artifact: type, `publication_time`, member_ids, occurrence_ids, source_ids. Source: platform, native_id, canonical_url, account, published_at, tier. | files; `references/schemas.yaml:24-41` |
| V3 | Status ladder: announced, tentative, confirmed, changed, postponed, cancelled, reinstated, occurred-awaiting-proof, occurred-verified, corrected, unresolved. | `references/rules.yaml:84-95` |
| V3 | 2,978 of 2,986 artifacts are IVE official posts and comments; only 4 link to an event. | counted from the file |

NOT_INSPECTED: row counts of the tag tables in the operator's live store (settle: one count query through an existing read command); how `library_id` and library roots apply to image items (settle: read `video_libraries.rs`); whether `import_local` copies or registers in place.

</topic>

<topic id="t1-decision" summary="A sourced picture is a library item with side records">

## T1: library item plus side records

**Decision.** Every sourced picture is a `library_item`. Sourcebook adds `sb_item` (one per item it has touched, id = library item id) and `sb_capture` (many per item).

**Why.**

- Milestone 1 shows pictures already in the library; Milestone 2 runs on the existing crawler, which already creates library items.
- Delete, operator-suppress, root rebind, media cleanup and thumbnails all act on library items. A second record type would need each of them again.
- Tags then reach videos, Instagram and TikTok without extra work (R9).

**What the side records add** (all missing from the real schema): content hash and size, picture date and its basis, subject and event links, favourite, hide, and many sources per picture (`ingest_provenance` allows one).

**Identity.** The library item id is the key; `sha256` on `sb_item` carries a unique index. Same bytes from a second place give a second `sb_capture`, not a second item.

**Query rule.** A view filtered by a Sourcebook facet (subject, event, favourite) starts from the side table and fetches items by id; an unfiltered view starts from `library_item` and subtracts the small hidden set.

**The one cross-owner write.** A capture must write the engine's four rows and `sb_item` + `sb_capture` in one transaction. Proposal: the host passes the Sourcebook statements to the existing finishing function, which appends them inside its transaction. The engine stays the only writer of its tables. The exact edit belongs to architecture.

</topic>

<topic id="tag-decision" summary="Reuse the four tag tables">

## Tags: reuse the existing tables

- `tag` + `library_item_tag` hold operator tags. `smart_tag` (kind, value) + `library_item_smart_tag` (confidence) hold agent and import suggestions. The existing split already keeps the two origins apart.
- Added fields, no new table: on `tag` `kind`, `aliases[]`, `merged_into`; on both link tables `actor`, `at_ms`, `state` (`applied`, `rejected`), so an operator rejection blocks re-import.
- Gains: search and library rows show tags with no reader change; delete-with-item already works; no re-pointing, so rollback stays clean.
- Costs: legacy field names (`vv_id`); targets are library items only. Tags on events or sources are later.
- The annotations crate becomes the only writer of these four tables and of `sb_note`.
- Later: parents, computed effective tags, platform hashtags, merge and undo beyond the journal.

</topic>

<topic id="tables" summary="Table list cut to two milestones, grouped by transaction">

## Tables for version one

Schemaless with a few typed field definitions (the pattern already proven in this build); validation in one write function per group; ids are caller-made strings, deterministic where a natural key exists.

| Milestone | Table | Content |
|---|---|---|
| 1 | `sb_subject` | kind, display name, `names[]` (value, type, script, start, end), `memberships[]`, birth or founding date, `ext_ids[]` (vault ids, Facial person) |
| 1 | `sb_event` | title, kind, status (vault ladder), `start`/`end` in the vault time shape plus two indexed bounds, location (embedded), `participants[]`, parent, origin, `ext_ids[]`. An era is an event of kind `era` with a span |
| 1 | `sb_item` | library item id, sha256 (when known), favourite, hidden + reason (`junk`, `not_subject`), date + basis + bounds, `subjects[]` (basis, state), event or unplaced reason |
| 1 | `sb_note` | target kind + id, body, author, origin, updated |
| 2 | `sb_source` | platform, family, kind, handle, native id, URL, status, subjects; each fact marked `measured` or `claimed` (L3) |
| 2 | `sb_publication` | id from `canonical_media_source`; source, URL, title, published time, declared and seen counts, `listing_complete` (set only by VV), event link with basis |
| 2 | `sb_lead` | target, origin, untrusted flag, state |
| 2 | `sb_probe` | one VV-run walk: scope, window, counts, end reached, block signal, cursor, job id |
| 2 | `sb_capture` | item, publication, media URL, resolved URL, outcome, status, bytes, job, time, event or unplaced reason, legacy path |
| 2 | `sb_cell` | [event, source]: state, stop reason, evidence probe ids, claims kept apart. Family view is a roll-up |
| 2 | `sb_order` | judgement order with an expiring claim |

**By transaction (crate boundary):**

| Group | Tables | Owner |
|---|---|---|
| Annotate | 4 tag tables, `sb_note` | annotations |
| Registry | `sb_subject`, `sb_event` | sourcebook |
| Marks and links | `sb_item` | sourcebook |
| Capture | engine's 4 + `sb_item`, `sb_capture`, `sb_publication` | engine executes, sourcebook supplies its statements |
| Probe and coverage | `sb_probe`, `sb_publication`, `sb_lead`, `sb_cell`, `sb_order` | sourcebook |

Size: adopting 0007 stills (about 5,300 files) adds about 37,000 rows across engine and Sourcebook tables. Frames (176,372) would add about 1.2 million; that number is the gate for the later frame decision.

**Later:** name, link and place tables, tag alias and parent tables, note revisions, cell log, runs, campaigns, receipts table, platform table, perceptual hash, frame fields, views, full-text search.

</topic>

<topic id="recovery-path" summary="L7 recovery design, shared with runtime">

## Recovery path (L7)

**One mechanism: the Sourcebook journal.** An append-only JSON Lines file, daily segments. Every Sourcebook and annotation write appends one line: time, actor, operation id, and the full new content of each row. Lines about a picture also carry its `sha256` and file path, so they make sense without the database.

- **Order** (runtime owns the final word): journal line → file move → database commit. At start, the tail since the last checkpoint is compared with the database and missing rows are re-applied; ids are caller-made, so this is harmless to repeat. This also closes the "file moved, row never written" gap.
- **Place.** Never inside the picture store. Default: VoxVulgi's app data folder, plus a copy of each closed segment to a folder the operator names. The copy happens when a segment closes and at shutdown, not on a timer.
- **Rebuild tool.** A small program that needs neither the database nor the app: it reads the journal and produces a readable tree (`Subject/2024-11_Event/001.jpg` by hard link or copy) with a list file (source URL, tags, notes), and a file a fresh VoxVulgi can import. The same code serves "Make a readable copy".
- **Gate.** The restore drill passes before the first file gets an opaque name. The journal itself starts at Milestone 1, because notes, tags, favourites and calendar entries exist from then.
- **Same database, not a second store:** the capture transaction spans engine and Sourcebook rows.
- Withdrawn: nightly full export (a timed table scan). Out: hash chain (L9).

</topic>

<topic id="hard-link-adoption" summary="Is hard-link adoption the safe migration">

## Hard-link adoption

**Yes for ledger-named stills**, under these conditions:

1. Store root and job folder on the same NTFS volume, checked before the run. Otherwise stills are copied (about 5,300 files); frames wait.
2. Per file: hash through the old path, write the journal line, create the link `<store>/<3 hex>/<sha256>.<ext>`, then compare size and modified time with the values read before hashing.
3. Extension from the file's content, from a fixed table; uniqueness is on the hash, not the name.
4. No attribute changes (attributes are shared by both names and would change how the old tree behaves).
5. The old job is marked frozen and stays outside every VoxVulgi library root, so media cleanup never sees two paths.

What it gives: no bytes copied, old tree untouched, undo is removing the new names, adopted pictures have hash names from day one (this removes scope contradiction 14). Old paths are kept on `sb_capture.legacy_path`, which is also how several locations of one picture are recorded.

Residual risk: a tool that edits a file in place changes both names. Control: size and time check when a picture is served or handed off; a mismatch quarantines it.

</topic>

<topic id="vault-and-calendar" summary="Read-only vault import and what it really yields">

## Vault and calendar

- Read-only, on demand, when a file's size or time changed. Fold each entity to its highest `sequence`. Store vault ids in `ext_ids[]`, so repeats are harmless. VoxVulgi verifies and writes nothing there.
- Mapping: `group-roster.yaml` → subjects with names and membership intervals; planned and occurred records → `sb_event` with status, time, location and participants copied field for field.
- Artifacts and sources (about 3,000 each) are dated official posts, not events. They are not imported at Milestone 1; at Milestone 2 they can enter as publications when their subject is dug.
- **Expectation to state:** the vault adds 7 events in total. The calendar fills from the operator's quick-add and from the old job's 456-row registry. Recommend moving that one-file registry import into Milestone 1 (no files touched), so the calendar is not empty.

</topic>

<topic id="family-grid-check" summary="Eight-family grid against the old source log">

## Family grid check

All 705 rows of job 0007's source log, family field only: 580 distinct strings, 77 blank. A keyword pass gives fan account 181, aggregator 109, press 107, community 66, official 26, fansite 19, partner 6, operator 6, unmatched 108. The unmatched are forum and repost sites (community or aggregator) or paperwork rows that name no source.

- The eight families cover what occurs.
- The old strings mix route, platform, event and action: 301 name a platform, 135 match two families. Family cannot be read from them.
- Fansite against fan account is decided by the account's type in the roster, not by the string.

Consequences: the cell is stored per source and family is a roll-up (`sb_cell`). The 705 rows are not imported as cells; under L3 they are claims, attached as notes where event and source resolve.

</topic>

<topic id="critic-answers" summary="Answers to critic points in this area">

## Critic points

| Point | Answer |
|---|---|
| Red team 5, database loss | Accepted: journal, rebuild tool, drill as gate |
| Red team 6, scope 5, vault | Accepted: read-only |
| Red team 9, migration | Accepted: ledgers only, hard links, locations on capture rows |
| Red team 11, R7 weakened | Accepted: journal never in the store; one operator question |
| Extension from content; pinned database version | Accepted; 4.0.1 (`TECHNICAL_DESIGN.md:33`) |
| Scope: caller-made ids | Accepted for every row |
| Scope contradictions 11, 12, 13, 15, 16 | Vault ladder; 11 tables, prefix `sb_`; T1 and tags decided; frames out; thumbnails stay in the existing cache |
| Advocate: rest of this post, everything from this source | From capture rows for new pictures; for existing ones from provenance and lineage |
| Advocate: "not her" apart from hide | `hidden` reason plus subject link state |
| Rejected: schemafull tables and typed record links now | Unproven on this build; the house pattern is proven |

</topic>

<topic id="operator-questions" summary="Questions only the operator can answer">

## For the operator

1. Why should file names be meaningless: so someone browsing the disk cannot tell, or just neutral and tidy? Default: neutral and tidy.
2. On which disk should the picture store live? Default: the same disk as the old jobs (D:), so adoption copies nothing.
3. Where should the safety copy of VoxVulgi's knowledge go? Default: a folder you name on another disk.

</topic>
