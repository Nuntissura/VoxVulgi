---
file_id: wp-0365-sourcebook-job0007-stills-refinement
file_kind: refinement
updated_at: 2026-12-05
---

<topic id="scope" wp="WP-0365">

# Scope

Packet 9 of Sourcebook (plan `governance/research/sourcing_manager_planning_20261203/SOURCEBOOK_PLAN.md`, delivery table row 9: "Job 0007 stills by hard link | No write under the job; rerun adds 0 | Needs 5, 8, G3"). Thin order 0, 1, 2, 3, 8, 4, 5, 9, 6, 7: packets 5 (WP-0361) and 8 (WP-0364) are DONE and G3 passed and was extended; this packet comes before WP-0362 (calendar), which places these pictures with a repeatable "attach from batch" step, and before WP-0367 (capture), because "its 5,300 hashes prevent re-downloads".

Operator request: "proceed" (relayed by the lead, 2026-12-05), within "All defaults" (O1), O2 and O3.

What the packet does (contract `WP-0365_SOURCEBOOK_JOB0007_STILLS_v1.json`):

- New crate `voxvulgi_adopt` for everything engine-free (A01, A02).
- A preview that writes nothing over the old job's lists and its three folders, one level deep, with every picture hashed and an exact report (A05, A06).
- Approval of that report, then the bring-in: hard link into `<data root>/<3 hex>/<scrape id>.<type>`, register-by-hash, one capture per picture with the old facts as claims, rejects Hidden, small pictures visible, the 21 roster accounts as sources out of reach (A07, A08, A15).
- Zero writes under the job, rerun adds 0, crash and resume, cancel, copy only with a tick (A09 to A13).
- The Brought in tab, the batch line and the "No event yet" shelf grouped by the old lists' dates; the viewer's "Brought in" block (A17, A25 to A27).
- Journal kinds `capture.def` and `batch.def`, repair, Check now, restore and vv; G3 rerun over 18 kinds (A04, A20 to A24).
- A read-only preview of the real job 0007 for the operator; the real bring-in is the operator's own action at the next stop (A39).

Non-goals: events, placement and "attach from batch" (packet 6); colours, walks, "Dug" (7, 12); "Mentioned, not listed" rows beyond the roster (15; claims keep the data); linking the out-of-reach accounts to a subject (7); the 174,995 video stills and every other folder of the job; jobs 0004 to 0006; any fetch; any write under the job; removing brought-in pictures; moving the store with the data folder; identity checks; age filters; any engine file.

Invariants: CLAUDE.md user data preservation (the job is third-party data, read-only; nothing deleted); database-first startup and shutdown order (VV-STARTUP-001 to 004, VV-DBRUNTIME-005); no file or folder name carries a person, event, date, place, source or job (O3); version 0.2.1 and `BUILD_CHANGELOG.md` unchanged; no drive letter in product code; nothing committed until the operator asks; the standing rule binds every microtask.

</topic>

<topic id="current-state" wp="WP-0365">

# Current state (read 2026-12-05, `main` at a721d5a, working tree clean)

## Job 0007 (read-only; commands below)

- Task folder: `D:\Projects\Image_sourcing\lora_avatar_test_0007\task_cwb_isrc_0007_01K9Z8Y7X6W5V4T3S2R1Q0P9N8` (context/02 `subject_task_root`). Top level: `.facial`, `.facial-media-retirement`, `.git`, `app`, `assistant_workspace`, `contact_sheets`, `governance`, `handoffs`, `intake`, `logs`, the stray `q*.jsonl` / `q*.err` files, and cookie files whose names were filtered out of the listing and never opened.
- The three folders, one level, files only:

| Folder | Files | Pictures | Bytes | Types | Subfolders |
|---|---|---|---|---|---|
| `intake/accepted` | 4,105 | 4,105 | 2,776,502,965 | jpg 4,043, jpeg 26, png 19, webp 17 | 1 (`operator_rejects`) |
| `intake/accepted/operator_rejects` | 544 | 543 | 540,374,275 | jpg 526, png 8, webp 9, .gitkeep 1 | 0 |
| `intake/supplemental_sub1080_unique_images` | 656 | 655 | 205,255,745 | jpg 574, png 10, webp 71, .gitkeep 1 | 3 quarantine folders (not read) |

  Total 5,303 pictures, 3,522,132,985 bytes (3.52 GB); the plan says "5,305 stills named by its lists".
