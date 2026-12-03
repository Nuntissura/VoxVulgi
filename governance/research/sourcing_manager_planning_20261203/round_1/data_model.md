---
file_id: sourcing-manager-planning-20261203-round-1-data-model
file_kind: research_report
updated_at: 2026-12-03
role: data-model and provenance architect
round: 1
---

<topic id="recommendations" summary="Ten decisions, each with why, reuse, risk and proof">

## Recommendations

| # | What | Why | Reuses | Risk → mitigation | Proof |
|---|---|---|---|---|---|
| 1 | One typed record model (list below) in new schemafull tables | The old rules reasoned about things that had no record (branch, container, lead, query, receipt) | VV job, bridge, `canonical_media_source`, `ImageAcquisition` seam | Scope creep → 19 tables, no more | Negative tests: each forbidden write fails |
| 2 | A file enters only through `capture`, which needs a container (which needs a source) and an event or a named "unplaced" reason | 92 of 8,626 old rows had an event link | Schemafull non-optional fields | Agents dump everything into "unplaced" → visible counter, campaign cannot close above a threshold | Write without container is rejected by the database |
| 3 | File name = `sha256.ext`, in 4,096 pre-made folders (first 3 hex characters) | Reveals nothing, never needs renaming, self-verifying, dedupes across jobs | `sha2`, `media_file_digest_cache`, `root_rebind` | Database is the only key to meaning → nightly mapping export | Restore drill from export on a copy |
| 4 | Browsing happens in VV; folders for people or Facial are generated "views" (hard links, same opaque names, plus a manifest) | Facial keys notes by path; with name = hash the join survives any move | Facial `review_init`, `media_meta_list` | Hard links over SMB unproven → copy or manifest-only fallback | Link 1,000 files on the real NAS |
| 5 | One coverage vocabulary: state (6) + stop reason + counts; "exhausted" is computed from sweep evidence | Three clashing vocabularies; 579 free source strings | — | Rule too strict → rule is data, per family | Roll-up query over imported job 0007 |
| 6 | New tag tables; subjects, events and sources are not tags | Existing tables are legacy-shaped, library-only, unwritten | Two existing tag readers get re-pointed | Old tables may hold rows → count first, copy | Count + reader regression test |
| 7 | Notes as rows with append-only revisions, attachable to any record | R10; Facial notes are path-keyed and per workspace | FULLTEXT index | CJK search → n-gram analyzer | Search Hangul substring |
| 8 | Dates stored as EDTF text plus two indexed bounds; age at capture stored as min/max per asset-subject link | Uncertain dates are the norm; filters must be index ranges | — | Wrong date basis → basis recorded, recompute job | Property test on bounds |
| 9 | VV is the master event store; vault and job registries imported once; vault files regenerated from VV | Only VV can join events to captures and coverage | Facial Timeline keeps reading the same files | Two writers → vault becomes output only | Round-trip one subject |
| 10 | Feature-owned, additive `ensure_schema()` after the database-ready gate; base 74-table list untouched | Runtime has no numbered migrations; base list is contract-checked | VV's `DEFINE TABLE IF NOT EXISTS` pattern | Index build on a big table → `CONCURRENTLY`, backfill as resumable job | Packaged headless start, old and new profile |

</topic>

<topic id="entity-list" summary="Record types with key fields">

## Entity list

Working prefix `sm_` (final prefix follows the chosen name; a prefix is required because `tag` already exists). Every row carries `created_rc` and `rc` (receipt ids). Nothing is hard-deleted.

