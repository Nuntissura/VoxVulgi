---
file_id: sourcing-manager-planning-20261203-round-3-data-model
file_kind: research_report
updated_at: 2026-12-03
role: data-model and provenance architect
round: 3
---

<topic id="decisions" summary="Final decisions for the data-model area">

## Decisions

1. **Existing subscriptions are sources (M1).** One `sb_source` row points at one existing subscription. Its items are read live from the engine's own tables; nothing is copied. `sb_source` moves to Milestone 1.
2. **One capture sequence (M6):** bytes → hash → known-hash check → journal line → staging write and rename to the hash name → engine transaction → Sourcebook side rows. Two database steps, repairable from the journal line. Three engine files need hooks.
3. **Agent answers get one home: `sb_opinion`** (new, twelfth table). Suggested tags live there, so they cannot reach search (M7). The `smart_tag` pair stays unused.
4. **Albums are tags of kind `album`.** No table.
5. **The journal is keyed by content hash, path or canonical source id, never by item id alone**, carries a per-record version, and covers every Sourcebook fact including removals made on the old page (M9). Restore into the app is a defined job.
6. **Second capture of the same bytes:** one more `sb_capture` row; no file, no item, no engine write.
7. **Adoption uses the existing local-import function** on the hash-named hard link. No engine edit unless spike D3 fails.
8. **Jobs 0004 to 0006 need two ledger adapters** (CSV manifest; item log). All rows carry a content hash; none carries an event.

</topic>

<topic id="m1-records" summary="Subscriptions as sources, placement by upload date, videos in a book">

## M1: existing archivers as sources

**Read in source** (`empty_sqlite_v68.json`). `provider_subscription_item` holds, per subscription, `media_id`, `published_at_ms` and `library_item_id`, indexed by (service, subscription_id), updated when a provider job finishes (`surreal_trial_work_store.rs:547`). YouTube also has `media_source_membership` and `media_provider_metadata.published_at_ms`. Subscription rows carry success time, last error, hold reason, cursor, per-refresh cap and discovery counts.

**Records.**

- `sb_source` gains `via` (`subscription`, `crawler`, `out_of_reach`), `subscription {service, id, source_url}` (one source per subscription), `subjects[]`, `state` (`listed`, `proposed`).
- `sb_item` (keyed by library item id; videos are items like pictures) gets, for each member item not yet present: subjects from the source, `date` = upload time with basis `upload`, and `event` only when exactly one event of that subject covers that day in the event's time zone; then `event_basis: by_date`, `event_state: unconfirmed`. Otherwise the item sits on its day with no event.
- `sb_walk` (Milestone 2): one row per finished refresh, id [source, success time], `via: subscription`, with the subscription's counters copied. Acquisition decides which end state each provider's refresh proves.

**When.** On linking, and when the clock (M3) sees the subscription's success time change. Chunks of 200.

**Unlink** removes only unconfirmed placements made by that source.

**Packet:** with Subjects (Milestone 1). **Proof:** fixture subscription with 12 members in an isolated profile; link gives 12 `sb_item` rows marked by-date; one more member after a refresh gives exactly one more; relink adds nothing; unlink leaves confirmed rows.

</topic>

<topic id="m6-capture" summary="The agreed capture sequence and the engine hooks it needs">

## M6: the capture sequence

Read in source: bytes are hashed in memory before any write (`image_batch.rs:1730-1735`); `before_write` runs just before the file write (`:1790-1791`); the write creates the final file directly, with no temporary file and no flush (`:1878-1900`); the finishing transaction requires the file inside the job's folder (`surreal_trial_images.rs:687`) and ignores the page link (`:683`).