- Lists in `logs/`: `<task>.media_items.jsonl` 25,288,091 bytes; `<task>.supplemental_sub1080_unique_images.jsonl` 2,894,783 bytes; `<task>.media_events.jsonl` 10,970,101 bytes (not read by adoption); the screen-grab ledger 459 MB and two `.bak` copies (never read).
- Row shapes (first rows and row 5,001 only): media_items rows carry `item_id, canonical_filename (<task>.b0001.i<7>.s<sha8>.<ext>), current_lane, current_path, original_filename, sha256, width, height, short_side, review_status, gate_result, source{direct_url, source_url, source_family, seed_id, quota_bucket, ...}` plus agent prose (`correction`, `headshot_review`); sub1080 rows add `accepted_at` (RFC 3339), `dimensions`, `quality_checks` and `source{event_date 'YYYY-MM-DD', event_date_token 'YYMMDD', event_label, event_type, source_page_title, target_subject, ...}`. Seed ids and original file names carry YYMMDD tokens (`01_seed_kpopping_260404_...`). Several values are typed-strings risks (`2025-09-23`, `2026-05-24T16:30:21Z`).
- Roster: `assistant_workspace/notes/summer_fansite_registry.json`, 4,215 bytes, `accounts` 21 × {handle, uid, type}.
- Volumes: D: NTFS 16.0 TB, 3.77 TB free; C: NTFS 8.0 TB, 254.6 GB free. `fsutil behavior query disablelastaccess` = 2 (system managed, last-access updates enabled): any read of a job file can update its last access time, so the zero-write proof excludes it.

Commands run (all read-only):

```text
ls -la <task root> | grep -v -i cookie ; ls -la <task root>/logs ; ls <task root>/intake
python -I (stdlib json, itertools.islice): first 2 rows of media_items.jsonl, row 5,001, first row of the sub1080 ledger, first 2 rows of media_events.jsonl (values cut at 60 characters)
ls -la <task root>/assistant_workspace/notes | grep -v -i cookie ; python -I: key shape of summer_fansite_registry.json (types and lengths only)
PowerShell Get-ChildItem -LiteralPath <folder> -File -Force / -Directory -Force (one level) for the three folders, Measure-Object Length, Group-Object Extension
Get-Volume -DriveLetter D, C ; fsutil behavior query disablelastaccess
```

## Code (a721d5a)

- `voxvulgi_sourcebook_host/src/register.rs` (139 lines): `register_by_hash` per file Known / Linked / Registered through `desktop_import_local_file(paths, path, false, false)`, single flight per hash, `item.hash` through the save sequence; "packet 9 uses it".
- `voxvulgi_handoff`: `sha256_file` (1 MiB buffer, cancel), `sniff_type`, `Placer` (hard link to `<id>.part`, hash the placed bytes, final name by `hard_link`, never `rename`, copy with `create_new` on OS errors 17, 1, 50, 1142, removes only its own `.part`).
- Engine `surreal_desktop_localization.rs:363-492`: isolated profiles refuse import sources outside the profile; the installed profile registers the canonical path in place; free text bound with a `~` prefix (`bind_literal_text_fields`). `library.rs:686-701`: the title is the file stem.
- `voxvulgi_journal::same_volume` compares path prefixes. `voxvulgi_sourcebook::runs`: `KEEP_FINISHED` 20, `EXCLUSIVE` on one line. `commands.rs`: one `DESCRIPTORS` table. Host `registry.rs`: `Surface::Window | Bridge`.
- `voxvulgi_subjects/src/rows.rs:35-38`: a 32-hex key comes back uuid-shaped and is normalised on read, so this packet's ids are 64 hex.
- Sizes (workspace rules): voxvulgi_sourcebook 4,605; host 4,296 of 4,400; voxvulgi_subjects 4,279; voxvulgi_restore 3,589; voxvulgi_journal 3,836; voxvulgi_annotations 3,334; voxvulgi_kernel 1,774; voxvulgi_handoff 825; vv 496.

## Asset repository (read-only)