| Record | Id | Key fields |
|---|---|---|
| subject | ULID | kind {person, group, brand, studio, organisation, other}; display_name; sort_name; disambiguation; begin/end (birth/death or founded/dissolved, EDTF + bounds); country; ext_ids {facial_person, musicbrainz, stash}; merged_into |
| subject_name | ULID | subject; name; script (ISO 15924); locale; kind {primary, stage, legal, romanised, nickname, handle, hashtag, search_hint, misspelling}; primary_for_locale; from/to; name_fold |
| subject_link (edge) | [in, role, out, from] | role {member_of, sub_unit_of, signed_to, ambassador_for, part_of, confusable_with}; from/to (EDTF); ended |
| place | ULID | names[]; city; country; tz |
| event | ULID | names[] (script, locale); kind (closed list); schedule {announced, rescheduled, postponed, cancelled, happened, unknown}; confidence {confirmed, probable, unconfirmed}; origin {official, reported, inferred_from_media, undisclosed}; when_edtf; start_lo/start_hi/end_hi; precision; tz; previous_start; place; parent_event; evidence_urls[]; ext_ids[] |
| event_subject (edge) | [event, subject] | role {main, guest, host, attendee, organiser}; presence {confirmed, probable, unverified}; start_lo copy |
| platform | slug | family (closed: official, press, fansite, social, video, community, archive_mirror, search, commerce, operator_drop); host rules |
| source | ULID | platform; kind {account, site, channel, board, feed}; handle; native_id; url; account_type; status {active, inactive, gone, blocked, unverified}; parent; unique (platform, native_id) |
| container | [service, media_id] from `canonical_media_source` | kind {post, gallery, article, video, thread, story, album, page, playlist}; source (required); canonical_url; aliases[]; title; published (EDTF + bounds); declared_items; items_seen; enumeration {unseen, listed, sampled, complete}; parent; platform_tags[] (raw) |
| container_event (edge) | [container, event] | basis {caption, date_match, official_link, operator, legacy_label}; state {suggested, confirmed, rejected} |
| lead | ULID | kind {url, account, container, query, hint}; target; target_fold (unique); origin; found_in; subject; event; state {new, queued, claimed, followed, converted, rejected, dead}; resolves_to |
| sweep | ULID | kind {account_window, container_items, search_query, site_listing}; scope (source, container or engine); window; query text + shape + language; items_seen; items_new; complete; cursor_end; run |
| capture | ULID | container (required); media_url; resolved_url; method {direct, api, page_extract, frame_grab, operator_drop, legacy_import}; event or unplaced_reason (one required); outcome {stored, duplicate, failed, blocked, truncated, refused}; http_status; bytes; asset; video ref + t_ms (frames); run; at |
| asset | sha256 | media_kind {image, frame, video}; ext; bytes; width; height; phash (optional); store; file_state {present, unreachable, missing, quarantined, removed}; integrity; date (EDTF, lo, hi, basis); first_capture; primary_event; subjects[]; effective_tags[]; review {state, origin, at}; superseded_by |
| asset_subject (edge) | [asset, subject] | basis {source_dedicated, caption, event_roster, identity_gate, operator}; state {suggested, confirmed, rejected}; age_min; age_max; date_lo copy |
| coverage | [event, family, source or NONE] | state; stop_reason; found; captured; new; evidence[] (sweep ids); next_action; legacy_claim |
| coverage_log | ULID | cell; from; to; reason; receipt (append-only) |
| tag / tag_alias / tag_parent / tagging | see tags | |
| note / note_rev | ULID | target (any record); body; author; origin; pinned; state — revisions append-only |
| campaign / run | ULID | campaign: subjects, window, targets, state. run: campaign, actor, primitive, params_hash, VV job id, counters, exit_reason |
| receipt | sha256(actor, operation) | actor_id; operation_id; command; request_hash; status; affected counts; run; error |
| store | slug | root alias (machine-configurable); fan-out scheme id; kind {primary, view} |

</topic>

<topic id="relation-diagram" summary="ASCII relation diagram">

## Relations