| Step | What | Crash here leaves | Repair |
|---|---|---|---|
| 0 | Engine claims the URL (today) | claim | job retry |
| 1 | Bytes in memory, hash | nothing | — |
| 2 | Hash already in `sb_item`? Then: journal line, `sb_capture` row, release the URL claim, stop | — | — |
| 3 | Journal line: hash, size, extension, target path, page link, picture link, source, event or reason, job, save id | line | retry adopts or re-fetches |
| 4 | Write `.staging/<hash>.part`, flush, rename to `<3 hex>/<hash>.<ext>`; an existing file is re-hashed and adopted | file + line | job retry reaches step 5 |
| 5 | Engine transaction, unchanged: item, provenance, lineage, URL bound | item, no side rows | start-up tail check writes step 6 from the line, finding the item by path |
| 6 | Sourcebook transaction: `sb_item`, `sb_capture`, publication counters | complete | — |

This keeps architecture's rule (no transaction with two owners) and runtime's crash table (the journal line is the intent). A stored file whose job never retried is counted as "stored, not registered".

**Hooks, by file** (architecture owns the final list):

- `image_batch.rs`: hash-store naming and extension from content at `:1764-1788`; pass the hash to `before_write` and accept a "known, skip" answer at `:1790`; staging, flush and rename in `write_selected_image` (`:1878`). Without the last one, a crash mid-write leaves a short file under a hash name that every retry refuses.
- `surreal_trial_images.rs`: the folder check at `:687` must accept the store root; the per-job manifest and summary files (`:362`, `:377`) must not be written into the store.
- `surreal_trial_workers.rs:641-650`: output root for Sourcebook jobs.

"Milestone 2 edits only the crawler file" is withdrawn: three engine files.

</topic>

<topic id="m7-tags-opinions-albums" summary="Suggested tags out of search, a home for agent answers, albums">

## M7, agent answers, albums

- **`sb_opinion`**: one row per agent answer. Fields: task, seat, kind (`place`, `tag`, `subject`, `check_source`, `remark`), target, value, state (`open`, `accepted`, `rejected`, `superseded`), time, decided by. Accepting applies it to the real record; rejecting is remembered here and blocks the same suggestion again. Bulk accept or reject by seat or task is one filter.
- **Homes:** proposed source → `sb_source` in state `proposed` plus an opinion; link or direct picture link → `sb_link`; placement, tag, "mixed or wrong", remark, "nothing there" → `sb_opinion`. Agents never write `sb_item`, which removes the hide-against-placement race.
- **M7.** `tag` and `library_item_tag` hold applied operator tags only. Added fields: `tag.kind`, `name_fold`, `aliases[]`; link `actor`, `at_ms`. No state field, so today's readers stay correct unchanged.
- **Index:** `library_item_tag (tag_id, item_id)`, built in the background, as `surreal_desktop_auto_retry.rs:42-43` already does for `job`.
- **Albums:** a tag with `kind: album`. Membership, search, delete-with-item and the journal come free. Order is by date; a `position` field on the link is the later step.
- **"Mentioned, not listed" (M8):** `sb_link` rows of kind `mention` with a count, measured by VoxVulgi. No table.

</topic>

<topic id="m9-journal" summary="Journal contents, concurrency fields, restore">

## M9: journal and restore