`D:/Projects/LLM projects/.assets/assets`: local `codex/handpick` at 388f29fb; `git fetch origin` on 2026-12-05 shows `origin/codex/handpick` at 93fcc0d5 (not pulled). `git grep` on origin by behaviour (hard link, import, adopt, dry run, preview, manifest): only `Ferric_Forager/product/crates/fforager-storage` (redb archive store with import batches and markers: source identity, source digest, line number; a test that a hard-linked stage file is refused before truncation) and studio file importers. Nothing owns adopt-in-place with hash naming, so nothing is adopted; the marker pattern (list digest and line per row) and the "never open a linked file for writing" lesson are taken. The create-assets bootstrap was not run and is not needed for this packet.

</topic>

<topic id="research" wp="WP-0365">

# Research basis

## Sources checked

| Area | Source | What it says, as used here |
|---|---|---|
| Hard links | [CreateHardLinkW](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-createhardlinkw) | NTFS only, files only; all links of a file on one volume; at most 1023 links per file; one security descriptor per file; directory-entry attributes refresh only through the link used. Taken: same-volume rule, 1142 handled, link count rises by one, no write to the source name. |
| Last access | [fsutil behavior](https://learn.microsoft.com/windows-server/administration/windows-commands/fsutil-behavior), [Disabling last access time (Microsoft, 2006)](https://techcommunity.microsoft.com/blog/filecab/disabling-last-access-time-in-windows-vista-to-improve-ntfs-performance/423328) | Last-access updates turn reads into metadata writes; system-managed mode is the default. Taken: the zero-write proof hashes name, size, last write, creation time and attributes, never last access. |
| Add in place vs copy | [Lightroom Classic import options](https://helpx.adobe.com/ie/lightroom-classic/desktop/import-photos/photo-video-import-options.html) (search extract) | "Add" keeps files where they are; "Don't import suspected duplicates" (name, capture time, size); the "New photos" filter hides already-imported ones in the preview. Taken: a preview with duplicates shown before anything happens; our duplicate test is the content hash. |
| External library | [Immich libraries](https://docs.immich.app/features/libraries) | Read-only mounts recommended; metadata lives in Immich, not in the files; a moved file becomes a new asset. Taken: the job is read-only to us; facts live in VoxVulgi; content-hash names survive moves. |
| Hash dedupe on upload | [Immich asset-media.service.ts](https://raw.githubusercontent.com/immich-app/immich/main/server/src/services/asset-media.service.ts) (source) | `getUploadAssetIdByChecksum` returns the existing id with status DUPLICATE (SHA-1 per user). Taken: Known answers the existing item and adds no new one. External libraries reportedly skip that check (community threads), the trap E16 avoids. |
| Originals and import | [PhotoPrism import](https://docs.photoprism.app/user-guide/library/import/) | Indexing reads originals in place; import copies (or moves) into originals with a checksum in the name. Taken: hash name in our own store, never move. Duplicate page answered 404. |
| Hash store | [hydrus FAQ](https://hydrusnetwork.github.io/hydrus/faq.html), [hydrus storage](https://hydrusnetwork.github.io/hydrus/database_migration.html), [ClientImportFileSeeds.py](https://raw.githubusercontent.com/hydrusnetwork/hydrus/master/hydrus/client/importing/ClientImportFileSeeds.py) (source) | Files stored by hash in 256 prefix folders; file names are not identity; a pre-import status from the sha256 ("already in db", "previously deleted"). Taken: Known and "removed earlier, not brought back" before any file work; the old file name kept only as a claim. |
| Content-addressed stores | [Git objects](https://git-scm.com/book/en/v2/Git-Internals-Git-Objects), [restic repository](https://restic.readthedocs.io/en/stable/100_references.html) | Objects named by hash under prefix folders; written once, never modified; data before index. Taken: `<3 hex>/<scrape id>.<type>`, never overwrite, rows only after the file is in place. |
| Collections | [digiKam collections](https://docs.digikam.org/en/setup_application/collections_settings.html) | Collections are folders the database points to; monitoring is costly; a moved disk needs "Update path". Taken: no folder watching; a rerun preview finds changes. |
| Dry run and resume | [immich-go best practices](https://sweepies.github.io/immich-go/guide/best-practices), search extracts of [NeMo Curator resumable processing](https://docs.nvidia.com/nemo/curator/latest/reference/infra/resumable-processing) and an import-pipeline design page | Dry run on a subset first; "safe to restart" with skips; resume needs idempotent sinks and deterministic names; a rerun's plan equals the first minus what is done. Taken: approval bound to the exact report and folder digest; content-keyed, idempotent writes; continue means preview again. |
| Asset | `Ferric_Forager` import markers and hard-link test (origin/codex/handpick) | Per row: source identity, digest, line. Taken: list digests on the batch, line numbers in claims; no linked file opened for writing. |
| Repo | spike 12 (`wp_runs/WP-0356/spike_12/summary.md`), register.rs, handoff, WP-0361 typed-strings and uuid findings | 50 links, zero source writes, rerun 0 with register-by-hash; isolated import has no image formats (no thumbnails); the typed-strings class; uuid-shaped strings. |

Blocked or thin: the Lightroom import page answered 403 (search extracts used); PhotoPrism's duplicate-detection developer page answered 404; Immich external-library dedupe is from community threads and generated code summaries only; restic's resume behaviour is not on its reference page. Not confirmed by any source: thumbnail cost per picture on the installed app (spike 12 estimate 1.1 to 1.2 s, UNVERIFIED; the real bring-in's progress line measures it); whether `x:@handle` stays text on the pinned server (MT-04 probes it).

## Patterns taken

- Preview first, exact counts, then one approval (Lightroom, immich-go).
- Identity by content hash, existing item answered, deleted not resurrected (Immich, hydrus).
- Hash-named, write-once store in prefix folders (git, restic, hydrus).
- Facts in the database, never in the files or names (Immich, O3).
- Idempotent sinks and deterministic names make resume a rerun (NeMo Curator, immich-go).
- Source digest and line per imported row (Ferric_Forager markers).

## Rejected options

- Copy by default; symbolic links; registering the job's own files in place.
- A report file on disk; trusting the lists' hashes.
- An intent journal line before the link (the job's files are the intent; reruns recover).
- Claims as typed fields before WP-0372; whole rows as claims.
- Adoption code in voxvulgi_sourcebook or the host; raising the host limit.
- A Batch filter in the Gallery; a system tag; a disabled "Place on event".
- Agents starting the real bring-in on the installed app.
- A real bring-in into a throwaway proof profile.

## Selected approach

The contract's decisions lead, crates, skeleton-first, job-format, preview, approval, store-and-links, copy-mode, adoption, claims, batch, accounts, resume, pacing, journal-kinds, repair, restore, vv, ui, interface-answers, real-job, schema, earlier-tests, fixtures, rollback-check and memory-gate.

## Validation plan

Pure unit tests in voxvulgi_adopt with a recording JobFs and a fake AdoptHost (opened-file set, report categories, claims, resume, crash points, cancel, copy rules); handoff link-only and part recovery; kernel, journal, vv and restore tests; host store tests on the pinned server (round-trip probe of risky strings, EXPLAIN without Sort, paging, budgets, counting port, refusals, answer fields); jsdom tests at 800x600 and 1280x800; then the governed core build and hidden-app proofs P01 to P18 on fixtures J1, J2, J5 with listings, fsutil and independent reads, the G3 drill for 18 kinds, the rollback check, and one read-only preview of the real job.

</topic>

<topic id="red-team" wp="WP-0365">

# Red team

| Risk | Failure scenario | Minimum control |
|---|---|---|
| Write under the job | A `.part`, thumbnail, report or rename lands in the old job | Placer writes only in the store; engine thumbnails go to app data; JobFs has no write method; listing hashes before and after on J1, J2, J5 and the real job (A05, A09, A39) |
| Credential file opened | The reader globs the job and opens cookie files | Fixed path table; names with cookie, credential, token or auth refused; decoys in fixtures; recording JobFs (A05) |
| Tree walk | 2.4 million files listed, minutes of disk and memory | One level of three folders only; subfolders counted, never opened (A05) |
| Linked file written | A copy path opens the existing store or job name for writing and truncates both | Only create_new opens a file for writing; final names by hard_link; leftover `.part` never reopened for writing (Ferric_Forager lesson) (A13) |
| Wrong duplicate rule | Lists' sha256 trusted; a hand-moved file gets the wrong facts | Computed hash is the identity; mismatches listed and flagged (A06, A08) |
| Rerun duplicates | Plain local import adds 5,303 duplicates (spike 12) | register_by_hash only; rerun proof 0 items, 0 files, 2 lines (A10) |
| Removed picture returns | A picture the operator removed comes back | Folded removed is checked before file work (A08) |
| Typed strings | Dates, `a:b` or uuids in claims or labels are stored typed and read back changed (WP-0372 open) | Claims inside one JSON text starting with `[`; batch text through `~`; integers for days; 64-hex ids; round-trip test of risky shapes (A14) |
| Uuid-shaped ids | 32-hex keys come back as uuids (WP-0361) | 64-hex ids; item_id normalised on read (A14) |
| Save gate held long | Imports or hashing inside the gate freeze notes (red team 7) | Gate covers one chunk commit; file and child-process work outside; holds under 250 ms (A18, A31) |
| Disk hammering while gaming | The preview and import saturate D: | One picture at a time, 1 MiB reads, pauses, exclusive run, cancel within 3 s; memory gate before timed proofs (A12, A18) |
| Store port hammering | Thousands of requests per second | Chunked saves; at most 15 requests per picture on average (A18) |
| Data folder on C: | Links fail; 3.52 GB copied silently to C: | Same-disk line in the report; copy only with a tick; free-space floor (A13; operator question 1) |
| Link limit | 1023 links on a file used by Facial folders | Error 1142 handled as not linkable; copy only with the tick |
| Approval drift | The folder changes between report and start | report_hash and listing_digest checked at start; 60-minute window (A07) |
| Agent starts the real import | An injected instruction or agent bulk-imports | Start served only from the window on installed profiles (A07) |
| Crash mid-run | Stray `.part`, items without captures, half a chunk | Every crash point proven; recover_part; repair voids unsaved lines; continue = new preview (A11) |
| Repair misses a field | WP-0364 D1: a field not read back, lines voided at restart | Per-kind read-back test; restarts after every action group (A20) |
| Journal growth | 5,303 lines of claims slow startup repair | Tail read from the segment end; 8 MiB segments; repair time measured after J5 (A20) |
| Paging repeats or skips | Many pictures share a claimed day | Keyset (claim_day, item_id); 1,050 same-day test; index without Sort (A17) |
| Retired or hidden shown | Rejects or removed pictures appear on the shelf (WP-0361 D1 class) | Lane rules; removed never shown; Hidden view only for rejects (A17, A25) |
| Layout at 800x600 | Report table or viewer block cut off (WP-0360 D1, D2) | jsdom layout tests; hidden snapshots judged (A26, A27) |
| UI reads missing fields | WP-0360 D9 class | Contract tests both sides (A28) |
| sourcebook or host grows | Packet passes a crate limit | Dispatch table; budgets; stop and report (A02) |
| Names leak | A store or Facial name carries the job or a person | Only `<3 hex>/<64 hex>.<type>`; title is the scrape id; name scan (A36) |
| Rollback refuses journal | The WP-0361 build meets two new kinds | Unknown kinds tolerated since WP-0361; proof (A33) |
| Edited job picture | A tool edits a job file in place; the library picture changes with it | Stated in the manual; a rerun preview reports "changed since brought in" |
| Data folder moved later | New bring-ins go elsewhere; old pictures stay at the old root | Library paths still valid (old folder kept); manual sentence; restore pictures folder is the old root |
| Proof touches live data | A script writes the operator profile or the real job | Scripts refuse %APPDATA%\com.voxvulgi.voxvulgi and D:\Projects\Image_sourcing for writes; listings identical (A36, A39) |
| Version drift | A build bumps the version | -ExpectedVersion 0.2.1; hashes before and after (A35) |
| Other agents' edits | Shared files changed by another packet | Precondition git status; stop and report (A38) |

</topic>

<topic id="open-decisions" wp="WP-0365">

# Open decisions (defaults used until the lead or operator says otherwise)

1. **Operator question 1: the Sourcebook data folder on D:.** Default: moved to a folder on D: at the next stop before the real bring-in (nothing to do if it already is). If no: "Copy instead" writes 3.52 GB onto the data folder's disk and needs a tick.
2. **Operator question 2: straight into Summer's book.** Default: no; "Also add to the book of" stays on No book and the operator adds later with one click.
3. **Files no list names.** Default: left out and counted; a report tick includes them.
4. **Limits.** 50 pictures per chunk, pauses 20 ms and 200 ms, 60 minutes to approve, 200 sample names, 8 claim rows and 16 KiB per picture, 50,000 pictures per job, 25 GB floor for copies. Keep until the real bring-in's numbers.
5. **Mentioned-not-listed rows.** Deferred to packet 15; claims keep the data.
6. **Repo authority text.** None.

</topic>