```text
campaign --< run --< receipt            (receipt id stamped on every written row)

subject --< subject_name
subject --< subject_link >-- subject    (member_of, from/to)
subject --< event_subject >-- event --> place
                               |  \-- parent_event
                               +--< coverage[event, family, source?] --< coverage_log
                               |          ^ evidence
                               |        sweep --> source | container | engine
                               +--< container_event >--+
platform <-- source --< container <--------------------+
                          |   \--< lead (found_in)
                          +--< capture --> asset(sha256) --> store
                                 (event | unplaced_reason)  |
                                 (video + t_ms for frames)  +--< asset_subject >-- subject
                                                            +--< tagging >-- tag --< tag_alias, tag_parent
                                                            +--< note --< note_rev
```

</topic>

<topic id="coverage-vocabulary" summary="One vocabulary for exhausted">

## One vocabulary for "how far did we dig"

The old words mixed three questions. Split them:

- **state** (how far): `untouched`, `in_progress`, `partial`, `exhausted`, `blocked`, `not_applicable`.
- **stop_reason** (why it ended; required for the last three): `enumerated_all`, `duplicate_saturated`, `nothing_found`, `wrong_or_noisy`, `http_block`, `login_required`, `rate_limited`, `source_gone`, `predates_source`, `operator_closed`.
- **counts** (what came out): derived from sweeps and captures, never typed.

`exhausted` cannot be typed by an agent. The store sets it when the cell's evidence holds complete sweeps of the kinds its family requires, newer than the last roster change. The requirement table is data. An event's status is the roll-up of its cells.

Mapping: `unstarted/not_started` → untouched; `active/running` → in_progress; `yielded/useful` → partial; `dry` → exhausted + nothing_found; `complete` → exhausted + enumerated_all; `duplicate_saturated`, `wrong_or_noisy` → exhausted + that reason; `rejected_path` → not_applicable. Imported "exhausted" claims become `partial` with `legacy_claim` kept, because the evidence shows they were premature.

</topic>

<topic id="provenance" summary="How an asset is tied to everything">

## Provenance

Modelled on W3C PROV: asset = entity, capture = activity, run/actor = agent, frame = derived-from.

- Chain: asset ← capture → container → source → platform. `capture.container` and `container.source` are non-optional typed fields, so the chain cannot be skipped at the database.
- Event: set on the container (`container_event`) and inherited; a capture may override (a gallery spanning two events, a video segment). A capture with no event must carry `unplaced_reason` {not_event_bound, undated, pending_pin, legacy_unlinked}. VV shows the unplaced count.
- One asset, many captures: the same bytes found in five places give five capture rows and one file. This replaces "seen URL" files and gives cross-job dedupe for free.
- Frames: `capture.method = frame_grab`, with the video container, `t_ms` and extraction parameters. Only frames that survive the cull become assets.
- Original URL, resolved original URL, HTTP status, byte count, time and run sit on the capture.
- Subject: `asset_subject` with basis and state. A suggestion from a tool is not operator truth.

</topic>

<topic id="opaque-naming" summary="R7 naming and foldering">

## Opaque naming (R7)