**Covered:** subjects; events; sources and subscription links (service plus profile link, not the subscription id); publications; per picture or video: subjects, event with basis and state, date, hidden; captures (links, job, time); tag definitions, tag links, albums; notes; favourites (a line per toggle from the new page plus one snapshot of today's list when the journal starts); opinions and their decisions; removals.

**Not covered, said plainly:** the library rows themselves, subscription settings, jobs. Part 1 should say "Sourcebook facts".

**Line format.** Keys: content hash and path for stored pictures; `service` + `media_id` for archiver items; caller-made ids for the rest. Field-level changes only. Each line carries `rev` (the record's new version) and `after` (the save it follows). A save writes with "only if the version is still what I read"; a loser appends a void line and retries. Valid history of a record is one chain; a lost race is a dead branch. Lock handling is runtime's.

**Removals.** A picture deleted on the old page is caught by a bounded daily check of `file_status` for Sourcebook's own items (and at shutdown) and journaled as `removed`, so a restore does not bring it back and a dig does not fetch it again.

**Failure rule.** Primary append fails: the save fails and says so. Second copy fails: the save stands and a Waiting line says the safety copy is behind.

**Start-up** re-checks only `capture` and plain `save` lines after the last checkpoint. `adopt` lines are never replayed.

**Restore into the app** (its own packet, operator-started): fold the journal; for each stored picture, check the file exists and its hash matches; register it through the adoption path; map old to new item ids by hash or canonical id; write subjects, events, sources, side rows, tags, notes, favourites, removals; re-link subscriptions by profile link. Repeatable.

</topic>

<topic id="adoption-and-ledgers" summary="Adoption write path and ledger shapes of jobs 0004 to 0006">

## Adoption path and old ledgers

**Engine function.** `desktop_import_local_file` (`surreal_desktop_localization.rs:363-480`) registers a file in place ("the file is only ever read", `:397-398`), creates the library item and thumbnail, and writes one finished `import_local` job row. Adoption per file: hash → journal `adopt` line → hard link → call it on the link → `sb_item` + `sb_capture` (legacy path, old links as claims).

- It does not look for an existing item when called this way, so adoption must check `sb_item` by hash first.
- Cost: one job row and two child processes per file; about 5,300 rows for job 0007.
- How library roots apply to such items: NOT_INSPECTED; spike D3 records it.
- Listed folders are three: accepted, operator rejects, sub-1080. The 92 event ids point at the 43-row event index, so that file is imported as candidates too.

**Ledger shapes, read as header plus one or two rows:**

| Job | File | Fields that matter | Missing |
|---|---|---|---|
| 0004 | `presentation_manifest.csv` (6.5 MB) | local_file, source_title, source_url, final size, sha256, a_hash, source_family, source_query | event, account, page link (the album link sits inside `source_query`) |
| 0004 | `presentation_duplicates.json` (9 MB) | source_url, reason, source_family | — (rejects and errors; not imported) |
| 0005 | `presentation_manifest.csv` (5.1 MB) | same, but `source_tags` replaces the last two | same |
| 0006 | `logs/…media_items.jsonl` (120 MB) | canonical and original file name, current_lane, current_path, sha256, phash, size, review fields, `source{family, source_url, page_url, discovered_at}` | event, account |
| 0006 | `logs/…screen_grabs_items.jsonl` (35 MB) | sha256, `source{video_path, time_seconds, fps}` | exact per-frame second is present, unlike 0007 |

Consequences: two adapters; hashes are verified, not trusted; in 0004 and 0005 presence in the folder decides what is accepted; dates come only from titles and old file names, stored as claims; every picture lands with no event.

</topic>

<topic id="final-tables" summary="Final table list">

## Final table list (12 new, 2 reused)

| Milestone | Table | Purpose |
|---|---|---|
| 1 | `sb_note` | notes on a picture, video, subject, event, source |
| 1 | `sb_subject` | who; names, memberships, birth or founding date |
| 1 | `sb_item` | side record of a library item: hash, subjects, event, date, hidden, removed |
| 1 | `sb_event` | calendar entry; keeps the raw imported row |
| 1 | `sb_source` | account, site or subscription; listed or proposed |
| 2 | `sb_publication` | one post, gallery, article or video |
| 2 | `sb_link` | links to check, direct picture links, mentions |
| 2 | `sb_walk` | one measured walk or finished refresh |
| 2 | `sb_capture` | one find of one picture |
| 2 | `sb_cell` | event at source: state and evidence |
| 2 | `sb_task` | judgement task with an expiring claim |
| 2 | `sb_opinion` | every agent answer and its decision |
| reused | `tag`, `library_item_tag` | applied tags and albums |

Every `sb_` record carries `rev`. Ids are caller-made.

</topic>

<topic id="critic-answers" summary="Round 2 critic points for this area">

## Critic points

| Point | Answer |
|---|---|
| Red team 6, capture path | Settled above; hash names for new pictures hold |
| Red team 7, journal | Accepted in full: scope wording, keys, versions, removals, re-hash on adopt, failure rule, no adoption replay, restore packet |
| Red team 3, source list completeness | `mention` links, measured |
| Scope: tags and suggestions match search | Suggestions moved to `sb_opinion`; index added |
| Scope 8, 92 event ids | Event index imported too |
| Scope 9, duplicate against error | Explicit hash read at step 2; a failed side write is re-read by hash |
| Scope: packet 4 drops roster fields | Raw row kept on the event |
| Advocate: albums, add to book, subscription link | Decided above |

</topic>

<topic id="appendix-text" summary="Final appendix text, at most 400 words">

## Appendix C text

- A sourced picture or video is an ordinary library item. Sourcebook adds side records; it never changes the engine's own rows.
- Twelve new tables (prefix `sb_`), five in Milestone 1, seven in Milestone 2; two existing tag tables reused. Schemaless with a few typed fields, caller-made ids, a version number on every record.
- Existing YouTube, Instagram and TikTok subscriptions become sources by one link row. Their items are read from the archiver's own records and placed on the calendar by upload date, marked "by date, not confirmed".
- New pictures are stored as `<content hash>.<type>` in 4,096 folders. The same picture found again adds a record of the find, never a second file.
- Capture order: hash, journal line, staging file renamed to the hash name, the engine's own save, then Sourcebook's rows. Every crash point repairs from the journal line or a normal retry. Three engine files need small hooks.
- Tags: applied tags and albums live in the existing tag tables with one new index. Anything an agent suggests (tag, placement, source, verdict, remark) lives in `sb_opinion` until the operator accepts it, so it never shows in search or filters.
- The safety copy is an append-only journal of Sourcebook facts: subjects, events, sources, which picture belongs to whom and to which event, tags, albums, notes, favourites, hidden, removed. It is keyed by content hash or canonical source id, so it survives a rebuilt library. It does not hold the library itself or subscription settings.
- Restore is an operator-started job that rebuilds the book in a fresh VoxVulgi from the journal and the stored files; it can be run twice without harm.
- Old jobs: adoption registers each accepted still through the existing local-import function on a hard link named by its hash. Jobs 0004 and 0005 use a CSV manifest, job 0006 an item log like job 0007; all carry content hashes, none carries events, and their dates come only from titles.
- Dates use the timeline vault's shape plus two bounds; age at a date is computed when filtering.
- Not inspected: live tag-table counts, how library roots apply to adopted items, the YouTube membership path in code. Each has a spike.

</topic>

<topic id="spikes" summary="Spikes owned by data model, with pass values">

## Spikes (packet 0, profile copy or isolated profile, throwaway worktree)

| # | Measured | Passes when | If it fails |
|---|---|---|---|
| D1 | Row counts and id type of the four tag tables; build of the new index; "items with tag X" at 100,000 links | Counts read; index ready in under 60 s; first 200 rows in under 150 ms | Tag links move to an `sb_` table |
| D2 | Members of one Instagram, one TikTok, one YouTube subscription with item id and upload time | 95% or more of items resolved with an upload time; under 300 ms per 1,000 members | Place by download date, marked as such; YouTube waits |
| D3 | 50 fixture files hard-linked and registered through local import | 50 items at hash paths; zero writes under the source folder; median 2 s or less per file; rerun adds 0; Jobs page effect and library-root behaviour recorded | One bulk register function in the engine port file |
| D4 | 1,000 mixed saves, 20 forced same-record races, a kill between line and save; restore into a fresh profile | Equal counts; 0 lost updates; 0 removed pictures returned; second restore adds 0 rows | Journal lines written under the save lock |
| D5 | Kill after steps 3, 4 and 5 on a fixture; same bytes from a second link (with runtime) | After retry: one file, one item, one side row per picture; second link gives 1 file and 2 capture rows | Sequence reopens before gate G2 |
| D6 | Write to `sb_capture` without a publication on the pinned database | Refused | Checks stay in the write function only |

</topic>