- **Name**: `<64 hex sha256>.<ext>`, extension from the sniffed content. **Folder**: first 3 hex characters, 4,096 folders created once. 2.4 M files → about 590 per folder; 20 M → about 4,900. Thumbnails in a parallel tree, same key.
- **Why 3 characters**: Hydrus defaults to 256 folders, is trialling 4,096 from v660, and warns that changing the split later moves every file at 50–250 files per second over SMB. A QNAP test suggests at most 100,000 files per folder over SMB; a Synology user reports minutes for 20,000 in Finder. 256 folders would hold 9,400 each today and 78,000 at 20 M; a two-level split means 65,536 folders.
- **Rename/move**: files are never renamed. Moving the store changes one root alias. The fan-out scheme id is stored on the store row.
- **Browsing**: VV gallery, driven by the database. **Views**: a generated folder of hard links for a saved filter, at most 20,000 files (Facial's dedupe cap), names still `sha256.ext`, plus `manifest.jsonl` (sha256, subject, event, date, age bounds, source, URL). Readable folder names only on an explicit operator export.
- **Facial fix**: because the name is the hash, Facial's path-keyed notes and tags made in a view can be read back by file name. No re-key needed.
- **Existing jobs**: adopt in place first (register each file at its current path after one resumable hashing pass), move later as same-volume renames. Import Facial metadata before any move.
- **Checks**: hash at ingest only; later scrubs use the size+mtime cache. A NAS timeout sets `unreachable`, never `missing`.

</topic>

<topic id="tags" summary="Tag system R9">

## Tags (R9)

Replace, do not reuse. The four existing tables stay in place (they are in the pinned base list), their two readers are re-pointed, and any rows are copied after a count.

- `tag`: namespace + name, unique; display names per locale; `merged_into`. Namespaces are a short closed list: none, `outfit`, `setting`, `shot`, `content`, `quality`, `era`, `label`, `meta`.
- `tag_alias`: many spellings (any script) → one tag (Hydrus siblings, Danbooru aliases, Stash aliases).
- `tag_parent`: child implies parent, many-to-many, no loops, shallow by rule (Hydrus and Danbooru both warn against over-building).
- `tagging`: [target, tag, origin]; target is any taggable record (asset, VV library item, container, event, source, subject); origin {operator, agent, platform_import, facial_import, rule}; state {applied, suggested, rejected}; actor; receipt. Origins stay separate like Hydrus tag services: an import never overwrites an operator tag, and an operator rejection blocks re-import.
- Stored tags are kept as written; alias and parent effects are computed into `effective_tags[]` on the target (Hydrus: nothing is lost, parents are virtual). Definition changes trigger a bounded rebuild job.
- Subjects, events and sources are entities. Search chips (`subject:`, `event:`, `source:`, `tag:`, `note:`, `age:`, `date:`) resolve to the right table.
- Platform hashtags are stored raw on the container and become tags only through alias rules.
- Bulk: apply/remove on a selection or saved filter, rename, merge, add parent, "apply to everything in this publication/event"; each is one receipt and can be undone.

</topic>

<topic id="notes-dates-age" summary="Notes, dates and age at capture">

## Notes, dates, age

- **Notes**: many per target; `note_rev` keeps every edit; soft delete; FULLTEXT index with an n-gram filter so Hangul, Kana and Hanzi substrings match without choosing a language. Facial notes import by sha256 with origin `facial_import`.
- **Dates**: EDTF Level 1 subset (`2024`, `2024-05`, `2024-05-11`, `2024-05?`, `2024-05-1X`, `2023/2024`) as the stored truth, plus `lo`, `hi` and `precision` for indexes. Asset date ladder: embedded capture date → publication date → event date → capture time as upper bound only; the basis is stored.
- **Age at capture**: `age_min = years(date_lo − birth_hi)`, `age_max = years(date_hi − birth_lo)`, stored on `asset_subject` and recomputed when either date changes. Filters offer "certainly in range" (default) and "possibly in range"; unknown-date assets are excluded from age-bounded hand-offs by default and counted.

</topic>

<topic id="surrealdb-fit" summary="Record ids, links, indexes, upgrade path">

## SurrealDB fit

VV pins SurrealDB 4.0.1 (`governance/spec/TECHNICAL_DESIGN.md:33`); the client is blocking HTTP, one statement string per request, writes never retried.

- **Ids**: deterministic wherever a natural key exists (asset = sha256; container, coverage, edges and tagging = array ids), so a resent write is harmless. ULID elsewhere. Array ids give index-free range scans, e.g. all cells of one event.
- **Links versus edges**: plain typed record fields plus ordinary indexes for required many-to-one links; relation tables only for many-to-many with data on the link. No graph-traversal dependence.
- **Schemafull** with enum `ASSERT`s for all new tables; the legacy 74 stay schemaless.
- **Indexes**: asset (date_lo), (media_kind, date_lo), (primary_event, date_lo), (subjects.*, date_lo), (effective_tags.*, date_lo), (file_state); asset_subject (out, date_lo), (out, age_min); event (start_lo), (schedule, start_lo); event_subject (out, start_lo); capture (container), (asset), (run); container (source, published_lo); coverage (state), (family, state); lead (state), unique (target_fold); source unique (platform, native_id); subject_name (name_fold) + FULLTEXT; tagging (target), (tag); note (target) + FULLTEXT; receipt (actor_id, started). Paging is keyset on (date_lo, id); totals use COUNT indexes for the few fixed facets.
- **Writes**: file work first, then one batched transaction (bounded rows and bytes per request); conflict retry is safe because ids are deterministic.
- **Upgrade path**: one idempotent `ensure_schema()` owned by the feature crate, run after the database-ready gate and before any feature reader; a manifest row records applied step ids; steps are additive only; index builds use `CONCURRENTLY`; backfills are resumable jobs with checkpoints, never startup work.

</topic>

<topic id="event-master-and-import" summary="Master event store and import mapping">

## Master event store and import

**Master: VV.** Import order: the Obsidian vault first (curated), then each job registry with match-or-create (same subject, overlapping date, similar name or venue → merge candidate; never silent merge). Every event keeps `ext_ids[]`, so re-import is idempotent. Afterwards VV regenerates the vault's four JSONL files, so Facial's Timeline tab keeps working unchanged. The weekly timeline skill must write to VV or its output must enter as proposals.

| Old record | Becomes |
|---|---|
| `media_items` (8,626) | asset (by sha256; 29 repeated hashes collapse) + capture `legacy_import` (direct_url, status URL) + container + source; `event_id` (92) → confirmed link; `event_date`/`event_label` → suggested link by date+label match; rest → unplaced `legacy_unlinked` |
| `media_events` (13,256) | Replayed to a final review fact per asset, reconciled against the file's real folder (folder wins); reject reasons → notes; wrong-identity → `asset_subject` rejected. Raw file archived, hash in the receipt |
| YouTube ledger (176,372), sub-1080 ledger (755) | frame assets with video container and `t_ms` (from frame number at 4 fps where recoverable); sub-1080 rows are ordinary assets |
| `event_registry` (456) and three other timelines | event + names by script + place; `label_source` authority/caption/none → confirmed-official / probable-reported / unconfirmed-inferred; `fansites[]` → sources; `coverage_status` → cells |
| `source_expansion_matrix` (705) | `coverage_log` rows with the raw JSON kept; 579 family strings mapped once through a reviewed lookup table |
| fansite registry, negative set | source rows + `subject_link confusable_with` |

Import is a dry run first, with a report: rows, files matched, files missing, hash mismatches, unlinked count.

</topic>

<topic id="names" summary="Five candidate names and nouns (R15)">

## Names (R15)

Feature: **Chronicle** (recommended: says calendar-first, fits a person, a house or a studio), **Almanac**, **Dossier**, **Fieldbook**, **Tracebook**.

| Internal | Operator-facing (recommended, alternates) |
|---|---|
| subject | Subject (Profile, Name) |
| event | Event (Appearance, Occasion) |
| source | Source (Outlet, Channel) |
| container | Publication (Post, Page) |
| lead | Lead (Tip, Trail) |
| capture | Capture (Grab, Pull) |
| asset | Item (Piece, Media) |
| coverage cell | Coverage (Dig status) |
| campaign | Assignment (Dig, Project) |
| receipt | Receipt (Record) |

</topic>

<topic id="gaps-wins-failures" summary="Gaps, quality-of-life wins, failure scenarios">

## Gaps in the operator's ideas

- Calendar-first misses media with no event (selfies, lookbooks, undated archives) and events only visible in the media: the old job recovered 277 events from photo-date clusters. The calendar must work both ways.
- Opaque names make the database the only key. A nightly mapping export and a tested restore are part of the feature.
- One picture can show several subjects and come from several sources; folders cannot express that.
- R7 conflicts with VV's video file names, which carry channel and title.
- Capture date is not the picture's date; age filters need the basis.

## Quality-of-life wins

"Why do I have this?" panel (every capture, publication, source, event for one item); calendar coloured by coverage; unplaced counter; merge with undo for subjects, events, sources; saved filters as reproducible hand-off definitions; date and age chips.

## Failure scenarios

| Scenario | Mitigation |
|---|---|
| Database lost | Mapping export beside (not inside) the store; files remain verifiable by name |
| Truncated download stored | Decode-completeness check before placement; later full copy links via `superseded_by` |
| Wrong event pinned | Link carries basis and state; re-pin per publication in one receipt |
| Wrong subject merge | Merge is a pointer with undo |
| NAS offline | `unreachable` state; no mass "missing" |
| Frame flood | Only culled frames become assets; gallery hides frames by default |
| Hard links refused | Copy view or manifest-only hand-off |

</topic>

<topic id="questions" summary="Resolved technical questions and operator questions">

## Resolved inside the team

Content-addressed sha256 names with 3-character fan-out; new tag tables; entities are not tags; typed links plus edges only for many-to-many; audit through a receipts table and per-domain logs, not change feeds (retention-bound); no XMP/IPTC sidecars for now (they would put the link back beside the file).

## For the operator

1. Should video files also get meaningless names, or only pictures and frames? Default: pictures and frames now.
2. Do you edit the Obsidian timeline by hand? Default: no; VV becomes the one place and rewrites those files.
3. When you ask for an export, may folder names show the name and event? Default: yes, only for exports you request.
4. If a picture's date is unknown, leave it out of age-filtered hand-offs? Default: yes, and show how many.
5. In group pictures, should the age filter consider everyone identified? Default: yes.
6. Which name? Default: Chronicle.

</topic>

<topic id="sources-and-unverified" summary="Sources read, options rejected, unverified items">

## Sources

Hydrus: hydrusnetwork.github.io/hydrus/advanced_siblings.html, advanced_parents.html, getting_started_tags.html, database_migration.html. Danbooru: danbooru.donmai.us/wiki_pages/help:tag_implications. Stash: raw.githubusercontent.com/stashapp/stash/develop/graphql/schema/types/{performer,tag,scene,file}.graphql; docs.stashapp.cc/in-app-manual/configuration/. MusicBrainz: musicbrainz.org/doc/Artist, /doc/Event, /doc/Aliases, /doc/Relationships, /relationships/artist-event. schema.org/Event, schema.org/EventStatusType. W3C: w3.org/TR/prov-primer/. EDTF: loc.gov/standards/datetime/. Git: git-scm.com/book/en/v2/Git-Internals-Git-Objects. SMB folder sizes: community.qnap.com/t/topic/886, truenas.com/docs/references/performance/smbfiletimes, discussions.apple.com/thread/8026898. SurrealDB: surrealdb.com/docs/surrealql/datamodel/{records,ids,references}, /statements/relate, /statements/define/{indexes,table,analyzer}.

## Rejected

ULID or UUID file names (not self-verifying, no free dedupe); readable per-subject folders (breaks R7 and every rename); 256 folders (git's layout); 2+2 fan-out; Stash-style path identity with fingerprint re-match (needs readable paths); Danbooru-style entity tags; rewriting stored tags on alias; Obsidian as master (no joins, no transactions); EDTF Level 2; graph-only modelling.

## UNVERIFIED

Hard links over SMB on the operator's NAS. Query-planner behaviour at 3 M rows on 4.0.1 (prove with a seeded headless profile and `EXPLAIN`). Cross-field `ASSERT` behaviour and the `segment` tokenizer in the pinned build. Which SurrealDB version introduced `REFERENCE` (not used). Row count and field shape of VV's four tag tables. The vault's JSONL field shapes. Frame-time fields in the old YouTube ledger. Danbooru's meta category and whether Hydrus appends extensions (pages read did not state them). No official Synology per-folder figure was found.

</topic>
